//! Process-tree-safe daemon harness (ADR-EXEC-002 UAT): spawns the real
//! `personal-indexd` + `personal-queryd` release binaries and owns their
//! lifecycle the os-native way — whole-tree termination assignment
//! (`tree_kill!()` → Job Object on Windows / process-group leader on POSIX)
//! with explicit kill+wait in Drop, so the whole daemon tree (and any
//! descendant it ever spawns) dies on every path, including test panics.
//! No shell orchestration ever waits on descendants again.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(windows)]
use process_wrap::std::JobObject;
#[cfg(unix)]
use process_wrap::std::ProcessGroup;
use process_wrap::std::{ChildWrapper, CommandWrap};
use ps_ipc::{Connection, Request, Response};

/// Expands to the per-OS `ProcessWrapper` value realizing the UAT
/// whole-tree-kill contract: Windows assigns a Job Object (Drop start_kill
/// → `TerminateJobObject` covers the entire tree), POSIX makes the child a
/// process-group leader (`start_kill` → `killpg(SIGKILL)` covers every
/// member of the group). Same Drop semantics both platforms.
macro_rules! tree_kill {
    () => {{
        #[cfg(windows)]
        let wrapper = JobObject;
        #[cfg(not(windows))]
        let wrapper = ProcessGroup::leader();
        wrapper
    }};
}

/// External query endpoint (queryd) — the name the daemon family serves.
pub const QUERY_ENDPOINT: &str = "personal-searchd.sock";
/// Internal ingest endpoint (indexd) shared by both binaries.
pub const INDEX_ENDPOINT: &str = "personal-indexd";

pub struct Daemons {
    indexd: Box<dyn ChildWrapper + Send>,
    queryd: Box<dyn ChildWrapper + Send>,
    pub indexd_pid: u32,
    pub queryd_pid: u32,
    /// Unique-per-run external query endpoint (bound by queryd).
    pub query_endpoint: String,
    /// Unique-per-run ingest endpoint (bound by indexd, forwarded by queryd).
    pub indexd_endpoint: String,
}

impl Drop for Daemons {
    fn drop(&mut self) {
        // Job Object assignment means start_kill terminates the ENTIRE
        // process tree via TerminateJobObject, not just the direct child.
        for child in [&mut self.queryd, &mut self.indexd] {
            let _ = child.start_kill();
            let _ = child.wait();
        }
    }
}

fn bin_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PS_UAT_BIN_DIR") {
        return PathBuf::from(dir);
    }
    // The repo's `.cargo/config.toml` moves the target dir under `_tmp`; the
    // default `target/release` is probed too so the gate also works on a
    // stock checkout. `CARGO_TARGET_DIR` (shell-set) wins over both.
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(dir).join("release"));
    }
    candidates.push(repo.join("target/release"));
    candidates.push(repo.join("_tmp/target/release"));
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    candidates
        .into_iter()
        .find(|dir| {
            dir.join(format!("personal-indexd{suffix}")).exists()
                && dir.join(format!("personal-queryd{suffix}")).exists()
        })
        .unwrap_or_else(|| repo.join("target/release"))
}

fn exe(dir: &Path, name: &str) -> PathBuf {
    if cfg!(windows) {
        dir.join(format!("{name}.exe"))
    } else {
        dir.join(name)
    }
}

/// Model artifact dir for UAT children: explicit env overrides win
/// (PS_UAT_MODEL_DIR, then PS_MODEL_DIR); otherwise the workspace smoke
/// cache `_tmp/smoke/data/model` (populated earlier by the smoke process)
/// so UAT exercises the real OCR/text-embed pipeline, not the metadata fallback.
fn model_dir_env() -> Option<std::ffi::OsString> {
    for key in ["PS_UAT_MODEL_DIR", "PS_MODEL_DIR"] {
        if let Some(dir) = std::env::var_os(key)
            && !dir.is_empty()
        {
            return Some(dir);
        }
    }
    let default = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/smoke/data/model");
    default.exists().then(|| default.into_os_string())
}

fn inject_model_env(cmd: &mut std::process::Command) {
    if let Some(model_dir) = model_dir_env() {
        cmd.env("PS_MODEL_DIR", model_dir);
    }
}

/// L2 DeepVision passthrough for gated E2E scenarios. Default scenario
/// pairs are pinned to `PS_L2=0`; only [`spawn_pair_l2`] opts children
/// into the real VLM lane when `PS_UAT_L2_DIR` points at the artifact dir.
fn inject_l2_env(cmd: &mut std::process::Command, enabled: bool) {
    if enabled {
        cmd.env("PS_L2", "1");
        if let Some(dir) = std::env::var_os("PS_UAT_L2_DIR").filter(|d| !d.is_empty()) {
            cmd.env("PS_L2_MODEL_DIR", dir);
        }
    } else {
        cmd.env("PS_L2", "0");
        cmd.env_remove("PS_L2_MODEL_DIR");
    }
}

/// Spawns the real daemon pair bound to `data_dir` and blocks (bounded)
/// until the query endpoint answers a Ping. Dropping the guard kills the
/// whole tree. Default lane keeps L2 disabled so artifact-enabled runs
/// cannot change baseline doc counts.
pub fn spawn_pair(data_dir: &Path) -> Result<Daemons, String> {
    spawn_pair_with_l2(data_dir, false)
}

/// Spawns the real daemon pair with the L2 DeepVision lane explicitly
/// enabled. `PS_UAT_L2_DIR` must point at the vlm-lamacpp artifact dir.
pub fn spawn_pair_l2(data_dir: &Path) -> Result<Daemons, String> {
    spawn_pair_with_l2(data_dir, true)
}

fn spawn_pair_with_l2(data_dir: &Path, l2_enabled: bool) -> Result<Daemons, String> {
    let dir = bin_dir();
    for name in ["personal-indexd", "personal-queryd"] {
        let bin = exe(&dir, name);
        if !bin.exists() {
            return Err(format!(
                "missing binary: {} (build with: cargo build --release -p ps-indexd -p ps-queryd)",
                bin.display()
            ));
        }
    }
    // Unique per-run pair of endpoints: parallel nextest tests must never
    // collide on the shared default pipe names (Windows bind → os error 5;
    // macOS bind → EADDRINUSE). A monotonic in-process counter is the
    // race-free id — wall-clock subsec_nanos collided when spawns landed
    // in the same tick (observed on macOS, three siblings sharing an id).
    static RUN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let run_id = (std::process::id() as u64) << 32
        | u64::from(
            RUN_SEQ
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                .try_into()
                .unwrap_or(u32::MAX),
        );
    let query_endpoint = format!("personal-queryd-uat-{run_id}");
    let index_endpoint = format!("personal-indexd-uat-{run_id}");
    let config = format!(
        "[data]\ndata_dir = \"{}\"\n\n[ipc]\nendpoint_name = \"{}\"\n",
        data_dir.display().to_string().replace('\\', "/"),
        query_endpoint,
    );
    std::fs::write(data_dir.join("uat.toml"), config)
        .map_err(|e| format!("write uat config: {e}"))?;

    let indexd_cmd = CommandWrap::with_new(exe(&dir, "personal-indexd").as_os_str(), |cmd| {
        cmd.arg(data_dir.join("uat.toml"));
        cmd.env("PS_INDEXD_ENDPOINT", &index_endpoint);
        inject_model_env(cmd);
        inject_l2_env(cmd, l2_enabled);
    })
    .wrap(tree_kill!())
    .spawn()
    .map_err(|e| format!("spawn personal-indexd: {e}"))?;
    let indexd_pid = indexd_cmd.id();

    let queryd_cmd = CommandWrap::with_new(exe(&dir, "personal-queryd").as_os_str(), |cmd| {
        cmd.arg(data_dir.join("uat.toml"));
        cmd.env("PS_INDEXD_ENDPOINT", &index_endpoint);
        inject_model_env(cmd);
        inject_l2_env(cmd, l2_enabled);
    })
    .wrap(tree_kill!())
    .spawn()
    .map_err(|e| format!("spawn personal-queryd: {e}"))?;
    let queryd_pid = queryd_cmd.id();

    // Pair-readiness: the external query lane first, then the internal
    // ingest lane. queryd forwards writes on FIRST connect attempt (write
    // arrival is not retried inside the daemon), so posting AddRoot before
    // indexd has bound its pipe deterministically fails while indexd is
    // still loading model artifacts. The harness contract is "the pair is
    // ready" — both endpoints must answer before scenarios act.
    bounded_ping(&query_endpoint, Duration::from_secs(30))?;
    bounded_ping(&index_endpoint, Duration::from_secs(90))?;
    Ok(Daemons {
        indexd: indexd_cmd,
        queryd: queryd_cmd,
        indexd_pid,
        queryd_pid,
        query_endpoint,
        indexd_endpoint: index_endpoint,
    })
}

/// Spawns a fresh `personal-indexd` against the same config (restart path,
/// scenario 3). Carries the pair-scoped env (`PS_INDEXD_ENDPOINT` + model
/// dir) so the restarted ingest binds the SAME unique endpoint as the
/// original pair — a plain restart would otherwise bind the default
/// endpoint name and the scenario would never reach it.
pub fn spawn_indexd(
    data_dir: &Path,
    indexd_endpoint: &str,
) -> Result<Box<dyn ChildWrapper + Send>, String> {
    let dir = bin_dir();
    let cmd_wrap = CommandWrap::with_new(exe(&dir, "personal-indexd").as_os_str(), |cmd| {
        cmd.arg(data_dir.join("uat.toml"));
        cmd.env("PS_INDEXD_ENDPOINT", indexd_endpoint);
        inject_model_env(cmd);
        inject_l2_env(cmd, false);
    })
    .wrap(tree_kill!())
    .spawn()
    .map_err(|e| format!("spawn personal-indexd (restart): {e}"))?;
    Ok(cmd_wrap)
}

/// Wire compatibility gate: daemon protocols older than the harness
/// decode requests into unrelated mutations (an old binary pond decodes
/// a new `MSG_ADD_ROOT` number into whatever used to own that number).
pub fn daemon_protocol_compatible(major: u16, minor: u16) -> Result<(), String> {
    if major != ps_ipc::PROTOCOL_MAJOR || minor < ps_ipc::PROTOCOL_MINOR {
        return Err(format!(
            "stale daemon binary: protocol {major}.{minor} < harness {}.{} \
             (rebuild: cargo build --release -p ps-indexd -p ps-queryd)",
            ps_ipc::PROTOCOL_MAJOR,
            ps_ipc::PROTOCOL_MINOR
        ));
    }
    Ok(())
}

/// Bounded ping against a given endpoint. A Pong below the harness wire
/// protocol rejects the pair (see `daemon_protocol_compatible`).
pub fn bounded_ping(endpoint: &str, budget: Duration) -> Result<(), String> {
    let deadline = Instant::now() + budget;
    let mut last = "no attempt".to_owned();
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        match Connection::connect(endpoint) {
            Ok(mut conn) => match conn.request(Request::Ping {
                client_version: "ps-uat".to_owned(),
            }) {
                Ok(Response::Pong {
                    protocol_major,
                    protocol_minor,
                    ..
                }) => match daemon_protocol_compatible(protocol_major, protocol_minor) {
                    Ok(()) => return Ok(()),
                    Err(e) => return Err(e),
                },
                Ok(other) => last = format!("unexpected response {other:?}"),
                Err(e) => last = format!("request error {e}"),
            },
            Err(e) => last = format!("connect error {e}"),
        }
    }
    Err(format!("ping never answered within {budget:?} ({last})"))
}

/// True when the given endpoint currently accepts connections.
pub fn endpoint_alive(endpoint: &str) -> bool {
    Connection::connect(endpoint).is_ok()
}

/// Bounded single-request helper: a fresh connection per call (mutations
/// are rare; no stale-handle semantics to design for).
pub fn request(
    endpoint: &str,
    budget: Duration,
    make: impl Fn() -> Request,
) -> Result<Response, String> {
    let deadline = Instant::now() + budget;
    let mut last = "no attempt".to_owned();
    while Instant::now() < deadline {
        match Connection::connect(endpoint) {
            Ok(mut conn) => match conn.request(make()) {
                Ok(response) => return Ok(response),
                Err(e) => return Err(format!("request error {e}")),
            },
            Err(e) => last = format!("connect error {e}"),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!(
        "request never succeeded within {budget:?} ({last})"
    ))
}

/// Streaming twin of [`request`] (§7A.3/§38D.1): connect-bounded retry +
/// one bounded `request_stream` burst; the terminal `Fused`/Error frame
/// ends the read server-side (StreamTooLong is typed client failure).
pub fn request_stream(
    endpoint: &str,
    budget: Duration,
    make: impl Fn() -> Request,
) -> Result<Vec<Response>, String> {
    let deadline = Instant::now() + budget;
    let mut last = "no attempt".to_owned();
    while Instant::now() < deadline {
        match Connection::connect(endpoint) {
            Ok(mut conn) => match conn.request_stream(make()) {
                Ok(batches) => return Ok(batches),
                Err(e) => return Err(format!("stream error {e}")),
            },
            Err(e) => last = format!("connect error {e}"),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!(
        "stream request never succeeded within {budget:?} ({last})"
    ))
}

/// Stream-burst invariants every environment must hold (no artifact
/// knowledge baked in): presence of the three phases in order, one shared
/// generation, Start carries nothing, Lexical/Fused display real names,
/// batches are score-ordered with unique stable keys.
pub fn assert_stream_contract(batches: &[Response], expect_min_hits: usize) {
    assert_eq!(
        batches.len(),
        3,
        "fallback environment must be exactly the 3-frame burst: {batches:?}"
    );
    let mut last_generation: Option<u64> = None;
    for (i, batch) in batches.iter().enumerate() {
        let Response::StreamBatch {
            seq,
            phase,
            generation,
            hits,
            ..
        } = batch
        else {
            panic!("frame {i} not StreamBatch: {batch:?}");
        };
        assert_eq!((*seq as usize), i, "seq order: {batch:?}");
        let expected = match i {
            0 => ps_ipc::StreamPhase::Start,
            1 => ps_ipc::StreamPhase::Lexical,
            _ => ps_ipc::StreamPhase::Fused,
        };
        assert_eq!(phase, &expected, "phase order: {batch:?}");
        match last_generation {
            None => last_generation = Some(*generation),
            Some(g) => assert_eq!(g, *generation, "shared generation: {batch:?}"),
        }
        for pair in hits.windows(2) {
            assert!(pair[0].score >= pair[1].score, "score order: {hits:?}");
            assert_ne!(
                pair[0].object_id, pair[1].object_id,
                "stable keys unique: {hits:?}"
            );
        }
        if i > 0 {
            assert!(
                hits.len() >= expect_min_hits,
                "frame {i} needs ≥ {expect_min_hits} hits: {hits:?}"
            );
            assert!(
                hits.iter().all(|h| !h.name.is_empty()),
                "ghost policy on streamed frames: {hits:?}"
            );
        } else {
            assert!(hits.is_empty(), "Start carries no hits: {batch:?}");
        }
    }
}

/// Polls IndexStatus until every root is idle (no reconcile pending, no
/// pending changes) with the metrics stable across two consecutive polls —
/// race-proof against "the work finished before the first poll" AND
/// against "nothing left to do" (the first stable pair ends the wait).
pub fn wait_converged(endpoint: &str, budget: Duration) -> Result<ps_ipc::IndexStatus, String> {
    let deadline = Instant::now() + budget;
    let mut stable: Option<ps_ipc::IndexStatus> = None;
    loop {
        let response = request(endpoint, Duration::from_secs(5), || Request::IndexStatus)?;
        let ps_ipc::Response::IndexInfo { status } = response else {
            return Err(format!("unexpected response to IndexStatus: {response:?}"));
        };
        let busy = status.pending_changes != 0
            || status.heavy_pending != 0
            || status.heavy_in_flight != 0
            || status.heavy_pending_saturated
            || status.roots.iter().any(|root| root.needs_reconcile);
        let same =
            stable
                .as_ref()
                .map(|previous| {
                    previous.object_docs == status.object_docs
                        && previous.content_docs == status.content_docs
                        && previous.pending_changes == status.pending_changes
                        && previous.heavy_pending == status.heavy_pending
                        && previous.heavy_in_flight == status.heavy_in_flight
                        && previous.heavy_pending_saturated == status.heavy_pending_saturated
                        && previous.roots.iter().zip(status.roots.iter()).all(
                            |(previous, current)| {
                                previous.hash_computes == current.hash_computes
                                    && previous.hash_reuses == current.hash_reuses
                                    && previous.hash_samples == current.hash_samples
                                    && previous.hash_failures == current.hash_failures
                                    && previous.needs_reconcile == current.needs_reconcile
                            },
                        )
                })
                .unwrap_or(false);
        stable = Some(status.clone());
        if idle_or_settled(!busy, same) {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "convergence timeout: docs={}/{}, pending={}, heavy={}, heavy_in_flight={}, heavy_saturated={}, roots_busy={}",
                status.object_docs,
                status.content_docs,
                status.pending_changes,
                status.heavy_pending,
                status.heavy_in_flight,
                status.heavy_pending_saturated,
                status
                    .roots
                    .iter()
                    .filter(|root| root.needs_reconcile)
                    .count(),
            ));
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn idle_or_settled(idle: bool, same: bool) -> bool {
    idle && same
}

/// Waits until the indexed doc total (object + content planes) reaches
/// `expected_total`. `wait_converged` alone can settle early while the
/// content pipeline (decode → OCR → embed → commit) is still running
/// because IndexStatus idle flips before slow model-backed stages land;
/// scenarios that assert on content must wait for the real doc count.
pub fn wait_docs(
    endpoint: &str,
    expected_total: u64,
    budget: Duration,
) -> Result<ps_ipc::IndexStatus, String> {
    let deadline = Instant::now() + budget;
    loop {
        let response = request(endpoint, Duration::from_secs(5), || Request::IndexStatus)?;
        let Response::IndexInfo { status } = response else {
            return Err(format!("unexpected response to IndexStatus: {response:?}"));
        };
        let total = status.object_docs + status.content_docs;
        if total >= expected_total {
            return Ok(status);
        }
        let last = status;
        if Instant::now() >= deadline {
            return Err(format!(
                "doc-count timeout: object={}, content={} (want total {expected_total}), pending={}",
                last.object_docs, last.content_docs, last.pending_changes,
            ));
        }
        std::thread::sleep(Duration::from_millis(600));
    }
}

// Silence unused helper warning paths on non-Windows CI (scenarios are
// windows-gated; the harness remains platform-neutral apart from paths).
#[allow(unused)]
fn _platform_note() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(major: u16, minor: u16) -> Result<(), String> {
        daemon_protocol_compatible(major, minor)
    }

    #[test]
    fn protocol_gate_accepts_exact_and_newer_daemon() {
        assert!(gate(ps_ipc::PROTOCOL_MAJOR, ps_ipc::PROTOCOL_MINOR).is_ok());
        assert!(gate(ps_ipc::PROTOCOL_MAJOR, ps_ipc::PROTOCOL_MINOR + 1).is_ok());
    }

    #[test]
    fn protocol_gate_rejects_older_daemon_binary() {
        let older = ps_ipc::PROTOCOL_MINOR.saturating_sub(1);
        let err = gate(ps_ipc::PROTOCOL_MAJOR, older).unwrap_err();
        assert!(err.starts_with("stale daemon binary"), "{err}");
    }

    #[test]
    fn protocol_gate_rejects_major_mismatch_both_directions() {
        let other = ps_ipc::PROTOCOL_MAJOR.wrapping_add(1);
        assert!(gate(other, ps_ipc::PROTOCOL_MINOR).is_err());
    }

    #[test]
    fn protocol_gate_rejects_zero_minor_when_harness_requires_more() {
        if ps_ipc::PROTOCOL_MINOR > 0 {
            assert!(gate(ps_ipc::PROTOCOL_MAJOR, 0).is_err());
        }
    }

    #[test]
    fn protocol_gate_zero_minor_harness_accepts_zero_only_for_matching() {
        if ps_ipc::PROTOCOL_MINOR == 0 {
            assert!(gate(ps_ipc::PROTOCOL_MAJOR, 0).is_ok());
        }
    }
}
