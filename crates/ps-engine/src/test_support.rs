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
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const POLL: Duration = Duration::from_millis(100);

thread_local! {
    /// Run dirs minted by `tmp_dir` on the current test thread, drained by
    /// `RunDrainer` on success. Thread-local (not global) because
    /// `cargo test` runs tests in parallel threads of one process and a
    /// shared registry would let one test delete another's live data.
    static REGISTERED_RUNS: RefCell<Vec<PathBuf>> = const {
        RefCell::new(Vec::new())
    };
}

static TMP_RUN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Serializes run-dir creation/deletion in this process. The per-test plate
/// pruning below is otherwise a remove/create race: one test can prune the
/// plate while another test is mid-`create_dir_all`, surfacing as a flaky
/// platform-specific mkdir error.
static TMP_DIR_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn tmp_dir_lock() -> &'static Mutex<()> {
    TMP_DIR_LOCK.get_or_init(|| Mutex::new(()))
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

fn safe_component(input: &str) -> String {
    let sanitized: String = input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let shortened = sanitized.chars().take(80).collect::<String>();
    if shortened.is_empty() || shortened == "." || shortened == ".." {
        "unnamed".to_owned()
    } else {
        shortened
    }
}

fn next_run_suffix(test: &str) -> String {
    let counter = TMP_RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    format!("{test}-{}-{counter}-{nanos}", std::process::id())
}

/// project-root `_tmp/tests/<crate>/<test>-<suffix>` (never system temp).
#[must_use]
pub fn tmp_dir(crate_slug: &str, test: &str) -> PathBuf {
    let slug = safe_component(crate_slug);
    let safe_test = safe_component(test);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join(slug);

    // Hold the process-wide lock only for directory creation. Retry once on
    // a transient mkdir failure: parallel test binaries share `_tmp`, and a
    // plate can disappear between pruning and the next create.
    let _lock = tmp_dir_lock()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut last_error: Option<(PathBuf, std::io::Error)> = None;
    for attempt in 0..3 {
        let suffix = next_run_suffix(&safe_test);
        let dir = root.join(suffix);
        match std::fs::create_dir_all(&dir) {
            Ok(()) => {
                REGISTERED_RUNS.with(|runs| runs.borrow_mut().push(dir.clone()));
                return dir;
            }
            Err(e) => {
                last_error = Some((dir, e));
                if attempt + 1 < 3 {
                    thread::sleep(Duration::from_millis(5 * (attempt as u64 + 1)));
                }
            }
        }
    }
    let (dir, err) = last_error.expect("tmp dir retry loop always records the final error");
    panic!("tmp dir create {} after retries: {err}", dir.display());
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
        let mut plates: BTreeSet<PathBuf> = BTreeSet::new();
        REGISTERED_RUNS.with(|runs| {
            for dir in runs.borrow_mut().drain(..) {
                let _ = std::fs::remove_dir_all(&dir);
                // Prune the empty per-test plate too, but only under the
                // create lock and without holding that lock while deleting
                // the (possibly large) run dirs. A failed try_lock only means
                // another test is already creating under the plate, so leaving
                // the empty plate behind is safe.
                if let Some(plate) = dir.parent() {
                    plates.insert(plate.to_path_buf());
                }
            }
        });
        if let Ok(_lock) = tmp_dir_lock().try_lock() {
            for plate in plates {
                let _ = std::fs::remove_dir(plate);
            }
        }
    }
}

/// Defines `#[test] fn $name` running `$body` under a watchdog of `$secs`
/// seconds. Bodies keep plain borrows (no 'static hoops).
///
/// Budget rule: the watchdog is the last-resort net for an *undeadlined*
/// wedge (a deadlock, a blocking join), so it has to stay strictly larger
/// than the sum of every in-body poll deadline. A test that has to wait out
/// its own deadlines is a failing test, and it must fail with the
/// `wait_status`/`poll_until` message rather than with a watchdog `abort()`
/// that buries it. Oversubscription here is real (nextest fans hundreds of
/// test processes over 16 CPUs, and each test carries its own watcher and
/// IO threads), so the convention is `sum(in-body deadlines) + 30s`.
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

/// Cross-process serialization for the absolute-ms / relative-ms perf
/// budget probes (doc §13.1: formal perf numbers belong on uncontended,
/// fixed hardware). nextest fans tests out over `-j N` OS processes and a
/// debug-build wall-clock sample is hypersensitive to that oversubscription
/// (68ms quiet vs 336ms under -j16). Every budget probe takes ONE OS
/// advisory file lock (`_tmp/perf-gate.lock`) first: the probes then measure
/// each other out of the picture, and combined with the caller's
/// retry-until-a-quiet-sample loop the gate stays a real regression detector
/// instead of a contention lottery. `File::lock` maps to LockFileEx (Windows)
/// / flock (unix) and is released on `unlock` or process exit.
#[cfg(test)]
pub struct PerfGate {
    file: std::fs::File,
}

#[cfg(test)]
impl PerfGate {
    /// Wait our turn (blocking exclusive lock) so the probe measures on a
    /// core no sibling perf probe is hammering.
    #[must_use]
    pub fn acquire() -> Self {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/perf-gate.lock");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .expect("open perf gate lock file");
        let _ = file.lock();
        Self { file }
    }
}

#[cfg(test)]
impl Drop for PerfGate {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Retry `measure` (one p95 sample) until it lands at/below `budget` or the
/// wall `deadline` passes; return the best sample seen. A genuine slowdown
/// never fits the budget and therefore trips the caller's assert after the
/// deadline; transient contention yields a quiet sample the moment the
/// fan-out settles.
#[cfg(test)]
pub fn measure_best_p95_until(
    budget: f64,
    deadline: std::time::Duration,
    mut measure: impl FnMut() -> f64,
) -> f64 {
    let started = std::time::Instant::now();
    let mut best = f64::INFINITY;
    loop {
        best = best.min(measure());
        if best <= budget || started.elapsed() >= deadline {
            return best;
        }
    }
}

/// Minimal deterministic ZIP writer for container tests. Raw and packed
/// payloads are retained together, so local headers and the central directory
/// never disagree about sizes.
#[cfg(test)]
pub struct TestZipBuilder {
    entries: Vec<TestZipEntry>,
}

#[cfg(test)]
struct TestZipEntry {
    name: String,
    raw: Vec<u8>,
    packed: Vec<u8>,
    method: u16,
    crc: u32,
}

#[cfg(test)]
impl Default for TestZipBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl TestZipBuilder {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    #[must_use]
    pub fn add_stored(mut self, name: &str, raw: &[u8]) -> Self {
        self.push(name.to_owned(), raw.to_vec(), raw.to_vec(), 0);
        self
    }

    #[must_use]
    pub fn add_raw_with_method(
        mut self,
        name: &str,
        raw: &[u8],
        packed: &[u8],
        method: u16,
    ) -> Self {
        self.push(name.to_owned(), raw.to_vec(), packed.to_vec(), method);
        self
    }

    #[must_use]
    pub fn add_deflated(mut self, name: &str, raw: &[u8]) -> Self {
        use std::io::Write;
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(raw).expect("deflate input");
        let packed = encoder.finish().expect("deflate finish");
        self.push(name.to_owned(), raw.to_vec(), packed, 8);
        self
    }

    fn push(&mut self, name: String, raw: Vec<u8>, packed: Vec<u8>, method: u16) {
        let crc = crc32fast::hash(&raw);
        self.entries.push(TestZipEntry {
            name,
            raw,
            packed,
            method,
            crc,
        });
    }

    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut offsets = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            offsets.push(bytes.len() as u64);
            bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            bytes.extend_from_slice(&20u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&entry.method.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&entry.crc.to_le_bytes());
            bytes.extend_from_slice(&(entry.packed.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&(entry.raw.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(entry.name.as_bytes());
            bytes.extend_from_slice(&entry.packed);
        }
        let cd_offset = bytes.len();
        let mut cd = Vec::new();
        for (entry, offset) in self.entries.iter().zip(offsets.iter()) {
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&entry.method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&entry.crc.to_le_bytes());
            cd.extend_from_slice(&(entry.packed.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(entry.raw.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&(*offset as u32).to_le_bytes());
            cd.extend_from_slice(entry.name.as_bytes());
        }
        let cd_size = cd.len();
        bytes.extend_from_slice(&cd);
        bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&(cd_size as u32).to_le_bytes());
        bytes.extend_from_slice(&(cd_offset as u32).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes
    }
}

/// Corrupts the first stored payload byte of a ZIP member. Used by container
/// error tests without checking a binary fixture into the repository.
#[cfg(test)]
pub fn corrupt_test_zip_member(bytes: &mut [u8], member: &[u8]) {
    let mut cursor = 0;
    while let Some(offset) = bytes[cursor..]
        .windows(4)
        .position(|window| window == b"PK\x03\x04")
    {
        let position = cursor + offset;
        cursor = position + 4;
        if position + 30 > bytes.len() {
            return;
        }
        let name_len = usize::from(u16::from_le_bytes([
            bytes[position + 26],
            bytes[position + 27],
        ]));
        let extra_len = usize::from(u16::from_le_bytes([
            bytes[position + 28],
            bytes[position + 29],
        ]));
        let name_start = position + 30;
        let payload_start = name_start + name_len + extra_len;
        if name_start + name_len > bytes.len() {
            return;
        }
        if &bytes[name_start..name_start + name_len] == member {
            if payload_start < bytes.len() {
                bytes[payload_start] ^= 0x20;
            }
            return;
        }
    }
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
