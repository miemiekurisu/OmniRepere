//! Project automation (AGENTS §46): PowerShell keeps only bootstrap; every
//! orchestration step is plain Rust. Windows process-tree control rides
//! `process-wrap`'s JobObject wherever daemons are spawned.

use std::fs;
use std::path::Path;
use std::process::{Command, exit};

mod coverage;
mod gaps;

/// Single source of truth for the coverage scope and its ratchet floor.
const COVERAGE_POLICY: &str = include_str!("../coverage-policy.txt");
const COVERAGE_LCOV: &str = "_tmp/coverage/lcov.info";
const COVERAGE_REPORT: &str = "_tmp/coverage/coverage-report.md";

fn run_checked(args: &[&str]) -> i32 {
    let name = args[0];
    eprintln!(":: {name} {}", args[1..].join(" "));
    let status = Command::new(name).args(&args[1..]).status();
    match status {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!(":: spawn failed: {name}: {e}");
            1
        }
    }
}

fn tmp_path(suffix: &str) -> std::path::PathBuf {
    Path::new("_tmp").join(suffix)
}

/// ort-sys downloads its prebuilt onnxruntime into a hash-keyed cache
/// under `%LOCALAPPDATA%\ort.pyke.io\dfbin\<target>\<hash>`. Fuzz builds
/// use a separate target dir but the cache is global — surface it via
/// ORT_LIB_PATH when not already configured so the build script does not
/// panic with a path-not-found while resolving the same cache.
#[cfg(windows)]
fn ort_lib_dir_with_base(base: &std::path::Path) -> Option<std::path::PathBuf> {
    let dfbin = base.join(r"ort.pyke.io\dfbin");
    let triples = std::fs::read_dir(&dfbin).ok()?;
    for triple in triples.flatten() {
        let Ok(hashes) = std::fs::read_dir(triple.path()) else {
            continue;
        };
        for hash in hashes.flatten() {
            if hash.path().join("onnxruntime.lib").exists() {
                return Some(hash.path());
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn ort_lib_dir_with_base(_base: &std::path::Path) -> Option<std::path::PathBuf> {
    None
}

fn prepare_tmp(suffix: &str) -> i32 {
    let path = tmp_path(suffix);
    match fs::create_dir_all(&path) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!(":: cannot create {}: {e}", path.display());
            1
        }
    }
}

fn clean_tmp() -> i32 {
    let path = Path::new("_tmp");
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => {
            eprintln!(":: cannot inspect {}: {e}", path.display());
            1
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            eprintln!(":: refusing to remove symlink {}", path.display());
            1
        }
        Ok(metadata) if !metadata.is_dir() => {
            eprintln!(":: refusing to remove non-directory {}", path.display());
            1
        }
        Ok(_) => match fs::remove_dir_all(path) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!(":: cannot remove {}: {e}", path.display());
                1
            }
        },
    }
}

fn test_args(scope: &str) -> Option<&'static [&'static str]> {
    match scope {
        "unit" => Some(&[
            "cargo",
            "test",
            "--workspace",
            "--exclude",
            "ps-uat",
            "--lib",
            "--bins",
            "--",
            "--test-threads=1",
        ]),
        "integration" => Some(&[
            "cargo",
            "test",
            "--workspace",
            "--exclude",
            "ps-uat",
            "--tests",
            "--",
            "--test-threads=1",
        ]),
        "all" => Some(&[
            "cargo",
            "test",
            "--workspace",
            "--exclude",
            "ps-uat",
            "--",
            "--test-threads=1",
        ]),
        _ => None,
    }
}

/// Instrument the production scope only. `--all-targets` would additionally
/// instrument benchmark binaries that no test executes, which inflates the
/// denominator and understates the real coverage of shipped code, so the
/// measured scope is `--tests` minus the non-production targets named by
/// `xtask/coverage-policy.txt`.
fn coverage_args() -> Option<Vec<String>> {
    let policy = coverage::parse_policy(COVERAGE_POLICY).ok()?;
    let mut args: Vec<String> = vec![
        "cargo".to_string(),
        "llvm-cov".to_string(),
        "--workspace".to_string(),
        "--all-features".to_string(),
        "--tests".to_string(),
    ];
    for excluded in &policy.excluded_crates {
        args.push("--exclude".to_string());
        args.push(excluded.name.clone());
    }
    args.push("--fail-under-lines".to_string());
    args.push(policy.min_lines.to_string());
    args.push("--lcov".to_string());
    args.push("--output-path".to_string());
    args.push(COVERAGE_LCOV.to_string());
    args.push("--".to_string());
    args.push("--test-threads=1".to_string());
    Some(args)
}

fn run_checked_vec(args: &[String]) -> i32 {
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    run_checked(&borrowed)
}

/// Turn an lcov trace into the authoritative report, then decide the exit code.
/// `strict` is the AGENTS 5.1 gate (zero uncovered production lines); the
/// measuring command only fails on policy drift plus the ratchet floor, which
/// `cargo llvm-cov --fail-under-lines` already enforced.
/// Read a workspace-relative source file for the `#[cfg(test)]` scanner.
/// Oversized or non-UTF-8 files report `None`, which keeps the file in the
/// production scope instead of silently shrinking the denominator.
fn read_source(path: &str) -> Option<String> {
    let bytes = fs::read(Path::new(path)).ok()?;
    if bytes.len() > coverage::MAX_SOURCE_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// How one `coverage-audit` run should read the trace.
///
/// `strict` keeps the original AGENTS 5.1 meaning: every raw zero-count
/// production line fails the gate. `classify` is a second, parallel reading of
/// the same trace and never relaxes that gate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AuditOptions {
    source: String,
    strict: bool,
    uncovered: Option<String>,
    classify: Option<String>,
}

impl AuditOptions {
    /// Plain report: neither inspection mode, and no gate.
    fn report_only() -> Self {
        Self {
            source: COVERAGE_LCOV.to_string(),
            strict: false,
            uncovered: None,
            classify: None,
        }
    }
}

fn coverage_audit_from(source: &Path, report: &Path, options: &AuditOptions) -> i32 {
    let policy = match coverage::parse_policy(COVERAGE_POLICY) {
        Ok(policy) => policy,
        Err(errors) => {
            for error in errors {
                eprintln!(":: coverage-policy.txt: {error}");
            }
            return 2;
        }
    };
    let text = match fs::read_to_string(source) {
        Ok(text) => text,
        Err(e) => {
            eprintln!(
                ":: cannot read {} ({e}); run `cargo xtask coverage` first",
                source.display()
            );
            return 2;
        }
    };
    let files = match coverage::parse_lcov(&text) {
        Ok(files) => files,
        Err(errors) => {
            for error in errors.iter().take(20) {
                eprintln!(":: lcov: {error}");
            }
            eprintln!(":: lcov: {} errors", errors.len());
            return 2;
        }
    };

    let scopes = coverage::split_scopes(&files, &read_source);
    let notes = scopes.notes();
    let audit = coverage::audit(&scopes.production, &policy);
    // `--uncovered <filter>` and `--classify <filter>` are inspection modes,
    // not the gate: they print production gaps and exit 0 even while AGENTS
    // 5.1 is unmet, and neither one changes what the gate itself counts.
    if let Some(filter) = &options.uncovered {
        let (text, matched) = coverage::render_uncovered(
            &scopes.production,
            filter,
            coverage::MAX_UNCOVERED_DUMP_FILES,
        );
        print!("{text}");
        println!(":: uncovered dump: {matched} production file(s) match {filter}");
        return 0;
    }
    if let Some(filter) = &options.classify {
        let (text, matched, class) = gaps::render_classified(
            &scopes.production,
            filter,
            &read_source,
            gaps::MAX_CLASS_DUMP_FILES,
        );
        print!("{text}");
        println!(
            ":: classified: zero={} real={} terminator={} decision={} [{} file(s) itemised of {matched}]",
            class.total(),
            class.real,
            class.terminator,
            class.decision,
            class.files
        );
        return 0;
    }
    let rendered = coverage::render_report(&audit, &policy, &source.display().to_string(), &notes);
    if let Err(e) = fs::write(report, &rendered) {
        eprintln!(":: cannot write {} ({e})", report.display());
        return 1;
    }

    println!(
        ":: coverage production scope: {} of {} lines ({}) [{} files]",
        audit.scope.hit,
        audit.scope.found,
        audit.scope.percent(),
        audit.scope.files
    );
    println!(
        ":: `#[cfg(test)]` scaffolding excluded from the gate: {} of {} lines ({}) [{} files]",
        notes.test_code.hit,
        notes.test_code.found,
        notes.test_code.percent(),
        notes.test_code.files
    );
    if !notes.unread_sources.is_empty() {
        println!(
            ":: {} sources unread, kept in the production scope (first: {})",
            notes.unread_sources.len(),
            notes.unread_sources[0]
        );
    }
    for error in &notes.scope_errors {
        eprintln!(":: cfg(test) scope: {error}");
    }
    println!(
        ":: production + policy-excluded targets: {} of {} ({})",
        audit.all.hit,
        audit.all.found,
        audit.all.percent()
    );
    println!(
        ":: ratchet floor {}%: {}",
        policy.min_lines,
        if coverage::meets_floor(&audit.scope, policy.min_lines) {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!(
        ":: AGENTS 5.1 zero-miss gate: {} ({} uncovered lines in {} files)",
        if audit.passed() { "PASS" } else { "FAIL" },
        audit.scope.missed(),
        audit.files_with_misses()
    );
    for violation in &audit.violations {
        eprintln!(":: policy violation: {violation}");
    }
    println!(":: report: {}", report.display());

    if !audit.violations.is_empty() {
        return 1;
    }
    if !coverage::meets_floor(&audit.scope, policy.min_lines) {
        return 1;
    }
    if options.strict && !audit.passed() {
        return 1;
    }
    0
}

fn coverage_audit_args(rest: &[String]) -> Option<AuditOptions> {
    let mut source = COVERAGE_LCOV.to_string();
    let mut strict = true;
    let mut uncovered: Option<String> = None;
    let mut classify: Option<String> = None;
    let mut index = 0;
    while index < rest.len() {
        match rest[index].as_str() {
            "--from" => {
                source = rest.get(index + 1)?.clone();
                index += 2;
            }
            "--ratchet-only" => {
                strict = false;
                index += 1;
            }
            "--uncovered" => {
                uncovered = Some(bounded_filter(rest.get(index + 1)?, "--uncovered")?);
                strict = false;
                index += 2;
            }
            "--classify" => {
                classify = Some(bounded_filter(rest.get(index + 1)?, "--classify")?);
                strict = false;
                index += 2;
            }
            other => {
                eprintln!(":: unknown coverage-audit option {other:?}");
                return None;
            }
        }
    }
    Some(AuditOptions {
        source,
        strict,
        uncovered,
        classify,
    })
}

/// Cap on the two inspection filters so neither accepts an unbounded needle.
const MAX_FILTER_BYTES: usize = 128;

/// Validate a filter shared by `--uncovered` and `--classify`.
fn bounded_filter(raw: &str, flag: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_FILTER_BYTES {
        eprintln!(":: {flag} needs a non-empty filter of at most {MAX_FILTER_BYTES} bytes");
        return None;
    }
    Some(raw.to_string())
}

const FUZZ_TARGETS: &[&str] = &[
    "ipc-frame",
    "config-parse",
    "subtitle-srt",
    "journal-decode",
    "heavy-pending-state",
    "pdf-parser",
    "usn-record",
    "usn-cursor",
    "epub-parser",
];
const DEFAULT_FUZZ_SECONDS: u64 = 20;
const MAX_FUZZ_SECONDS: u64 = 3600;

fn fuzz_args(target: &str, seconds: u64) -> Option<Vec<String>> {
    if !FUZZ_TARGETS.contains(&target) {
        return None;
    }
    let seconds = seconds.clamp(1, MAX_FUZZ_SECONDS).to_string();
    Some(vec![
        String::from("cargo"),
        String::from("+nightly"),
        String::from("fuzz"),
        String::from("run"),
        String::from(target),
        String::from("--fuzz-dir"),
        String::from("fuzz"),
        String::from("--target-dir"),
        String::from("_tmp/fuzz/target"),
        format!("_tmp/fuzz/corpus/{target}"),
        String::from("--"),
        format!("-artifact_prefix=_tmp/fuzz/artifacts/{target}/"),
        format!("-max_total_time={seconds}"),
        String::from("-timeout=5"),
        String::from("-max_len=65536"),
    ])
}

fn prepare_fuzz(target: &str) -> i32 {
    prepare_tmp(&format!("fuzz/corpus/{target}"))
        .max(prepare_tmp(&format!("fuzz/artifacts/{target}")))
        .max(prepare_tmp("fuzz/target"))
}

/// cargo-fuzz targets link against the MSVC AddressSanitizer runtime
/// (`clang_rt.asan_dynamic-x86_64.dll`), which lives in the VS 2022
/// toolchain directory and is NOT on the default PATH — without it the
/// fuzz binary dies at startup with STATUS_DLL_NOT_FOUND (rust-fuzz
/// book: cargo-fuzz/windows/setup). Detect the DLL and return its
/// directory so the fuzz child process can prepend it to PATH.
#[cfg(windows)]
fn msvc_asan_runtime_dir() -> Option<std::path::PathBuf> {
    let roots = [
        r"C:\Program Files\Microsoft Visual Studio",
        r"C:\Program Files (x86)\Microsoft Visual Studio",
    ];
    for root in roots {
        let Ok(years) = std::fs::read_dir(root) else {
            continue;
        };
        for year in years.flatten() {
            let Ok(editions) = std::fs::read_dir(year.path()) else {
                continue;
            };
            for edition in editions.flatten() {
                let msvc = edition.path().join(r"VC\Tools\MSVC");
                let Ok(versions) = std::fs::read_dir(&msvc) else {
                    continue;
                };
                for version in versions.flatten() {
                    let candidate = version.path().join(r"bin\Hostx64\x64");
                    if candidate.join("clang_rt.asan_dynamic-x86_64.dll").exists() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn msvc_asan_runtime_dir() -> Option<std::path::PathBuf> {
    None
}

fn run_fuzz(target: &str, seconds: u64) -> i32 {
    match fuzz_args(target, seconds) {
        None => 2,
        Some(command) => {
            if prepare_fuzz(target) != 0 {
                1
            } else {
                let name = &command[0];
                let args: Vec<&str> = command[1..].iter().map(String::as_str).collect();
                eprintln!(":: {name} {}", args.join(" "));
                let mut cmd = Command::new(name);
                cmd.args(&args);
                if let Some(dir) = msvc_asan_runtime_dir() {
                    let new_path = match std::env::var_os("PATH") {
                        Some(path) => {
                            let mut joined = std::ffi::OsString::from(&dir);
                            joined.push(";");
                            joined.push(path);
                            joined
                        }
                        None => std::ffi::OsString::from(&dir),
                    };
                    cmd.env("PATH", new_path);
                }
                if std::env::var_os("ORT_LIB_PATH").is_none()
                    && let Some(base) = std::env::var_os("LOCALAPPDATA")
                    && let Some(dir) = ort_lib_dir_with_base(std::path::Path::new(&base))
                {
                    cmd.env("ORT_LIB_PATH", dir);
                }
                match cmd.status() {
                    Ok(status) => status.code().unwrap_or(1),
                    Err(e) => {
                        eprintln!(":: spawn failed: {name}: {e}");
                        1
                    }
                }
            }
        }
    }
}

fn fuzz_smoke() -> i32 {
    for target in FUZZ_TARGETS {
        if run_fuzz(target, DEFAULT_FUZZ_SECONDS) != 0 {
            return 1;
        }
    }
    0
}

fn perf_all_args() -> Option<[&'static [&'static str]; 3]> {
    Some([perf_args("ipc")?, perf_args("redb")?, perf_args("journal")?])
}

fn run_all(cases: &[&'static [&'static str]]) -> i32 {
    for case in cases {
        if run_checked(case) != 0 {
            return 1;
        }
    }
    0
}

fn perf_args(case: &str) -> Option<&'static [&'static str]> {
    match case {
        "ipc" => Some(&[
            "cargo",
            "run",
            "--release",
            "-p",
            "ps-bench",
            "--",
            "ipc",
            "--warmup",
            "20",
            "--rounds",
            "200",
        ]),
        "redb" => Some(&[
            "cargo",
            "run",
            "--release",
            "-p",
            "ps-bench",
            "--",
            "state",
            "--backend",
            "redb",
            "--records",
            "5000",
        ]),
        "journal" => Some(&[
            "cargo",
            "run",
            "--release",
            "-p",
            "ps-bench",
            "--",
            "state",
            "--backend",
            "journal",
            "--records",
            "5000",
        ]),
        _ => None,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!(
            "usage: cargo xtask <check|fmt|clippy|test-unit|test-integration|verify|e2e|test-scenario|release|perf|perf-smoke|fuzz|fuzz-smoke|coverage|coverage-audit|clean-tmp>"
        );
        exit(2);
    }
    let code = match args[0].as_str() {
        "check" => run_checked(&["cargo", "check", "--workspace"]),
        "fmt" => run_checked(&["cargo", "fmt", "--all", "--", "--check"]),
        "audit" | "clippy" => run_checked(&[
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--exclude",
            "ps-vectors-bench",
            "--",
            "-D",
            "warnings",
        ]),
        "test-unit" => test_args("unit").map_or(2, run_checked),
        "test-integration" => test_args("integration").map_or(2, run_checked),
        "nextest" => run_checked(&[
            "cargo",
            "nextest",
            "run",
            "--workspace",
            "--exclude",
            "ps-uat",
            "--profile",
            "default",
        ]),
        "verify" => {
            let mut c = run_checked(&["cargo", "fmt", "--all", "--", "--check"]);
            if c == 0 {
                c = run_checked(&[
                    "cargo",
                    "clippy",
                    "--workspace",
                    "--all-targets",
                    "--all-features",
                    "--exclude",
                    "ps-vectors-bench",
                    "--",
                    "-D",
                    "warnings",
                ]);
            }
            if c == 0 {
                c = run_checked(&[
                    "cargo",
                    "nextest",
                    "run",
                    "--workspace",
                    "--exclude",
                    "ps-uat",
                    "--profile",
                    "default",
                ]);
            }
            c
        }
        "release" => run_checked(&[
            "cargo",
            "build",
            "--release",
            "-p",
            "ps-indexd",
            "-p",
            "ps-queryd",
        ]),
        "e2e" | "test-scenario" => {
            let mut c = run_checked(&[
                "cargo",
                "build",
                "--release",
                "-p",
                "ps-indexd",
                "-p",
                "ps-queryd",
            ]);
            if c == 0 {
                c = run_checked(&["cargo", "test", "-p", "ps-uat", "--", "--test-threads=1"]);
            }
            c
        }
        "perf" => {
            let case = args.get(1).map(String::as_str).unwrap_or("");
            perf_args(case).map_or(2, run_checked)
        }
        "fuzz" => {
            let target = args.get(1).map(String::as_str).unwrap_or("");
            let seconds = match args.get(2) {
                None => Some(DEFAULT_FUZZ_SECONDS),
                Some(raw) => raw
                    .parse::<u64>()
                    .ok()
                    .map(|seconds| seconds.clamp(1, MAX_FUZZ_SECONDS)),
            };
            seconds.map_or(2, |seconds| run_fuzz(target, seconds))
        }
        "fuzz-smoke" => fuzz_smoke(),
        "perf-smoke" => match perf_all_args() {
            Some(cases) if prepare_tmp("bench") == 0 => run_all(&cases),
            Some(_) => 1,
            None => 2,
        },
        "coverage" => {
            if prepare_tmp("coverage") != 0 {
                1
            } else if let Some(args) = coverage_args() {
                let code = run_checked_vec(&args);
                if code != 0 {
                    code
                } else {
                    coverage_audit_from(
                        Path::new(COVERAGE_LCOV),
                        Path::new(COVERAGE_REPORT),
                        &AuditOptions::report_only(),
                    )
                }
            } else {
                eprintln!(":: coverage-policy.txt is invalid; run `cargo test -p xtask`");
                2
            }
        }
        "coverage-audit" => coverage_audit_args(&args[1..]).map_or(2, |options| {
            if prepare_tmp("coverage") != 0 {
                1
            } else {
                let source = Path::new(&options.source);
                coverage_audit_from(source, Path::new(COVERAGE_REPORT), &options)
            }
        }),
        "clean-tmp" => clean_tmp(),
        other => {
            eprintln!("unknown xtask task: {other}");
            2
        }
    };
    exit(code);
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::ort_lib_dir_with_base;
    use super::{
        AuditOptions, COVERAGE_LCOV, COVERAGE_POLICY, DEFAULT_FUZZ_SECONDS, FUZZ_TARGETS,
        MAX_FILTER_BYTES, MAX_FUZZ_SECONDS, coverage, coverage_args, coverage_audit_args,
        fuzz_args, perf_all_args, perf_args, test_args,
    };

    #[cfg(windows)]
    #[test]
    fn ort_lib_dir_picks_hash_dir_with_onnxruntime_lib() {
        let base = std::env::temp_dir().join("ps-xtask-ort-test");
        let lib_dir = base.join(r"ort.pyke.io\dfbin\x86_64-pc-windows-msvc\abc123");
        std::fs::create_dir_all(&lib_dir).expect("create lib dir");
        let empty_dir = base.join(r"ort.pyke.io\dfbin\x86_64-pc-windows-msvc\empty");
        std::fs::create_dir_all(&empty_dir).expect("create empty dir");
        std::fs::write(lib_dir.join("onnxruntime.lib"), b"stub").expect("write stub lib");
        let found = ort_lib_dir_with_base(&base).expect("lib dir discovered");
        assert!(found.ends_with("abc123"));
        std::fs::remove_dir_all(&base).expect("cleanup");
    }

    #[cfg(windows)]
    #[test]
    fn ort_lib_dir_missing_cache_returns_none() {
        let base = std::env::temp_dir().join("ps-xtask-ort-missing");
        std::fs::remove_dir_all(&base).ok();
        assert!(ort_lib_dir_with_base(&base).is_none());
    }

    #[test]
    fn test_scopes_exclude_release_e2e_from_fast_lane() {
        for scope in ["unit", "integration", "all"] {
            let args = test_args(scope).unwrap_or_else(|| panic!("missing scope {scope}"));
            assert!(args.contains(&"cargo"));
            let excluded = "ps-uat";
            assert!(args.contains(&excluded));
            assert_eq!(args.iter().filter(|arg| **arg == excluded).count(), 1);
            assert!(
                args.ends_with(["--", "--test-threads=1"].as_slice()),
                "test scopes must keep process-spawning tests deterministic: {args:?}"
            );
        }
        assert!(test_args("unknown").is_none());
    }

    #[test]
    fn coverage_command_uses_production_scope_and_single_thread_tests() {
        let args = coverage_args().expect("coverage-policy.txt must parse");
        let excluded = "ps-uat".to_string();
        assert!(args.contains(&excluded));
        assert_eq!(args.iter().filter(|arg| **arg == excluded).count(), 1);
        assert!(
            args.contains(&"--tests".to_string()),
            "bench binaries must not inflate the denominator: {args:?}"
        );
        assert!(!args.iter().any(|arg| arg == "--all-targets"));
        for name in ["ps-bench", "ps-ocr-bench", "ps-vectors-bench", "xtask"] {
            assert!(args.contains(&name.to_string()), "{name} must be excluded");
            assert_eq!(args.iter().filter(|arg| **arg == name).count(), 1);
        }
        assert!(args.contains(&"--fail-under-lines".to_string()));
        let floor_index = args
            .iter()
            .position(|arg| arg == "--fail-under-lines")
            .expect("floor");
        assert_eq!(
            args[floor_index + 1],
            coverage::parse_policy(COVERAGE_POLICY)
                .expect("policy")
                .min_lines
                .to_string(),
            "the floor must come from the policy file"
        );
        assert!(args.contains(&COVERAGE_LCOV.to_string()));
        assert!(
            args.ends_with(["--".to_string(), "--test-threads=1".to_string()].as_slice()),
            "coverage tests must avoid parallel subprocess races: {args:?}"
        );
    }

    #[test]
    fn coverage_policy_names_every_non_production_target() {
        let policy = coverage::parse_policy(COVERAGE_POLICY).expect("policy must parse");
        assert!(
            policy.exceptions.is_empty(),
            "5.4 exceptions need a real path"
        );
        let text = std::fs::read_to_string("xtask/coverage-policy.txt")
            .or_else(|_| std::fs::read_to_string("coverage-policy.txt"))
            .expect("policy file is tracked");
        assert_eq!(
            text.replace('\r', "")
                .lines()
                .filter(|line| line.starts_with("exclude-crate "))
                .count(),
            policy.excluded_crates.len()
        );
    }

    #[test]
    fn coverage_audit_options_are_bounded() {
        let options = coverage_audit_args(&[]).expect("defaults");
        assert_eq!(options.source, COVERAGE_LCOV);
        assert!(
            options.strict,
            "coverage-audit is the strict AGENTS 5.1 gate by default"
        );
        assert_eq!(options.uncovered, None);
        assert_eq!(options.classify, None);
        let options = coverage_audit_args(&["--from".to_string(), "x.info".to_string()])
            .expect("explicit trace");
        assert_eq!(options.source, "x.info");
        assert!(options.strict);
        assert_eq!(options.uncovered, None);
        assert_eq!(options.classify, None);
        let options = coverage_audit_args(&["--ratchet-only".to_string()]).expect("flag");
        assert!(!options.strict);
        assert_eq!(options.uncovered, None);
        assert_eq!(options.classify, None);
        let options = coverage_audit_args(&["--uncovered".to_string(), "ps-log".to_string()])
            .expect("gap dump");
        assert_eq!(options.uncovered.as_deref(), Some("ps-log"));
        assert_eq!(options.classify, None);
        assert!(!options.strict, "a gap dump is inspection, not the gate");
        assert_eq!(options.source, COVERAGE_LCOV);
        let options = coverage_audit_args(&[
            "--from".to_string(),
            "biz.info".to_string(),
            "--classify".to_string(),
            "ps-business".to_string(),
        ])
        .expect("classification dump");
        assert_eq!(options.source, "biz.info");
        assert_eq!(options.classify.as_deref(), Some("ps-business"));
        assert_eq!(options.uncovered, None);
        assert!(
            !options.strict,
            "a classification dump is inspection, not the gate"
        );
        assert!(
            coverage_audit_args(&["--from".to_string()]).is_none(),
            "missing value"
        );
        assert!(
            coverage_audit_args(&["--uncovered".to_string()]).is_none(),
            "missing filter"
        );
        assert!(
            coverage_audit_args(&["--uncovered".to_string(), String::new()]).is_none(),
            "empty filter"
        );
        assert!(
            coverage_audit_args(&["--classify".to_string()]).is_none(),
            "missing classify filter"
        );
        assert!(
            coverage_audit_args(&["--classify".to_string(), String::new()]).is_none(),
            "empty classify filter"
        );
        assert!(
            coverage_audit_args(&["--classify".to_string(), "x".repeat(MAX_FILTER_BYTES + 1)])
                .is_none(),
            "oversize classify filter"
        );
        assert!(
            coverage_audit_args(&["--uncovered".to_string(), "x".repeat(MAX_FILTER_BYTES + 1)])
                .is_none(),
            "oversize filter"
        );
        assert!(
            coverage_audit_args(&["--nope".to_string()]).is_none(),
            "unknown flag"
        );
    }

    #[test]
    fn report_only_options_never_enforce_the_gate() {
        let options = AuditOptions::report_only();
        assert_eq!(options.source, COVERAGE_LCOV);
        assert!(
            !options.strict,
            "the measuring run must not fail on AGENTS 5.1"
        );
        assert_eq!(options.uncovered, None);
        assert_eq!(options.classify, None);
    }

    #[test]
    fn perf_cases_are_bounded() {
        let ipc = perf_args("ipc").expect("ipc case");
        assert!(ipc.contains(&"200"));
        for backend in ["redb", "journal"] {
            let args = perf_args(backend).unwrap_or_else(|| panic!("missing {backend}"));
            assert!(args.contains(&"5000"));
        }
        assert!(perf_args("unknown").is_none());

        let all = perf_all_args().expect("perf smoke cases");
        assert_eq!(all.len(), 3);
        assert!(all.iter().all(|case| case.contains(&"ps-bench")));
    }

    #[test]
    fn fuzz_commands_cover_required_boundaries() {
        assert_eq!(DEFAULT_FUZZ_SECONDS, 20);
        assert_eq!(MAX_FUZZ_SECONDS, 3_600);

        for target in FUZZ_TARGETS {
            let command = fuzz_args(target, 99_999).unwrap_or_else(|| panic!("missing {target}"));
            let command = command.join(" ");
            assert!(command.contains("_tmp/fuzz/corpus/"));
            assert!(command.contains("_tmp/fuzz/artifacts/"));
            assert!(command.contains("-max_total_time=3600"));
            assert!(command.contains("-timeout=5"));
            assert!(command.contains("-max_len=65536"));
        }
        assert!(fuzz_args("unknown", 1).is_none());
        assert!(
            fuzz_args("ipc-frame", 0)
                .expect("bounded fuzz args")
                .contains(&String::from("-max_total_time=1"))
        );
    }
}
