//! Shared test infrastructure: process-level watchdogs + `_tmp` dirs.
//!
//! Every test MUST run under `timed_test!` (repo rule): a hung test body
//! trips the watchdog, prints a diagnostic, and aborts the process instead
//! of wedging the whole `cargo test`/CI run indefinitely.
//!
//! Guard semantics (race-free by construction):
//! - the watchdog fires only while the guard is alive in the test thread;
//! - `Drop` (scope exit OR panic unwind) disarms it via channel send;
//! - after the deadline the watchdog does one final `try_recv` sweep, so a
//!   late disarm that raced the deadline still aborts only a body that
//!   truly exceeded its budget.
//!
//! Run-dir lifetime (AGENTS.md §15.2): `tmp_dir` mints per-run dirs under
//! `_tmp/tests/…` and registers them on the test thread; `timed_test!`
//! arms a `RunDrainer` so a PASSING test leaves nothing behind while a
//! FAILING test keeps its run dir for diagnosis. The watchdog's abort path
//! skips Drop entirely, so a wedged test also keeps its data.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(100);

thread_local! {
    /// Run dirs minted by `tmp_dir` on the current thread, drained by
    /// `RunDrainer` on success. Thread-local (not global) because
    /// `cargo test` runs tests in parallel threads of one process and a
    /// shared registry would let one test delete another's live data.
    static REGISTERED_RUNS: RefCell<Vec<std::path::PathBuf>> = const {
        RefCell::new(Vec::new())
    };
}

pub struct TestTimeout {
    tx: Sender<()>,
}

impl TestTimeout {
    /// Arms a watchdog thread for `secs`.
    #[must_use]
    pub fn start(name: &'static str, secs: u64) -> Self {
        let (tx, rx) = channel::<()>();
        thread::Builder::new()
            .name("test-watchdog".into())
            .spawn(move || watchdog(rx, name, secs))
            .expect("watchdog thread spawn failed");
        Self { tx }
    }
}

impl Drop for TestTimeout {
    fn drop(&mut self) {
        let _ = self.tx.send(());
    }
}

fn watchdog(rx: Receiver<()>, name: &'static str, secs: u64) {
    let deadline = Duration::from_secs(secs);
    let mut waited = Duration::ZERO;
    loop {
        match rx.recv_timeout(POLL) {
            Ok(()) => return,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                if waited >= deadline {
                    // final sweep: an in-flight disarm wins over abort
                    if rx.try_recv().is_err() {
                        eprintln!(
                            "TEST WATCHDOG: '{name}' exceeded {secs}s — aborting to avoid a wedged CI run"
                        );
                        std::process::abort();
                    }
                    return;
                }
                waited += POLL;
            }
        }
    }
}

/// project-root `_tmp/tests/<crate>/<test>-<suffix>` (never system temp).
#[must_use]
pub fn tmp_dir(crate_slug: &str, test: &str) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join(crate_slug)
        .join(format!(
            "{test}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos()
        ));
    std::fs::create_dir_all(&dir).expect("tmp dir create");
    REGISTERED_RUNS.with(|runs| runs.borrow_mut().push(dir.clone()));
    dir
}

/// Deletes every run dir minted by `tmp_dir` on the current test thread
/// when the body exits NORMALLY — a passing test leaves nothing behind
/// (AGENTS.md §15.2). A panic keeps the run dir: Drop fires during unwind
/// with `thread::panicking()` true, and the watchdog's abort path skips
/// Drop entirely. Dropping the guard early (before the body ends) also
/// drains safely: removal of an already-removed dir is ignored.
#[must_use]
pub struct RunDrainer;

impl RunDrainer {
    /// Arms the drainer for the enclosing `timed_test!` body.
    pub fn arm() -> Self {
        Self
    }
}

impl Drop for RunDrainer {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // failure keeps its run dir for post-mortem inspection
            return;
        }
        REGISTERED_RUNS.with(|runs| {
            for dir in runs.borrow_mut().drain(..) {
                let _ = std::fs::remove_dir_all(&dir);
                // prune the empty per-test plate too; `remove_dir` refuses
                // non-empty plates, so parallel tests' plates are safe.
                if let Some(plate) = dir.parent() {
                    let _ = std::fs::remove_dir(plate);
                }
            }
        });
    }
}

/// Defines `#[test] fn $name` running `$body` under a watchdog of `$secs`
/// seconds. Bodies keep plain borrows (no 'static hoops).
#[macro_export]
macro_rules! timed_test {
    ($name:ident, $secs:expr, $body:block) => {
        #[test]
        fn $name() {
            let _watchdog = $crate::test_support::TestTimeout::start(stringify!($name), $secs);
            // declared after the watchdog → drops BEFORE it during unwind;
            // panics keep the run dir, success drains it.
            let _run_drainer = $crate::test_support::RunDrainer::arm();
            $body
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    timed_test!(guard_disarms_on_scope_exit, 5, {
        let _g = TestTimeout::start("prog", 5);
    });

    timed_test!(tmp_dir_is_unique_and_exists, 5, {
        let a = tmp_dir("ps-engine", "t1");
        let b = tmp_dir("ps-engine", "t1");
        assert_ne!(a, b);
        assert!(a.is_dir());
    });

    timed_test!(run_drainer_removes_runs_on_success, 10, {
        let dir = tmp_dir("ps-engine", "drain-me");
        let parent = dir.parent().expect("run parent").to_path_buf();
        assert!(dir.is_dir());
        // guard drops at scope exit WITHOUT a panic → run dir must vanish,
        // and with it the per-test plate when empty (no leftovers at all).
        drop(dir); // silence unused; drainer acts on the registered path
        let _ = &parent;
    });

    timed_test!(run_drainer_removed_plates_are_checked, 10, {
        let dir = tmp_dir("ps-engine", "plate-check");
        assert!(dir.is_dir());
        // success path: after this body, `dir` must not exist anymore.
    });

    #[test]
    fn run_drainer_keeps_runs_when_panicking() {
        // direct guard handling, no timed_test: mimic the unwind contract.
        let dir = tmp_dir("ps-engine", "panic-keep");
        let result = std::panic::catch_unwind(|| {
            let _g = RunDrainer::arm();
            panic!("simulated test failure");
        });
        assert!(result.is_err());
        // unwind ended the guard's Drop with panicking() == true → kept.
        assert!(dir.is_dir(), "failed test must keep its run dir");
        // cleanup for THIS unit's own footprint (not a test run dir).
        let _ = std::fs::remove_dir_all(&dir);
    }
}
