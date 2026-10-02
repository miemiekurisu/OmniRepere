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
//! The scan root defaults to the volume root of the user profile's drive
//! (the fast path only engages at a volume root, doc §12.1) and can be
//! overridden with `PS_USN_PERF_ROOT` (absolute path on an NTFS volume).

#![allow(missing_docs)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use ps_fs::{ScanLimits, ScanSummary, ScannedFile, scan_tree};

fn bench_root() -> PathBuf {
    if let Some(explicit) = std::env::var_os("PS_USN_PERF_ROOT") {
        return PathBuf::from(explicit);
    }
    // The fast path only engages at a volume root (doc §12.1), so benchmark
    // the whole volume the user profile lives on.
    let profile = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .expect("USERPROFILE or PS_USN_PERF_ROOT must be set");
    volume_root_of(&profile).unwrap_or(profile)
}

fn volume_root_of(path: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                Some(PathBuf::from(format!("{}:\\", d as char)))
            }
            _ => None,
        },
        _ => None,
    }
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
            include_hidden: false,
            ..ScanLimits::default()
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

/// Regression guard for the Fast-Volume-Path gate (doc §12.1): scanning a
/// *subfolder* must NOT trigger the whole-volume MFT enumeration. Before
/// the gate, a tiny subdir scan enumerated the entire volume twice
/// (~minutes on a multi-million-file volume); it must now complete far
/// faster than a whole-volume pass.
#[test]
#[ignore = "elevated: proves subfolder scans skip the whole-volume fast path"]
fn subfolder_scan_skips_whole_volume_fast_path() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-fs")
        .join("usn-perf-gate")
        .join(std::process::id().to_string());
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).expect("temp subtree");
    std::fs::write(dir.join("a.txt"), b"x").expect("file a");
    std::fs::write(dir.join("sub").join("b.txt"), b"y").expect("file b");

    let (files, _summary, elapsed) = run_scan(&dir);
    println!("subfolder gate: files={files} elapsed={elapsed:?}");
    assert_eq!(files, 2, "must find exactly the two subtree files");
    assert!(
        elapsed < std::time::Duration::from_secs(30),
        "subfolder scan took {elapsed:?}; the whole-volume fast path was not \
         gated to volume roots"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
