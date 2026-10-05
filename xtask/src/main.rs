//! Project automation (AGENTS §46): PowerShell keeps only bootstrap; every
//! orchestration step is plain Rust. Windows process-tree control rides
//! `process-wrap`'s JobObject wherever daemons are spawned.

use std::fs;
use std::path::Path;
use std::process::{Command, exit};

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
            "--exclude",
            "ps-gui",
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
            "--exclude",
            "ps-gui",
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
            "--exclude",
            "ps-gui",
            "--",
            "--test-threads=1",
        ]),
        _ => None,
    }
}

fn coverage_args() -> [&'static str; 14] {
    [
        "cargo",
        "llvm-cov",
        "--workspace",
        "--all-features",
        "--all-targets",
        "--exclude",
        "ps-uat",
        "--fail-under-lines",
        "72",
        "--lcov",
        "--output-path",
        "_tmp/coverage/lcov.info",
        "--",
        "--test-threads=1",
    ]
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
            "usage: cargo xtask <check|fmt|clippy|test-unit|test-integration|verify|e2e|test-scenario|release|perf|perf-smoke|fuzz|fuzz-smoke|coverage|clean-tmp>"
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
            "--exclude",
            "ps-gui",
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
                    "--exclude",
                    "ps-gui",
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
            } else {
                run_checked(&coverage_args())
            }
        }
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
        DEFAULT_FUZZ_SECONDS, FUZZ_TARGETS, MAX_FUZZ_SECONDS, coverage_args, fuzz_args,
        perf_all_args, perf_args, test_args,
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
            for excluded in ["ps-uat", "ps-gui"] {
                assert!(args.contains(&excluded));
                assert_eq!(args.iter().filter(|arg| **arg == excluded).count(), 1);
            }
            assert!(
                args.ends_with(["--", "--test-threads=1"].as_slice()),
                "test scopes must keep process-spawning tests deterministic: {args:?}"
            );
        }
        assert!(test_args("unknown").is_none());
    }

    #[test]
    fn coverage_command_includes_gui_and_uses_single_thread_tests() {
        let args = coverage_args();
        let excluded = "ps-uat";
        assert!(args.contains(&excluded));
        assert_eq!(args.iter().filter(|arg| **arg == excluded).count(), 1);
        assert!(!args.contains(&"ps-gui"));
        assert!(args.contains(&"72"));
        assert!(args.contains(&"--fail-under-lines"));
        assert!(args.contains(&"_tmp/coverage/lcov.info"));
        assert!(
            args.ends_with(["--", "--test-threads=1"].as_slice()),
            "coverage tests must avoid parallel subprocess races: {args:?}"
        );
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
