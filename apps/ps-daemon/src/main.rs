use std::sync::Arc;

use anyhow::Context;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use ps_engine::indexer::IndexerConfig;
use ps_engine::service::IndexServiceConfig;
use ps_engine::{Engine, IndexService};
use ps_ipc::{Response, ServerShutdown, serve_until};

use ps_config::{IndexConfig, WatchPolicy};
use ps_fs::WatchMode;

/// Fail-closed on an explicit-but-missing config path (same contract as
/// the split daemons): a silent default would materialize a relative
/// CWD `data/` index tree.
fn load_config() -> anyhow::Result<ps_config::Config> {
    load_config_from(std::env::args_os().skip(1))
}

fn load_config_from<P, I>(mut args: I) -> anyhow::Result<ps_config::Config>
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
            "config file not found: {} (daemon refuses to fall back to a CWD-relative data dir)",
            path.display()
        );
    }
    ps_config::Config::load(path.as_deref()).context("load config")
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Config → engine policy mapping. Clamps are already applied by ps-config;
/// this is the single place engines learn about file configs.
fn index_service_config(index: &IndexConfig) -> IndexServiceConfig {
    let watch = match index.watch {
        WatchPolicy::Auto => WatchMode::Native,
        WatchPolicy::Poll => {
            WatchMode::PollWith(std::time::Duration::from_secs(index.poll_interval_secs))
        }
        WatchPolicy::Slow => {
            WatchMode::PollSlow(std::time::Duration::from_secs(index.poll_interval_secs))
        }
        WatchPolicy::Journal => {
            WatchMode::JournalWith(std::time::Duration::from_secs(index.poll_interval_secs))
        }
    };
    IndexServiceConfig {
        tick: std::time::Duration::from_millis(index.tick_ms),
        watch,
        queue_cap: index.queue_cap,
        indexer: IndexerConfig {
            debounce_quiet: std::time::Duration::from_millis(index.debounce_quiet_ms),
            debounce_max: std::time::Duration::from_millis(index.debounce_max_ms),
            reconcile_cadence: std::time::Duration::from_secs(index.reconcile_cadence_secs),
            l2: l2_enabled(index.l2),
            video_frames: index.video_frames,
            video_asr_seconds: index.video_asr_seconds,
            concepts: index.concepts,
            ..IndexerConfig::default()
        },
    }
}

fn l2_enabled(config_flag: bool) -> bool {
    l2_enabled_with(config_flag, std::env::var(ps_engine::L2_GATE_ENV).ok())
}

fn l2_enabled_with(config_flag: bool, env: Option<String>) -> bool {
    config_flag || env.as_deref() == Some("1")
}

fn main() -> anyhow::Result<()> {
    init_tracing();
    let config = load_config()?;
    let engine = std::sync::Arc::new(
        Engine::open(&config.data.data_dir)
            .map_err(|e| anyhow::anyhow!("open engine planes: {e}"))
            .context("open engine planes")?,
    );
    let shutdown = Arc::new(ServerShutdown::for_endpoint(&config.ipc.endpoint_name));
    let business_dir = config.data.data_dir.join("business");
    std::fs::create_dir_all(&business_dir)
        .with_context(|| format!("create data dir {}", business_dir.display()))?;
    let _business = ps_business::BusinessStore::open(&business_dir.join("business.db"))
        .context("open business plane")?;
    info!(
        version = Engine::version(),
        endpoint = %config.ipc.endpoint_name,
        data_dir = %config.data.data_dir.display(),
        business_schema = ps_business::SCHEMA_VERSION,
        "personal-searchd starting"
    );
    // Batch 1C maintenance plane: business-truth ↔ registry reconciliation,
    // per-root watchers and incremental indexing run here so request
    // handlers stay lock-light (doc §11/§52). Policy comes from `[index]`
    // in the config file; clamped bounds live in ps-config.
    let mut service =
        IndexService::start_with(Arc::clone(&engine), index_service_config(&config.index));
    let shutdown_for_handler = Arc::clone(&shutdown);
    let engine_for_handler = Arc::clone(&engine);
    let result = serve_until(
        &config.ipc.endpoint_name,
        move |request, request_id| {
            // The request-id gateway returns the bounded Start→Lexical→Fused
            // burst for StreamSearch (§7A.3/§38D.1) and a single response
            // for every other family; both are cancel-aware (§8.3.1).
            let responses = engine_for_handler.handle_with_request_id(request, request_id);
            for response in &responses {
                if matches!(response, Response::Bye) {
                    info!("shutdown request accepted; draining ipc server");
                    shutdown_for_handler.stop();
                }
            }
            responses
        },
        &shutdown,
    );
    service.stop();
    if let Err(e) = engine.shutdown_indexers() {
        warn!(
            error = %e,
            "indexer teardown finished with errors; state flags stay persisted"
        );
    }
    match result {
        Ok(()) => {
            info!("personal-searchd stopped");
            Ok(())
        }
        Err(e) => anyhow::bail!("ipc server failed: {e}"),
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
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-daemon")
            .join(run);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_config_without_path_uses_default_data_dir() {
        let config = load_config_from(std::iter::empty::<std::path::PathBuf>()).unwrap();
        assert_eq!(config.data.data_dir, std::path::Path::new("data"));
    }

    #[test]
    fn load_config_explicit_missing_path_is_fail_closed() {
        let missing = tmp_dir("missing").join("absent.toml");
        let err = load_config_from(std::iter::once(missing.clone())).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("config file not found"));
        assert!(message.contains(&missing.display().to_string()));
    }

    #[test]
    fn load_config_existing_empty_file_uses_defaults() {
        let dir = tmp_dir("empty");
        let path = dir.join("empty.toml");
        std::fs::write(&path, "").unwrap();
        let config = load_config_from(std::iter::once(path)).unwrap();
        assert_eq!(config.data.data_dir, std::path::Path::new("data"));
    }

    #[test]
    fn load_config_existing_directory_is_not_silently_defaulted() {
        let dir = tmp_dir("directory");
        let err = load_config_from(std::iter::once(dir)).unwrap_err();
        assert!(err.to_string().contains("load config"));
    }

    #[test]
    fn index_service_config_maps_watch_and_timing_policies() {
        let config = IndexConfig {
            watch: WatchPolicy::Poll,
            poll_interval_secs: 7,
            queue_cap: 1234,
            tick_ms: 90,
            debounce_quiet_ms: 40,
            debounce_max_ms: 300,
            reconcile_cadence_secs: 60,
            l2: true,
            video_frames: false,
            video_asr_seconds: 11,
            concepts: false,
            ..IndexConfig::default()
        };
        let mapped = index_service_config(&config);
        assert_eq!(
            mapped.watch,
            WatchMode::PollWith(std::time::Duration::from_secs(7))
        );
        assert_eq!(mapped.tick, std::time::Duration::from_millis(90));
        assert_eq!(mapped.queue_cap, 1234);
        assert!(mapped.indexer.l2);
        assert_eq!(mapped.indexer.video_asr_seconds, 11);
    }

    #[test]
    fn index_service_config_maps_auto_and_slow_watch_policies() {
        let auto = index_service_config(&IndexConfig {
            watch: WatchPolicy::Auto,
            poll_interval_secs: 1,
            ..IndexConfig::default()
        });
        assert_eq!(auto.watch, WatchMode::Native);

        let journal = index_service_config(&IndexConfig {
            watch: WatchPolicy::Journal,
            poll_interval_secs: 5,
            ..IndexConfig::default()
        });
        assert_eq!(
            journal.watch,
            WatchMode::JournalWith(std::time::Duration::from_secs(5))
        );

        let slow = index_service_config(&IndexConfig {
            watch: WatchPolicy::Slow,
            poll_interval_secs: 11,
            ..IndexConfig::default()
        });
        assert_eq!(
            slow.watch,
            WatchMode::PollSlow(std::time::Duration::from_secs(11))
        );
    }

    #[test]
    fn l2_lever_follows_config_or_exact_env_one() {
        assert!(l2_enabled_with(true, None));
        assert!(l2_enabled_with(false, Some("1".into())));
        assert!(!l2_enabled_with(false, None));
        assert!(!l2_enabled_with(false, Some("0".into())));
        assert!(!l2_enabled_with(false, Some("true".into())));
    }
}
