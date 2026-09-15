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

/// Config loading, fail-closed on an explicit-but-missing config path:
/// silently falling back to the default config would materialize a
/// relative `data/` index tree in the CWD (repo pollution, UAT spill
/// class of bug). Tests always pass an absolute path that exists.
fn engine_config() -> anyhow::Result<ps_config::Config> {
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    if let Some(path) = &path
        && !path.try_exists().unwrap_or(false)
    {
        anyhow::bail!(
            "config file not found: {} (config paths must exist; engine refuses to fall back to a CWD-relative data dir)",
            path.display()
        );
    }
    ps_config::Config::load(path.as_deref()).context("load config")
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Config → engine policy mapping. Same mapping as ps-daemon: clamps are
/// already applied by ps-config; this is the single ingest-policy place.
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
            l2: l2_enabled(index.l2),
            l2_clip: l2_clip_enabled(index.l2_clip),
            video_frames: index.video_frames,
            video_asr_seconds: index.video_asr_seconds,
            concepts: index.concepts,
            ..IndexerConfig::default()
        },
    }
}

/// L2 lever composition (ADR-MODEL-005 §70A): config flag OR the process
/// env (`PS_L2=1`). The VLM engine stays lazy either way — artifacts and
/// the plane's spawn-once contract gate the actual subprocess.
fn l2_enabled(config_flag: bool) -> bool {
    config_flag || matches!(std::env::var(ps_engine::L2_GATE_ENV).as_deref(), Ok("1"))
}

/// L2-CLIP lever (ADR-MODEL-005 §1a elected M-CLIP): config flag OR the
/// process env (`PS_L2_CLIP=1`); `PS_L2_CLIP=0` on the engine open path
/// still fails closed (artifacts gate stays the second wall).
fn l2_clip_enabled(config_flag: bool) -> bool {
    config_flag
        || matches!(
            std::env::var(ps_engine::L2_CLIP_GATE_ENV).as_deref(),
            Ok("1")
        )
}

fn main() -> anyhow::Result<()> {
    init_tracing();
    let config = engine_config()?;
    // Full writer engine: tantivy writers, EngineState single-writer,
    // model planes for the ingest lanes (ADR-EXEC-002).
    let engine = std::sync::Arc::new(
        Engine::open(&config.data.data_dir)
            .map_err(|e| anyhow::anyhow!("open engine planes: {e}"))
            .context("open engine planes")?,
    );
    let shutdown = Arc::new(ServerShutdown::for_endpoint(&ps_engine::indexd_endpoint()));
    info!(
        version = Engine::version(),
        endpoint = ps_engine::indexd_endpoint(),
        data_dir = %config.data.data_dir.display(),
        "personal-indexd starting (ingest process per ADR-EXEC-002)"
    );
    let mut service =
        IndexService::start_with(Arc::clone(&engine), index_service_config(&config.index));
    let shutdown_for_handler = Arc::clone(&shutdown);
    let engine_for_handler = Arc::clone(&engine);
    let result = serve_until(
        &ps_engine::indexd_endpoint(),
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
                    info!("shutdown request accepted; draining ingest ipc server");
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
            info!("personal-indexd stopped");
            Ok(())
        }
        Err(e) => anyhow::bail!("ipc server failed: {e}"),
    }
}
