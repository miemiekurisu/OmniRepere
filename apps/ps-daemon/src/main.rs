use std::collections::HashMap;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::Context;
use tracing::{error, info, warn};

use ps_config::Config;
use ps_log::RollingLogWriter;

const INDEXD_NAME: &str = "personal-indexd";
const QUERYD_NAME: &str = "personal-queryd";
// A fresh start can lose the race with the previous supervisor's shutdown: indexd opens the
// tantivy writer and the EngineState single-writer, and Windows may not have released the dead
// process's file lock yet.  That is a transient, not a broken install, so the launcher retries a
// bounded number of times instead of turning one unlucky start into a red light.  Attempts and
// backoff are compile-time constants: five tries over four seconds, never an unbounded loop.
const INDEXD_START_ATTEMPTS: u32 = 5;
const INDEXD_RETRY_BACKOFF: Duration = Duration::from_millis(400);
// The first open may legitimately walk a large index, so it keeps the full window.  A retry
// follows a child that already died (lock race), so it only needs enough time to reopen; the
// pair of constants keeps the worst case bounded well inside the GUI's readiness probe.
const INDEXD_FIRST_READY_TIMEOUT: Duration = Duration::from_secs(90);
const INDEXD_RETRY_READY_TIMEOUT: Duration = Duration::from_secs(25);

/// One child plane's captured stderr: the only place a native library explains
/// a hard failure. Tracing writes to the plane's own rolling file, but the
/// 2026-11-23 aborts (`0xC0000409`) came from ONNX (`bad allocation`) and from
/// the Rust allocation-failure handler, which write only to stderr and never
/// produce a tracing record. A plane that can log normally leaves this file
/// empty, so the cap is generous and the truncation rule keeps it bounded to
/// one launcher generation instead of growing across restarts.
const CHILD_STDERR_MAX_BYTES: u64 = 8 * 1024 * 1024;

fn load_config() -> anyhow::Result<Config> {
    load_config_from(std::env::args_os().skip(1))
}

fn load_config_from<P, I>(mut args: I) -> anyhow::Result<Config>
where
    P: AsRef<std::path::Path>,
    I: Iterator<Item = P>,
{
    let path = args
        .next()
        .map(|path| std::path::PathBuf::from(path.as_ref()));
    if let Some(path) = &path
        && !path.try_exists().unwrap_or(false)
    {
        anyhow::bail!(
            "config file not found: {} (compatibility launcher refuses to fall back to a CWD-relative data dir)",
            path.display()
        );
    }
    Config::load(path.as_deref()).context("load config")
}

fn init_tracing(config: &Config) {
    let filter = ps_log::env_filter_from_env();
    let writer =
        RollingLogWriter::open(ps_log::log_file_path(&config.data.data_dir, "daemon"), true);
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .init();
}

fn sibling_path(name: &str) -> anyhow::Result<std::path::PathBuf> {
    let current = std::env::current_exe().context("resolve current executable")?;
    let mut path = current
        .parent()
        .with_context(|| format!("resolve parent of {}", current.display()))?
        .join(name);
    path.set_extension(std::env::consts::EXE_EXTENSION);
    if !path.is_file() {
        anyhow::bail!(
            "missing compatibility binary: {} (build with: cargo build -p ps-indexd -p ps-queryd)",
            path.display()
        );
    }
    Ok(path)
}

/// Directory holding the launcher and its sibling planes.
fn install_dir() -> anyhow::Result<std::path::PathBuf> {
    let current = std::env::current_exe().context("resolve current executable")?;
    let parent = current
        .parent()
        .with_context(|| format!("resolve parent of {}", current.display()))?;
    Ok(parent.to_path_buf())
}

/// A packaged install ships `config.toml` beside the binaries and resolves `data_dir = "data"`
/// against the application directory.  The GUI always hands the launcher that adjacent config,
/// so the pair (config path, exe dir) distinguishes install-owned relative data from a
/// shell-relative path a developer typed on a CLI.
fn config_owned_by_install(
    config_path: Option<&std::path::Path>,
    install: &std::path::Path,
) -> bool {
    config_path
        .and_then(std::path::Path::parent)
        .is_some_and(|parent| parent == install)
}

fn spawn_sibling(
    name: &str,
    config_args: &[std::ffi::OsString],
    ingest_endpoint: &str,
    data_dir: &std::path::Path,
) -> anyhow::Result<Child> {
    let mut cmd = Command::new(sibling_path(name)?);
    cmd.args(config_args)
        // KI-2026-11-08-03: the launcher pins the resolved ingest endpoint
        // for both children, so a second instance with its own
        // `ipc.endpoint_name` can never attach to the first instance's
        // indexd (that cross-write silently indexed into the wrong tree).
        .env("PS_INDEXD_ENDPOINT", ingest_endpoint);
    // KI-2026-11-21-11: the packaged supervisor is started detached, so a
    // console subsystem child would open its own black window at launch.
    ps_exec::hide_console(&mut cmd);
    // Detached means no console owns either stream: without this, a native
    // `bad allocation` (or a Rust panic) is written to a handle nobody reads.
    let stderr = child_stderr_file(data_dir, name)?;
    cmd.stdout(Stdio::from(stderr.try_clone()?))
        .stderr(Stdio::from(stderr));
    cmd.spawn().with_context(|| format!("spawn {name}"))
}

/// Opens the bounded stderr capture for one sibling plane. Appends across
/// restarts so the newest failure survives, but truncates first when the file
/// outgrew [`CHILD_STDERR_MAX_BYTES`], so a runaway plane cannot fill the disk.
fn child_stderr_file(data_dir: &std::path::Path, name: &str) -> anyhow::Result<std::fs::File> {
    let path = ps_log::log_file_path(data_dir, &format!("{name}.stderr"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create stderr log dir {}", parent.display()))?;
    }
    let oversized = std::fs::metadata(&path)
        .map(|meta| meta.len() > CHILD_STDERR_MAX_BYTES)
        .unwrap_or(false);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true);
    if oversized {
        options.truncate(true);
    } else {
        options.append(true);
    }
    options
        .open(&path)
        .with_context(|| format!("open stderr capture {}", path.display()))
}

fn wait_for_indexd(child: &mut Child, endpoint: &str, timeout: Duration) -> anyhow::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            anyhow::bail!("personal-indexd exited before becoming ready: {status}");
        }
        if ps_ipc::Connection::connect(endpoint).is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("timed out waiting for personal-indexd endpoint '{endpoint}'");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

// One bounded retry gate for a child that must reach a ready endpoint.  `wait` reports the
// failure and leaves the token dead or half-started, so `discard` always runs before the next
// attempt: a retry must never leave a second indexd alive next to the one it is replacing.
fn start_with_retries<T, S, W, D>(
    attempts: u32,
    backoff: Duration,
    mut spawn: S,
    mut wait: W,
    mut discard: D,
) -> anyhow::Result<T>
where
    S: FnMut() -> anyhow::Result<T>,
    W: FnMut(&mut T, u32) -> anyhow::Result<()>,
    D: FnMut(T),
{
    let attempts = attempts.max(1);
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 1..=attempts {
        match spawn() {
            Ok(mut token) => match wait(&mut token, attempt) {
                Ok(()) => return Ok(token),
                Err(failure) => {
                    warn!(attempt, attempts, error = %failure, "child did not become ready");
                    discard(token);
                    last_error = Some(failure);
                }
            },
            Err(failure) => {
                warn!(attempt, attempts, error = %failure, "child did not spawn");
                last_error = Some(failure);
            }
        }
        if attempt < attempts && !backoff.is_zero() {
            std::thread::sleep(backoff.saturating_mul(attempt));
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("child start retries exhausted")))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum ProcessKind {
    Indexd,
    Queryd,
}

impl ProcessKind {
    fn name(self) -> &'static str {
        match self {
            Self::Indexd => INDEXD_NAME,
            Self::Queryd => QUERYD_NAME,
        }
    }
}

#[derive(Default)]
struct ChildPair {
    children: HashMap<ProcessKind, Child>,
}

impl ChildPair {
    fn insert(&mut self, kind: ProcessKind, child: Child) {
        self.children.insert(kind, child);
    }

    fn stop(&mut self, kind: ProcessKind) {
        if let Some(mut child) = self.children.remove(&kind) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop_all(&mut self) {
        for kind in [ProcessKind::Indexd, ProcessKind::Queryd] {
            self.stop(kind);
        }
    }
}

// Liveness poll for the two planes.  Both `Child` handles stay inside `ChildPair`: an earlier
// version moved one handle into each worker thread, so the survivor was no longer in the map
// when the other plane died.  `stop_other` then found nothing to kill, `join()` blocked on a
// plane that never exits, and the daemon socket kept answering while indexing was dead
// (KI-2026-11-21-08).  Polling two handles four times a second is cheap and bounded.
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Report the first plane that has exited, without removing it from the pair.
fn poll_exit(pair: &mut ChildPair) -> anyhow::Result<Option<(ProcessKind, ExitStatus)>> {
    for kind in [ProcessKind::Indexd, ProcessKind::Queryd] {
        let Some(child) = pair.children.get_mut(&kind) else {
            continue;
        };
        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("poll {}", kind.name()))?
        {
            return Ok(Some((kind, status)));
        }
    }
    Ok(None)
}

/// Wait for the first plane to exit, stop its sibling, and report the exit.
///
/// Neither `Child` handle is moved out, so every exit path can still kill the survivor and the
/// launcher returns a bounded time after any plane dies.
fn supervise_pair(pair: &mut ChildPair) -> anyhow::Result<()> {
    let (kind, status) = loop {
        match poll_exit(pair) {
            Ok(Some(exit)) => break exit,
            Ok(None) => std::thread::sleep(CHILD_POLL_INTERVAL),
            Err(error) => {
                pair.stop_all();
                return Err(error);
            }
        }
    };
    pair.stop_all();
    if status.success() {
        info!(
            plane = kind.name(),
            "background plane exited; sibling stopped"
        );
        Ok(())
    } else {
        anyhow::bail!("{} exited with {status}", kind.name())
    }
}

fn main() -> anyhow::Result<()> {
    let config_path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let config = load_config()?;
    // Resolve `data_dir = "data"` and the rolling log against the install, not against whatever
    // working directory Explorer, a shortcut or a shell happened to pass down.  Children inherit
    // this directory, so indexd and queryd agree with the launcher on where `data/` lives.
    if let Ok(install) = install_dir()
        && config_owned_by_install(config_path.as_deref(), &install)
        && let Err(error) = std::env::set_current_dir(&install)
    {
        eprintln!("personal-searchd: keeping the inherited working directory: {error}");
    }
    init_tracing(&config);
    // This process fronts every client request and spawns its siblings,
    // so it pins the OS default instead of trusting what it inherited: a
    // de-prioritized shell or service host would otherwise hand that class
    // to the process serving keystrokes and to both children it spawns.
    // (indexd deliberately lowers itself again from its own config.)
    // Not fatal -- a plane stuck at its inherited class still answers.
    if let Err(error) = ps_exec::priority::apply(ps_exec::priority::ProcessPriority::Normal) {
        warn!(error = %error, "keeping the inherited scheduling class");
    } else {
        info!(
            in_force = ?ps_exec::priority::current().map(|force| force.token()),
            "search scheduling class pinned"
        );
    }
    let config_args: Vec<_> = std::env::args_os().skip(1).collect();
    // One resolution for this instance: wait budget, child env and log all
    // agree, and a differently-configured second launcher resolves a
    // different endpoint.
    let ingest_endpoint = ps_engine::indexd_endpoint_or(&config.ipc.endpoint_name);
    // Resolved once: the retry closure and the queryd spawn must capture the
    // same directory the logging subscriber opened its rolling files in.
    let data_dir = config.data.data_dir.clone();
    let mut children = ChildPair::default();
    let indexd = match start_with_retries(
        INDEXD_START_ATTEMPTS,
        INDEXD_RETRY_BACKOFF,
        || spawn_sibling(INDEXD_NAME, &config_args, &ingest_endpoint, &data_dir),
        |child, attempt| {
            let timeout = if attempt == 1 {
                INDEXD_FIRST_READY_TIMEOUT
            } else {
                INDEXD_RETRY_READY_TIMEOUT
            };
            wait_for_indexd(child, &ingest_endpoint, timeout)
        },
        |mut child| {
            let _ = child.kill();
            let _ = child.wait();
        },
    ) {
        Ok(child) => child,
        Err(failure) => {
            // stderr is gone: the GUI starts this process DETACHED so no console owns it.  The
            // reason a plane never answered has to land in the rolling log or nobody can see it.
            error!(error = %failure, "indexd did not become ready; launcher exiting");
            return Err(failure);
        }
    };
    children.insert(ProcessKind::Indexd, indexd);
    match spawn_sibling(QUERYD_NAME, &config_args, &ingest_endpoint, &data_dir) {
        Ok(child) => {
            children.insert(ProcessKind::Queryd, child);
        }
        Err(error) => {
            error!(error = %error, "queryd did not spawn; launcher stopping indexd");
            children.stop(ProcessKind::Indexd);
            return Err(error);
        }
    }
    info!(
        endpoint = %config.ipc.endpoint_name,
        indexd = %ingest_endpoint,
        "personal-searchd compatibility launcher started"
    );

    match supervise_pair(&mut children) {
        Ok(()) => {
            info!("personal-searchd compatibility launcher stopped");
            Ok(())
        }
        Err(failure) => {
            error!(error = %failure, "background plane exited; launcher stopping the pair");
            Err(failure)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let run = format!(
            "{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-daemon")
            .join(run)
    }

    #[test]
    fn load_config_without_path_uses_default_data_dir() {
        let config = load_config_from(std::iter::empty::<std::path::PathBuf>()).unwrap();
        assert_eq!(config.data.data_dir, std::path::Path::new("data"));
    }

    #[test]
    fn load_config_explicit_missing_path_is_fail_closed() {
        let dir = tmp_dir("missing");
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("absent.toml");
        let err = load_config_from(std::iter::once(missing.clone())).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("config file not found"));
        assert!(message.contains(&missing.display().to_string()));
    }

    #[test]
    fn load_config_existing_empty_file_uses_defaults() {
        let dir = tmp_dir("empty");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("empty.toml");
        std::fs::write(&path, "").unwrap();
        let config = load_config_from(std::iter::once(path)).unwrap();
        assert_eq!(config.data.data_dir, std::path::Path::new("data"));
    }

    #[test]
    fn load_config_existing_directory_is_not_silently_defaulted() {
        let dir = tmp_dir("directory");
        std::fs::create_dir_all(&dir).unwrap();
        let err = load_config_from(std::iter::once(dir)).unwrap_err();
        assert!(err.to_string().contains("load config"));
    }

    #[test]
    fn child_stderr_capture_appends_and_truncates_only_past_the_cap() {
        use std::io::Write as _;

        let dir = tmp_dir("stderr");
        // The data/logs directory does not exist yet: opening must create it,
        // exactly as it does on a first launch of a packaged install.
        let mut file = child_stderr_file(&dir, INDEXD_NAME).unwrap();
        file.write_all(b"first\n").unwrap();
        drop(file);
        // A restart appends, so the newest failure keeps the earlier text.
        let mut file = child_stderr_file(&dir, INDEXD_NAME).unwrap();
        file.write_all(b"second\n").unwrap();
        drop(file);
        let path = ps_log::log_file_path(&dir, "personal-indexd.stderr");
        assert_eq!(std::fs::read(&path).unwrap(), b"first\nsecond\n");

        // Boundary: exactly at the cap is kept, one byte over is dropped.
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(CHILD_STDERR_MAX_BYTES).unwrap();
        drop(file);
        let reopened = child_stderr_file(&dir, INDEXD_NAME).unwrap();
        drop(reopened);
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            CHILD_STDERR_MAX_BYTES
        );

        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(CHILD_STDERR_MAX_BYTES + 1).unwrap();
        drop(file);
        let truncated = child_stderr_file(&dir, INDEXD_NAME).unwrap();
        drop(truncated);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        assert_eq!(std::fs::read(&path).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn install_dir_is_the_executable_directory() {
        let install = install_dir().unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(install, exe.parent().unwrap());
    }

    #[test]
    fn adjacent_config_is_install_owned() {
        let install = std::path::Path::new("C:/OmniRepere");
        let config = install.join("config.toml");
        assert!(config_owned_by_install(Some(config.as_path()), install));
    }

    #[test]
    fn foreign_or_absent_config_is_not_install_owned() {
        let install = std::path::Path::new("C:/OmniRepere");
        assert!(!config_owned_by_install(
            Some(std::path::Path::new("D:/work/config.toml")),
            install
        ));
        assert!(!config_owned_by_install(
            Some(std::path::Path::new("config.toml")),
            install
        ));
        assert!(!config_owned_by_install(None, install));
    }

    #[test]
    fn process_kind_names_match_the_sibling_binaries() {
        assert_eq!(ProcessKind::Indexd.name(), INDEXD_NAME);
        assert_eq!(ProcessKind::Queryd.name(), QUERYD_NAME);
    }

    #[test]
    fn retry_returns_the_first_ready_child() {
        let mut spawns = 0_u32;
        let mut discards = 0_u32;
        let ready = start_with_retries(
            5,
            Duration::ZERO,
            || {
                spawns += 1;
                Ok::<u32, anyhow::Error>(spawns)
            },
            |_, _| Ok(()),
            |_| discards += 1,
        )
        .unwrap();
        assert_eq!(ready, 1);
        assert_eq!(spawns, 1);
        assert_eq!(discards, 0);
    }

    #[test]
    fn retry_discards_every_dead_child_and_is_bounded() {
        let mut spawns = 0_u32;
        let mut discards = 0_u32;
        let failure = start_with_retries(
            3,
            Duration::ZERO,
            || {
                spawns += 1;
                Ok::<u32, anyhow::Error>(spawns)
            },
            |_, _| Err(anyhow::anyhow!("not ready")),
            |_| discards += 1,
        )
        .unwrap_err();
        assert!(failure.to_string().contains("not ready"));
        assert_eq!(spawns, 3);
        assert_eq!(discards, 3);
    }

    #[test]
    fn retry_succeeds_after_transient_failures() {
        let mut spawns = 0_u32;
        let mut discards = 0_u32;
        let ready = start_with_retries(
            4,
            Duration::ZERO,
            || {
                spawns += 1;
                Ok::<u32, anyhow::Error>(spawns)
            },
            |token, _| {
                if *token < 3 {
                    Err(anyhow::anyhow!("writer lock still held"))
                } else {
                    Ok(())
                }
            },
            |_| discards += 1,
        )
        .unwrap();
        assert_eq!(ready, 3);
        assert_eq!(spawns, 3);
        assert_eq!(discards, 2);
    }

    #[test]
    fn retry_counts_spawn_errors_towards_the_bound() {
        let mut spawns = 0_u32;
        let failure = start_with_retries(
            2,
            Duration::ZERO,
            || {
                spawns += 1;
                Err::<u32, anyhow::Error>(anyhow::anyhow!("missing binary"))
            },
            |_, _| Ok(()),
            |_| panic!("a child that never spawned must not be discarded"),
        )
        .unwrap_err();
        assert!(failure.to_string().contains("missing binary"));
        assert_eq!(spawns, 2);
    }

    #[test]
    fn retry_clamps_zero_attempts_to_one() {
        let mut spawns = 0_u32;
        let failure = start_with_retries(
            0,
            Duration::ZERO,
            || {
                spawns += 1;
                Err::<u32, anyhow::Error>(anyhow::anyhow!("refused"))
            },
            |_, _| Ok(()),
            |_| panic!("no child was spawned"),
        )
        .unwrap_err();
        assert!(failure.to_string().contains("refused"));
        assert_eq!(spawns, 1);
    }

    fn exit_child(code: i32) -> Child {
        #[cfg(windows)]
        {
            Command::new("cmd.exe")
                .args(["/C", &format!("exit {code}")])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        }
        #[cfg(not(windows))]
        {
            Command::new("sh")
                .args(["-c", &format!("exit {code}")])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        }
    }

    fn long_lived_child() -> Child {
        #[cfg(windows)]
        {
            Command::new("ping.exe")
                .args(["-n", "120", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        }
        #[cfg(not(windows))]
        {
            Command::new("sleep")
                .arg("120")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        }
    }

    #[test]
    fn poll_exit_ignores_absent_and_live_planes() {
        let mut empty = ChildPair::default();
        assert!(poll_exit(&mut empty).unwrap().is_none());

        let mut pair = ChildPair::default();
        pair.insert(ProcessKind::Indexd, long_lived_child());
        pair.insert(ProcessKind::Queryd, long_lived_child());
        assert!(poll_exit(&mut pair).unwrap().is_none());
        pair.stop_all();
        assert!(pair.children.is_empty());
    }

    // KI-2026-11-21-08: the index plane dies while the query plane (which owns the socket)
    // survives.  The launcher must kill the survivor and return instead of blocking on it,
    // otherwise the GUI keeps a green light over a dead index.
    #[test]
    fn supervise_pair_kills_query_plane_when_index_plane_dies() {
        let mut pair = ChildPair::default();
        pair.insert(ProcessKind::Indexd, exit_child(3));
        pair.insert(ProcessKind::Queryd, long_lived_child());
        let started = Instant::now();
        let failure = supervise_pair(&mut pair).unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "launcher did not converge"
        );
        assert!(failure.to_string().contains("personal-indexd exited with"));
        assert!(pair.children.is_empty());
    }

    #[test]
    fn supervise_pair_kills_index_plane_when_query_plane_dies() {
        let mut pair = ChildPair::default();
        pair.insert(ProcessKind::Indexd, long_lived_child());
        pair.insert(ProcessKind::Queryd, exit_child(7));
        let started = Instant::now();
        let failure = supervise_pair(&mut pair).unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "launcher did not converge"
        );
        assert!(failure.to_string().contains("personal-queryd exited with"));
        assert!(pair.children.is_empty());
    }

    #[test]
    fn supervise_pair_stops_sibling_on_clean_plane_exit() {
        let mut pair = ChildPair::default();
        pair.insert(ProcessKind::Indexd, exit_child(0));
        pair.insert(ProcessKind::Queryd, long_lived_child());
        let started = Instant::now();
        supervise_pair(&mut pair).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "launcher did not converge"
        );
        assert!(pair.children.is_empty());
    }
}
