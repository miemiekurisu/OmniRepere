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

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(100);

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
    dir
}

/// Defines `#[test] fn $name` running `$body` under a watchdog of `$secs`
/// seconds. Bodies keep plain borrows (no 'static hoops).
#[macro_export]
macro_rules! timed_test {
    ($name:ident, $secs:expr, $body:block) => {
        #[test]
        fn $name() {
            let _watchdog = $crate::test_support::TestTimeout::start(stringify!($name), $secs);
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
}
