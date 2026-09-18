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
        ]),
        "integration" => Some(&[
            "cargo",
            "test",
            "--workspace",
            "--exclude",
            "ps-uat",
            "--tests",
        ]),
        "all" => Some(&["cargo", "test", "--workspace", "--exclude", "ps-uat"]),
        _ => None,
    }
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
            "usage: cargo xtask <check|fmt|clippy|test-unit|test-integration|verify|e2e|test-scenario|release|perf|perf-smoke|coverage|clean-tmp>"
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
        "perf-smoke" => match perf_all_args() {
            Some(cases) if prepare_tmp("bench") == 0 => run_all(&cases),
            Some(_) => 1,
            None => 2,
        },
        "coverage" => {
            if prepare_tmp("coverage") != 0 {
                1
            } else {
                run_checked(&[
                    "cargo",
                    "llvm-cov",
                    "--workspace",
                    "--all-features",
                    "--all-targets",
                    "--exclude",
                    "ps-uat",
                    "--exclude",
                    "ps-gui",
                    "--fail-under-lines",
                    "75",
                    "--lcov",
                    "--output-path",
                    "_tmp/coverage/lcov.info",
                ])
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
    use super::{perf_all_args, perf_args, test_args};

    #[test]
    fn test_scopes_exclude_release_e2e_from_fast_lane() {
        for scope in ["unit", "integration", "all"] {
            let args = test_args(scope).unwrap_or_else(|| panic!("missing scope {scope}"));
            assert!(args.contains(&"cargo"));
            assert!(args.contains(&"ps-uat"));
            assert_eq!(args.iter().filter(|arg| **arg == "ps-uat").count(), 1);
        }
        assert!(test_args("unknown").is_none());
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
}
