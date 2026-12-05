use std::sync::Arc;

use anyhow::Context;
use tracing::{info, warn};

use ps_engine::Engine;
use ps_ipc::{Handler, IndexAction, IpcError, Request, Response, ServerShutdown, serve_until};

fn init_tracing(config: &ps_config::Config) {
    let filter = ps_log::env_filter_from_env();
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
    // The query plane answers a person who is typing, so it pins the OS
    // default instead of trusting what it inherited: a launcher, a
    // service host or a shell at a lower class would hand that class
    // to the process serving keystrokes, and to every child it spawns.
    // Not fatal -- a plane stuck at its inherited class still answers.
    if let Err(error) = ps_exec::priority::apply(ps_exec::priority::ProcessPriority::Normal) {
        warn!(error = %error, "keeping the inherited scheduling class");
    } else {
        info!(
            in_force = ?ps_exec::priority::current().map(|force| force.token()),
            "query scheduling class pinned"
        );
    }
    // Query mirror: opens read-only tantivy mirrors + the query-side text embedder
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
    // Lane policy authority is indexd. Seed the mirror immediately from the
    // config so gated work is closed/open consistently even when indexd is
    // absent, then adopt the canonical `IndexStatus` once ingest answers.
    let lanes = config_lanes(&config);
    engine.apply_analysis_lanes_mirror(
        lanes.l2,
        lanes.l2_clip,
        lanes.video_frames,
        lanes.video_asr_seconds,
        lanes.concepts,
    );
    let lane_epoch = Arc::new(std::sync::Mutex::new(0u64));
    // KI-2026-11-08-03: forward to the ingest plane that belongs to this
    // instance, never to another instance's single writer.
    let ingest_endpoint = ps_engine::indexd_endpoint_or(&config.ipc.endpoint_name);
    spawn_lane_seed(
        Arc::clone(&engine),
        ingest_endpoint.clone(),
        lanes,
        Arc::clone(&lane_epoch),
    );
    info!(
        version = Engine::version(),
        endpoint = %config.ipc.endpoint_name,
        indexd_endpoint = %ingest_endpoint,
        data_dir = %config.data.data_dir.display(),
        "personal-queryd starting (query/process split per ADR-EXEC-002)"
    );
    let shutdown = Arc::new(ServerShutdown::for_endpoint(&config.ipc.endpoint_name));
    let handler = QueryPlaneHandler {
        engine: Arc::clone(&engine),
        shutdown: Arc::clone(&shutdown),
        ingest_endpoint,
        lane_epoch,
    };
    let result = serve_until(&config.ipc.endpoint_name, handler, &shutdown);
    match result {
        Ok(()) => {
            info!("personal-queryd stopped");
            Ok(())
        }
        Err(e) => anyhow::bail!("ipc server failed: {e}"),
    }
}

/// Query-plane IPC handler (ADR-EXEC-002 sec 3; frame contract sec 8.3/8.5).
///
/// Implements the frame-emitting `Handler` contract rather than the
/// request-to-Vec shape on purpose: a streaming burst must leave frame by
/// frame so the lexical batch reaches the UI before semantic fusion finishes
/// (doc sec 4 first-batch budget). `Engine::handle_with_request_id` collects
/// the whole burst instead, which answers the same frames late, and
/// `ps_ipc::Handler` documents a buffered burst as a budget failure.
/// Clears the restore pause on the query plane's root snapshot on every exit
/// from a forwarded restore, including a panic in the forward hop.
struct RestoreFlag<'a>(&'a Engine);

impl Drop for RestoreFlag<'_> {
    fn drop(&mut self) {
        self.0.set_restore_active(false);
    }
}

struct QueryPlaneHandler {
    engine: Arc<Engine>,
    shutdown: Arc<ServerShutdown>,
    /// Ingest plane endpoint. A field rather than a direct `indexd_endpoint()`
    /// call so the forwarding arms stay testable against an absent plane.
    ingest_endpoint: String,
    /// Bumped whenever an acked `SetAnalysisLanes` is mirrored locally. The
    /// startup seed adopts `IndexStatus` only while this stays zero, so a
    /// late status reply can never clobber a newer operator lane change.
    lane_epoch: Arc<std::sync::Mutex<u64>>,
}

impl Handler for QueryPlaneHandler {
    fn handle(
        &self,
        request: Request,
        request_id: u64,
        emit: &mut dyn FnMut(Response) -> Result<(), IpcError>,
    ) -> Result<(), IpcError> {
        // Lane policy is canonical in indexd. Forward first and mirror the
        // values only after the ack: a failed hop must leave the local gates
        // exactly as they were (indexd is still authoritative).
        let lane_change = match &request {
            Request::IndexControl {
                action:
                    IndexAction::SetAnalysisLanes {
                        l2,
                        l2_clip,
                        video_frames,
                        video_asr_seconds,
                        concepts,
                    },
            } => Some((*l2, *l2_clip, *video_frames, *video_asr_seconds, *concepts)),
            _ => None,
        };
        if let Some((l2, l2_clip, video_frames, video_asr_seconds, concepts)) = lane_change {
            let response = forward_to(&self.ingest_endpoint, request);
            if matches!(response, Response::Ack { .. }) {
                let mut epoch = self
                    .lane_epoch
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                *epoch = epoch.wrapping_add(1);
                self.engine.apply_analysis_lanes_mirror(
                    l2,
                    l2_clip,
                    video_frames,
                    video_asr_seconds,
                    concepts,
                );
            }
            return emit(response);
        }
        // Root mutations are committed by the ingest process, which the query
        // plane's cached root view cannot observe in-process: after the ack
        // the local snapshot must be invalidated and re-read. A restore swaps
        // business.db wholesale, so pause snapshot refresh across the hop and
        // refresh once the swap is acknowledged.
        match &request {
            Request::AddRoot { .. } | Request::RemoveRoot { .. } | Request::SetRoot { .. } => {
                let response = forward_to(&self.ingest_endpoint, request);
                if matches!(response, Response::Ack { .. }) {
                    self.engine.invalidate_and_refresh_root_registry();
                }
                return emit(response);
            }
            Request::RestoreBusiness { .. } => {
                let response = {
                    self.engine.set_restore_active(true);
                    let _reset = RestoreFlag(&self.engine);
                    forward_to(&self.ingest_endpoint, request)
                };
                if matches!(response, Response::Ack { .. }) {
                    self.engine.invalidate_and_refresh_root_registry();
                }
                return emit(response);
            }
            _ => {}
        }
        if should_serve_locally(&request) {
            // Local mirror. A streaming family reaches `emit` as the phase
            // that produced each frame finishes; the first write failure stops
            // producing (fail-closed, so a half-delivered burst never leaves
            // this connection in a state a later request would reuse).
            let mut failure: Option<IpcError> = None;
            self.engine
                .handle_with_request_id_emit(request, request_id, &mut |response| {
                    if failure.is_some() {
                        return false;
                    }
                    match emit(response) {
                        Ok(()) => true,
                        Err(e) => {
                            failure = Some(e);
                            false
                        }
                    }
                });
            return match failure {
                None => Ok(()),
                Some(e) => Err(e),
            };
        }
        // A document preview registers its cancel token in the ingest process
        // under the frame id, and the GUI names that same id in
        // `CancelDocumentPreview`. Preserve it across the hop.
        if matches!(request, Request::DocumentPreview { .. }) {
            return emit(forward_to_with_id(
                &self.ingest_endpoint,
                request,
                Some(request_id),
            ));
        }
        if matches!(request, Request::Shutdown) {
            // forward then stop: the ingest process tears down too
            trust_forward_then_stop_to(&self.ingest_endpoint, &request);
            info!("shutdown request accepted; draining ipc server");
            self.shutdown.stop();
            return emit(Response::Bye);
        }
        // Everything else is the ingest process single-writer domain (roots,
        // notes CRUD and their index/vector projection, business reads,
        // identity states, control actions).
        emit(forward_to(&self.ingest_endpoint, request))
    }
}

fn config_lanes(config: &ps_config::Config) -> ps_engine::AnalysisLanes {
    ps_engine::AnalysisLanes {
        l2: config.index.l2,
        l2_clip: config.index.l2_clip,
        video_frames: config.index.video_frames,
        video_asr_seconds: config.index.video_asr_seconds,
        concepts: config.index.concepts,
    }
}

/// Bounded startup probe: poll indexd for its canonical lane policy for a few
/// seconds without delaying queryd startup. One named thread, a fixed retry
/// budget, and no unbounded queue.
fn spawn_lane_seed(
    engine: Arc<Engine>,
    endpoint: String,
    fallback: ps_engine::AnalysisLanes,
    epoch: Arc<std::sync::Mutex<u64>>,
) {
    let spawned = std::thread::Builder::new()
        .name("ps-query-lane-seed".to_owned())
        .spawn(move || {
            const ATTEMPTS: u32 = 60;
            for attempt in 1..=ATTEMPTS {
                if attempt > 1 {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                let Ok(mut conn) = ps_ipc::Connection::connect(&endpoint) else {
                    continue;
                };
                match conn.request(Request::IndexStatus) {
                    Ok(Response::IndexInfo { status }) => {
                        let guard = epoch.lock().unwrap_or_else(|p| p.into_inner());
                        if *guard == 0 {
                            engine.apply_analysis_lanes_mirror(
                                status.l2,
                                status.l2_clip,
                                status.video_frames,
                                status.video_asr_seconds,
                                status.concepts,
                            );
                            info!(
                                l2 = status.l2,
                                l2_clip = status.l2_clip,
                                video_frames = status.video_frames,
                                video_asr_seconds = status.video_asr_seconds,
                                concepts = status.concepts,
                                "analysis lanes adopted from indexd"
                            );
                        } else {
                            info!("analysis lanes already changed locally; startup status ignored");
                        }
                        return;
                    }
                    Ok(other) => {
                        warn!(
                            response = ?other,
                            "indexd answered IndexStatus with an unexpected frame; \
                             keeping configured lanes"
                        );
                        return;
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "lane seed request failed; retrying");
                    }
                }
            }
            info!(
                l2 = fallback.l2,
                l2_clip = fallback.l2_clip,
                "indexd unavailable during startup; keeping configured analysis lanes"
            );
        });
    if let Err(e) = spawned {
        warn!(error = %e, "lane seed thread could not start; keeping configured lanes");
    }
}

/// Query-plane routing table: does the local mirror answer this request?
///
/// Deliberately EXHAUSTIVE, with no wildcard fallback. A defaulted answer
/// quietly sends a whole request family to the wrong plane, and that is
/// exactly what happened here: StreamSearchFilteredOptions (the request the
/// WinUI launcher sends) was absent, so it fell through to the ingest forward,
/// which reads one reply frame and therefore stranded the client after the
/// Start frame. A new Request variant must now be classified here at compile
/// time.
/// True when a search carries a time/size hard filter, which the engine
/// resolves against the writer's per-object `FileRecord` facts (size and
/// mtime live in the ingest plane's EngineState, not in the Tantivy
/// schema). The query mirror keeps an intentionally empty state plane, so
/// serving such a request locally answered a silent empty result set
/// (KI-2026-11-01-11). Those searches forward to the ingest daemon, which
/// owns the facts; every other search keeps query-plane priority.
fn search_requires_ingest_state(request: &Request) -> bool {
    match request {
        Request::SearchFiltered { filters, .. }
        | Request::SearchFilteredOptions { filters, .. }
        | Request::SearchPage { filters, .. }
        | Request::SearchPageOptions { filters, .. }
        | Request::StreamSearchFilteredOptions { filters, .. } => filters
            .iter()
            .any(ps_ipc::SearchFilter::requires_file_metadata),
        Request::SearchFilteredExpr {
            filters,
            filter_expr,
            ..
        } => {
            filters
                .iter()
                .any(ps_ipc::SearchFilter::requires_file_metadata)
                || filter_expr
                    .as_ref()
                    .is_some_and(ps_ipc::SearchFilterExpr::requires_file_metadata)
        }
        _ => false,
    }
}

fn should_serve_locally(request: &Request) -> bool {
    match request {
        // Time/size filtered searches need the writer's FileRecord facts;
        // the empty query mirror cannot answer them honestly, so they ride
        // the ingest plane like DocumentPreview does.
        Request::SearchFiltered { .. }
        | Request::SearchFilteredOptions { .. }
        | Request::SearchFilteredExpr { .. }
        | Request::SearchPage { .. }
        | Request::SearchPageOptions { .. }
        | Request::StreamSearchFilteredOptions { .. } => !search_requires_ingest_state(request),
        // Query plane: answered from the local read-only mirror with
        // unconditional query priority (ADR-EXEC-002 sec 3). The streaming
        // family belongs here as a whole because a forwarded burst cannot be
        // relayed at all (see forward_to).
        Request::Ping { .. }
        | Request::Status
        | Request::Capabilities
        | Request::ListRoots
        | Request::Search { .. }
        | Request::CancelSearch { .. }
        | Request::StreamSearch { .. }
        | Request::StreamSearchOptions { .. }
        | Request::ContentGroup { .. }
        | Request::Duplicates { .. }
        | Request::PhotoPreview { .. }
        | Request::HierarchyDirs { .. } => true,
        // Ingest plane: the single-writer business domain and the destructive
        // controls. Two processes must not write the same state.
        Request::Shutdown
        | Request::ScanRoot { .. }
        | Request::PutNote { .. }
        | Request::UpdateNote { .. }
        | Request::DeleteNote { .. }
        | Request::PutFileNote { .. }
        | Request::DeleteFileNote { .. }
        | Request::PutFileFavorite { .. }
        | Request::PutFileTag { .. }
        | Request::DeleteFileTag { .. }
        | Request::AddFileToCollection { .. }
        | Request::RemoveFileFromCollection { .. }
        | Request::CreateCollection { .. }
        | Request::PutCollection { .. }
        | Request::DeleteCollection { .. }
        | Request::PutSmartCollection { .. }
        | Request::DeleteSmartCollection { .. }
        | Request::PutBookmark { .. }
        | Request::DeleteBookmark { .. }
        | Request::AddRoot { .. }
        | Request::RemoveRoot { .. }
        | Request::SetRoot { .. }
        | Request::IndexControl { .. }
        | Request::ReanalyzeObject { .. }
        | Request::PutSchedule { .. }
        | Request::DeleteSchedule { .. }
        | Request::PutSetting { .. }
        | Request::DeleteSetting { .. }
        | Request::BackupBusiness { .. }
        | Request::RestoreBusiness { .. }
        | Request::ClearPreviewCache
        | Request::ClearNotes
        | Request::ClearBookmarks => false,
        // Ingest plane: business-store reads. The mirror state plane is empty
        // (ADR-EXEC-002 sec 2), so only the process that owns the SQLite truth
        // can answer these; GUI preferences keep their backend authority here.
        Request::GetFileNote { .. }
        | Request::GetFileFavorite { .. }
        | Request::GetFileTags { .. }
        | Request::ListCollections
        | Request::GetFileCollections { .. }
        | Request::ListCollectionFiles { .. }
        | Request::ListSmartCollections
        | Request::ListSchedule
        | Request::GetSetting { .. }
        | Request::ModelStatus
        | Request::ModelDownloadStart { .. }
        | Request::ModelDownloadCancel { .. }
        | Request::ModelDownloadStatus => false,
        // Ingest plane: identity-plane and index-diagnostics reads, same
        // empty-mirror reason. These own identity rows the mirror does not
        // have, so forwarding them is a correctness requirement, not a default.
        Request::IndexStatus
        | Request::ObjectStatus { .. }
        | Request::TimeNeighbors { .. }
        | Request::SimilarTo { .. }
        | Request::PhotoSimilar { .. }
        | Request::PhotoDupes { .. }
        | Request::VideoSimilar { .. }
        | Request::PhotoMetadataSearch { .. }
        | Request::ReanalyzeStatusQuery { .. }
        | Request::ParseFailures { .. } => false,
        // DocumentPreview re-reads the writer's FileRecord identity row
        // (size/mtime generation guard) plus the ingest textstore, so the
        // empty query mirror cannot answer it: forward to the index daemon.
        // The preview-cancel registry lives in the same (ingest) process.
        Request::DocumentPreview { .. } | Request::CancelDocumentPreview { .. } => false,
    }
}

fn trust_forward_then_stop_to(endpoint: &str, request: &Request) {
    if let Ok(mut conn) = ps_ipc::Connection::connect(endpoint) {
        let _ = conn.request(request.clone());
    }
}

fn forward_to(endpoint: &str, request: Request) -> Response {
    forward_to_with_id(endpoint, request, None)
}

/// Forward hop with an optional caller-chosen wire id.
///
/// `DocumentPreview` registers its cancel token in the ingest process under
/// the FRAME id, so the hop must preserve the id the GUI will later name in
/// `CancelDocumentPreview`. A fresh id here made every cross-process cancel
/// resolve to "no active preview".
fn forward_to_with_id(endpoint: &str, request: Request, request_id: Option<u64>) -> Response {
    use ps_ipc::messages::{MSG_STREAM_BATCH, expected_response_type, message_type_of_request};
    // A forward hop reads exactly one reply frame, so it structurally cannot
    // relay a Start-Lexical-Fused burst: the client would get the lone Start
    // frame and then block forever on a connection that has already been
    // dropped with the rest of the burst. The routing table keeps the
    // streaming family local; this guard keeps any future routing change loud
    // instead of silently truncating a burst.
    if expected_response_type(&request) == MSG_STREAM_BATCH {
        return Response::Error {
            message: format!(
                "streaming request (message type {}) must be served by the query plane",
                message_type_of_request(&request)
            ),
        };
    }
    match ps_ipc::Connection::connect(endpoint) {
        Ok(mut conn) => {
            let reply = match request_id {
                Some(id) => conn.request_with_id(request, id),
                None => conn.request(request),
            };
            match reply {
                Ok(response) => response,
                Err(e) => Response::Error {
                    message: format!("ingest process unavailable: {e}"),
                },
            }
        }
        Err(e) => Response::Error {
            message: format!("ingest process not running: {e}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Engine, QueryPlaneHandler, config_lanes, forward_to, load_config_from,
        search_requires_ingest_state, should_serve_locally, trust_forward_then_stop_to,
    };
    use ps_ipc::{IndexAction, Request, Response, serve_until};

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
            Request::SearchPageOptions {
                query: "query".into(),
                top_k: 1,
                filters: Vec::new(),
                cursor: 0,
                options: ps_ipc::SearchOptions::default(),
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
            Request::StreamSearchFilteredOptions {
                query: "query".into(),
                top_k: 1,
                filters: Vec::new(),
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
    fn time_size_filters_route_to_the_ingest_plane() {
        use ps_ipc::{SearchFilter as F, SearchFilterExpr as E};
        let options = ps_ipc::SearchOptions::default();
        let forwarded = [
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::SizeMin(0)],
            },
            Request::SearchFilteredOptions {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::MTimeStart(0)],
                options,
            },
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: 5,
                filters: Vec::new(),
                filter_expr: Some(E::Not(Box::new(E::Leaf(F::SizeMax(1))))),
                options,
            },
            Request::SearchPage {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::SizeMax(u64::MAX)],
                cursor: 0,
            },
            Request::SearchPageOptions {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::MTimeEnd(0)],
                cursor: 0,
                options,
            },
            Request::StreamSearchFilteredOptions {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::SizeMin(1)],
                options,
            },
        ];
        for request in forwarded {
            assert!(search_requires_ingest_state(&request), "{request:?}");
            assert!(!should_serve_locally(&request), "must forward: {request:?}");
        }
        let local = [
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::RootId(1), F::Kind("file".into())],
            },
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::RootId(1)],
                filter_expr: Some(E::Any(vec![E::Leaf(F::Extension("pdf".into()))])),
                options,
            },
            Request::Search {
                query: "q".into(),
                top_k: 5,
            },
            Request::StreamSearchFilteredOptions {
                query: "q".into(),
                top_k: 5,
                filters: Vec::new(),
                options,
            },
        ];
        for request in local {
            assert!(!search_requires_ingest_state(&request), "{request:?}");
            assert!(
                should_serve_locally(&request),
                "must stay local: {request:?}"
            );
        }
    }

    #[test]
    fn every_non_local_request_family_forwards_to_the_ingest_plane() {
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
            Request::ObjectStatus {
                root_id: 1,
                object_id: 2,
            },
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
            Request::PutFileFavorite {
                path: r"D:\docs\a.txt".into(),
                favorite: true,
            },
            Request::GetFileFavorite {
                path: r"D:\docs\a.txt".into(),
            },
            Request::PutFileTag {
                path: r"D:\docs\a.txt".into(),
                tag: "tag".into(),
            },
            Request::DeleteFileTag {
                path: r"D:\docs\a.txt".into(),
                tag: "tag".into(),
            },
            Request::GetFileTags {
                path: r"D:\docs\a.txt".into(),
            },
            Request::PutSmartCollection {
                title: "smart".into(),
                query: "query".into(),
                filter: None,
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            },
            Request::ListSmartCollections,
            Request::DeleteSmartCollection { id: 1 },
            Request::GetSetting { key: "key".into() },
            Request::ModelStatus,
            Request::ModelDownloadStart {
                ids: vec!["bge".into()],
                source: ps_ipc::DownloadSource::default(),
            },
            Request::ModelDownloadCancel {
                ids: vec!["bge".into()],
            },
            Request::ModelDownloadStatus,
            Request::TimeNeighbors {
                root_id: 1,
                object_id: 2,
                window_ms: 1_000,
                top_k: 1,
            },
        ];
        // Together with the local family above this is every `Request` variant:
        // `should_serve_locally` is an exhaustive match, so a new variant
        // cannot default its way into the wrong plane.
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

    /// The whole streaming family: the burst the GUI launcher depends on.
    fn stream_requests() -> [Request; 3] {
        [
            Request::StreamSearch {
                query: "query".into(),
                top_k: 1,
            },
            Request::StreamSearchOptions {
                query: "query".into(),
                top_k: 1,
                options: ps_ipc::SearchOptions::default(),
            },
            Request::StreamSearchFilteredOptions {
                query: "query".into(),
                top_k: 1,
                filters: Vec::new(),
                options: ps_ipc::SearchOptions::default(),
            },
        ]
    }

    #[test]
    fn streaming_family_is_served_by_the_query_plane() {
        // Regression (UAT blocker): MSG 96 was missing from the routing table,
        // so the WinUI launcher streamed through the ingest hop, which reads
        // exactly one reply frame. The client got Start and then waited
        // forever for batches that were dropped with the forward connection.
        for request in stream_requests() {
            assert!(
                should_serve_locally(&request),
                "stream family must stay on the query plane: {request:?}"
            );
            assert_eq!(
                ps_ipc::messages::expected_response_type(&request),
                ps_ipc::messages::MSG_STREAM_BATCH,
                "the burst reply family is the guard predicate: {request:?}"
            );
        }
    }

    #[test]
    fn forwarding_a_stream_burst_is_rejected_before_the_hop() {
        // The endpoint is absent on purpose: the guard must fire on the request
        // shape alone. A silent truncation reported as a healthy forward is
        // the failure mode this test exists to prevent.
        for request in stream_requests() {
            let response = forward_to(&missing_endpoint("burst"), request.clone());
            match response {
                Response::Error { message } => {
                    assert!(
                        message.contains("must be served by the query plane"),
                        "truncating forward must be rejected by shape: {message}"
                    );
                }
                other => panic!("a truncated burst is worse than a typed error: {other:?}"),
            }
        }
    }

    use ps_ipc::{Handler as _, ServerShutdown};
    use std::sync::Arc;

    /// Real query mirror on a cold data dir (zero wait budget skips the mirror
    /// wait), opened once for the handler tests. Frames therefore come from
    /// the production engine path, not a stand-in (section 11: real components).
    fn query_plane_handler() -> &'static QueryPlaneHandler {
        static HANDLER: std::sync::OnceLock<QueryPlaneHandler> = std::sync::OnceLock::new();
        HANDLER.get_or_init(|| QueryPlaneHandler {
            engine: Arc::new(
                ps_engine::Engine::open_query_plane_with_wait(
                    &tmp_dir("handler"),
                    std::time::Duration::ZERO,
                )
                .expect("open cold query plane"),
            ),
            shutdown: Arc::new(ServerShutdown::for_endpoint(
                "personal-search-queryd-handler-tests-unused",
            )),
            ingest_endpoint: missing_endpoint("handler-ingest"),
            lane_epoch: Arc::new(std::sync::Mutex::new(0)),
        })
    }

    #[test]
    fn query_plane_handler_emits_the_burst_in_order() {
        let handler = query_plane_handler();
        for request in stream_requests() {
            let mut frames = Vec::new();
            handler
                .handle(request.clone(), 4242, &mut |response| {
                    frames.push(response);
                    Ok(())
                })
                .expect("emit every frame");
            let batches: Vec<(u8, ps_ipc::StreamPhase)> = frames
                .iter()
                .map(|response| match response {
                    Response::StreamBatch { seq, phase, .. } => (*seq, *phase),
                    other => {
                        panic!("stream family must reply with StreamBatch: {other:?}")
                    }
                })
                .collect();
            assert_eq!(
                batches,
                vec![
                    (0, ps_ipc::StreamPhase::Start),
                    (1, ps_ipc::StreamPhase::Lexical),
                    (2, ps_ipc::StreamPhase::Fused),
                ],
                "{request:?} must produce the ordered Start-Lexical-Fused burst"
            );
            // Start carries nothing: a handler that buffered the burst until
            // the last phase could not produce this shape either.
            match &frames[0] {
                Response::StreamBatch { hits, evidence, .. } => assert!(
                    hits.is_empty() && evidence.is_empty(),
                    "the Start frame announces the burst and carries no rows"
                ),
                other => panic!("expected a Start batch: {other:?}"),
            }
        }
    }

    #[test]
    fn query_plane_handler_stops_producing_when_the_peer_is_gone() {
        let handler = query_plane_handler();
        let mut emitted = 0usize;
        let error = handler
            .handle(stream_requests()[2].clone(), 4243, &mut |response| {
                emitted += 1;
                let _ = response;
                Err(ps_ipc::IpcError::ConnectionClosed)
            })
            .expect_err("a dead peer is reported, not swallowed");
        assert!(matches!(error, ps_ipc::IpcError::ConnectionClosed));
        assert_eq!(emitted, 1, "producing stops at the first write failure");
    }

    #[test]
    fn query_plane_handler_answers_local_reads_from_the_mirror() {
        let handler = query_plane_handler();
        let mut frames = Vec::new();
        handler
            .handle(
                Request::Ping {
                    client_version: "test".into(),
                },
                4244,
                &mut |response| {
                    frames.push(response);
                    Ok(())
                },
            )
            .expect("a local read emits its frame");
        assert_eq!(frames.len(), 1, "a single-frame family emits one frame");
        assert!(
            matches!(frames[0], Response::Pong { .. }),
            "the local mirror answers the read family: {frames:?}"
        );
    }

    #[test]
    fn query_plane_handler_forwards_business_writes_to_the_ingest_plane() {
        let handler = query_plane_handler();
        let mut frames = Vec::new();
        handler
            .handle(
                Request::PutNote {
                    title: "note".into(),
                    body: "body".into(),
                },
                4245,
                &mut |response| {
                    frames.push(response);
                    Ok(())
                },
            )
            .expect("a failed forward is still a typed frame");
        assert_eq!(frames.len(), 1, "a forward emits exactly one frame");
        match &frames[0] {
            Response::Error { message } => assert!(
                message.contains("ingest process not running"),
                "an absent ingest plane is typed: {message}"
            ),
            other => panic!("forward failure must be typed as Error: {other:?}"),
        }
    }

    #[test]
    fn query_plane_handler_shutdown_forwards_then_stops() {
        let handler = query_plane_handler();
        let mut frames = Vec::new();
        handler
            .handle(Request::Shutdown, 4246, &mut |response| {
                frames.push(response);
                Ok(())
            })
            .expect("shutdown replies");
        assert!(
            matches!(frames[0], Response::Bye),
            "shutdown answers Bye to the client: {frames:?}"
        );
        assert!(
            handler.shutdown.is_stopped(),
            "shutdown also drains the query ipc server"
        );
    }

    #[test]
    fn forward_reports_ingest_process_unavailable_when_the_peer_dies() {
        // The wedged/crashing ingest process, reproduced without a second
        // daemon: the request lands in the listen backlog, the accepted
        // stream is closed on the spot, and the read side must turn that into
        // a typed error instead of hanging or inventing a reply. There is no
        // readiness probe on purpose: the connect is what releases the accept.
        let endpoint = missing_endpoint("dying-peer");
        let listener = ps_ipc::server::bind_checked(&endpoint).expect("bind test listener");
        let peer = std::thread::spawn(move || {
            if let Ok(stream) = ps_ipc::server::accept_one(&listener) {
                drop(stream);
            }
        });
        let response = forward_to(
            &endpoint,
            Request::Ping {
                client_version: "test".into(),
            },
        );
        peer.join().expect("peer thread");
        match response {
            Response::Error { message } => assert!(
                message.contains("ingest process unavailable"),
                "a peer that dies mid-request is typed as unavailable: {message}"
            ),
            other => panic!("forwarded failure must be typed as Error: {other:?}"),
        }
    }

    #[test]
    fn document_preview_forward_preserves_the_caller_request_id() {
        // The ingest process registers the preview cancel token under the
        // FRAME id, and the GUI later names that exact id in
        // `CancelDocumentPreview`. A fresh id on the queryd->indexd hop made
        // every cross-process cancel resolve to "no active preview"; this
        // probe pins the id end to end through the real handler and a real
        // socket.
        let endpoint = missing_endpoint("preview-id-forward");
        let listener = ps_ipc::server::bind_checked(&endpoint).expect("bind test listener");
        let peer = std::thread::spawn(move || {
            let mut stream = ps_ipc::server::accept_one(&listener).expect("accept");
            let frame = ps_ipc::codec::read_frame(&mut stream)
                .expect("read preview frame")
                .expect("preview frame present");
            let reply = ps_ipc::codec::encode_message(&Response::Error {
                message: "mock ingest reply".into(),
            })
            .expect("encode reply");
            ps_ipc::codec::write_frame(
                &mut stream,
                ps_ipc::messages::MSG_ERROR,
                frame.request_id,
                &reply,
            )
            .expect("write reply");
            (frame.message_type, frame.request_id)
        });
        let handler = QueryPlaneHandler {
            engine: Arc::new(
                ps_engine::Engine::open_query_plane_with_wait(
                    &tmp_dir("preview-id-forward"),
                    std::time::Duration::ZERO,
                )
                .expect("open cold query plane"),
            ),
            shutdown: Arc::new(ServerShutdown::for_endpoint(&missing_endpoint(
                "preview-id-forward-shutdown",
            ))),
            ingest_endpoint: endpoint,
            lane_epoch: Arc::new(std::sync::Mutex::new(0)),
        };
        let request = Request::DocumentPreview {
            root_id: 1,
            object_id: 2,
            path: r"D:\docs\probe.txt".into(),
            expected_size: Some(10),
            expected_mtime_ms: Some(0),
            segment_id: None,
            locator: ps_ipc::PreviewLocator::None,
            mode: ps_ipc::PreviewMode::TextContext,
            max_chars: 256,
        };
        let mut frames = Vec::new();
        handler
            .handle(request, 4242, &mut |response| {
                frames.push(response);
                Ok(())
            })
            .expect("a forwarded preview replies with one frame");
        let (message_type, request_id) = peer.join().expect("peer thread");
        assert_eq!(
            message_type,
            ps_ipc::messages::MSG_DOCUMENT_PREVIEW,
            "the hop must carry the preview request type"
        );
        assert_eq!(
            request_id, 4242,
            "the GUI cancels by this exact id, so the hop must not mint a new one"
        );
        assert!(
            matches!(frames.as_slice(), [Response::Error { .. }]),
            "the mock ingest reply is relayed verbatim: {frames:?}"
        );
    }

    #[test]
    fn config_lanes_mirror_the_index_flags() {
        let mut config = ps_config::Config::default();
        config.index.l2 = true;
        config.index.l2_clip = true;
        config.index.video_frames = false;
        config.index.video_asr_seconds = 30;
        config.index.concepts = false;
        assert_eq!(
            config_lanes(&config),
            ps_engine::AnalysisLanes {
                l2: true,
                l2_clip: true,
                video_frames: false,
                video_asr_seconds: 30,
                concepts: false,
            }
        );
    }

    #[test]
    fn failed_lane_ack_leaves_mirror_gates_unchanged() {
        let engine = Arc::new(
            Engine::open_query_plane_with_wait(&tmp_dir("lane-forward"), std::time::Duration::ZERO)
                .expect("open cold query plane"),
        );
        let before = ps_engine::AnalysisLanes {
            l2: false,
            l2_clip: false,
            video_frames: true,
            video_asr_seconds: 600,
            concepts: true,
        };
        engine.apply_analysis_lanes_mirror(
            before.l2,
            before.l2_clip,
            before.video_frames,
            before.video_asr_seconds,
            before.concepts,
        );
        let handler = QueryPlaneHandler {
            engine: Arc::clone(&engine),
            shutdown: Arc::new(ServerShutdown::for_endpoint(
                "personal-search-queryd-lane-forward-unused",
            )),
            ingest_endpoint: missing_endpoint("lane-forward-ingest"),
            lane_epoch: Arc::new(std::sync::Mutex::new(0)),
        };
        let mut frames = Vec::new();
        handler
            .handle(
                Request::IndexControl {
                    action: IndexAction::SetAnalysisLanes {
                        l2: true,
                        l2_clip: true,
                        video_frames: false,
                        video_asr_seconds: 30,
                        concepts: false,
                    },
                },
                4247,
                &mut |response| {
                    frames.push(response);
                    Ok(())
                },
            )
            .expect("forward failure still replies");
        assert!(
            matches!(frames.as_slice(), [Response::Error { .. }]),
            "an absent indexd is a typed error: {frames:?}"
        );
        assert_eq!(
            engine.analysis_lanes(),
            before,
            "a failed forward must not move the query-side gates"
        );
        assert_eq!(
            *handler.lane_epoch.lock().expect("epoch lock"),
            0,
            "no ack means no epoch bump, so the startup seed stays eligible"
        );
    }

    #[test]
    fn acked_lane_change_updates_the_mirror_gates() {
        let endpoint = missing_endpoint("lane-ack-ingest");
        let shutdown = Arc::new(ServerShutdown::for_endpoint(&endpoint));
        let server_shutdown = Arc::clone(&shutdown);
        let server_endpoint = endpoint.clone();
        let server = std::thread::spawn(move || {
            serve_until(
                &server_endpoint,
                |_request: Request, _request_id: u64| {
                    vec![Response::Ack {
                        message: "lanes set".to_owned(),
                    }]
                },
                &server_shutdown,
            )
        });
        // Bind is asynchronous: poll with a fixed deadline instead of sleeping.
        let mut ready = false;
        for _ in 0..40 {
            if ps_ipc::Connection::connect(&endpoint).is_ok() {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(ready, "fake indexd bound its endpoint");

        let engine = Arc::new(
            Engine::open_query_plane_with_wait(&tmp_dir("lane-ack"), std::time::Duration::ZERO)
                .expect("open cold query plane"),
        );
        engine.apply_analysis_lanes_mirror(false, false, true, 600, true);
        let handler = QueryPlaneHandler {
            engine: Arc::clone(&engine),
            shutdown: Arc::new(ServerShutdown::for_endpoint(
                "personal-search-queryd-lane-ack-unused",
            )),
            ingest_endpoint: endpoint.clone(),
            lane_epoch: Arc::new(std::sync::Mutex::new(0)),
        };
        let mut frames = Vec::new();
        handler
            .handle(
                Request::IndexControl {
                    action: IndexAction::SetAnalysisLanes {
                        l2: true,
                        l2_clip: true,
                        video_frames: false,
                        video_asr_seconds: 30,
                        concepts: false,
                    },
                },
                4248,
                &mut |response| {
                    frames.push(response);
                    Ok(())
                },
            )
            .expect("acked lane change replies");
        assert!(
            matches!(frames.as_slice(), [Response::Ack { .. }]),
            "indexd ack is relayed: {frames:?}"
        );
        assert_eq!(
            engine.analysis_lanes(),
            ps_engine::AnalysisLanes {
                l2: true,
                l2_clip: true,
                video_frames: false,
                video_asr_seconds: 30,
                concepts: false,
            },
            "ack mirrors the canonical values into the query plane"
        );
        assert_eq!(
            *handler.lane_epoch.lock().expect("epoch lock"),
            1,
            "an ack bumps the epoch so a stale startup status is ignored"
        );
        shutdown.stop();
        let _ = server.join().expect("fake indexd joins");
    }
}
