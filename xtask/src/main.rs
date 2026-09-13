//! Project automation (AGENTS §46): PowerShell keeps only bootstrap; every
//! orchestration step is plain Rust. Windows process-tree control rides
//! `process-wrap`'s JobObject wherever daemons are spawned.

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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: cargo xtask <check|fmt|clippy|nextest|verify|e2e>");
        exit(2);
    }
    let code = match args[0].as_str() {
        "check" => run_checked(&["cargo", "check", "--workspace"]),
        "fmt" => run_checked(&["cargo", "fmt", "--all", "--", "--check"]),
        "clippy" => run_checked(&[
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
        "nextest" => run_checked(&["cargo", "nextest", "run", "--profile", "default"]),
        // One-stop gate (AGENTS §45 提交前层次): fmt + clippy + tests.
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
                c = run_checked(&["cargo", "nextest", "run", "--profile", "default"]);
            }
            c
        }
        // Real-process E2E: JobObject-guarded daemon pair + IPC scenarios.
        // Implemented as a ps-uat integration test so nextest owns the
        // lifecycle (its leaked-stdout detector + tree terminate).
        "e2e" => run_checked(&[
            "cargo",
            "nextest",
            "run",
            "--package",
            "ps-uat",
            "--profile",
            "default",
        ]),
        other => {
            eprintln!("unknown xtask task: {other}");
            2
        }
    };
    exit(code);
}
