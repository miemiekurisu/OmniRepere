//! ELEVATED-only throughput benchmark for the NTFS USN fast path
//! (AGENTS §13: performance measured on real components; results land in
//! _tmp/bench-results/).
//!
//! Requires administrator privileges (raw volume handle). Run from an
//! elevated shell:
//!
//! ```text
//! cargo test -p ps-fs --release --test usn_perf -- --ignored --nocapture
//! ```
//!
//! The scan root defaults to the user profile dir and can be overridden
//! with `PS_USN_PERF_ROOT` (absolute path on an NTFS volume).

#![allow(missing_docs)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use ps_fs::{ScanLimits, ScanSummary, ScannedFile, scan_tree};

fn bench_root() -> PathBuf {
    std::env::var_os("PS_USN_PERF_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .expect("USERPROFILE or PS_USN_PERF_ROOT must be set")
        })
}

#[derive(Default)]
struct CountingVisitor {
    files: u64,
}

impl ps_fs::ScanVisitor for CountingVisitor {
    fn visit(&mut self, _file: &ScannedFile) -> bool {
        self.files += 1;
        true
    }
}

fn run_scan(root: &Path) -> (u64, ScanSummary, std::time::Duration) {
    let started = Instant::now();
    let mut visitor = CountingVisitor::default();
    let summary = scan_tree(
        root,
        &ScanLimits {
            max_files: u64::MAX,
            max_depth: 128,
        },
        &mut visitor,
    )
    .expect("scan_tree must succeed on an existing root");
    let elapsed = started.elapsed();
    (visitor.files, summary, elapsed)
}

fn write_result(
    root: &Path,
    label: &str,
    files: u64,
    summary: ScanSummary,
    elapsed: std::time::Duration,
) {
    let out_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("bench-results");
    std::fs::create_dir_all(&out_dir).expect("create bench-results dir");
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let line = format!(
        "{label} root={root:?} files={files} dirs={} truncated={} denied={} \
         elapsed={elapsed:?} files_per_s={:.0}\n",
        summary.dirs_visited,
        summary.truncated,
        summary.permission_denied,
        files as f64 / elapsed.as_secs_f64().max(f64::EPSILON),
    );
    let file = out_dir.join(format!("usn-perf-{stamp}.txt"));
    let mut handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .expect("open bench result file");
    handle.write_all(line.as_bytes()).expect("write result");
    print!("{line}");
}

#[test]
#[ignore = "elevated throughput benchmark: run with --ignored from an admin shell"]
fn usn_fast_path_throughput() {
    let root = bench_root();
    assert!(root.is_dir(), "bench root must exist: {root:?}");

    let (files_cold, summary_cold, elapsed_cold) = run_scan(&root);
    write_result(
        &root,
        "fast-path-cold",
        files_cold,
        summary_cold,
        elapsed_cold,
    );

    // Second run exercises warm-cache behavior (memory-mapped MFT pages).
    let (files_warm, summary_warm, elapsed_warm) = run_scan(&root);
    write_result(
        &root,
        "fast-path-warm",
        files_warm,
        summary_warm,
        elapsed_warm,
    );

    assert_eq!(
        files_cold, files_warm,
        "two consecutive scans must observe the same file count"
    );
}
