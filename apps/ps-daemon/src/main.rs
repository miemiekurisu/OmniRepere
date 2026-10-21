use std::collections::HashMap;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use ps_config::Config;
use ps_log::RollingLogWriter;

const INDEXD_NAME: &str = "personal-indexd";
const QUERYD_NAME: &str = "personal-queryd";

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
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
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

fn spawn_sibling(name: &str, config_args: &[std::ffi::OsString]) -> anyhow::Result<Child> {
    Command::new(sibling_path(name)?)
        .args(config_args)
        .spawn()
        .with_context(|| format!("spawn {name}"))
}

fn wait_for_indexd(child: &mut Child, endpoint: &str) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(90);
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

    fn other(self) -> Self {
        match self {
            Self::Indexd => Self::Queryd,
            Self::Queryd => Self::Indexd,
        }
    }
}

#[derive(Default)]
struct ChildPair {
    children: HashMap<ProcessKind, Child>,
}

impl ChildPair {
    fn take(&mut self, kind: ProcessKind) -> Option<Child> {
        self.children.remove(&kind)
    }

    fn stop_other(&mut self, exited: ProcessKind) {
        let other = exited.other();
        if let Some(mut child) = self.children.remove(&other) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn supervise_child(
    kind: ProcessKind,
    mut child: Child,
    pair: Arc<Mutex<ChildPair>>,
) -> anyhow::Result<()> {
    let status = child
        .wait()
        .with_context(|| format!("wait for {}", kind.name()))?;
    let mut pair = pair.lock().expect("child pair mutex poisoned");
    pair.stop_other(kind);
    if status.success() {
        Ok(())
    } else {
        anyhow::bail!("{} exited with {status}", kind.name());
    }
}

fn stop_child(pair: &mut ChildPair, kind: ProcessKind) {
    if let Some(mut child) = pair.take(kind) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn main() -> anyhow::Result<()> {
    let config = load_config()?;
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
    let mut children = ChildPair::default();
    children.children.insert(
        ProcessKind::Indexd,
        spawn_sibling(INDEXD_NAME, &config_args)?,
    );
    wait_for_indexd(
        children
            .children
            .get_mut(&ProcessKind::Indexd)
            .expect("indexd child was just inserted"),
        &ps_engine::indexd_endpoint(),
    )?;
    match spawn_sibling(QUERYD_NAME, &config_args) {
        Ok(child) => {
            children.children.insert(ProcessKind::Queryd, child);
        }
        Err(error) => {
            stop_child(&mut children, ProcessKind::Indexd);
            return Err(error);
        }
    }
    let pair = Arc::new(Mutex::new(children));
    info!(
        endpoint = %config.ipc.endpoint_name,
        indexd = ps_engine::indexd_endpoint(),
        "personal-searchd compatibility launcher started"
    );

    let workers = [ProcessKind::Indexd, ProcessKind::Queryd]
        .into_iter()
        .filter_map(|kind| {
            let child = pair.lock().expect("child pair mutex poisoned").take(kind)?;
            let pair = Arc::clone(&pair);
            Some(std::thread::spawn(move || {
                supervise_child(kind, child, pair)
            }))
        })
        .collect::<Vec<_>>();

    let mut first_error = None;
    for worker in workers {
        if let Err(error) = worker.join().expect("compatibility worker panicked") {
            first_error.get_or_insert(error);
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => {
            info!("personal-searchd compatibility launcher stopped");
            Ok(())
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
    fn process_kind_selects_the_complementary_process() {
        assert_eq!(ProcessKind::Indexd.other(), ProcessKind::Queryd);
        assert_eq!(ProcessKind::Queryd.other(), ProcessKind::Indexd);
        assert_eq!(ProcessKind::Indexd.name(), INDEXD_NAME);
        assert_eq!(ProcessKind::Queryd.name(), QUERYD_NAME);
    }
}
