//! Query deadline enforcement (authority doc: query path budget).
//!
//! A lexical query runs on the bounded QueryPool with a wall-clock
//! budget. Exceeding the budget returns `Timeout`. Work already inside a
//! backend cannot be unsafely aborted; however, work that has not started
//! is skipped once its budget expired, and the cancellable variant flips a
//! cooperative token so all later stages stop. This bounds zombie work to
//! at most one in-flight backend call per expired query.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ps_exec::query_pool;

/// Default per-plane lexical deadline. Visible to the CLI/GUI surfaces
/// through the timeout error message; tuning happens with the engine.
pub const QUERY_DEADLINE_MS: u64 = 800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadlineError {
    /// Wall-clock budget exhausted (the task may still be finishing
    /// on the pool thread; pool concurrency bounds its footprint).
    Timeout { deadline_ms: u64 },
    /// Query queue is full — overloaded, not slow (backpressure §36).
    Overloaded,
}

impl std::fmt::Display for DeadlineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout { deadline_ms } => write!(
                f,
                "timeout: lexical query exceeded {deadline_ms}ms deadline"
            ),
            Self::Overloaded => write!(f, "busy: query queue full, retry with backoff"),
        }
    }
}

/// Runs `task` on the QueryPool under a `deadline_ms` wall-clock budget.
pub fn run_with_deadline<T, F>(deadline_ms: u64, task: F) -> Result<T, DeadlineError>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    run_with_deadline_on(query_pool(), deadline_ms, task)
}

/// Same deadline discipline on an explicit logical pool (e.g. ModelPool
/// for vector-plane inference; ADR-EXEC-001 keeps thread families apart).
pub fn run_with_deadline_on<T, F>(
    pool: &'static ps_exec::BoundedPool,
    deadline_ms: u64,
    task: F,
) -> Result<T, DeadlineError>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let budget = Duration::from_millis(deadline_ms.max(1));
    let started = Instant::now();
    let deadline = started + budget;
    let (tx, rx) = mpsc::channel();
    let submitted = pool.try_submit(move || {
        // A task that waited past the caller's budget is no longer useful;
        // starting it would turn a timeout into a pool-thread zombie.
        if Instant::now() >= deadline {
            return;
        }
        let _ignored = tx.send(task());
    });
    if submitted.is_err() {
        return Err(DeadlineError::Overloaded);
    }
    let remaining = budget.saturating_sub(started.elapsed());
    rx.recv_timeout(remaining)
        .map_err(|_| DeadlineError::Timeout { deadline_ms })
}

/// Runs a task with both wall-clock expiry and cooperative cancellation.
/// On timeout the supplied token is flipped so later stages stop before
/// starting; a task queued past the deadline is skipped instead of running.
pub fn run_with_deadline_on_cancellable<T, F>(
    pool: &'static ps_exec::BoundedPool,
    deadline_ms: u64,
    cancel: Option<Arc<AtomicBool>>,
    task: F,
) -> Result<T, DeadlineError>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let budget = Duration::from_millis(deadline_ms.max(1));
    let started = Instant::now();
    let deadline = started + budget;
    let cancel_for_task = cancel.clone();
    let (tx, rx) = mpsc::channel();
    let submitted = pool.try_submit(move || {
        if Instant::now() >= deadline || cancelled(&cancel_for_task) {
            return;
        }
        let _ignored = tx.send(task());
    });
    if submitted.is_err() {
        return Err(DeadlineError::Overloaded);
    }
    let remaining = budget.saturating_sub(started.elapsed());
    rx.recv_timeout(remaining)
        .inspect_err(|_| {
            if let Some(token) = &cancel {
                token.store(true, Ordering::SeqCst);
            }
        })
        .map_err(|_| DeadlineError::Timeout { deadline_ms })
}

/// Runs several independent channel tasks (§38.1 Level 1) on `pool` under a
/// SHARED wall-clock budget: all tasks are submitted up front, then awaited
/// with the remaining deadline each. On expiry the token is flipped and any
/// unfinished channel reports `Timeout`. Submission failure reports
/// `Overloaded` for every channel. Work already inside a backend is bounded
/// by pool concurrency, exactly as in the single-task variant.
pub fn run_many_with_deadline_on_cancellable<T>(
    pool: &'static ps_exec::BoundedPool,
    deadline_ms: u64,
    cancel: Option<Arc<AtomicBool>>,
    tasks: Vec<Box<dyn FnOnce() -> T + Send>>,
) -> Vec<Result<T, DeadlineError>>
where
    T: Send + 'static,
{
    // Degraded planes reuse the shared token for their own slot, so an expiry
    // keeps the original "flip the cooperative token" contract.
    let tokens = (0..tasks.len()).map(|_| cancel.clone()).collect();
    run_many_with_deadline_on_tokens(pool, deadline_ms, cancel, tokens, tasks)
}

/// Same shared-budget discipline, but every channel owns an optional
/// deadline token in addition to the shared `cancel`. A channel is skipped
/// when the shared token is already set or its own token is; on expiry only
/// THAT channel's token is flipped, so an optional plane (for example the
/// single-hanzi caption plane) can time out without stopping the mandatory
/// object/content planes. `tokens` is positional: one entry per task.
pub fn run_many_with_deadline_on_tokens<T>(
    pool: &'static ps_exec::BoundedPool,
    deadline_ms: u64,
    cancel: Option<Arc<AtomicBool>>,
    tokens: Vec<Option<Arc<AtomicBool>>>,
    tasks: Vec<Box<dyn FnOnce() -> T + Send>>,
) -> Vec<Result<T, DeadlineError>>
where
    T: Send + 'static,
{
    // Programmer invariant: callers build both vectors from the same channel
    // list; a mismatch would silently mis-assign deadline tokens.
    assert_eq!(tokens.len(), tasks.len(), "one deadline token per channel");
    let budget = Duration::from_millis(deadline_ms.max(1));
    let started = Instant::now();
    let deadline = started + budget;
    let total = tasks.len();
    let mut receivers = Vec::with_capacity(total);
    for (own_token, task) in tokens.into_iter().zip(tasks) {
        let (tx, rx) = mpsc::channel();
        let task_cancel = cancel.clone();
        let own_for_task = own_token.clone();
        let submitted = pool.try_submit(move || {
            if Instant::now() >= deadline || cancelled(&task_cancel) || cancelled(&own_for_task) {
                return;
            }
            let _ignored = tx.send(task());
        });
        if submitted.is_err() {
            // Every channel reports Overloaded, matching `total` slots so the
            // caller's positional channel handling stays intact.
            return (0..total).map(|_| Err(DeadlineError::Overloaded)).collect();
        }
        receivers.push((rx, own_token));
    }
    receivers
        .into_iter()
        .map(|(rx, own_token)| {
            let remaining = budget.saturating_sub(started.elapsed());
            match rx.recv_timeout(remaining) {
                Ok(value) => Ok(value),
                Err(_) => {
                    if let Some(token) = &own_token {
                        token.store(true, Ordering::SeqCst);
                    }
                    Err(DeadlineError::Timeout { deadline_ms })
                }
            }
        })
        .collect()
}

fn cancelled(cancel: &Option<Arc<AtomicBool>>) -> bool {
    cancel
        .as_ref()
        .is_some_and(|token| token.load(Ordering::SeqCst))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn deadline_fast_task_returns_value() {
        let value = run_with_deadline(2_000, || 41 + 1).unwrap();
        assert_eq!(value, 42);
    }

    #[test]
    fn deadline_slow_task_returns_timeout() {
        let started = std::time::Instant::now();
        let outcome = run_with_deadline(50, || std::thread::sleep(Duration::from_millis(400)));
        assert!(matches!(
            outcome,
            Err(DeadlineError::Timeout { deadline_ms: 50 })
        ));
        assert!(started.elapsed() < Duration::from_millis(300));
    }

    #[test]
    fn deadline_zero_floor_behaves_as_minimum_budget() {
        // 0-budget clamps to 1ms; either outcome is legal for a fast op.
        let outcome = run_with_deadline(0, || 1u8);
        assert!(
            outcome.is_ok() || matches!(outcome, Err(DeadlineError::Timeout { deadline_ms: 0 }))
        );
    }

    #[test]
    fn deadline_timeout_task_still_completes_in_background() {
        // Private one-thread pool: this assertion is about the *task* outliving
        // the caller's budget, so it must not depend on the process-wide query
        // pool having a free worker at that instant (which flaked on loaded or
        // coverage-instrumented hosts).
        let pool: &'static ps_exec::BoundedPool = Box::leak(Box::new(
            ps_exec::BoundedPool::new("test-bg", 1, 4).expect("pool"),
        ));
        let counter = Arc::new(AtomicUsize::new(0));
        let mark = Arc::clone(&counter);
        let outcome = run_with_deadline_on(pool, 200, move || {
            std::thread::sleep(Duration::from_millis(400));
            mark.store(1, Ordering::SeqCst);
        });
        assert!(matches!(
            outcome,
            Err(DeadlineError::Timeout { deadline_ms: 200 })
        ));
        // bounded background finish: the pool thread still runs the task
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while counter.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "task vanished");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn cancellable_timeout_flips_cooperative_token() {
        let cancel = Arc::new(AtomicBool::new(false));
        let outcome =
            run_with_deadline_on_cancellable(query_pool(), 10, Some(Arc::clone(&cancel)), || {
                std::thread::sleep(Duration::from_millis(300));
                1u8
            });
        assert!(matches!(
            outcome,
            Err(DeadlineError::Timeout { deadline_ms: 10 })
        ));
        assert!(cancel.load(Ordering::SeqCst));
    }

    #[test]
    fn pre_cancelled_task_is_not_executed() {
        let cancel = Arc::new(AtomicBool::new(true));
        let executed = Arc::new(AtomicUsize::new(0));
        let task_executed = Arc::clone(&executed);
        let outcome = run_with_deadline_on_cancellable(query_pool(), 50, Some(cancel), move || {
            task_executed.fetch_add(1, Ordering::SeqCst);
            1u8
        });
        assert!(matches!(
            outcome,
            Err(DeadlineError::Timeout { deadline_ms: 50 })
        ));
        assert_eq!(executed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn deadline_error_message_is_user_facing() {
        assert_eq!(
            DeadlineError::Timeout { deadline_ms: 800 }.to_string(),
            "timeout: lexical query exceeded 800ms deadline"
        );
        assert_eq!(
            DeadlineError::Overloaded.to_string(),
            "busy: query queue full, retry with backoff"
        );
    }

    #[test]
    fn full_pool_reports_overloaded_for_both_deadline_apis() {
        let pool = Box::leak(Box::new(
            ps_exec::BoundedPool::new("deadline-overload-probe", 1, 1).unwrap(),
        ));
        let (started_tx, started_rx) = mpsc::channel();
        pool.try_submit(move || {
            let _ = started_tx.send(());
            std::thread::sleep(Duration::from_millis(300));
        })
        .unwrap();
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("pool worker started");

        let (hold_tx, hold_rx): (mpsc::Sender<()>, mpsc::Receiver<()>) = mpsc::channel();
        pool.try_submit(move || {
            let _ = hold_rx.recv();
        })
        .unwrap();

        assert!(matches!(
            run_with_deadline_on(pool, 50, || 1u8),
            Err(DeadlineError::Overloaded)
        ));
        assert!(matches!(
            run_with_deadline_on_cancellable(pool, 50, None, || 1u8),
            Err(DeadlineError::Overloaded)
        ));

        drop(hold_tx);
        std::thread::sleep(Duration::from_millis(350));
    }

    #[test]
    fn many_channels_complete_in_order() {
        let results = run_many_with_deadline_on_cancellable(
            query_pool(),
            800,
            None,
            vec![Box::new(|| 1u8), Box::new(|| 2u8), Box::new(|| 3u8)],
        );
        assert_eq!(
            results,
            vec![Ok(1), Ok(2), Ok(3)],
            "channel results keep submission order"
        );
    }

    #[test]
    fn many_channels_run_in_parallel_not_serially() {
        // Two independent channel sleeps complete in ~max, not ~sum, under a
        // shared budget — proves §38.1 Level 1 fan-out actually overlaps.
        let started = std::time::Instant::now();
        let results = run_many_with_deadline_on_cancellable(
            query_pool(),
            2000,
            None,
            vec![
                Box::new(|| {
                    std::thread::sleep(Duration::from_millis(120));
                    1u8
                }),
                Box::new(|| {
                    std::thread::sleep(Duration::from_millis(120));
                    2u8
                }),
            ],
        );
        let elapsed = started.elapsed();
        assert_eq!(results, vec![Ok(1), Ok(2)]);
        assert!(
            elapsed < Duration::from_millis(220),
            "channels must overlap, took {elapsed:?}"
        );
    }

    #[test]
    fn slow_channel_times_out_fast_channel_survives_and_flips_cancel() {
        let cancel = Arc::new(AtomicBool::new(false));
        let results = run_many_with_deadline_on_cancellable(
            query_pool(),
            60,
            Some(Arc::clone(&cancel)),
            vec![
                Box::new(|| {
                    std::thread::sleep(Duration::from_millis(400));
                    1u8
                }),
                Box::new(|| 2u8),
            ],
        );
        assert_eq!(results[1], Ok(2), "fast channel still completes");
        assert!(matches!(results[0], Err(DeadlineError::Timeout { .. })));
        assert!(cancel.load(Ordering::SeqCst), "timeout must flip the token");
    }

    #[test]
    fn many_channels_overloaded_when_queue_full() {
        let pool = Box::leak(Box::new(
            ps_exec::BoundedPool::new("deadline-many-overload", 1, 1).unwrap(),
        ));
        let (hold_tx, hold_rx): (mpsc::Sender<()>, mpsc::Receiver<()>) = mpsc::channel();
        pool.try_submit(move || {
            let _ = hold_rx.recv();
        })
        .unwrap();
        let results = run_many_with_deadline_on_cancellable(
            pool,
            50,
            None,
            vec![Box::new(|| 1u8), Box::new(|| 2u8)],
        );
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|r| matches!(r, Err(DeadlineError::Overloaded)))
        );
        drop(hold_tx);
    }

    #[test]
    fn many_channels_skip_tasks_that_start_past_deadline() {
        let pool = Box::leak(Box::new(
            ps_exec::BoundedPool::new("deadline-many-skip", 1, 8).unwrap(),
        ));
        let (started_tx, started_rx) = mpsc::channel();
        pool.try_submit(move || {
            let _ = started_tx.send(());
            std::thread::sleep(Duration::from_millis(300));
        })
        .unwrap();
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker started");
        // both channels queue behind the sleeper; the worker frees well past
        // the 60ms budget, so each task is skipped instead of run.
        let results = run_many_with_deadline_on_cancellable(
            pool,
            60,
            None,
            vec![Box::new(|| 1u8), Box::new(|| 2u8)],
        );
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|r| matches!(r, Err(DeadlineError::Timeout { .. }))),
            "late-started channels must skip and time out"
        );
        std::thread::sleep(Duration::from_millis(350));
    }

    #[test]
    fn token_variant_flips_only_the_expired_channel() {
        let shared = Arc::new(AtomicBool::new(false));
        let slow = Arc::new(AtomicBool::new(false));
        let fast = Arc::new(AtomicBool::new(false));
        // Fast channel first: receivers are awaited in order under one shared
        // budget, so the survivor must be read before the slow one eats it.
        let results = run_many_with_deadline_on_tokens(
            query_pool(),
            60,
            Some(Arc::clone(&shared)),
            vec![Some(Arc::clone(&fast)), Some(Arc::clone(&slow))],
            vec![
                Box::new(|| 2u8),
                Box::new(|| {
                    std::thread::sleep(Duration::from_millis(400));
                    1u8
                }),
            ],
        );
        assert_eq!(results[0], Ok(2));
        assert!(matches!(results[1], Err(DeadlineError::Timeout { .. })));
        assert!(
            slow.load(Ordering::SeqCst),
            "expired channel flips its own token"
        );
        assert!(
            !shared.load(Ordering::SeqCst),
            "optional plane must not cancel the query"
        );
        assert!(!fast.load(Ordering::SeqCst));
        // bounded background finish: the slow task's pool thread is still busy
        std::thread::sleep(Duration::from_millis(400));
    }

    #[test]
    fn token_variant_skips_pre_cancelled_channel_without_touching_shared() {
        let shared = Arc::new(AtomicBool::new(false));
        let own = Arc::new(AtomicBool::new(true));
        let executed = Arc::new(AtomicUsize::new(0));
        let mark = Arc::clone(&executed);
        let results = run_many_with_deadline_on_tokens(
            query_pool(),
            200,
            Some(Arc::clone(&shared)),
            vec![Some(own), None],
            vec![
                Box::new(move || {
                    mark.fetch_add(1, Ordering::SeqCst);
                    1u8
                }),
                Box::new(|| 2u8),
            ],
        );
        assert_eq!(results[0], Err(DeadlineError::Timeout { deadline_ms: 200 }));
        assert_eq!(results[1], Ok(2));
        assert_eq!(executed.load(Ordering::SeqCst), 0);
        assert!(!shared.load(Ordering::SeqCst));
    }

    #[test]
    fn token_variant_shared_cancel_skips_every_channel() {
        let shared = Arc::new(AtomicBool::new(true));
        let executed = Arc::new(AtomicUsize::new(0));
        let a = Arc::clone(&executed);
        let b = Arc::clone(&executed);
        let results = run_many_with_deadline_on_tokens(
            query_pool(),
            200,
            Some(shared),
            vec![None, None],
            vec![
                Box::new(move || {
                    a.fetch_add(1, Ordering::SeqCst);
                    1u8
                }),
                Box::new(move || {
                    b.fetch_add(1, Ordering::SeqCst);
                    2u8
                }),
            ],
        );
        assert!(
            results
                .iter()
                .all(|r| matches!(r, Err(DeadlineError::Timeout { .. })))
        );
        assert_eq!(executed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn token_variant_reports_overloaded_for_every_slot() {
        let pool = Box::leak(Box::new(
            ps_exec::BoundedPool::new("deadline-token-overload", 1, 1).unwrap(),
        ));
        let (hold_tx, hold_rx): (mpsc::Sender<()>, mpsc::Receiver<()>) = mpsc::channel();
        pool.try_submit(move || {
            let _ = hold_rx.recv();
        })
        .unwrap();
        let results = run_many_with_deadline_on_tokens(
            pool,
            50,
            None,
            vec![None, None],
            vec![Box::new(|| 1u8), Box::new(|| 2u8)],
        );
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|r| matches!(r, Err(DeadlineError::Overloaded)))
        );
        drop(hold_tx);
    }

    #[test]
    #[should_panic(expected = "one deadline token per channel")]
    fn token_variant_rejects_mismatched_channel_and_token_counts() {
        let _ = run_many_with_deadline_on_tokens(
            query_pool(),
            100,
            None,
            vec![None],
            vec![Box::new(|| 1u8), Box::new(|| 2u8)],
        );
    }

    #[test]
    fn single_task_that_starts_past_deadline_is_skipped() {
        let pool = Box::leak(Box::new(
            ps_exec::BoundedPool::new("deadline-single-skip", 1, 4).unwrap(),
        ));
        let (started_tx, started_rx) = mpsc::channel();
        pool.try_submit(move || {
            let _ = started_tx.send(());
            std::thread::sleep(Duration::from_millis(300));
        })
        .unwrap();
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker started");
        let executed = Arc::new(AtomicUsize::new(0));
        let mark = Arc::clone(&executed);
        let outcome = run_with_deadline_on(pool, 60, move || {
            mark.fetch_add(1, Ordering::SeqCst);
            1u8
        });
        assert!(matches!(outcome, Err(DeadlineError::Timeout { .. })));
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(
            executed.load(Ordering::SeqCst),
            0,
            "late task skipped, not run"
        );
    }
}
