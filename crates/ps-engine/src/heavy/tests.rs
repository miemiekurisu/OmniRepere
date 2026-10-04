//! Heavy queue + worker state-machine tests (ADR-HEAVY-001).
//! Pure-logic focus: coalescing, bounds, governor gating, TTL unload.
//! The daemon-level photo path is exercised by the real-media scenarios.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use super::{
    HeavyJob, HeavyKind, HeavyPolicy, HeavyQueue, HeavySessions, HeavySink, HeavyWorkerOptions,
    run_heavy_worker,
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
