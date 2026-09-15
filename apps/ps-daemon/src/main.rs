use std::sync::Arc;

use anyhow::Context;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use ps_engine::indexer::IndexerConfig;
use ps_engine::service::IndexServiceConfig;
use ps_engine::{Engine, IndexService};
use ps_ipc::{Request, Response, ServerShutdown, serve_until};

use ps_config::{IndexConfig, WatchPolicy};
use ps_fs::WatchMode;

/// Fail-closed on an explicit-but-missing config path (same contract as
/// the split daemons): a silent default would materialize a relative
/// CWD `data/` index tree.
fn load_config() -> anyhow::Result<ps_config::Config> {
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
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
    };
    IndexServiceConfig {
        tick: std::time::Duration::from_millis(index.tick_ms),
        watch,
        queue_cap: index.queue_cap,
        indexer: IndexerConfig {
            debounce_quiet: std::time::Duration::from_millis(index.debounce_quiet_ms),
            debounce_max: std::time::Duration::from_millis(index.debounce_max_ms),
            reconcile_cadence: std::time::Duration::from_secs(index.reconcile_cadence_secs),
            l2: index.l2 || matches!(std::env::var(ps_engine::L2_GATE_ENV).as_deref(), Ok("1")),
            video_frames: index.video_frames,
            video_asr_seconds: index.video_asr_seconds,
            concepts: index.concepts,
            ..IndexerConfig::default()
        },
    }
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
        move |request| {
            let responses = if matches!(request, Request::StreamSearch { .. }) {
                // Streaming family (§7A.3/§38D.1): bounded Start→Lexical→
                // Fused burst, produced by the same handler thread.
                engine_for_handler.handle_stream(request)
            } else {
                vec![engine_for_handler.handle(request)]
            };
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
