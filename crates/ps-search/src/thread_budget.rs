//! SearchThreadBudget (authority doc §38.2/§38.3): the single token budget
//! every search channel (ObjectIndex / ContentIndex / VectorIndex) draws
//! from before running. It caps the TOTAL number of concurrently runnable
//! channel searches across all in-flight queries — the anti-pattern the doc
//! forbids is `3 outer channels × N segment threads + M vector threads`
//! piling into unbounded runnable workers.
//!
//! - tokens are acquired ON the pool worker that will run the channel, so a
//!   blocked acquire occupies one bounded pool slot, never an unbounded
//!   caller thread;
//! - acquire is cancellation-aware (a cancelled wait degrades to a
//!   cancelled channel result — the caller's existing `check_cancel` path
//!   discards the whole result set per §8.3.1);
//! - the budget is adaptive per §38.3: <=4 physical cores → 2, otherwise
//!   the desktop default cap of 4.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

/// Desktop default cap for the search thread budget (§38.3: ">8 cores →
/// desktop default still cap around 4"; 5-8 cores → 3-4).
pub const DEFAULT_SEARCH_THREAD_BUDGET: usize = 4;

/// Smallest budget admitted (>= 1 guarantees forward progress).
pub const MIN_SEARCH_THREAD_BUDGET: usize = 1;

/// Largest budget admitted (a QueryGovernor query cap of 64, doubled).
pub const MAX_SEARCH_THREAD_BUDGET: usize = 64;

/// Pure §38.3 policy: channel budget from physical-core count.
#[must_use]
pub const fn default_budget_from(cores: usize) -> usize {
    if cores <= 4 {
        2
    } else {
        DEFAULT_SEARCH_THREAD_BUDGET
    }
}

/// Counting semaphore: `free` tokens, Condvar wakeup on release.
pub struct SearchThreadBudget {
    inner: Mutex<usize>,
    nonempty: Condvar,
}

impl SearchThreadBudget {
    /// `n` in `MIN..=MAX`; rejected otherwise.
    pub fn new(n: usize) -> Result<Self, String> {
        if !(MIN_SEARCH_THREAD_BUDGET..=MAX_SEARCH_THREAD_BUDGET).contains(&n) {
            return Err(format!(
                "search thread budget {n} outside {MIN_SEARCH_THREAD_BUDGET}..={MAX_SEARCH_THREAD_BUDGET}"
            ));
        }
        Ok(Self {
            inner: Mutex::new(n),
            nonempty: Condvar::new(),
        })
    }

    /// Blocking acquire with cancellation. Returns `None` if `cancel` flips
    /// while waiting (or is already set). Acquire is bounded: every holder
    /// is deadline-bound, so a wait unblocks within one channel deadline.
    /// Cancel is polled via a bounded `wait_timeout` (a pure condvar wait
    /// could never be woken by a cancel that owns no token to release).
    pub fn acquire_cancellable(&self, cancel: Option<&AtomicBool>) -> Option<BudgetGuard<'_>> {
        const CANCEL_POLL: Duration = Duration::from_millis(25);
        let mut free = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        // already cancelled → don't run the channel at all, even if a token
        // is free (§38.2: cancelled work is never started).
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return None;
        }
        while *free == 0 {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                return None;
            }
            let (guard, _timed_out) = self
                .nonempty
                .wait_timeout(free, CANCEL_POLL)
                .unwrap_or_else(|p| p.into_inner());
            free = guard;
        }
        *free -= 1;
        Some(BudgetGuard { budget: self })
    }

    /// Blocking acquire without cancellation (bounded by holder deadlines).
    pub fn acquire(&self) -> BudgetGuard<'_> {
        let mut free = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while *free == 0 {
            free = self.nonempty.wait(free).unwrap_or_else(|p| p.into_inner());
        }
        *free -= 1;
        BudgetGuard { budget: self }
    }

    /// Currently free tokens (diagnostics/tests).
    pub fn free(&self) -> usize {
        *self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// RAII token; releasing wakes exactly one waiter.
pub struct BudgetGuard<'a> {
    budget: &'a SearchThreadBudget,
}

impl Drop for BudgetGuard<'_> {
    fn drop(&mut self) {
        let mut free = self.budget.inner.lock().unwrap_or_else(|p| p.into_inner());
        *free += 1;
        self.budget.nonempty.notify_one();
    }
}

/// Process-wide budget, sized by §38.3 on first touch.
pub fn global_budget() -> &'static SearchThreadBudget {
    static BUDGET: OnceLock<SearchThreadBudget> = OnceLock::new();
    BUDGET.get_or_init(|| {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(DEFAULT_SEARCH_THREAD_BUDGET);
        SearchThreadBudget::new(default_budget_from(cores))
            .expect("static search thread budget within bounds")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn policy_maps_core_count_to_budget() {
        assert_eq!(default_budget_from(0), 2);
        assert_eq!(default_budget_from(4), 2);
        assert_eq!(default_budget_from(5), 4);
        assert_eq!(default_budget_from(8), 4);
        assert_eq!(default_budget_from(64), 4);
    }

    #[test]
    fn new_rejects_out_of_range_budgets() {
        assert!(SearchThreadBudget::new(0).is_err());
        assert!(SearchThreadBudget::new(65).is_err());
        assert!(SearchThreadBudget::new(1).is_ok());
        assert!(SearchThreadBudget::new(64).is_ok());
    }

    #[test]
    fn acquire_and_release_recycle_tokens() {
        let budget = SearchThreadBudget::new(1).unwrap();
        assert_eq!(budget.free(), 1);
        let guard = budget.acquire();
        assert_eq!(budget.free(), 0);
        drop(guard);
        assert_eq!(budget.free(), 1);
    }

    #[test]
    fn cancellable_acquire_refuses_when_already_cancelled() {
        let budget = SearchThreadBudget::new(1).unwrap();
        let cancel = AtomicBool::new(true);
        assert!(budget.acquire_cancellable(Some(&cancel)).is_none());
        // token untouched
        assert_eq!(budget.free(), 1);
    }

    #[test]
    fn cancellable_acquire_wakes_on_cancel() {
        let budget = Arc::new(SearchThreadBudget::new(1).unwrap());
        let guard = budget.acquire();
        let cancel = Arc::new(AtomicBool::new(false));
        let b2 = Arc::clone(&budget);
        let c2 = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || b2.acquire_cancellable(Some(&c2)).is_none());
        // let the waiter block, then cancel it
        std::thread::sleep(std::time::Duration::from_millis(30));
        cancel.store(true, Ordering::SeqCst);
        assert!(
            handle.join().expect("waiter"),
            "cancel must wake the waiter"
        );
        drop(guard);
        assert_eq!(budget.free(), 1);
    }

    #[test]
    fn cancellable_acquire_wakes_on_release() {
        let budget = Arc::new(SearchThreadBudget::new(1).unwrap());
        let guard = budget.acquire();
        let b2 = Arc::clone(&budget);
        let handle = std::thread::spawn(move || b2.acquire_cancellable(None).is_some());
        std::thread::sleep(std::time::Duration::from_millis(30));
        drop(guard);
        assert!(handle.join().expect("waiter"), "release must wake a waiter");
        // the waiter's own guard released on closure return
        assert_eq!(budget.free(), 1);
    }

    #[test]
    fn at_most_budget_runners_in_parallel() {
        let budget = Arc::new(SearchThreadBudget::new(3).unwrap());
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..12 {
            let b = Arc::clone(&budget);
            let r = Arc::clone(&running);
            let p = Arc::clone(&peak);
            handles.push(std::thread::spawn(move || {
                let _guard = b.acquire();
                let now = r.fetch_add(1, Ordering::SeqCst) + 1;
                p.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(10));
                r.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for h in handles {
            h.join().expect("runner");
        }
        let peak_value = peak.load(Ordering::SeqCst);
        assert!(peak_value <= 3, "peak {peak_value} > budget");
        assert_eq!(budget.free(), 3);
    }

    #[test]
    fn global_budget_is_a_singleton_within_bounds() {
        let a = global_budget();
        let b = global_budget();
        assert!(std::ptr::eq(a, b), "global budget initializes once");
        let free = a.free();
        assert!(
            (MIN_SEARCH_THREAD_BUDGET..=MAX_SEARCH_THREAD_BUDGET).contains(&free),
            "budget {free} within bounds"
        );
    }
}
