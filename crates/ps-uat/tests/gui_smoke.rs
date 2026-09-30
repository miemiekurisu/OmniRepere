//! Gated Windows GUI smoke via the in-process winapi harness (doc §47/§48):
//! spawns the real daemon pair, ingests a small corpus shaped for the
//! harness queries (`m4h` row-rich, `drive`, `1-1` exact-duplicate group),
//! launches `ps-gui` with `PS_GUI_WINAPI_SMOKE=1`, and fails if the
//! scoreboard is not a PASS.
//!
//! The body only runs on a Windows desktop session with the env switch set;
//! everywhere else it passes trivially, so `cargo test --workspace` stays
//! green on headless/CI machines. The GUI window is always-on-top by design;
//! run it when a live desktop session is available:
//!
//! ```text
//! cargo build --release -p ps-indexd -p ps-queryd -p ps-gui
//! $env:PS_GUI_WINAPI_SMOKE = "1"
//! cargo test -p ps-uat --test gui_smoke -- --nocapture
//! ```

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ps_ipc::Request;
use ps_uat::{Daemons, request, spawn_pair, wait_docs};

const ENV_RUN: &str = "PS_GUI_WINAPI_SMOKE";
const ENV_QUERY: &str = "PS_GUI_WINAPI_SMOKE_QUERY";
const ENV_QUERY2: &str = "PS_GUI_WINAPI_SMOKE_QUERY2";
const ENV_QUERY3: &str = "PS_GUI_WINAPI_SMOKE_QUERY3";
const ENV_IDLE_S: &str = "PS_GUI_WINAPI_SMOKE_IDLE_S";
const ENV_GUI_BIN: &str = "PS_GUI_BIN";

/// Query that must produce a scrollable (> 12 rows) result set; the harness
/// drives the pointer scenarios on the LAST query (see winapi.rs: it passes
/// `queries.last()` as the row-rich set), so the q2 fixture owns the bulk.
const ROW_RICH_QUERY: &str = "drive";
/// Query whose top row must carry an exact-duplicate group (scenarios R/V).
const DUP_QUERY: &str = "1-1";
/// Number of `Drive*` fixtures; >= 12 keeps scenario SC/Q off the 3-row floor.
const ROW_RICH_FILES: usize = 16;
/// Number of `1-1*` fixtures; 3 share identical bytes for the ContentIdentity
/// group, the rest are distinct so the dup query is also row-rich.
const DUP_FILES: usize = 15;
/// Budgets (bounded; AGENTS §36): corpus convergence, harness verdict wait.
const CONVERGE_BUDGET: Duration = Duration::from_secs(120);
const SMOKE_BUDGET: Duration = Duration::from_secs(600);

/// Resolves the release `ps-gui.exe` like `ps-uat::bin_dir`: explicit env
/// wins, then the configured target dir candidates, then the default.
fn gui_exe() -> PathBuf {
    if let Some(dir) = std::env::var_os(ENV_GUI_BIN) {
        return PathBuf::from(dir);
    }
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(dir).join("release"));
    }
    candidates.push(repo.join("target/release"));
    candidates.push(repo.join("_tmp/target/release"));
    candidates
        .into_iter()
        .map(|dir| dir.join("ps-gui.exe"))
        .find(|path| path.exists())
        .unwrap_or_else(|| repo.join("target/release/ps-gui.exe"))
}

/// Kills the GUI child if the test panics or times out (never leaves a
/// floating launcher behind).
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn materialize_corpus(root: &Path) {
    for i in 1..=ROW_RICH_FILES {
        std::fs::write(
            root.join(format!("Drive.Angry.{i:03}.txt")),
            format!("drive night chase report number {i}"),
        )
        .expect("write row-rich fixture");
    }
    for i in 1..=12 {
        std::fs::write(
            root.join(format!("M4H{i:04}.txt")),
            format!("m4h progress report number {i}"),
        )
        .expect("write m4h fixture");
    }
    // Exact-duplicate group (ContentIdentity): the first three "1-1" files
    // share identical bytes so the top row of the dup query reports
    // duplicates >= 1; the rest stay distinct to keep the set row-rich.
    let payload = b"duplicate payload 1-1 shared bytes";
    for i in 1..=DUP_FILES {
        let content = if i <= 3 {
            payload.to_vec()
        } else {
            format!("1-1 distinct variant number {i}").into_bytes()
        };
        std::fs::write(root.join(format!("1-1-{i:03}.txt")), content).expect("write dup fixture");
    }
}

fn search_hits(endpoint: &str, query: &str, top_k: usize) -> Vec<ps_ipc::SearchHit> {
    let response = request(endpoint, Duration::from_secs(10), || Request::Search {
        query: query.to_owned(),
        top_k,
    })
    .expect("search responds");
    let ps_ipc::Response::SearchFound { hits, .. } = response else {
        panic!("search must return SearchFound, got {response:?}");
    };
    hits
}

#[test]
fn e2e_gui_winapi_smoke_scoreboard() {
    if std::env::var(ENV_RUN).unwrap_or_default() != "1" {
        eprintln!("{ENV_RUN}=1 not set; GUI winapi smoke skipped (passes trivially)");
        return;
    }
    let gui = gui_exe();
    assert!(
        gui.exists(),
        "ps-gui release binary missing at {} (build: cargo build --release -p ps-gui)",
        gui.display()
    );

    // Isolated data + corpus under _tmp (AGENTS §15): never touches the
    // user's live index or desktop daemons.
    let run = std::process::id();
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/e2e")
        .join(format!("gui-smoke-{run}"));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("create smoke base");
    let data_dir = base.join("data");
    std::fs::create_dir(&data_dir).expect("create data dir");
    let corpus = base.join("corpus");
    std::fs::create_dir(&corpus).expect("create corpus dir");
    materialize_corpus(&corpus);

    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");
    let endpoint = daemons.query_endpoint.clone();

    let response = request(&endpoint, Duration::from_secs(10), || Request::AddRoot {
        root: corpus.to_string_lossy().into_owned(),
        label: "gui-smoke".to_owned(),
    })
    .expect("AddRoot reaches queryd");
    assert!(
        matches!(response, ps_ipc::Response::Ack { .. }),
        "{response:?}"
    );

    let total = u64::try_from(ROW_RICH_FILES + 12 + DUP_FILES).expect("fixture count fits u64");
    wait_docs(&endpoint, total, CONVERGE_BUDGET).expect("corpus converges");

    // The corpus must actually satisfy the harness: a scrollable row-rich
    // set and a top duplicate row. Loud failure here beats a skip-laden
    // scoreboard from a silent corpus mismatch.
    let row_rich = search_hits(&endpoint, ROW_RICH_QUERY, 32);
    assert!(
        row_rich.len() >= 12,
        "row-rich query {ROW_RICH_QUERY} returned {} hits (want >= 12)",
        row_rich.len()
    );
    // The duplicate plane publishes on a ~10 s cadence and the query mirror
    // refreshes every ~2 s, so the first search can legally predate the
    // group. Poll bounded until the group appears (or the budget dies).
    let dup_deadline = Instant::now() + Duration::from_secs(45);
    let mut dup_seen = false;
    while Instant::now() < dup_deadline {
        let dup = search_hits(&endpoint, DUP_QUERY, 10);
        if dup.iter().any(|hit| hit.duplicates >= 1) {
            dup_seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
    assert!(
        dup_seen,
        "dup query {DUP_QUERY} never produced a grouped row (dup plane publish stalled)"
    );

    // Launch the real GUI with the harness env; the harness posts into its
    // own message queue and exits the process with its verdict.
    let child = Command::new(&gui)
        .arg(data_dir.join("uat.toml"))
        .env(ENV_RUN, "1")
        .env(ENV_QUERY, ROW_RICH_QUERY)
        .env(ENV_QUERY2, "drive")
        .env(ENV_QUERY3, DUP_QUERY)
        .env(ENV_IDLE_S, "2")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ps-gui");
    let mut guard = ChildGuard(child);
    let out = Arc::new(Mutex::new(String::new()));
    let err = Arc::new(Mutex::new(String::new()));
    {
        let mut stdout = guard.0.stdout.take().expect("stdout pipe");
        let buf = Arc::clone(&out);
        std::thread::spawn(move || {
            use std::io::Read;
            let mut chunk = [0u8; 8192];
            while let Ok(n) = stdout.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.lock()
                    .expect("stdout lock")
                    .push_str(&String::from_utf8_lossy(&chunk[..n]));
            }
        });
    }
    {
        let mut stderr = guard.0.stderr.take().expect("stderr pipe");
        let buf = Arc::clone(&err);
        std::thread::spawn(move || {
            use std::io::Read;
            let mut chunk = [0u8; 8192];
            while let Ok(n) = stderr.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.lock()
                    .expect("stderr lock")
                    .push_str(&String::from_utf8_lossy(&chunk[..n]));
            }
        });
    }

    let deadline = Instant::now() + SMOKE_BUDGET;
    let status = loop {
        if let Some(status) = guard.0.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = guard.0.kill();
            let _ = guard.0.wait();
            panic!("ps-gui smoke exceeded {SMOKE_BUDGET:?}; stdout below");
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    std::thread::sleep(Duration::from_millis(300)); // drain pipes
    drop(guard);

    let stdout = out.lock().expect("stdout").clone();
    let stderr = err.lock().expect("stderr").clone();
    println!("===== ps-gui winapi smoke stdout =====\n{stdout}");
    if !stderr.is_empty() {
        eprintln!("===== ps-gui winapi smoke stderr =====\n{stderr}");
    }
    assert!(status.success(), "smoke exit status: {status}");
    assert!(
        stdout.contains("PASS"),
        "scoreboard did not PASS:\n{stdout}"
    );
}
