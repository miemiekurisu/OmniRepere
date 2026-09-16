use std::sync::Arc;

use anyhow::Context;
use tracing::info;
use tracing_subscriber::EnvFilter;

use ps_engine::{Engine, indexd_endpoint};
use ps_ipc::{Request, Response, ServerShutdown, serve_until};

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Fail-closed on an explicit-but-missing config path: a silent default
/// fallback would point the query mirror at a CWD-relative `data/` tree
/// and quietly mirror the wrong index (UAT spill class of bug).
fn load_config() -> anyhow::Result<ps_config::Config> {
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    if let Some(path) = &path
        && !path.try_exists().unwrap_or(false)
    {
        anyhow::bail!(
            "config file not found: {} (query daemon refuses to fall back to a CWD-relative data dir)",
            path.display()
        );
    }
    ps_config::Config::load(path.as_deref()).context("load config")
}

fn main() -> anyhow::Result<()> {
    init_tracing();
    let config = load_config()?;
    // Query mirror: opens read-only tantivy mirrors + the query-side BGE
    // session. Ingest process absent? Dirty-read semantics (ADR-EXEC-002
    // §2): whatever the last commit produced is queryable.
    let engine = Arc::new(
        Engine::open_query_plane(&config.data.data_dir)
            .map_err(|e| anyhow::anyhow!("open query plane: {e}"))
            .context("open query plane")?,
    );
    info!(
        version = Engine::version(),
        endpoint = %config.ipc.endpoint_name,
        indexd_endpoint = indexd_endpoint(),
        data_dir = %config.data.data_dir.display(),
        "personal-queryd starting (query/process split per ADR-EXEC-002)"
    );
    let shutdown = Arc::new(ServerShutdown::for_endpoint(&config.ipc.endpoint_name));
    let engine_for_handler = Arc::clone(&engine);
    let shutdown_for_handler = Arc::clone(&shutdown);
    let result = serve_until(
        &config.ipc.endpoint_name,
        move |request, request_id| {
            match &request {
                // Read family: served from the local mirror (unconditional
                // query priority, ADR-EXEC-002 §3). StreamSearch replies
                // with its Start→Lexical→Fused burst (§7A.3/§38D.1).
                Request::Ping { .. } | Request::Status | Request::Search { .. } => {
                    engine_for_handler.handle_with_request_id(request.clone(), request_id)
                }
                Request::StreamSearch { .. } => {
                    engine_for_handler.handle_with_request_id(request.clone(), request_id)
                }
                Request::Shutdown => {
                    // forward then stop: the ingest process tears down too
                    trust_forward_then_stop(&Request::Shutdown);
                    info!("shutdown request accepted; draining ipc server");
                    shutdown_for_handler.stop();
                    vec![Response::Bye]
                }
                // Everything else is the ingest process's single-writer
                // domain (roots, notes CRUD + their index/vector
                // projection, identity states, control actions).
                _ => vec![forward(request.clone())],
            }
        },
        &shutdown,
    );
    match result {
        Ok(()) => {
            info!("personal-queryd stopped");
            Ok(())
        }
        Err(e) => anyhow::bail!("ipc server failed: {e}"),
    }
}

fn trust_forward_then_stop(request: &Request) {
    if let Ok(mut conn) = ps_ipc::Connection::connect(&indexd_endpoint()) {
        let _ = conn.request(request.clone());
    }
}

/// One bounded cross-process hop per forwarded call (mutations are rare;
/// no connection pooling = no stale-handle semantics to design for).
fn forward(request: Request) -> Response {
    match ps_ipc::Connection::connect(&indexd_endpoint()) {
        Ok(mut conn) => match conn.request(request) {
            Ok(response) => response,
            Err(e) => Response::Error {
                message: format!("ingest process unavailable: {e}"),
            },
        },
        Err(e) => Response::Error {
            message: format!("ingest process not running: {e}"),
        },
    }
}
