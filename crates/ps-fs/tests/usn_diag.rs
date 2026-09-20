//! ELEVATED-only diagnostic for the USN fast path parent-chain bug.
//! Prints enumeration statistics so the chain break becomes visible.
//!
//! ```text
//! cargo test -p ps-fs --release --test usn_diag -- --ignored --nocapture
//! ```

#![allow(missing_docs)]
#![cfg(windows)]

use std::collections::HashMap;
use std::path::PathBuf;

use ps_fs::{ScanLimits, ScanVisitor, ScannedFile, UsnRecord, scan_tree};

struct Printer(u32);

impl ScanVisitor for Printer {
    fn visit(&mut self, file: &ScannedFile) -> bool {
        if self.0 < 5 {
            eprintln!("visit: {}", file.path.display());
        }
        self.0 += 1;
        true
    }
}

#[test]
#[ignore = "elevated diagnostic"]
fn usn_chain_diagnosis() {
    let root = std::env::var_os("PS_USN_PERF_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(
                std::env::var_os("USERPROFILE")
                    .expect("USERPROFILE")
                    .to_string_lossy()
                    .into_owned(),
            )
        });
    eprintln!("root = {root:?}");

    // 1. Portable walk as sanity reference.
    let mut visitor = Printer(0);
    let summary =
        scan_tree(&root, &ScanLimits::default(), &mut visitor).expect("portable scan must work");
    eprintln!(
        "portable: files={} dirs={} denied={}",
        summary.files_visited, summary.dirs_visited, summary.permission_denied
    );

    // 2. Fast path internals.
    let letter = root.to_string_lossy().chars().next().unwrap_or('C');
    let letter = letter as u8 - b'A' + 1;
    let Some(frn) = ps_fs::usn_debug::debug_root_frn(&root) else {
        panic!("root_frn unavailable");
    };
    eprintln!("root_frn (masked) = {frn:#x}");

    let Some(mut stream) = ps_fs::usn_debug::debug_stream(letter) else {
        panic!("volume handle unavailable (needs admin)");
    };
    let mask = 0x0000_FFFF_FFFF_FFFF_u64;
    let mut total = 0u64;
    let mut dir_count = 0u64;
    let mut dirs: HashMap<u64, UsnRecord> = HashMap::new();
    let mut samples = 0u32;
    let mut root_record = None;
    for record in &mut stream {
        total += 1;
        if record.is_directory() {
            dir_count += 1;
            dirs.insert(record.file_reference & mask, record.clone());
        }
        let masked = record.file_reference & mask;
        if masked == frn && root_record.is_none() {
            root_record = Some(record.clone());
        }
        if samples < 5 {
            eprintln!(
                "sample: frn={:#x} parent={:#x} attrs={:#x} dir={} name={:?}",
                masked,
                record.parent_reference & mask,
                record.attributes,
                record.is_directory(),
                record.name
            );
            samples += 1;
        }
    }
    let stream_err = stream.take_error().map(|e| e.to_string());
    eprintln!("total={total} dirs={dir_count} stream_err={stream_err:?}");
    eprintln!(
        "root record in MFT: {}",
        root_record
            .map(|r| format!(
                "frn={:#x} parent={:#x} name={:?}",
                r.file_reference, r.parent_reference, r.name
            ))
            .unwrap_or_else(|| "NOT FOUND".into())
    );
    // Does the root's parent chain terminate?
    let mut hop = frn;
    let mut hops = 0u32;
    while hops < 200 {
        match dirs.get(&hop) {
            Some(dir) => {
                eprintln!(
                    "chain at {hops}: {:#x} name={:?} parent={:#x}",
                    hop,
                    dir.name,
                    dir.parent_reference & mask
                );
                hop = dir.parent_reference & mask;
            }
            None => {
                eprintln!("chain broken at {hops}: frn {hop:#x} not in dirs map");
                break;
            }
        }
        hops += 1;
    }
}
