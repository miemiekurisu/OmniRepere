#![allow(missing_docs)]
#![cfg(windows)]
//! Low-level journal diagnostic (elevated, `#[ignore]`): confirms that a
//! freshly created file's record is actually delivered by
//! `read_events` and what its parent FRN resolves to — bypassing the
//! watcher thread entirely. Run elevated.

use std::path::PathBuf;
use std::time::Duration;

use ps_fs::usn_journal;

fn scratch(name: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-fs")
        .join(format!("journal-diag-{name}-{stamp}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[cfg(windows)]
#[test]
#[ignore]
fn diag_read_events_sees_create() {
    let root = scratch("create");
    if !ps_fs::journal_supported(&root) {
        eprintln!("SKIP diag: no journal access (elevate)");
        return;
    }
    // Take a cursor, THEN create a file, THEN read from the cursor.
    let cursor = usn_journal::fresh_cursor(b'D').expect("fresh cursor");
    eprintln!("cursor = {cursor:?}");
    let file = root.join("diag-created.txt");
    std::fs::write(&file, b"x").expect("write");
    std::thread::sleep(Duration::from_millis(300));

    let (events, next) = usn_journal::read_events(b'D', cursor, 8192).expect("read_events");
    eprintln!(
        "read_events: {} events, next.next_usn={} (advanced={})",
        events.len(),
        next.next_usn,
        next.next_usn > cursor.next_usn
    );
    for e in events.iter().take(40) {
        eprintln!("  ev {e:?}");
    }
    let root_s = root.to_string_lossy().into_owned();
    eprintln!("scratch root = {root_s}");
    let hit = events
        .iter()
        .any(|e| format!("{e:?}").contains("diag-created"));
    eprintln!("contains our file event: {hit}");
    let _ = std::fs::remove_dir_all(&root);
    assert!(hit, "our create record was not in the journal window");
}

#[cfg(windows)]
#[test]
#[ignore]
fn diag_mft_stream_record_count() {
    // Counts raw MFT enumeration records to confirm the ENUM fast path
    // actually streams (independent of the journal). A 0 count means the
    // FSCTL_ENUM_USN_DATA input/control code is not yielding records.
    // Drive is selectable via PS_DIAG_DRIVE (default C) so the reported
    // real volume can be checked directly.
    let drive = std::env::var("PS_DIAG_DRIVE")
        .ok()
        .and_then(|s| s.bytes().next())
        .map(|b| b.to_ascii_uppercase())
        .unwrap_or(b'C');
    let Some(mut stream) = ps_fs::usn_debug::debug_stream(drive) else {
        eprintln!("no MFT stream on {}: (needs volume handle)", drive as char);
        return;
    };
    let mut total = 0u64;
    let mut dirs = 0u64;
    for rec in &mut stream {
        total += 1;
        if rec.is_directory() {
            dirs += 1;
        }
        if total >= 2_000_000 {
            break;
        }
    }
    let err = stream.take_error();
    eprintln!(
        "MFT stream on {}: total={total} dirs={dirs} err={err:?}",
        drive as char
    );
    // Informational only: a healthy MFT enumeration of C: yields many
    // thousands of records. The historical double-digit count was the
    // FSCTL_ENUM_USN_DATA `HighUsn = 0` truncation defect, now fixed
    // (usn.rs pins HighUsn to i64::MAX and try_fast_scan guards against an
    // under-reporting enumeration); a low count here would now signal a
    // real regression, not a journal-watcher issue.
    if total < 1000 {
        eprintln!(
            "WARN: MFT enumeration returned only {total} records — fast path \
             looks truncated (ENUM USN range regression?); the journal \
             reader is unaffected."
        );
    }
}
