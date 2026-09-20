#![allow(missing_docs)]
//! Real-journal end-to-end test for the 1B-J journal watcher.
//!
//! Builds the FRN→path table from a live MFT directory pass and drives the
//! poll thread against the real USN journal on the volume hosting the
//! repo's `_tmp` (AGENTS §11: real components, no mocks). Requires the same
//! volume-handle access as the USN fast path, so it is `#[ignore]`d and run
//! explicitly:
//!
//! ```text
//! cargo test -p ps-fs --release --test journal_watch_e2e -- --ignored --nocapture
//! ```

#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

#[cfg(not(windows))]
use ps_fs::WatchMode;
#[cfg(windows)]
use ps_fs::{WatchEvent, WatchEventKind};

#[cfg(windows)]
fn scratch_dir(name: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-fs")
        .join(format!("journal-e2e-{name}-{stamp}"));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir.canonicalize().expect("canonicalize scratch")
}

#[cfg(windows)]
fn wait_for(
    source: &ps_fs::ChangeSource,
    timeout: Duration,
    pred: impl Fn(&[WatchEvent]) -> bool,
) -> Vec<WatchEvent> {
    let deadline = Instant::now() + timeout;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        seen.extend(source.queue().try_take_batch(64));
        if pred(&seen) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    seen
}

/// Skips cleanly (returns Ok) when the volume handle cannot be opened in
/// the current session (needs elevation); run from an elevated shell to
/// exercise the real assertions.
#[cfg(windows)]
fn require_journal_or_skip(root: &Path) -> bool {
    if ps_fs::journal_supported(root) {
        return true;
    }
    eprintln!(
        "SKIP journal e2e: no volume-handle journal access on {root:?} \
         (run elevated: cargo test -p ps-fs --release --test journal_watch_e2e -- --ignored --nocapture)"
    );
    false
}

#[cfg(windows)]
#[test]
#[ignore = "requires volume handle + live USN journal; run manually"]
fn journal_create_modify_rename_delete_round_trip() {
    let root = scratch_dir("roundtrip");
    if !require_journal_or_skip(&root) {
        let _ = std::fs::remove_dir_all(&root);
        return;
    }
    let (mut source, backend) =
        ps_fs::ChangeSource::start_journal(&root, Duration::from_millis(200), 4096, None)
            .expect("journal source starts on a journaled NTFS volume");
    assert_eq!(backend, "journal");

    // A file created under the root surfaces as a Create event.
    let file = root.join("新文件.txt");
    std::fs::write(&file, b"v1").expect("write");
    let seen = wait_for(&source, Duration::from_secs(6), |evs| {
        evs.iter()
            .any(|e| e.kind == WatchEventKind::Create && e.file_name_eq_loose(&file))
    });
    assert!(
        seen.iter()
            .any(|e| e.kind == WatchEventKind::Create && e.file_name_eq_loose(&file)),
        "create not observed: {seen:?}"
    );

    // Rename surfaces as a Remove of the old path and a Create of the new.
    let renamed = root.join("改名后.txt");
    std::fs::rename(&file, &renamed).expect("rename");
    let seen = wait_for(&source, Duration::from_secs(6), |evs| {
        evs.iter()
            .any(|e| e.kind == WatchEventKind::Create && e.file_name_eq_loose(&renamed))
    });
    assert!(
        seen.iter()
            .any(|e| e.kind == WatchEventKind::Create && e.file_name_eq_loose(&renamed)),
        "rename target not observed: {seen:?}"
    );

    // Delete surfaces as a Remove.
    std::fs::remove_file(&renamed).expect("delete");
    let seen = wait_for(&source, Duration::from_secs(6), |evs| {
        evs.iter()
            .any(|e| e.kind == WatchEventKind::Remove && e.file_name_eq_loose(&renamed))
    });
    assert!(
        seen.iter()
            .any(|e| e.kind == WatchEventKind::Remove && e.file_name_eq_loose(&renamed)),
        "delete not observed: {seen:?}"
    );

    // A cursor was published for persistence across restarts.
    assert!(source.journal_cursor().is_some(), "cursor published");
    source.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
#[ignore = "requires volume handle + live USN journal; run manually"]
fn journal_cursor_resume_catches_up_while_stopped() {
    let root = scratch_dir("resume");
    if !require_journal_or_skip(&root) {
        let _ = std::fs::remove_dir_all(&root);
        return;
    }
    let (mut source, _) =
        ps_fs::ChangeSource::start_journal(&root, Duration::from_millis(200), 4096, None)
            .expect("journal source");
    // Create a marker and wait until it is observed: that proves the first
    // tick ran and the cursor has advanced past a known point.
    let marker = root.join("marker.txt");
    std::fs::write(&marker, b"m").expect("marker");
    let _ = wait_for(&source, Duration::from_secs(6), |evs| {
        evs.iter().any(|e| e.file_name_eq_loose(&marker))
    });
    let cursor = source
        .journal_cursor()
        .and_then(|b| ps_fs::UsnCursor::decode(&b).ok())
        .expect("cursor after first tick");
    source.stop();

    // Changes happen while NO watcher is running.
    let late = root.join("while-stopped.txt");
    std::fs::remove_file(&marker).ok();
    std::fs::write(&late, b"x").expect("write while stopped");

    // Restart from the persisted cursor: the catch-up must replay them.
    let (mut source, backend) =
        ps_fs::ChangeSource::start_journal(&root, Duration::from_millis(200), 4096, Some(cursor))
            .expect("restart from cursor");
    assert_eq!(backend, "journal");
    let seen = wait_for(&source, Duration::from_secs(6), |evs| {
        evs.iter()
            .any(|e| e.kind == WatchEventKind::Create && e.file_name_eq_loose(&late))
    });
    assert!(
        seen.iter()
            .any(|e| e.kind == WatchEventKind::Create && e.file_name_eq_loose(&late)),
        "while-stopped create not caught up on resume: {seen:?}"
    );
    source.stop();
    let _ = std::fs::remove_dir_all(&root);
}

// Cross-platform guard so the file still compiles (and reports) on non-Windows.
#[cfg(not(windows))]
#[test]
fn journal_watch_is_windows_only() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/tests/ps-fs/journal-nonwindows")
        .join(std::process::id().to_string());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch dir");
    let root = root.canonicalize().expect("canonicalize scratch dir");
    assert!(!ps_fs::journal_supported(&root));
    assert!(ps_fs::ChangeSource::start_journal(&root, Duration::from_secs(1), 16, None).is_err());
    // And requesting Journal mode elsewhere degrades to a native hint.
    let (mut source, backend) = ps_fs::ChangeSource::start(&root, WatchMode::Journal, 16)
        .expect("journal request degrades to native on non-Windows");
    assert_eq!(backend, "journal-unsupported");
    assert!(source.take_reconcile_needed(), "degrade forces reconcile");
    source.stop();
    let _ = std::fs::remove_dir_all(&root);
}

/// Loose path comparison tolerant of the canonical-prefix re-anchoring:
/// compares the tail relative to a shared scratch ancestor.
#[cfg(windows)]
trait FileNameEq {
    fn file_name_eq_loose(&self, expected: &Path) -> bool;
}

#[cfg(windows)]
impl FileNameEq for WatchEvent {
    fn file_name_eq_loose(&self, expected: &Path) -> bool {
        // Both the event path and `expected` are canonicalized under the
        // same scratch root, so compare their file names as the identity
        // that survives the re-anchor.
        self.path.file_name() == expected.file_name()
    }
}
