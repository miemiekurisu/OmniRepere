use std::sync::Arc;

use anyhow::Context;
use tracing::info;
use tracing_subscriber::EnvFilter;

use ps_engine::{Engine, indexd_endpoint};
use ps_ipc::{Request, Response, ServerShutdown, serve_until};

fn init_tracing(config: &ps_config::Config) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let writer = ps_log::RollingLogWriter::open(
        ps_log::log_file_path(&config.data.data_dir, "queryd"),
        true,
    );
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .init();
}

/// Fail-closed on an explicit-but-missing config path: a silent default
/// fallback would point the query mirror at a CWD-relative `data/` tree
/// and quietly mirror the wrong index (UAT spill class of bug).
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
            "config file not found: {} (query daemon refuses to fall back to a CWD-relative data dir)",
            path.display()
        );
    }
    ps_config::Config::load(path.as_deref()).context("load config")
}

fn main() -> anyhow::Result<()> {
    let config = load_config()?;
    init_tracing(&config);
    // Query mirror: opens read-only tantivy mirrors + the query-side BGE
    // session. Ingest process absent? Dirty-read semantics (ADR-EXEC-002
    // §2): whatever the last commit produced is queryable.
    let engine = Arc::new(
        Engine::open_query_plane_with_profile(
            &config.data.data_dir,
            config.search,
            std::time::Duration::from_secs(30),
        )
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
                // Read family served from the local mirror (unconditional
                // query priority, ADR-EXEC-002 §3). StreamSearch replies
                // with its Start→Lexical→Fused burst (§7A.3/§38D.1).
                //
                // Identity-plane reads (Similar/PhotoSimilar/PhotoDupes/
                // VideoSimilar/PhotoMetadataSearch) are deliberately NOT
                // local: the query mirror's state plane is empty
                // (ADR-EXEC-002 §2), so those requests must reach the
                // ingest process that owns the identity rows. They fall
                // through to `forward` below like every other
                // single-writer-domain request.
                request if should_serve_locally(request) => {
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
                request => vec![forward(request.clone())],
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

fn should_serve_locally(request: &Request) -> bool {
    matches!(
        request,
        Request::Ping { .. }
            | Request::Status
            | Request::Capabilities
            | Request::ListRoots
            | Request::Search { .. }
            | Request::SearchFiltered { .. }
            | Request::SearchFilteredOptions { .. }
            | Request::SearchFilteredExpr { .. }
            | Request::SearchPage { .. }
            | Request::CancelSearch { .. }
            | Request::StreamSearch { .. }
            | Request::StreamSearchOptions { .. }
            | Request::ContentGroup { .. }
            | Request::Duplicates { .. }
            | Request::PhotoPreview { .. }
            | Request::HierarchyDirs { .. }
    )
}

fn trust_forward_then_stop(request: &Request) {
    trust_forward_then_stop_to(&indexd_endpoint(), request)
}

fn trust_forward_then_stop_to(endpoint: &str, request: &Request) {
    if let Ok(mut conn) = ps_ipc::Connection::connect(endpoint) {
        let _ = conn.request(request.clone());
    }
}

/// One bounded cross-process hop per forwarded call (mutations are rare;
/// no connection pooling = no stale-handle semantics to design for).
fn forward(request: Request) -> Response {
    forward_to(&indexd_endpoint(), request)
}

fn forward_to(endpoint: &str, request: Request) -> Response {
    match ps_ipc::Connection::connect(endpoint) {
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

#[cfg(test)]
mod tests {
    use super::{forward_to, load_config_from, should_serve_locally, trust_forward_then_stop_to};
    use ps_ipc::{IndexAction, Request, Response};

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
            .join("ps-queryd")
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
    fn read_family_is_served_by_the_query_plane() {
        let requests = [
            Request::Ping {
                client_version: "test".into(),
            },
            Request::Status,
            Request::Capabilities,
            Request::ListRoots,
            Request::Search {
                query: "query".into(),
                top_k: 1,
            },
            Request::SearchFiltered {
                query: "query".into(),
                top_k: 1,
                filters: Vec::new(),
            },
            Request::SearchFilteredOptions {
                query: "query".into(),
                top_k: 1,
                filters: Vec::new(),
                options: ps_ipc::SearchOptions::default(),
            },
            Request::SearchFilteredExpr {
                query: "query".into(),
                top_k: 1,
                filters: Vec::new(),
                filter_expr: None,
                options: ps_ipc::SearchOptions::default(),
            },
            Request::SearchPage {
                query: "query".into(),
                top_k: 1,
                filters: Vec::new(),
                cursor: 0,
            },
            Request::CancelSearch { request_id: 1 },
            Request::StreamSearch {
                query: "query".into(),
                top_k: 1,
            },
            Request::StreamSearchOptions {
                query: "query".into(),
                top_k: 1,
                options: ps_ipc::SearchOptions::default(),
            },
            Request::ContentGroup {
                token: [0; 32],
                top_k: 1,
            },
            Request::Duplicates {
                root_id: 1,
                object_id: 2,
                top_k: 1,
            },
            Request::PhotoPreview {
                path: "photo.jpg".into(),
            },
            Request::HierarchyDirs {
                query: "query".into(),
                top_k: 1,
            },
        ];
        assert!(requests.iter().all(should_serve_locally));
    }

    #[test]
    fn writes_and_control_actions_forward_to_the_ingest_plane() {
        let requests = [
            Request::Shutdown,
            Request::ScanRoot {
                root: "root".into(),
            },
            Request::PutNote {
                title: "note".into(),
                body: "body".into(),
            },
            Request::UpdateNote {
                id: 1,
                title: "note".into(),
                body: "body".into(),
            },
            Request::DeleteNote { id: 1 },
            Request::PutFileNote {
                path: r"D:\docs\a.txt".into(),
                title: "t".into(),
                body: "b".into(),
            },
            Request::GetFileNote {
                path: r"D:\docs\a.txt".into(),
            },
            Request::DeleteFileNote {
                path: r"D:\docs\a.txt".into(),
            },
            Request::ListCollections,
            Request::GetFileCollections {
                path: r"D:\docs\a.txt".into(),
            },
            Request::AddFileToCollection {
                collection_id: 1,
                path: r"D:\docs\a.txt".into(),
            },
            Request::RemoveFileFromCollection {
                collection_id: 1,
                path: r"D:\docs\a.txt".into(),
            },
            Request::CreateCollection {
                title: "collection".into(),
                description: String::new(),
            },
            Request::ListCollectionFiles { collection_id: 1 },
            Request::PutBookmark {
                title: "link".into(),
                url: "https://example.invalid".into(),
                note: String::new(),
            },
            Request::DeleteBookmark { id: 1 },
            Request::AddRoot {
                root: "root".into(),
                label: String::new(),
            },
            Request::RemoveRoot { id: 1 },
            Request::IndexStatus,
            Request::SetRoot {
                id: 1,
                enabled: true,
            },
            Request::IndexControl {
                action: IndexAction::Pause,
            },
            Request::PutCollection {
                title: "collection".into(),
                description: String::new(),
            },
            Request::DeleteCollection { id: 1 },
            Request::PutSchedule {
                title: "event".into(),
                starts_at_ms: 0,
                ends_at_ms: None,
                note: String::new(),
            },
            Request::ListSchedule,
            Request::DeleteSchedule { id: 1 },
            Request::PutSetting {
                key: "key".into(),
                value: "value".into(),
            },
            Request::DeleteSetting { key: "key".into() },
            Request::BackupBusiness {
                path: "backup.db".into(),
            },
            Request::RestoreBusiness {
                path: "backup.db".into(),
            },
            Request::SimilarTo {
                root_id: 1,
                object_id: 2,
                top_k: 1,
            },
            Request::PhotoSimilar {
                root_id: 1,
                object_id: 2,
                top_k: 1,
            },
            Request::PhotoDupes {
                root_id: 1,
                top_k: 1,
            },
            Request::VideoSimilar {
                root_id: 1,
                object_id: 2,
                top_k: 1,
            },
            Request::PhotoMetadataSearch {
                root_id: 1,
                capture_start_ms: None,
                capture_end_ms: None,
                gps_lat_e7: None,
                gps_lon_e7: None,
                radius_m: None,
                sharpness_min: None,
                sharpness_max: None,
                exposure_min: None,
                exposure_max: None,
                top_k: 1,
            },
            Request::ClearPreviewCache,
            Request::ClearNotes,
            Request::ClearBookmarks,
        ];
        assert!(!requests.iter().any(should_serve_locally));
    }

    fn missing_endpoint(name: &str) -> String {
        format!(
            "personal-search-queryd-missing-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        )
    }

    #[test]
    fn forward_reports_ingest_process_not_running_when_endpoint_is_absent() {
        let response = forward_to(
            &missing_endpoint("forward"),
            Request::Ping {
                client_version: "test".into(),
            },
        );

        match response {
            Response::Error { message } => {
                assert!(
                    message.contains("ingest process not running"),
                    "absent ingest endpoint must produce a typed error: {message}"
                );
            }
            other => panic!("forwarded failure must be typed as Error, got {other:?}"),
        }
    }

    #[test]
    fn trust_forward_then_stop_tolerates_absent_ingest_endpoint() {
        trust_forward_then_stop_to(&missing_endpoint("trust-stop"), &Request::Shutdown);
    }
}
