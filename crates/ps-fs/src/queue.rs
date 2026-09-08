//! Bounded MPSC queue (authority doc §9.1: every queue has a hard cap).
//!
//! Blocking push with a timeout; consumers drain in batches. No unbounded
//! growth is possible — callers choose between losing the push (and then
//! marking a root `NEED_RECONCILE`) or blocking.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error("push timed out: queue stayed full")]
pub struct PushTimeout;

struct Inner<T> {
    items: VecDeque<T>,
    closed: bool,
}

pub struct BoundedQueue<T> {
    inner: Mutex<Inner<T>>,
    nonempty: Condvar,
    nonfull: Condvar,
    cap: usize,
}

impl<T: Send> BoundedQueue<T> {
    /// `cap == 0` is rejected by the caller contract (must be >= 1).
    pub fn new(cap: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                items: VecDeque::with_capacity(cap.min(1024)),
                closed: false,
            }),
            nonempty: Condvar::new(),
            nonfull: Condvar::new(),
            cap: cap.max(1),
        }
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    /// Pushes one item. Blocks while full, up to `timeout`. On timeout the
    /// item is NOT pushed: the caller must treat the loss as data loss that
    /// requires reconciliation.
    pub fn push_timeout(&self, item: T, timeout: Duration) -> Result<(), (T, PushTimeout)> {
        let mut inner = self.lock();
        if inner.closed {
            return Err((item, PushTimeout));
        }
        let deadline = std::time::Instant::now() + timeout;
        while inner.items.len() >= self.cap {
            let now = std::time::Instant::now();
            if now >= deadline {
                return Err((item, PushTimeout));
            }
            let (guard, wait) = self
                .nonfull
                .wait_timeout(inner, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            inner = guard;
            if wait.timed_out() && inner.items.len() >= self.cap {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err((item, PushTimeout));
                }
                continue;
            }
            if inner.closed {
                return Err((item, PushTimeout));
            }
        }
        inner.items.push_back(item);
        self.nonempty.notify_one();
        Ok(())
    }

    /// Removes up to `max` items; blocks until at least one is available or
    /// the queue is closed. Empty slice means closed and drained.
    pub fn take_batch(&self, max: usize) -> Vec<T> {
        let max = max.max(1);
        let mut inner = self.lock();
        while inner.items.is_empty() {
            if inner.closed {
                return Vec::new();
            }
            inner = self.nonempty.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        drain(&mut inner.items, max)
    }

    /// Removes up to `max` items, waiting up to `timeout` for the first
    /// one. Returns an empty vec on timeout so callers can interleave
    /// bounded wakeups (watchdog/promotion checks) with draining.
    pub fn take_batch_timeout(&self, max: usize, timeout: Duration) -> Vec<T> {
        let max = max.max(1);
        let deadline = std::time::Instant::now() + timeout;
        let mut inner = self.lock();
        while inner.items.is_empty() {
            if inner.closed {
                return Vec::new();
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Vec::new();
            }
            let (guard, wait) = self
                .nonempty
                .wait_timeout(inner, remaining)
                .unwrap_or_else(|e| e.into_inner());
            inner = guard;
            // On timeout without items we return below via the loop
            // condition (remaining == 0 → Vec::new()).
            if wait.timed_out() && inner.items.is_empty() {
                return Vec::new();
            }
        }
        drain(&mut inner.items, max)
    }

    /// Removes up to `max` items without blocking.
    pub fn try_take_batch(&self, max: usize) -> Vec<T> {
        let mut inner = self.lock();
        drain(&mut inner.items, max.max(1))
    }

    /// Whether close() has been called. Waiters use this to distinguish
    /// "empty and forever empty" from "empty right now".
    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Close signals all waiters; pushing after close fails immediately.
    pub fn close(&self) {
        let mut inner = self.lock();
        inner.closed = true;
        self.nonempty.notify_all();
        self.nonfull.notify_all();
    }

    pub fn len(&self) -> usize {
        self.lock().items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<T>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn drain<T>(items: &mut VecDeque<T>, max: usize) -> Vec<T> {
    let take = max.min(items.len());
    items.drain(..take).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    fn queue_capped(cap: usize) -> BoundedQueue<u32> {
        BoundedQueue::new(cap)
    }

    #[test]
    fn cap_zero_is_clamped_to_one() {
        let q = queue_capped(0);
        assert_eq!(q.cap(), 1);
        q.push_timeout(1, Duration::from_millis(10)).unwrap();
        assert!(q.push_timeout(2, Duration::from_millis(10)).is_err());
    }

    #[test]
    fn push_and_take_batch_fifo() {
        let q = queue_capped(4);
        for v in [1u32, 2, 3] {
            q.push_timeout(v, Duration::from_millis(10)).unwrap();
        }
        assert_eq!(q.try_take_batch(2), vec![1, 2]);
        assert_eq!(q.try_take_batch(10), vec![3]);
        assert!(q.is_empty());
    }

    #[test]
    fn fill_to_cap_then_timeout_preserves_item_and_queue() {
        let q = queue_capped(2);
        q.push_timeout(1, Duration::ZERO).unwrap();
        q.push_timeout(2, Duration::ZERO).unwrap();
        // full: the caller gets its item back on timeout
        assert!(matches!(
            q.push_timeout(3, Duration::from_millis(5)),
            Err((3, _))
        ));
        assert_eq!(q.len(), 2);
        // drain one, then the push succeeds again
        assert_eq!(q.try_take_batch(1), vec![1]);
        q.push_timeout(3, Duration::from_millis(5)).unwrap();
        assert_eq!(q.try_take_batch(10), vec![2, 3]);
    }

    #[test]
    fn take_batch_blocks_until_push_or_close() {
        let q = Arc::new(queue_capped(2));
        let producer = {
            let q = Arc::clone(&q);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(60));
                q.push_timeout(7, Duration::from_secs(1)).unwrap();
            })
        };
        let started = std::time::Instant::now();
        assert_eq!(q.take_batch(1), vec![7]);
        assert!(started.elapsed() >= Duration::from_millis(40));
        producer.join().unwrap();
        // close wakes blocked consumers with an empty (drained) result
        let consumer = {
            let q = Arc::clone(&q);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                q.close();
                q.len()
            })
        };
        assert!(q.take_batch(1).is_empty());
        consumer.join().unwrap();
    }

    #[test]
    fn push_after_close_fails() {
        let q = queue_capped(2);
        q.close();
        assert!(q.push_timeout(1, Duration::from_millis(1)).is_err());
        assert!(q.is_empty());
    }
}
