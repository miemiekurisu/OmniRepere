//! Bounded execution pools (authority doc §35/§36).
//!
//! Every background unit of work in the daemon must run inside a named
//! logical pool; modules never spawn ad-hoc threads. Pools are bounded
//! on both concurrency and queue length: a full queue is a *rejection*
//! (caller decides backpressure / coalesce / drop), never silent growth.
//! Worker panics are caught; a worker that panics keeps serving (AGENTS
//! §30: external inputs must never take the daemon down).

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

pub mod cpu_load;
pub mod governor;
pub mod priority;

/// Suppresses the console window a console-subsystem child would otherwise
/// open when its parent has none (daemon -> indexd/queryd, indexd -> ffmpeg).
///
/// A packaged install runs the supervisor detached, so every child spawned
/// without this flag allocates its own console window: that is the pair of
/// black windows users see at launch (KI-2026-11-21-11). The flag stays
/// required *after* indexd/queryd stop allocating consoles, because their
/// own console children (ffmpeg/ffprobe/llama-server) would then each pop a
/// window. Children that need stdio set stdin/stdout/stderr explicitly, so
/// hiding the console never loses a stream.
#[cfg(windows)]
pub fn hide_console(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// Non-Windows spawns inherit the caller's terminal naturally; no-op.
#[cfg(not(windows))]
pub fn hide_console(_cmd: &mut std::process::Command) {}

/// Hard quotas for the four logical pools. One process spawns exactly
/// `threads * 4` service threads at most, regardless of roots/clients.
#[derive(Debug)]
pub struct PoolQuota {
    pub query: (usize, usize),
    pub io: (usize, usize),
    pub parser: (usize, usize),
    pub model: (usize, usize),
}

pub const DEFAULT_QUOTA: PoolQuota = PoolQuota {
    query: (8, 256),
    io: (6, 512),
    parser: (2, 64),
    model: (1, 16),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolError {
    /// Queue is full: the caller's backpressure decision.
    Full,
    /// Pool is shut down.
    Closed,
}

/// Bounded submission queue + fixed worker set. `Arc` shared.
pub struct BoundedPool {
    name: &'static str,
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    rejected: AtomicU64,
    executed: AtomicU64,
}

struct Shared {
    queue: Mutex<Inner>,
    not_empty: Condvar,
    not_full: Condvar,
    cap: usize,
    threads: usize,
}

struct Inner {
    queue: VecDeque<BoxedTask>,
    closed: bool,
    in_flight: usize,
}

type BoxedTask = Box<dyn FnOnce() + Send + 'static>;

impl Shared {
    fn push(&self, task: BoxedTask, blocking: bool) -> Result<(), PoolError> {
        let mut inner = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if inner.closed {
                return Err(PoolError::Closed);
            }
            if inner.queue.len() < self.cap {
                inner.queue.push_back(task);
                self.not_empty.notify_one();
                return Ok(());
            }
            if blocking {
                inner = self.not_full.wait(inner).unwrap_or_else(|p| p.into_inner());
            } else {
                return Err(PoolError::Full);
            }
        }
    }

    fn pop(&self) -> Option<BoxedTask> {
        let mut inner = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(task) = inner.queue.pop_front() {
                inner.in_flight += 1;
                return Some(task);
            }
            if inner.closed {
                return None;
            }
            inner = self
                .not_empty
                .wait(inner)
                .unwrap_or_else(|p| p.into_inner());
        }
    }

    fn complete(&self) {
        let mut inner = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        inner.in_flight = inner.in_flight.saturating_sub(1);
        self.not_full.notify_one();
    }

    fn close(&self) {
        let mut inner = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        inner.closed = true;
        self.not_empty.notify_all();
        self.not_full.notify_all();
    }

    fn stats(&self) -> (usize, usize, bool) {
        let inner = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        (inner.queue.len(), inner.in_flight, inner.closed)
    }
}

impl BoundedPool {
    /// Creates a pool; validation mirrors the authority doc (bounded,
    /// non-zero, never oversized).
    pub fn new(name: &'static str, threads: usize, queue_cap: usize) -> Result<Self, String> {
        if threads == 0 || threads > 64 {
            return Err(format!("{name}: threads {threads} outside 1..=64"));
        }
        if queue_cap == 0 || queue_cap > 65_536 {
            return Err(format!("{name}: queue_cap {queue_cap} outside 1..=65536"));
        }
        let shared = Arc::new(Shared {
            queue: Mutex::new(Inner {
                queue: VecDeque::with_capacity(queue_cap),
                closed: false,
                in_flight: 0,
            }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            cap: queue_cap,
            threads,
        });
        let mut workers = Vec::with_capacity(threads);
        for worker_id in 0..threads {
            let shared = Arc::clone(&shared);
            workers.push(
                std::thread::Builder::new()
                    .name(format!("ps-exec-{name}-{worker_id}"))
                    .spawn(move || {
                        loop {
                            let Some(task) = shared.pop() else {
                                break;
                            };
                            let _ = std::panic::catch_unwind(AssertUnwindSafe(task));
                            shared.complete();
                        }
                    })
                    .map_err(|e| format!("{name}: worker {worker_id} spawn failed: {e}"))?,
            );
        }
        Ok(Self {
            name,
            shared,
            workers: Mutex::new(workers),
            rejected: AtomicU64::new(0),
            executed: AtomicU64::new(0),
        })
    }

    /// Non-blocking submit; rejects with `Full` when the queue is at cap.
    pub fn try_submit<F>(&self, task: F) -> Result<(), PoolError>
    where
        F: FnOnce() + Send + 'static,
    {
        let outcome = self.shared.push(
            Box::new(move || {
                task();
            }),
            false,
        );
        if outcome.is_err() {
            self.rejected.fetch_add(1, Ordering::Relaxed);
        }
        outcome
    }

    /// Blocking submit: waits for queue space (backpressure, bounded).
    pub fn submit<F>(&self, task: F) -> Result<(), PoolError>
    where
        F: FnOnce() + Send + 'static,
    {
        self.shared.push(
            Box::new(move || {
                task();
            }),
            true,
        )
    }

    /// Marks one unit executed (callers that want counters).
    pub fn mark_executed(&self) {
        self.executed.fetch_add(1, Ordering::Relaxed);
    }

    /// Queue stats: (pending, in_flight, closed) + cumulative rejects.
    pub fn stats(&self) -> (usize, usize, bool, u64) {
        let (pending, in_flight, closed) = self.shared.stats();
        (
            pending,
            in_flight,
            closed,
            self.rejected.load(Ordering::Relaxed),
        )
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Configured worker count (diagnostics).
    pub fn worker_count(&self) -> usize {
        self.shared.threads
    }

    /// Closes the queue and joins all workers. Pending tasks drain fully
    /// (AGENTS §36 shutdown semantics: nothing half-executed, nothing lost).
    /// Idempotent-close, join-once; further submits land on `Closed`.
    pub fn close_join(&self) {
        self.shared.close();
        // A poisoned worker ledger must still be joined, not silently
        // skipped: every other lock here recovers the guard for exactly that
        // reason, and skipping the join would leave detached threads that
        // outlive shutdown.
        let mut workers = self
            .workers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for handle in workers.drain(..) {
            let _ = handle.join();
        }
    }
}

/// Process-wide named pools (doc §35): QueryPool / IOPool / ParserPool /
/// ModelPool. One instance each per process; lazily initialised.
mod named {
    use super::{BoundedPool, DEFAULT_QUOTA};
    use std::sync::OnceLock;

    fn get(
        cell: &'static OnceLock<BoundedPool>,
        name: &'static str,
        quota: (usize, usize),
    ) -> &'static BoundedPool {
        cell.get_or_init(|| BoundedPool::new(name, quota.0, quota.1).expect("static pool quota"))
    }

    pub fn query_pool() -> &'static BoundedPool {
        static POOL: OnceLock<BoundedPool> = OnceLock::new();
        get(&POOL, "query", DEFAULT_QUOTA.query)
    }

    pub fn io_pool() -> &'static BoundedPool {
        static POOL: OnceLock<BoundedPool> = OnceLock::new();
        get(&POOL, "io", DEFAULT_QUOTA.io)
    }

    pub fn parser_pool() -> &'static BoundedPool {
        static POOL: OnceLock<BoundedPool> = OnceLock::new();
        get(&POOL, "parser", DEFAULT_QUOTA.parser)
    }

    pub fn model_pool() -> &'static BoundedPool {
        static POOL: OnceLock<BoundedPool> = OnceLock::new();
        get(&POOL, "model", DEFAULT_QUOTA.model)
    }
}

pub use named::{io_pool, model_pool, parser_pool, query_pool};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// The flag must not break spawning or stdio wiring: a console-subsystem
    /// child still runs to completion with its console suppressed.  Window
    /// absence itself is asserted by the packaged-install window enumeration
    /// in the UAT run, which is the only place a real console could appear.
    #[test]
    fn hide_console_child_still_runs_and_exits_zero() {
        #[cfg(windows)]
        let (program, args) = ("cmd.exe", ["/c", "exit 0"]);
        #[cfg(not(windows))]
        let (program, args) = ("sh", ["-c", "exit 0"]);
        let mut cmd = std::process::Command::new(program);
        cmd.args(args).stdin(std::process::Stdio::null());
        hide_console(&mut cmd);
        let status = cmd.status().expect("child spawn");
        assert!(status.success());
    }
    use std::sync::mpsc;

    fn make(threads: usize, cap: usize) -> BoundedPool {
        BoundedPool::new("t", threads, cap).unwrap()
    }

    #[test]
    fn pool_rejects_zero_threads_and_zero_cap() {
        assert!(BoundedPool::new("zero", 0, 2).is_err());
        assert!(BoundedPool::new("zero", 2, 0).is_err());
        assert!(BoundedPool::new("big", 65, 2).is_err());
        assert!(BoundedPool::new("big", 2, 65_537).is_err());
    }

    #[test]
    fn pool_executes_tasks_and_runs_to_completion() {
        let pool = make(2, 32);
        let counter = Arc::new(AtomicUsize::new(0));
        for _ in 0..10 {
            let counter = Arc::clone(&counter);
            pool.try_submit(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })
            .unwrap();
        }
        let (tx, rx) = mpsc::channel();
        pool.try_submit(move || tx.send(()).unwrap()).unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(counter.load(Ordering::SeqCst), 10);
        let (pending, _in_flight, _closed, rejected) = pool.stats();
        assert_eq!(pending, 0);
        assert_eq!(rejected, 0);
        pool.close_join();
    }

    /// Waits until the pool worker has picked the parked task up, so the
    /// queue-cap probes below are deterministic (worker spawn is async).
    fn wait_parked(pool: &BoundedPool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if pool.stats().1 == 1 {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "task never picked up: {:?}",
                pool.stats()
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn pool_try_submit_rejects_when_full() {
        // Single worker: the first task parks it until the gate fires.
        let pool = make(1, 1);
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        pool.try_submit(move || {
            let _ = gate_rx.recv_timeout(std::time::Duration::from_secs(5));
        })
        .unwrap();
        wait_parked(&pool);
        let (done_tx, done_rx) = mpsc::channel();
        pool.try_submit(move || done_tx.send(()).unwrap()).unwrap();
        // Third must reject: one slot parked, one queued (cap 1).
        let filler_tx: mpsc::Sender<()> = mpsc::channel().0;
        assert_eq!(
            pool.try_submit(move || filler_tx.send(()).unwrap())
                .unwrap_err(),
            PoolError::Full
        );
        gate_tx.send(()).unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        pool.close_join();
        let (pending, _in, _closed, rejected) = pool.stats();
        assert_eq!(pending, 0);
        assert_eq!(rejected, 1);
    }

    #[test]
    fn pool_worker_survives_panic() {
        let pool = make(1, 4);
        pool.try_submit(|| panic!("boom")).unwrap();
        let (tx, rx) = mpsc::channel();
        pool.try_submit(move || tx.send(1).unwrap()).unwrap();
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
            1
        );
        pool.close_join();
    }

    #[test]
    fn pool_shutdown_drains_pending_queue() {
        let pool = make(2, 16);
        let counter = Arc::new(AtomicUsize::new(0));
        for _ in 0..8 {
            let counter = Arc::clone(&counter);
            pool.try_submit(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })
            .unwrap();
        }
        pool.close_join();
        assert_eq!(counter.load(Ordering::SeqCst), 8);
        // Closed pool rejects further work.
        assert_eq!(pool.try_submit(|| {}).unwrap_err(), PoolError::Closed);
    }

    /// `submit` is the backpressure path (AGENTS 36), so it must actually
    /// park on queue space. Regression: this probe used to submit while the
    /// queue was empty again (the single worker had already taken the only
    /// task), so it proved only that the job had not started and the waiting
    /// branch of `Shared::push` never ran.
    #[test]
    fn blocking_submit_waits_for_queue_space_then_lands() {
        let pool = Arc::new(make(1, 1));
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        pool.try_submit(move || {
            let _ = gate_rx.recv_timeout(std::time::Duration::from_secs(5));
        })
        .unwrap();
        wait_parked(&pool);
        // Park the only worker AND fill the only queue slot: now the queue is
        // genuinely at cap and a blocking submit has nowhere to go.
        let filler_tx: mpsc::Sender<()> = mpsc::channel().0;
        pool.try_submit(move || filler_tx.send(()).unwrap())
            .unwrap();
        let counter = Arc::new(AtomicUsize::new(0));
        let q = Arc::clone(&counter);
        let (done_tx, done_rx) = mpsc::channel();
        let submitter_pool = Arc::clone(&pool);
        let submitter = std::thread::spawn(move || {
            submitter_pool
                .submit(move || {
                    q.fetch_add(1, Ordering::SeqCst);
                    done_tx.send(()).unwrap();
                })
                .unwrap();
        });
        std::thread::sleep(std::time::Duration::from_millis(120));
        assert!(
            !submitter.is_finished(),
            "queue is at cap: the blocking submit must still be waiting"
        );
        assert_eq!(counter.load(Ordering::SeqCst), 0);
        // Releasing the worker frees a slot, and only then does the waiter
        // land (the slot is handed over by `Shared::complete`).
        gate_tx.send(()).unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        submitter.join().unwrap();
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        pool.close_join();
    }

    #[test]
    fn named_pools_accept_work_and_have_expected_names() {
        assert_eq!(query_pool().name(), "query");
        assert_eq!(io_pool().name(), "io");
        assert_eq!(parser_pool().name(), "parser");
        assert_eq!(model_pool().name(), "model");
        assert_eq!(query_pool().worker_count(), DEFAULT_QUOTA.query.0);
        assert_eq!(model_pool().worker_count(), DEFAULT_QUOTA.model.0);
        let (tx, rx) = mpsc::channel();
        model_pool()
            .try_submit(move || tx.send(7).unwrap())
            .unwrap();
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
            7
        );
    }

    #[test]
    fn pool_executed_counter_and_mark() {
        let pool = make(1, 4);
        pool.try_submit(|| std::thread::sleep(std::time::Duration::from_millis(1)))
            .unwrap();
        pool.mark_executed();
        let (_, _, _, _) = pool.stats();
        pool.close_join();
    }
}
