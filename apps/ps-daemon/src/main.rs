use std::sync::Arc;

use anyhow::Context;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use ps_engine::Engine;
use ps_engine::IndexService;
use ps_ipc::{Response, ServerShutdown, serve_until};

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn main() -> anyhow::Result<()> {
    init_tracing();
    let config = ps_config::Config::load(
        std::env::args_os()
            .nth(1)
            .map(std::path::PathBuf::from)
            .as_deref(),
    )
    .context("load config")?;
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
    // handlers stay lock-light (doc §11/§52).
    let mut service = IndexService::start(Arc::clone(&engine));
    let shutdown_for_handler = Arc::clone(&shutdown);
    let engine_for_handler = Arc::clone(&engine);
    let result = serve_until(
        &config.ipc.endpoint_name,
        move |request| {
            let response = engine_for_handler.handle(request);
            if matches!(response, Response::Bye) {
                info!("shutdown request accepted; draining ipc server");
                shutdown_for_handler.stop();
            }
            response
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
