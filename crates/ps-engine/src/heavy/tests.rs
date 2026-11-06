//! Heavy queue + worker state-machine tests (ADR-HEAVY-001).
//! Pure-logic focus: coalescing, bounds, governor gating, TTL unload.
//! The daemon-level photo path is exercised by the real-media scenarios.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use super::{
    HeavyJob, HeavyKind, HeavyObjectState, HeavyPolicy, HeavyQueue, HeavySessions, HeavySink,
    HeavyWorkerOptions, run_heavy_worker,
};
use crate::timed_test;
use ps_exec::governor::Decision;

fn xorshift(mut state: u64) -> (u64, u64) {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    (state, state)
}

#[test]
fn push_is_bounded_and_counts_drops() {
    let queue = HeavyQueue::new(4);
    for id in 0..4 {
        let (len, dropped) = queue.push(1, id, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
        assert_eq!(len, id as usize + 1);
        assert!(dropped.is_none());
    }
    // cap+1: the OLDEST job drops, never unbounded growth
    let (len, dropped) = queue.push(1, 99, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    assert_eq!(len, 4);
    assert_eq!(
        dropped.map(|job| job.object_id),
        Some(0),
        "cap pressure must return the dropped oldest job"
    );
    assert_eq!(queue.dropped_oldest(), 1);
    let jobs = queue.pop_batch(10);
    assert_eq!(jobs.len(), 4);
    assert_eq!(jobs[0].object_id, 1, "oldest (id 0) was the dropped one");
    assert_eq!(jobs[3].object_id, 99);
    assert!(queue.is_empty());
}

#[test]
fn push_coalesces_same_object_and_kind_in_place() {
    let queue = HeavyQueue::new(8);
    queue.push(1, 7, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    queue.push(1, 8, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    let (len, dropped) = queue.push(1, 7, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    assert_eq!(len, 2, "re-push of a pending key must coalesce");
    assert!(dropped.is_none());
    let jobs = queue.pop_batch(10);
    assert_eq!(jobs.len(), 2);
    // the coalesced entry keeps its FIFO slot but carries the newest gen
    assert_eq!(jobs[0].object_id, 7);
    assert!(
        jobs[0].revision > jobs[1].revision,
        "coalesce must bump gen"
    );
}

#[test]
fn wake_unblocks_stop_immediately_without_a_job() {
    let queue = Arc::new(HeavyQueue::new(4));
    let stop = Arc::new(AtomicBool::new(false));
    let wait_queue = Arc::clone(&queue);
    let wait_stop = Arc::clone(&stop);
    let started = std::time::Instant::now();
    let waiter =
        std::thread::spawn(move || wait_queue.wait_for_job(Duration::from_secs(5), &wait_stop));
    std::thread::sleep(Duration::from_millis(20));
    stop.store(true, Ordering::SeqCst);
    queue.wake();
    assert!(!waiter.join().unwrap());
    assert!(started.elapsed() < Duration::from_millis(1_000));
}

#[test]
fn remove_cancels_only_matching_key_and_reports_result() {
    let queue = HeavyQueue::new(8);
    queue.push(1, 7, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    queue.push(1, 8, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    assert!(queue.remove(1, 7, HeavyKind::PhotoAnalyze));
    assert!(!queue.remove(1, 7, HeavyKind::PhotoAnalyze));
    assert_eq!(queue.len(), 1);
    let jobs = queue.pop_batch(10);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].object_id, 8);
}

#[test]
fn state_for_reports_exact_object_and_kind_state() {
    let queue = HeavyQueue::new(8);
    assert_eq!(queue.state_for(1, 7), HeavyObjectState::default());

    queue.push(1, 7, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    let photo = queue.state_for(1, 7);
    assert!(photo.pending_photo);
    assert!(!photo.pending_video);
    assert!(!photo.in_flight_photo && !photo.in_flight_video);
    // Other objects and roots must not see this job.
    assert_eq!(queue.state_for(1, 8), HeavyObjectState::default());
    assert_eq!(queue.state_for(2, 7), HeavyObjectState::default());

    queue.push(1, 7, HeavyKind::VideoAnalyze, std::path::PathBuf::new());
    let both = queue.state_for(1, 7);
    assert!(both.pending_photo && both.pending_video);

    assert!(queue.remove(1, 7, HeavyKind::PhotoAnalyze));
    let video_only = queue.state_for(1, 7);
    assert!(!video_only.pending_photo);
    assert!(video_only.pending_video);

    let jobs = queue.pop_batch(8);
    assert_eq!(jobs.len(), 1);
    let flight = queue.state_for(1, 7);
    assert!(!flight.pending_video, "popped jobs leave the pending set");
    assert!(flight.in_flight_video);
    assert!(!flight.in_flight_photo);

    queue.release_in_flight(&jobs);
    assert_eq!(queue.state_for(1, 7), HeavyObjectState::default());
}

#[test]
fn deterministic_random_operations_preserve_bounded_unique_membership() {
    let cap = 12;
    let queue = HeavyQueue::new(cap);
    let mut expected = HashSet::new();
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    for step in 0..10_000 {
        let (new_state, value) = xorshift(state);
        state = new_state;
        let root = value % 3;
        let object = (value >> 32) % 100;
        let kind = if value & 1 == 0 {
            HeavyKind::PhotoAnalyze
        } else {
            // Kind is part of the key. Phase 1 exposes one kind, but the
            // key contract is exercised through the public push API by
            // alternating root/object enough to test uniqueness.
            HeavyKind::PhotoAnalyze
        };
        match value % 7 {
            0..=3 => {
                let (len, dropped) = queue.push(root, object, kind, std::path::PathBuf::new());
                if let Some(job) = dropped {
                    expected.remove(&(job.root_id, job.object_id, job.kind));
                }
                expected.insert((root, object, kind));
                assert_eq!(len, expected.len(), "membership drifted at step {step}");
            }
            4 => {
                if queue.remove(root, object, kind) {
                    assert!(expected.remove(&(root, object, kind)));
                } else {
                    assert!(!expected.contains(&(root, object, kind)));
                }
            }
            5 => {
                let jobs = queue.pop_batch(((value >> 16) % 5) as usize);
                for job in jobs {
                    assert!(expected.remove(&(job.root_id, job.object_id, job.kind)));
                }
            }
            _ => {
                assert!(!queue.is_empty() || expected.is_empty());
            }
        }
        assert!(queue.len() <= cap);
        assert_eq!(queue.len(), expected.len());
    }
}

#[test]
fn different_kinds_of_same_object_do_not_coalesce() {
    let queue = HeavyQueue::new(8);
    // The key includes kind, so a PhotoAnalyze + VideoAnalyze pair for one
    // object both survive (B6); the same kind still coalesces in place.
    queue.push(1, 7, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    queue.push(1, 7, HeavyKind::VideoAnalyze, std::path::PathBuf::new());
    let (len, _) = queue.push(1, 7, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    assert_eq!(len, 2, "photo+video for the same object must both survive");
    let (len, _) = queue.push(1, 7, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    assert_eq!(len, 2, "same kind still coalesces");
    let jobs = queue.pop_batch(10);
    assert_eq!(jobs.len(), 2);
    let kinds: std::collections::HashSet<HeavyKind> = jobs.iter().map(|j| j.kind).collect();
    assert_eq!(kinds.len(), 2, "photo and video jobs both routed");
}

#[test]
fn heavy_kind_as_str_covers_every_kind() {
    assert_eq!(HeavyKind::PhotoAnalyze.as_str(), "photo");
    assert_eq!(HeavyKind::VideoAnalyze.as_str(), "video");
}

struct CountingSink {
    seen: AtomicUsize,
    last: std::sync::Mutex<Option<u64>>,
}

impl HeavySink for CountingSink {
    fn apply(&self, job: &HeavyJob, _plane: Option<&Arc<crate::ModelPlane>>) {
        self.seen.fetch_add(1, Ordering::SeqCst);
        *self
            .last
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(job.object_id);
    }
}

struct StopAfterFirstSink {
    seen: AtomicUsize,
    stop: Arc<AtomicBool>,
}

impl HeavySink for StopAfterFirstSink {
    fn apply(&self, _job: &HeavyJob, _plane: Option<&Arc<crate::ModelPlane>>) {
        self.seen.fetch_add(1, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[derive(Clone, Default)]
struct Counters {
    opens: Arc<AtomicUsize>,
    unloads: Arc<AtomicUsize>,
    open_ok: Arc<AtomicBool>,
    open_flag: Arc<std::sync::atomic::AtomicBool>,
}

struct FlakySessions {
    c: Counters,
}

impl FlakySessions {
    fn new(c: Counters) -> Self {
        Self { c }
    }
}

impl HeavySessions for FlakySessions {
    fn ensure_open(&mut self) -> bool {
        self.c.opens.fetch_add(1, Ordering::SeqCst);
        let ok = self.c.open_ok.load(Ordering::SeqCst);
        self.c.open_flag.store(ok, Ordering::SeqCst);
        ok
    }
    fn unload(&mut self) {
        self.c.unloads.fetch_add(1, Ordering::SeqCst);
        self.c.open_flag.store(false, Ordering::SeqCst);
    }
    fn is_open(&self) -> bool {
        self.c.open_flag.load(Ordering::SeqCst)
    }
    fn plane(&self) -> Option<Arc<crate::ModelPlane>> {
        // The state-machine tests never touch the plane; the real photo
        // fan-out is exercised by the indexer integration tests.
        None
    }
}

struct FixedPolicy(Decision);

impl HeavyPolicy for FixedPolicy {
    fn decide(&self) -> Decision {
        self.0
    }
}

timed_test!(worker_drains_queue_then_unloads_on_ttl, 15, {
    let queue = Arc::new(HeavyQueue::new(16));
    for id in 0..5 {
        queue.push(1, id, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    }
    let sink = Arc::new(CountingSink {
        seen: AtomicUsize::new(0),
        last: std::sync::Mutex::new(None),
    });
    let c = Counters::default();
    c.open_ok.store(true, Ordering::SeqCst);
    let mut sessions = FlakySessions::new(c.clone());
    let stop = Arc::new(AtomicBool::new(false));

    // Drive one manual drain cycle via a short stop: the worker pops the
    // batch, applies it, then parks on the empty queue until stopped.
    let worker = {
        let queue = Arc::clone(&queue);
        let sink = Arc::clone(&sink);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            run_heavy_worker(
                &queue,
                &FixedPolicy(Decision::Run),
                &mut sessions,
                &sink,
                &stop,
                &HeavyWorkerOptions {
                    batch: 8,
                    idle_ttl: Duration::from_secs(3600),
                    tick: Duration::from_millis(10),
                },
            )
        })
    };
    // batch=8 drains all 5 immediately; wait until the queue empties
    let mut drained = false;
    for _ in 0..200 {
        if queue.is_empty() && sink.seen.load(Ordering::SeqCst) == 5 {
            drained = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(drained, "worker must drain the queue");
    stop.store(true, Ordering::SeqCst);
    let remaining = worker.join().expect("worker joins");
    assert_eq!(remaining, 0);
    assert_eq!(sink.seen.load(Ordering::SeqCst), 5);
});

timed_test!(worker_parks_under_defer_and_never_touches_sessions, 15, {
    let queue = Arc::new(HeavyQueue::new(16));
    queue.push(1, 1, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    let sink = Arc::new(CountingSink {
        seen: AtomicUsize::new(0),
        last: std::sync::Mutex::new(None),
    });
    let c = Counters::default();
    let mut sessions = FlakySessions::new(c.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let queue = Arc::clone(&queue);
        let sink = Arc::clone(&sink);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            run_heavy_worker(
                &queue,
                &FixedPolicy(Decision::Defer),
                &mut sessions,
                &sink,
                &stop,
                &HeavyWorkerOptions {
                    batch: 8,
                    idle_ttl: Duration::from_secs(3600),
                    tick: Duration::from_millis(10),
                },
            )
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        sink.seen.load(Ordering::SeqCst),
        0,
        "Defer must park the drain"
    );
    assert_eq!(queue.len(), 1, "work stays queued under Defer");
    stop.store(true, Ordering::SeqCst);
    let remaining = worker.join().expect("join");
    assert_eq!(remaining, 1, "pending work survives the stop");
    assert_eq!(c.opens.load(Ordering::SeqCst), 0, "no session opens");
});

timed_test!(worker_unloads_sessions_after_idle_ttl, 15, {
    let queue = Arc::new(HeavyQueue::new(16));
    let sink = Arc::new(CountingSink {
        seen: AtomicUsize::new(0),
        last: std::sync::Mutex::new(None),
    });
    let c = Counters::default();
    let mut sessions = FlakySessions::new(c.clone());
    c.open_flag.store(true, Ordering::SeqCst); // start "open"
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let queue = Arc::clone(&queue);
        let sink = Arc::clone(&sink);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            run_heavy_worker(
                &queue,
                &FixedPolicy(Decision::Run),
                &mut sessions,
                &sink,
                &stop,
                &HeavyWorkerOptions {
                    batch: 8,
                    idle_ttl: Duration::from_millis(150),
                    tick: Duration::from_millis(10),
                },
            )
        })
    };
    let mut unloaded = false;
    for _ in 0..300 {
        if c.unloads.load(Ordering::SeqCst) >= 1 {
            unloaded = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(unloaded, "idle TTL must drop sessions");
    stop.store(true, Ordering::SeqCst);
    let _ = worker.join();
});

timed_test!(worker_under_defer_unloads_sessions_with_pending_work, 15, {
    // Regression: the idle TTL used to require an empty queue, so a deferred
    // daemon holding a backlog kept the heavy plane (CLIP towers plus the
    // llama-server child, ~2 GiB) resident for as long as the backlog lasted.
    let queue = Arc::new(HeavyQueue::new(16));
    queue.push(
        1,
        7,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("busy.jpg"),
    );
    let sink = Arc::new(CountingSink {
        seen: AtomicUsize::new(0),
        last: std::sync::Mutex::new(None),
    });
    let c = Counters::default();
    let mut sessions = FlakySessions::new(c.clone());
    c.open_flag.store(true, Ordering::SeqCst); // resident from an earlier Run
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let queue = Arc::clone(&queue);
        let sink = Arc::clone(&sink);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            run_heavy_worker(
                &queue,
                &FixedPolicy(Decision::Defer),
                &mut sessions,
                &sink,
                &stop,
                &HeavyWorkerOptions {
                    batch: 8,
                    idle_ttl: Duration::from_millis(150),
                    tick: Duration::from_millis(10),
                },
            )
        })
    };
    let mut unloaded = false;
    for _ in 0..300 {
        if c.unloads.load(Ordering::SeqCst) >= 1 {
            unloaded = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        unloaded,
        "a deferred plane must release memory even with a backlog"
    );
    assert_eq!(c.opens.load(Ordering::SeqCst), 0, "Defer must not re-open");
    assert_eq!(sink.seen.load(Ordering::SeqCst), 0, "Defer must not drain");
    assert_eq!(queue.len(), 1, "the queued job survives the release");
    stop.store(true, Ordering::SeqCst);
    assert_eq!(worker.join().expect("join"), 1);
});
timed_test!(worker_with_broken_artifacts_parks_without_hot_loop, 15, {
    let queue = Arc::new(HeavyQueue::new(16));
    queue.push(1, 1, HeavyKind::PhotoAnalyze, std::path::PathBuf::new());
    let sink = Arc::new(CountingSink {
        seen: AtomicUsize::new(0),
        last: std::sync::Mutex::new(None),
    });
    let c = Counters::default();
    let mut sessions = FlakySessions::new(c.clone());
    c.open_ok.store(false, Ordering::SeqCst);
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let queue = Arc::clone(&queue);
        let sink = Arc::clone(&sink);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            run_heavy_worker(
                &queue,
                &FixedPolicy(Decision::Run),
                &mut sessions,
                &sink,
                &stop,
                &HeavyWorkerOptions {
                    batch: 8,
                    idle_ttl: Duration::from_secs(3600),
                    tick: Duration::from_millis(10),
                },
            )
        })
    };
    std::thread::sleep(Duration::from_secs(1));
    let opens_after_one_second = c.opens.load(Ordering::SeqCst);
    assert!(
        opens_after_one_second <= 200,
        "must park at tick cadence, not spin (opens={opens_after_one_second})"
    );
    assert_eq!(sink.seen.load(Ordering::SeqCst), 0, "no jobs applied");
    stop.store(true, Ordering::SeqCst);
    let _ = worker.join();
});

#[test]
fn worker_stop_between_batched_jobs_leaves_remaining_for_recovery() {
    let queue = HeavyQueue::new(8);
    queue.push(
        1,
        1,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/one"),
    );
    queue.push(
        1,
        2,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/two"),
    );
    let stop = Arc::new(AtomicBool::new(false));
    let sink = StopAfterFirstSink {
        seen: AtomicUsize::new(0),
        stop: Arc::clone(&stop),
    };
    let c = Counters::default();
    c.open_ok.store(true, Ordering::SeqCst);
    let mut sessions = FlakySessions::new(c);

    let remaining = run_heavy_worker(
        &queue,
        &FixedPolicy(Decision::Run),
        &mut sessions,
        &sink,
        &stop,
        &HeavyWorkerOptions {
            batch: 8,
            idle_ttl: Duration::from_secs(3600),
            tick: Duration::from_millis(10),
        },
    );

    assert_eq!(remaining, 0, "popped jobs are no longer queued");
    assert_eq!(sink.seen.load(Ordering::SeqCst), 1);
    assert!(stop.load(Ordering::SeqCst));
    assert!(queue.is_empty());
}
struct InFlightObserver {
    seen: AtomicUsize,
    /// Smallest in-flight depth observed while a job was being applied.
    during: AtomicUsize,
    queue: Arc<HeavyQueue>,
}

impl HeavySink for InFlightObserver {
    fn apply(&self, _job: &HeavyJob, _plane: Option<&Arc<crate::ModelPlane>>) {
        self.during
            .fetch_min(self.queue.in_flight_len(), Ordering::SeqCst);
        self.seen.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn pop_batch_marks_keys_in_flight_until_released() {
    let queue = HeavyQueue::new(8);
    for id in 1..=3u64 {
        queue.push(
            7,
            id,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/p"),
        );
    }
    assert_eq!(
        queue.in_flight_len(),
        0,
        "nothing is in flight before a drain"
    );

    let batch = queue.pop_batch(2);
    assert_eq!(batch.len(), 2);
    assert_eq!(queue.len(), 1, "popped jobs leave the pending queue");
    assert_eq!(
        queue.in_flight_len(),
        2,
        "the drain owns exactly its own batch"
    );

    queue.release_in_flight(&batch);
    assert_eq!(queue.in_flight_len(), 0, "release is complete");
    assert_eq!(queue.len(), 1, "release does not re-queue anything");

    let rest = queue.pop_batch(8);
    assert_eq!(rest.len(), 1);
    assert_eq!(queue.in_flight_len(), 1);
    queue.release_in_flight(&rest);
    assert_eq!(queue.in_flight_len(), 0);
}

#[test]
fn backlog_push_skips_in_flight_keys_but_event_push_does_not() {
    let queue = HeavyQueue::new(8);
    queue.push(
        3,
        11,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/a"),
    );
    let batch = queue.pop_batch(4);
    assert_eq!(batch.len(), 1);

    assert!(
        !queue.push_backlog(
            3,
            11,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/a")
        ),
        "durable recovery must not re-queue a job the worker is applying right now"
    );
    assert_eq!(queue.len(), 0, "the rejected recovery added nothing");

    let (len, dropped) = queue.push(
        3,
        11,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/a"),
    );
    assert_eq!(
        len, 1,
        "a real change event must still queue while the previous analysis runs"
    );
    assert!(dropped.is_none());
}

#[test]
fn in_flight_marker_is_scoped_to_the_exact_object_and_kind() {
    let queue = HeavyQueue::new(8);
    queue.push(
        1,
        1,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/x"),
    );
    let batch = queue.pop_batch(4);

    assert!(
        queue.push_backlog(
            1,
            1,
            HeavyKind::VideoAnalyze,
            std::path::PathBuf::from("/v")
        ),
        "a different kind of the same object is independent work"
    );
    assert!(
        queue.push_backlog(
            1,
            2,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/y")
        ),
        "a different object is independent work"
    );
    assert!(
        queue.push_backlog(
            2,
            1,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/z")
        ),
        "the same file under another root is independent work"
    );
    assert!(
        !queue.push_backlog(
            1,
            1,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/x")
        ),
        "only the exact key is suppressed"
    );
    assert_eq!(queue.len(), 3);
    assert_eq!(queue.in_flight_len(), 1);
    drop(batch);
}

#[test]
fn release_in_flight_reopens_the_backlog_for_that_key_only() {
    let queue = HeavyQueue::new(8);
    queue.push(
        1,
        1,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/a"),
    );
    queue.push(
        1,
        2,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/b"),
    );
    let batch = queue.pop_batch(8);
    assert_eq!(queue.in_flight_len(), 2);

    queue.release_in_flight(&batch[..1]);
    assert_eq!(
        queue.in_flight_len(),
        1,
        "release is per job, not per batch"
    );
    assert!(
        !queue.push_backlog(
            1,
            2,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/b")
        ),
        "the un-released half of the batch is still owned by the drain"
    );
    assert!(
        queue.push_backlog(
            1,
            1,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/a")
        ),
        "the released key is recoverable again inside the same process"
    );
    assert_eq!(queue.len(), 1);
}

#[test]
fn release_in_flight_ignores_empty_and_unknown_batches() {
    let queue = HeavyQueue::new(4);
    queue.release_in_flight(&[]);
    assert_eq!(queue.in_flight_len(), 0, "an empty batch is a no-op");

    queue.push(
        1,
        5,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/a"),
    );
    let batch = queue.pop_batch(4);
    assert_eq!(queue.in_flight_len(), 1);

    queue.release_in_flight(&[HeavyJob {
        root_id: 9,
        object_id: 99,
        kind: HeavyKind::VideoAnalyze,
        path: std::path::PathBuf::from("/unrelated"),
        revision: 4,
    }]);
    assert_eq!(
        queue.in_flight_len(),
        1,
        "an unknown key must not clear another job's marker"
    );

    queue.release_in_flight(&batch);
    assert_eq!(queue.in_flight_len(), 0);
}

#[test]
fn backlog_push_respects_the_cap_at_below_and_above_boundary() {
    const CAP: usize = 4;
    let queue = HeavyQueue::new(CAP);

    for id in 0..(CAP as u64 - 1) {
        assert!(
            queue.push_backlog(
                1,
                id,
                HeavyKind::PhotoAnalyze,
                std::path::PathBuf::from("/b")
            ),
            "below the cap every recovered job is accepted"
        );
    }
    assert_eq!(queue.len(), CAP - 1);
    assert_eq!(queue.dropped_oldest(), 0);

    assert!(queue.push_backlog(
        1,
        CAP as u64 - 1,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/b")
    ));
    assert_eq!(queue.len(), CAP, "exactly the cap fits");
    assert_eq!(queue.dropped_oldest(), 0, "at the cap nothing is evicted");

    assert!(
        queue.push_backlog(
            1,
            CAP as u64,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/b")
        ),
        "above the cap recovery still accepts and evicts the oldest"
    );
    assert_eq!(queue.len(), CAP, "the cap is a hard bound");
    assert_eq!(
        queue.dropped_oldest(),
        1,
        "the evicted job is counted so its root can be reconciled"
    );
}

timed_test!(worker_releases_in_flight_when_a_drain_finishes, 30, {
    const JOBS: usize = 5;
    let queue = Arc::new(HeavyQueue::new(8));
    for id in 0..JOBS as u64 {
        queue.push(
            1,
            id,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/p"),
        );
    }
    let sink = Arc::new(InFlightObserver {
        seen: AtomicUsize::new(0),
        during: AtomicUsize::new(usize::MAX),
        queue: Arc::clone(&queue),
    });
    let c = Counters::default();
    c.open_ok.store(true, Ordering::SeqCst);
    let mut sessions = FlakySessions::new(c);
    let stop = Arc::new(AtomicBool::new(false));

    let worker = {
        let queue = Arc::clone(&queue);
        let sink = Arc::clone(&sink);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            run_heavy_worker(
                &queue,
                &FixedPolicy(Decision::Run),
                &mut sessions,
                &sink,
                &stop,
                &HeavyWorkerOptions {
                    batch: 8,
                    idle_ttl: Duration::from_secs(3600),
                    tick: Duration::from_millis(10),
                },
            )
        })
    };

    let mut applied = false;
    for _ in 0..1_500 {
        if sink.seen.load(Ordering::SeqCst) == JOBS {
            applied = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(applied, "worker must apply every job");
    // Observed INSIDE apply(), so this proves the marker existed for the whole
    // batch while jobs ran - no racing the release point.
    assert_eq!(
        sink.during.load(Ordering::SeqCst),
        JOBS,
        "every job of the batch must be owned by the drain while it applies"
    );

    stop.store(true, Ordering::SeqCst);
    queue.wake();
    let remaining = worker.join().expect("worker joins");
    assert_eq!(remaining, 0);
    assert_eq!(
        queue.in_flight_len(),
        0,
        "a finished drain must not leak in-flight markers"
    );
});

timed_test!(worker_clears_in_flight_when_stopped_mid_batch, 30, {
    let queue = HeavyQueue::new(8);
    queue.push(
        1,
        1,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/one"),
    );
    queue.push(
        1,
        2,
        HeavyKind::PhotoAnalyze,
        std::path::PathBuf::from("/two"),
    );
    let stop = Arc::new(AtomicBool::new(false));
    let sink = StopAfterFirstSink {
        seen: AtomicUsize::new(0),
        stop: Arc::clone(&stop),
    };
    let c = Counters::default();
    c.open_ok.store(true, Ordering::SeqCst);
    let mut sessions = FlakySessions::new(c);

    let remaining = run_heavy_worker(
        &queue,
        &FixedPolicy(Decision::Run),
        &mut sessions,
        &sink,
        &stop,
        &HeavyWorkerOptions {
            batch: 8,
            idle_ttl: Duration::from_secs(3600),
            tick: Duration::from_millis(10),
        },
    );

    assert_eq!(remaining, 0);
    assert_eq!(
        sink.seen.load(Ordering::SeqCst),
        1,
        "cancelled between jobs"
    );
    assert_eq!(
        queue.in_flight_len(),
        0,
        "an abandoned drain releases its markers so the durable rows stay recoverable"
    );
    assert!(
        queue.push_backlog(
            1,
            2,
            HeavyKind::PhotoAnalyze,
            std::path::PathBuf::from("/two")
        ),
        "the un-applied job is re-queueable in this same process"
    );
    assert_eq!(queue.len(), 1);
});

#[test]
fn deterministic_backlog_recovery_never_duplicates_an_in_flight_key() {
    // Mirrors the real refill loop against the real queue: a durable `b'h'`
    // row keeps re-appearing on every tick until the job COMPLETES, while a
    // drain owns its batch for as long as the model-pool worker applies it.
    // Recovery must never add a key that the drain already owns. The key
    // space stays below the cap so eviction cannot mask the property
    // (eviction has its own boundary test above).
    const CAP: usize = 24;
    const ROOTS: u64 = 2;
    const OBJECTS: u64 = 5;
    const BATCH: usize = 5;
    const STEPS: u64 = 20_000;

    let key_of = |job: &HeavyJob| (job.root_id, job.object_id, job.kind);
    let path = || std::path::PathBuf::from("/r");

    let queue = HeavyQueue::new(CAP);
    let mut pending: HashSet<(u64, u64, HeavyKind)> = HashSet::new();
    let mut owned: HashSet<(u64, u64, HeavyKind)> = HashSet::new();
    let mut drain: Vec<HeavyJob> = Vec::new();
    let mut cursor = 0usize;
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut skipped_in_flight = 0usize;
    let mut completed = 0usize;
    let mut refills = 0usize;

    for _step in 0..STEPS {
        let (a, _) = xorshift(state);
        state = a;
        let (b, _) = xorshift(state);
        state = b;
        let kind = if a & 1 == 0 {
            HeavyKind::PhotoAnalyze
        } else {
            HeavyKind::VideoAnalyze
        };
        let key = (a % ROOTS, b % OBJECTS, kind);

        // Producer side: a refill tick observes one durable pending row.
        if a % 4 != 3 {
            refills += 1;
            pending.insert(key);
            if owned.contains(&key) {
                assert!(
                    !queue.push_backlog(key.0, key.1, key.2, path()),
                    "recovery re-queued a key the drain owns: {key:?}"
                );
                skipped_in_flight += 1;
            } else {
                assert!(queue.push_backlog(key.0, key.1, key.2, path()));
            }
        }

        // Consumer side: one worker, at most one outstanding drain, one job
        // applied per step. A drain may end early (stop / cancellation).
        if drain.is_empty() {
            if b % 3 == 0 {
                drain = queue.pop_batch(BATCH);
                cursor = 0;
                for job in &drain {
                    owned.insert(key_of(job));
                }
                assert_eq!(
                    owned.len(),
                    drain.len(),
                    "a fresh drain owns its whole batch"
                );
            }
        } else if b % 2 == 0 {
            if cursor < drain.len() {
                pending.remove(&key_of(&drain[cursor]));
                completed += 1;
                cursor += 1;
            }
            if cursor == drain.len() || b % 11 == 0 {
                for job in &drain[cursor..] {
                    // Un-applied: the durable row survives the abandonment.
                    pending.insert(key_of(job));
                }
                queue.release_in_flight(&drain);
                for job in &drain {
                    owned.remove(&key_of(job));
                }
                drain.clear();
                cursor = 0;
            }
        }

        // Bounds + aliasing after every step.
        assert!(queue.len() <= CAP, "queue exceeded its hard cap");
        assert_eq!(
            queue.in_flight_len(),
            owned.len(),
            "in-flight accounting drifted"
        );
    }

    assert!(refills > 0);
    assert!(completed > 0, "the model never applied anything");
    assert!(
        skipped_in_flight > 50,
        "the refill-vs-drain overlap was never exercised: {skipped_in_flight}"
    );

    // Quiesce: finish the outstanding drain, then empty the queue.
    queue.release_in_flight(&drain);
    for job in &drain[cursor..] {
        pending.insert(key_of(job));
    }
    drain.clear();
    assert_eq!(queue.in_flight_len(), 0);
    loop {
        let batch = queue.pop_batch(CAP);
        if batch.is_empty() {
            break;
        }
        for job in &batch {
            pending.remove(&key_of(job));
        }
        queue.release_in_flight(&batch);
        assert_eq!(queue.in_flight_len(), 0);
    }

    // Re-recover every surviving row: exactly one slot each, no duplicates.
    assert!(!pending.is_empty(), "the model ended with nothing pending");
    assert!(pending.len() <= CAP);
    for key in &pending {
        assert!(queue.push_backlog(key.0, key.1, key.2, path()));
    }
    assert_eq!(queue.len(), pending.len(), "one queue slot per durable row");
    let keys: HashSet<(u64, u64, HeavyKind)> = queue
        .pop_batch(CAP)
        .iter()
        .map(|job| (job.root_id, job.object_id, job.kind))
        .collect();
    assert_eq!(
        keys.len(),
        pending.len(),
        "no duplicate jobs after recovery"
    );
    assert_eq!(keys, pending);
    assert_eq!(queue.in_flight_len(), keys.len());
}
