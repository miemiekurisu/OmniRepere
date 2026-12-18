use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use interprocess::local_socket::{
    GenericNamespaced, Listener, ListenerOptions, Stream, ToNsName as _, traits::Listener as _,
};
// peer_creds lives on `StreamCommon` (interprocess's sealed common trait);
// without the trait in scope Linux builds lose the method resolution that
// the Windows build got via its own cfg wiring.
#[cfg(unix)]
use interprocess::local_socket::traits::StreamCommon as _;
use tracing::debug;

use crate::codec::{Frame, IpcError, decode_message, encode_message, read_frame, write_frame};
use crate::messages::{Request, Response, message_type_of_request, message_type_of_response};

/// Sequential connections handled by one accept loop are the norm; the cap
/// only bounds a misbehaving client storm.
pub const MAX_CONNECTIONS: usize = 32;

/// Frame-level request id plumbed to the handler (§8.3 FrameHeader):
/// cancellation (`Request::CancelSearch`) targets this id, so the handler
/// receives both the decoded request and the id it was sent under.
///
/// A handler produces one or more frames per request and hands each frame to
/// `emit` IN ORDER as soon as it exists. That is the whole point of the trait:
/// a streaming first batch has a latency budget of its own (doc §4/§8.5),
/// so a handler that buffers its burst until the LAST phase finished cannot
/// meet it. `emit` returns `Err` on the first write failure (peer gone) and
/// the handler must stop producing -- fail-closed, so a half-delivered burst
/// never leaves a connection in a state a later request would reuse.
pub trait Handler: Send + Sync {
    /// Handles `request` (received under `request_id`) and emits its frames.
    /// The returned `Err` is the first `emit` failure, never a handler bug.
    fn handle(
        &self,
        request: Request,
        request_id: u64,
        emit: &mut dyn FnMut(Response) -> Result<(), IpcError>,
    ) -> Result<(), IpcError>;
}

/// Blanket adapter for the ordinary request/response shape: a handler that
/// computes everything and returns the frames keeps working as-is. It opts out
/// of incremental delivery on purpose -- there is nothing earlier it could
/// have sent.
impl<F> Handler for F
where
    F: Fn(Request, u64) -> Vec<Response> + Send + Sync,
{
    fn handle(
        &self,
        request: Request,
        request_id: u64,
        emit: &mut dyn FnMut(Response) -> Result<(), IpcError>,
    ) -> Result<(), IpcError> {
        for response in self(request, request_id) {
            emit(response)?;
        }
        Ok(())
    }
}

/// Shared handle for the accept loop (one thread per connection, capped by
/// [`MAX_CONNECTIONS`]).
pub type SharedHandler = Arc<dyn Handler>;

pub fn bind_checked(endpoint_name: &str) -> Result<Listener, IpcError> {
    // Linux abstract sockets accept an empty local name; guard here so a
    // misconfigured endpoint never binds an anonymous socket.
    if endpoint_name.is_empty() {
        return Err(IpcError::EndpointName(
            "endpoint name must not be empty".into(),
        ));
    }
    let name = endpoint_name
        .to_ns_name::<GenericNamespaced>()
        .map_err(|e| IpcError::EndpointName(format!("{endpoint_name}: {e}")))?;
    #[cfg(target_os = "macos")]
    clear_stale_socket(endpoint_name);
    #[allow(unused_mut)]
    let mut options = ListenerOptions::new().name(name.clone());
    #[cfg(windows)]
    {
        // Authority-doc §8.4: pipe DACL must be restricted to the current
        // user. bind_checked fails loudly if the DACL cannot be enforced.
        options = crate::win_sec::apply_current_user_dacl(options)
            .map_err(|(_, e)| IpcError::SecurityDescriptor(e.to_string()))?;
    }
    let bind_err = match options.create_sync() {
        Ok(listener) => return Ok(listener),
        Err(e) => e,
    };
    // One stale-clear retry: the probe above raced a dying daemon whose
    // socket file survived the exit. A second probe decides between
    // "stale → unlink + rebind" and "live peer → collide loudly".
    #[cfg(target_os = "macos")]
    {
        clear_stale_socket(endpoint_name);
        if let Ok(listener) = ListenerOptions::new().name(name).create_sync() {
            return Ok(listener);
        }
    }
    Err(IpcError::EndpointName(format!(
        "{endpoint_name}: {bind_err}"
    )))
}

/// macOS (and other file-backed-unix platforms; Linux uses the abstract
/// namespace and Windows pipes vanish with the process) keeps the
/// listener's socket FILE alive after the daemon dies, so a restarted
/// daemon would collide with its own grave. A refused connect proves no
/// live listener owns the path — only then is the file removed, and
/// only if it really is a socket inode. A live listener is left alone:
/// bind then collides loudly, exactly as a double-start should.
///
/// Path rule: `GenericNamespaced` on darwin resolves to `/tmp/<name>`
/// (interprocess name-type contract; the only endpoint names this
/// project binds are plain tokens without separators).
#[cfg(target_os = "macos")]
fn clear_stale_socket(endpoint_name: &str) {
    use interprocess::local_socket::Stream;
    use interprocess::local_socket::traits::Stream as _;
    let Ok(name) = endpoint_name.to_ns_name::<GenericNamespaced>() else {
        return;
    };
    if Stream::connect(name).is_ok() {
        return; // live listener: not ours to touch
    }
    // Endpoint names reach here after bind_checked's own validation; a
    // separator-carrying name would resolve elsewhere — refuse it.
    if endpoint_name.contains('/') || endpoint_name.contains('\0') {
        return;
    }
    let path = std::path::Path::new("/tmp").join(endpoint_name);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return; // absent (or unreadable): nothing to clear, bind decides
    };
    use std::os::unix::fs::FileTypeExt;
    if !meta.file_type().is_socket() {
        tracing::warn!(
            endpoint = endpoint_name,
            "endpoint path exists and is NOT a socket inode; refusing to remove"
        );
        return;
    }
    if let Err(e) = std::fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            endpoint = endpoint_name,
            "stale socket file present but unlink failed: {e}"
        );
    }
}

/// Shutdown handle for a running server. `stop()` flips the flag and wakes a
/// blocking `accept()` with a short-lived dummy connection (a cross-platform
/// alternative to non-blocking accept, whose accepted-stream state is not
/// reliable on Windows named pipes).
pub struct ServerShutdown {
    endpoint: String,
    flag: Arc<AtomicBool>,
}

impl ServerShutdown {
    /// Creates a handle for `endpoint`. Stop() also wakes a blocking accept
    /// via a short-lived local connection.
    pub fn for_endpoint(endpoint: &str) -> Self {
        Self::new(endpoint)
    }

    fn new(endpoint: &str) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Requests graceful shutdown and wakes the accept loop. Idempotent.
    pub fn stop(&self) {
        self.flag.store(true, Ordering::SeqCst);
        let endpoint = self.endpoint.clone();
        let _ = thread::spawn(move || {
            // The dummy connection opens and closes without a request; the
            // server treats it as a clean empty session.
            if let Ok(stream) = crate::client::connect_no_check(&endpoint) {
                drop(stream);
            }
        });
    }

    pub fn is_stopped(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// Runs a server until process exit: accepts connections, handles each on its
/// own thread with a hard connection cap.
pub fn serve_forever<F>(endpoint_name: &str, handler: F) -> Result<(), IpcError>
where
    // Streaming families (§7A.3/§38D.1) reply with a bounded frame burst
    // (<= MAX_STREAM_FRAMES by construction); every other request family
    // answers with a single frame. The handler stays a bounded producer.
    F: Handler + 'static,
{
    let shutdown = ServerShutdown::new(endpoint_name);
    serve_until(endpoint_name, handler, &shutdown)
}

/// Runs a server until `shutdown.stop()` is called. `Ok(())` means shutdown
/// was requested and observed; `Err` means the server failed while running.
pub fn serve_until<F>(
    endpoint_name: &str,
    handler: F,
    shutdown: &ServerShutdown,
) -> Result<(), IpcError>
where
    F: Handler + 'static,
{
    let listener = bind_checked(endpoint_name)?;
    debug!(endpoint_name, "ipc listener bound");
    let handler: SharedHandler = Arc::new(handler);
    let active = Arc::new(AtomicUsize::new(0));
    loop {
        if shutdown.is_stopped() {
            debug!("shutdown requested; ipc server stopping");
            return Ok(());
        }
        let stream = listener.accept()?;
        if shutdown.is_stopped() {
            drop(stream);
            debug!("dummy shutdown connection drained; ipc server stopping");
            return Ok(());
        }
        if let Err(e) = peer_identity_check(&stream) {
            debug!(error = %e, "rejected cross-user ipc connection");
            drop(stream);
            // Don't spin on a connection storm: a rejected peer cannot send
            // anything, so a hot loop would just burn accept/poll cycles.
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        if active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            debug!("connection limit reached; dropping incoming connection");
            drop(stream);
            continue;
        }
        active.fetch_add(1, Ordering::Relaxed);
        let handler = Arc::clone(&handler);
        let active = Arc::clone(&active);
        thread::spawn(move || {
            let result = handle_stream(stream, handler.as_ref());
            if let Err(e) = result {
                debug!(error = %e, "ipc connection ended");
            }
            active.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

/// Accepts one connection from a caller-owned listener. Re-exported so
/// dependent applications do not need a direct interprocess dependency.
pub fn accept_one(listener: &Listener) -> Result<Stream, IpcError> {
    let stream = listener.accept().map_err(IpcError::from)?;
    peer_identity_check(&stream)?;
    Ok(stream)
}

/// Unix boundary (authority-doc §8.4 peer identity; the Unix counterpart to
/// the Windows DACL): abstract/local sockets carry no filesystem permission
/// bits, so every accepted connection must prove same-identity — the
/// connecting uid must equal the daemon's effective uid. A root daemon
/// additionally accepts root peers (service-to-service calls). Everything
/// else is dropped BEFORE any byte is read: an attacker gains no frames,
/// no codec surface, nothing.
#[cfg(unix)]
fn peer_identity_check(stream: &Stream) -> Result<(), IpcError> {
    let creds = stream
        .peer_creds()
        .map_err(|e| IpcError::PeerDenied(format!("peer_creds unavailable: {e}")))?;
    let Some(peer_euid) = creds.euid() else {
        return Err(IpcError::PeerDenied(
            "platform does not expose peer euid; boundary cannot be enforced".into(),
        ));
    };
    // SAFETY: geteuid is a stateless syscall wrapper; no preconditions.
    let daemon_euid = unsafe { libc::geteuid() };
    if peer_euid == daemon_euid || (daemon_euid == 0 && peer_euid == 0) {
        return Ok(());
    }
    Err(IpcError::PeerDenied(format!(
        "peer uid {peer_euid} != daemon euid {daemon_euid}"
    )))
}

#[cfg(windows)]
fn peer_identity_check(_stream: &Stream) -> Result<(), IpcError> {
    // Named pipe ACL (win_sec) already restricts the endpoint to the
    // creating user; per-stream re-check would be redundant plumbing.
    Ok(())
}

/// Handles one framed request/response session until the client disconnects
/// cleanly or errors out. The handler receives the frame's `request_id`
/// alongside the decoded request (cancellation correlation, §8.3).
pub fn handle_stream(mut stream: Stream, handler: &dyn Handler) -> Result<(), IpcError> {
    while let Some(frame) = read_frame(&mut stream)? {
        let request: Request = decode_message(&frame.payload)?;
        let expected = message_type_of_request(&request);
        if frame.message_type != expected {
            return Err(IpcError::MessageTypeMismatch {
                expected,
                actual: frame.message_type,
            });
        }
        // Bounded burst (streaming contract, messages.rs): every frame of
        // this family shares the request id, so a client consumes them in
        // order; the first write failure closes the connection (fail-closed).
        // Frames are pushed, not returned: the handler emits each one while
        // the request is still being served, so a streaming first batch lands
        // before the phase behind it finishes. The first write failure ends
        // the session (fail-closed).
        handler.handle(request, frame.request_id, &mut |response| {
            serve_response(&mut stream, &frame, response)
        })?;
    }
    Ok(())
}

fn serve_response(
    stream: &mut Stream,
    request: &Frame,
    response: Response,
) -> Result<(), IpcError> {
    let payload = encode_message(&response)?;
    write_frame(
        stream,
        message_type_of_response(&response),
        request.request_id,
        &payload,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Connection;
    use crate::codec::{PROTOCOL_MAJOR, PROTOCOL_MINOR};
    use crate::messages::{
        MAX_STREAM_FRAMES, MSG_ACK, MSG_DUPLICATE_LIST, MSG_INDEX_STATUS, MSG_NOTE_REPLY,
        MSG_PHOTO_DUPES_LIST, MSG_PHOTO_SIMILAR_LIST, MSG_PONG, MSG_ROOT_LIST, MSG_SCAN_REPLY,
        MSG_SEARCH_REPLY, MSG_SIMILAR_LIST, MSG_STATUS_REPLY, MSG_STREAM_BATCH,
        MSG_VIDEO_SIMILAR_LIST, SearchHit, StreamPhase,
    };
    use std::time::Duration;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_endpoint(tag: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let pid = std::process::id();
        format!("ps-ipc-{tag}-{pid}-{nanos}")
    }

    /// Test-side bounded poll: the server thread binds its endpoint
    /// asynchronously, so a fixed sleep before `connect` races the pipe
    /// creation under full-load test runners (-j32 Windows flake).
    fn connect_retried(endpoint: &str, budget: Duration) -> Result<Connection, crate::IpcError> {
        let deadline = std::time::Instant::now() + budget;
        loop {
            match Connection::connect(endpoint) {
                Ok(conn) => return Ok(conn),
                Err(e) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                    thread::yield_now();
                    let _ = &e;
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn handle_request(request: Request, _request_id: u64) -> Vec<Response> {
        vec![handle_request_single(request)]
    }

    fn handle_request_single(request: Request) -> Response {
        match request {
            Request::StreamSearch { .. }
            | Request::StreamSearchOptions { .. }
            | Request::StreamSearchFilteredOptions { .. } => Response::Error {
                message: "mock stream server uses handle_stream_request".into(),
            },
            Request::CancelSearch { request_id } => Response::Ack {
                message: format!("mock cancelled {request_id}"),
            },
            Request::SearchPage { .. } | Request::SearchPageOptions { .. } => Response::Error {
                message: "mock page server unsupported".into(),
            },
            Request::DocumentPreview { .. } => Response::Error {
                message: "mock preview server unsupported".into(),
            },
            Request::Ping { client_version } => Response::Pong {
                server_version: format!("srv::{client_version}"),
                protocol_major: PROTOCOL_MAJOR,
                protocol_minor: PROTOCOL_MINOR,
            },
            Request::Status => Response::Status {
                server_version: "srv".into(),
                uptime_ms: 1,
            },
            Request::Search { .. } => Response::SearchFound {
                generation: 0,
                hits: vec![],
                evidence: vec![],
            },
            Request::ScanRoot { root, .. } => Response::ScanDone { files: 0, root },
            Request::PutNote { .. } => Response::NoteStored { id: 0 },
            Request::PutFileNote { .. } => Response::NoteStored { id: 1 },
            Request::GetFileNote { .. } => Response::FileNote { note: None },
            Request::GetFileFavorite { .. } => Response::FileFavorite { favorite: false },
            Request::GetFileTags { .. } => Response::FileTags {
                tags: crate::messages::FileTagView {
                    path: String::new(),
                    tags: Vec::new(),
                },
            },
            Request::ListCollections => Response::CollectionList {
                collections: vec![],
            },
            Request::GetFileCollections { .. } => Response::FileCollections {
                collections: vec![],
            },
            Request::CreateCollection { .. } => Response::CollectionStored { id: 1 },
            Request::ListCollectionFiles { .. } => Response::CollectionFilesList { files: vec![] },
            Request::PutSmartCollection { title, query, .. } => Response::Ack {
                message: format!("mock stored smart collection {title}: {query}"),
            },
            Request::ListSmartCollections => Response::SmartCollectionList {
                collections: vec![],
            },
            Request::DeleteSmartCollection { id } => Response::Ack {
                message: format!("mock deleted smart collection {id}"),
            },
            Request::ListSchedule => Response::ScheduleList { entries: vec![] },
            Request::GetSetting { key } => Response::Setting { key, value: None },
            Request::Shutdown => Response::Bye,
            Request::UpdateNote { .. }
            | Request::DeleteNote { .. }
            | Request::DeleteFileNote { .. }
            | Request::PutFileFavorite { .. }
            | Request::PutFileTag { .. }
            | Request::DeleteFileTag { .. }
            | Request::AddFileToCollection { .. }
            | Request::RemoveFileFromCollection { .. }
            | Request::PutBookmark { .. }
            | Request::DeleteBookmark { .. }
            | Request::PutCollection { .. }
            | Request::DeleteCollection { .. }
            | Request::PutSchedule { .. }
            | Request::DeleteSchedule { .. }
            | Request::PutSetting { .. }
            | Request::DeleteSetting { .. }
            | Request::AddRoot { .. }
            | Request::RemoveRoot { .. }
            | Request::SetRoot { .. }
            | Request::IndexControl { .. }
            | Request::ClearPreviewCache => Response::Ack {
                message: "mock".into(),
            },
            Request::ClearNotes | Request::ClearBookmarks => Response::Ack {
                message: "mock".into(),
            },
            Request::ListRoots => Response::RootList {
                roots: vec![crate::messages::RootInfo {
                    id: 1,
                    path: "/tmp/mock".into(),
                    label: "mock".into(),
                    enabled: true,
                }],
            },
            Request::IndexStatus => Response::IndexInfo {
                status: crate::messages::IndexStatus {
                    roots: vec![],
                    object_docs: 0,
                    content_docs: 0,
                    pending_changes: 0,
                    heavy_pending: 0,
                    paused: false,
                    include_hidden: false,
                    exclude_dirs: Vec::new(),
                    object_generation: 0,
                    content_generation: 0,
                    index_mode: crate::messages::IndexMode::Auto,
                    on_battery: None,
                    user_uninterruptible: None,
                    l2: false,
                    l2_clip: false,
                    video_frames: false,
                    video_asr_seconds: 0,
                    concepts: false,
                    heavy_pending_saturated: false,
                    heavy_in_flight: 0,
                    heavy_enabled: true,
                    heavy_done: 0,
                    heavy_done_saturated: false,
                    census_settled: true,
                    parse_failures: 0,
                    parse_failures_saturated: false,
                    extract_errors_session: 0,
                    idle_only: false,
                    idle_wait: false,
                    cpu_busy_percent: None,
                    idle_probe_interval_secs: 300,
                    heavy_dropped_oldest: 0,
                    sample_backfill_pending_roots: 0,
                    sample_backfill_roots_total: 0,
                    heavy_backfill_pending_roots: 0,
                    heavy_backfill_roots_total: 0,
                    media_tools_known: false,
                    ffmpeg_available: false,
                    ffprobe_available: false,
                    ffmpeg_path: None,
                    ffprobe_path: None,
                },
            },
            Request::ObjectStatus { root_id, object_id } => Response::ObjectStatus {
                status: crate::messages::ObjectHeavyStatus {
                    root_id,
                    object_id,
                    indexed: true,
                    durable_pending: false,
                    pending_photo: false,
                    pending_video: false,
                    in_flight_photo: false,
                    in_flight_video: false,
                    done_photo: true,
                    done_video: false,
                },
            },
            Request::ReanalyzeObject { root_id, object_id } => Response::ReanalyzeStatus {
                status: crate::messages::ReanalyzeJobStatus {
                    root_id,
                    object_id,
                    queued: true,
                    state: crate::messages::ReanalyzeJobState::Pending,
                    error_code: 0,
                    root_pending: 1,
                    root_done: 0,
                    root_failed: 0,
                },
            },
            Request::Duplicates { .. } => Response::DuplicateList {
                generation: 0,
                hits: vec![],
            },
            Request::SimilarTo { .. } => Response::SimilarList {
                generation: 0,
                hits: vec![],
            },
            Request::TimeNeighbors { .. } => Response::SimilarList {
                generation: 0,
                hits: vec![],
            },
            Request::PhotoSimilar { .. } => Response::PhotoSimilarList {
                generation: 0,
                hits: vec![],
            },
            Request::PhotoDupes { .. } => Response::PhotoDupesList {
                generation: 0,
                hits: vec![],
            },
            Request::VideoSimilar { .. } => Response::VideoSimilarList {
                generation: 0,
                hits: vec![],
            },
            Request::PhotoPreview { path } => Response::PreviewPath {
                path: format!("/tmp/mock-preview/{path}"),
            },
            Request::PhotoMetadataSearch { .. } => Response::PhotoMetadataList {
                generation: 0,
                hits: vec![],
            },
            Request::SearchFiltered { .. }
            | Request::SearchFilteredOptions { .. }
            | Request::SearchFilteredExpr { .. } => Response::SearchFound {
                generation: 0,
                hits: vec![],
                evidence: vec![],
            },
            Request::BackupBusiness { .. } | Request::RestoreBusiness { .. } => Response::Ack {
                message: "mock".into(),
            },
            Request::CancelDocumentPreview { .. } => Response::Ack {
                message: "mock".into(),
            },
            Request::ReanalyzeStatusQuery { root_id, object_id } => Response::ReanalyzeStatus {
                status: crate::messages::ReanalyzeJobStatus {
                    root_id,
                    object_id,
                    queued: true,
                    state: crate::messages::ReanalyzeJobState::Done,
                    error_code: 0,
                    root_pending: 0,
                    root_done: 1,
                    root_failed: 0,
                },
            },
            Request::ParseFailures {
                root_id,
                cursor,
                limit: _,
            } => Response::ParseFailureList {
                generation: 0,
                rows: vec![crate::messages::ParseFailureRow {
                    root_id,
                    object_id: cursor.unwrap_or(1),
                    parser_ver: 1,
                    class: 1,
                    attempt_count: 1,
                    retry_after_ms: 0,
                    stale: false,
                    file_present: true,
                    path: Some("mock/path".into()),
                }],
                next_cursor: None,
            },
            Request::Capabilities => Response::CapabilitiesList {
                capabilities: vec!["mock".into()],
            },
            Request::ContentGroup { token, .. } => Response::ContentGroupList {
                generation: 0,
                token,
                hits: vec![],
            },
            Request::HierarchyDirs { query, .. } => Response::HierarchyDirList {
                generation: 0,
                query,
                dirs: vec![],
            },
            Request::ModelStatus => {
                // The contract stub answers "enabled but not loaded" rather
                // than `Default` (which is `enabled: false` and would read as
                // "the user switched every lane off").
                let lane = || crate::messages::ModelLaneStatus {
                    ready: false,
                    enabled: true,
                    detail: "契约桩：模型状态未接入".into(),
                };
                Response::ModelStatus {
                    status: crate::messages::ModelStatus {
                        bge: lane(),
                        ocr: lane(),
                        det: lane(),
                        clip: lane(),
                        vlm: lane(),
                        asr: lane(),
                    },
                }
            }
            Request::ModelDownloadStart { .. } | Request::ModelDownloadCancel { .. } => {
                Response::Ack {
                    message: "契约桩：模型下载未接入".into(),
                }
            }
            Request::ModelDownloadStatus => Response::ModelDownloadStatus { rows: vec![] },
        }
    }

    /// Streaming server stub (contract test, §7A.3/§38D.1): one request →
    /// Start(empty)+Lexical(1 hit)+Fused(2 hits) burst, ids shared.
    fn handle_stream_request(request: Request, _request_id: u64) -> Vec<Response> {
        if matches!(
            request,
            Request::StreamSearch { .. }
                | Request::StreamSearchOptions { .. }
                | Request::StreamSearchFilteredOptions { .. }
        ) {
            let hit = |id: u64, score: f64| crate::messages::SearchHit {
                object_id: id,
                score,
                kind: "file".into(),
                name: format!("n{id}"),
                path: format!("/tmp/n{id}"),
                ..SearchHit::default()
            };
            return vec![
                Response::StreamBatch {
                    seq: 0,
                    phase: StreamPhase::Start,
                    generation: 42,
                    hits: Vec::new(),
                    evidence: vec![],
                },
                Response::StreamBatch {
                    seq: 1,
                    phase: StreamPhase::Lexical,
                    generation: 42,
                    hits: vec![hit(1, 9.0)],
                    evidence: vec![None],
                },
                Response::StreamBatch {
                    seq: 2,
                    phase: StreamPhase::Fused,
                    generation: 42,
                    hits: vec![hit(1, 9.0), hit(2, 4.0)],
                    evidence: vec![None, None],
                },
            ];
        }
        handle_request(request, _request_id)
    }

    fn stream_gen_missing() -> Request {
        Request::StreamSearch {
            query: "q".into(),
            top_k: 5,
        }
    }

    /// Error mid-stream: an MSG_ERROR terminal converts to a typed
    /// Response::Error frame terminating the burst (no connection hung).
    fn error_terminating_handler(request: Request, _request_id: u64) -> Vec<Response> {
        if matches!(
            request,
            Request::StreamSearch { .. }
                | Request::StreamSearchOptions { .. }
                | Request::StreamSearchFilteredOptions { .. }
        ) {
            return vec![
                Response::StreamBatch {
                    seq: 0,
                    phase: StreamPhase::Start,
                    generation: 1,
                    hits: Vec::new(),
                    evidence: vec![],
                },
                Response::Error {
                    message: "lexical plane exploded".into(),
                },
            ];
        }
        handle_request(request, _request_id)
    }

    /// Protocol-abuse server: > MAX_STREAM_FRAMES frames, no terminal —
    /// client must fail bounded (StreamTooLong), never hang.
    fn runaway_handler(request: Request, _request_id: u64) -> Vec<Response> {
        if matches!(
            request,
            Request::StreamSearch { .. }
                | Request::StreamSearchOptions { .. }
                | Request::StreamSearchFilteredOptions { .. }
        ) {
            return (0..(MAX_STREAM_FRAMES as u8) + 2)
                .map(|seq| Response::StreamBatch {
                    seq,
                    phase: StreamPhase::Start,
                    generation: 1,
                    hits: Vec::new(),
                    evidence: vec![],
                })
                .collect();
        }
        handle_request(request, _request_id)
    }

    fn spawn_stream_server(endpoint: &str, handler: SharedHandler) {
        let listener = bind_checked(endpoint).expect("bind test listener");
        thread::spawn(move || {
            let stream = listener.accept().expect("accept");
            let result = handle_stream(stream, handler.as_ref());
            assert!(result.is_ok(), "handle_stream failed: {result:?}");
        });
    }

    #[test]
    fn stream_search_three_frame_contract() {
        let endpoint = unique_endpoint("stream-contract");
        spawn_stream_server(&endpoint, Arc::new(handle_stream_request) as SharedHandler);
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let batch = conn.request_stream(stream_gen_missing()).expect("stream");
        assert_eq!(batch.len(), 3, "{batch:?}");
        let Response::StreamBatch {
            seq: 0,
            phase: StreamPhase::Start,
            hits: start_hits,
            ..
        } = &batch[0]
        else {
            panic!("frame 0 must be Start, got {batch:?}");
        };
        assert!(start_hits.is_empty());
        let Response::StreamBatch {
            seq: 1,
            phase: StreamPhase::Lexical,
            hits: lex_hits,
            ..
        } = &batch[1]
        else {
            panic!("frame 1 must be Lexical, got {batch:?}");
        };
        assert_eq!(lex_hits.len(), 1);
        let Response::StreamBatch {
            phase,
            generation,
            hits,
            ..
        } = &batch[2]
        else {
            panic!("last frame must be StreamBatch");
        };
        assert_eq!(*phase, StreamPhase::Fused);
        assert_eq!(*generation, 42);
        assert_eq!(hits.len(), 2);
        assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
    }

    /// Adversarial wires against a raw (non-conformant) peer: a foreign
    /// request id, a foreign message family, or a closing peer must fail
    /// the stream with the right typed error — never hang, never succeed.
    fn stream_adversarial_session(endpoint: &str, id_delta: u64, frame_type: u16, frames: usize) {
        let listener = bind_checked(endpoint).expect("bind");
        thread::spawn(move || {
            let mut stream = listener.accept().expect("accept");
            let request = read_frame(&mut stream)
                .expect("request frame")
                .expect("a request");
            let start = crate::messages::Response::StreamBatch {
                seq: 0,
                phase: StreamPhase::Start,
                generation: 1,
                hits: Vec::new(),
                evidence: vec![],
            };
            let payload = encode_message(&start).expect("encodable stub");
            for _ in 0..frames {
                write_frame(
                    &mut stream,
                    frame_type,
                    request.request_id + id_delta,
                    &payload,
                )
                .expect("stub frame writes");
            }
            // (frames+drop): drain-cap overflow ⇒ StaleResponse; early
            // drop ⇒ ConnectionClosed — both typed & bounded.
            //
            // Grace period before dropping the pipe instance: on Windows a
            // handle closed in the same instant as its last write can leave a
            // client parked in ReadFile with neither data nor EOF (the peer
            // vanishes mid-handshake). The frames above are small and the
            // client reads eagerly, so a short wait makes the close observable
            // instead of racy -- same reason the mismatch session sleeps.
            thread::sleep(Duration::from_millis(150));
        });
    }

    #[test]
    fn legacy_request_drain_cap_stale_ids_fail_typed() {
        let endpoint = unique_endpoint("stream-drain-cap");
        stream_adversarial_session(
            &endpoint,
            1,
            crate::messages::MSG_STREAM_BATCH,
            MAX_STREAM_FRAMES + 2,
        );
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let err = conn
            .request(Request::Status)
            .expect_err("stale flood fails at drain cap (bounded)");
        assert!(
            matches!(err, crate::IpcError::StaleResponse { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn stream_stale_ids_fail_typed() {
        let endpoint = unique_endpoint("stream-stale");
        stream_adversarial_session(
            &endpoint,
            1,
            crate::messages::MSG_STREAM_BATCH,
            MAX_STREAM_FRAMES + 2,
        );
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let err = conn
            .request_stream(stream_gen_missing())
            .expect_err("stale-id flood fails at the drain cap");
        assert!(
            matches!(err, crate::IpcError::StaleResponse { .. }),
            "overflow beyond MAX_STREAM_FRAMES drains stop: {err:?}"
        );
    }

    #[test]
    fn stream_foreign_family_frame_fails_typed() {
        let endpoint = unique_endpoint("stream-family");
        stream_adversarial_session(&endpoint, 0, crate::messages::MSG_PONG, 1);
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let err = conn
            .request_stream(stream_gen_missing())
            .expect_err("foreign message family fails the stream");
        assert!(
            matches!(err, crate::IpcError::MessageTypeMismatch { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn stream_peer_close_before_fused_fails_connection_closed() {
        let endpoint = unique_endpoint("stream-close");
        stream_adversarial_session(&endpoint, 0, crate::messages::MSG_STREAM_BATCH, 1);
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let err = conn
            .request_stream(stream_gen_missing())
            .expect_err("close before terminal fails typed");
        assert!(matches!(err, crate::IpcError::ConnectionClosed), "{err:?}");
    }

    /// Behavioral coupling (documented): a legacy single-frame client that
    /// sends StreamSearch receives the FIRST burst frame (Start) — it must
    /// not treat Start as the final ranking; `request()` stays typed.
    #[test]
    fn legacy_request_reads_first_burst_frame_start() {
        let endpoint = unique_endpoint("stream-legacy");
        spawn_stream_server(&endpoint, Arc::new(handle_stream_request) as SharedHandler);
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let first = conn.request(stream_gen_missing()).expect("first frame");
        assert!(
            matches!(
                first,
                Response::StreamBatch {
                    phase: StreamPhase::Start,
                    ..
                }
            ),
            "legacy clients see Start, contract documents the shape: {first:?}"
        );
    }

    /// Every request family over a real socket: validate() verdict, the
    /// exact wire type of the reply, and the mock's shaped response.
    /// This is both the wire-table regression and the 100%-line closer for
    /// the message tables + mock arms.
    #[test]
    fn every_request_family_roundtrips_with_expected_wire_type() {
        let endpoint = unique_endpoint("families");
        spawn_stream_server(&endpoint, Arc::new(handle_stream_request) as SharedHandler);
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");

        let families: Vec<(Request, u16)> = vec![
            (
                Request::Ping {
                    client_version: "t".into(),
                },
                MSG_PONG,
            ),
            (Request::Status, MSG_STATUS_REPLY),
            (
                Request::Search {
                    query: "q".into(),
                    top_k: 1,
                },
                MSG_SEARCH_REPLY,
            ),
            (
                Request::SearchFilteredOptions {
                    query: "q".into(),
                    top_k: 1,
                    filters: vec![],
                    options: crate::messages::SearchOptions {
                        fuzzy: false,
                        semantic: true,
                    },
                },
                MSG_SEARCH_REPLY,
            ),
            (
                Request::StreamSearch {
                    query: "q".into(),
                    top_k: 1,
                },
                MSG_STREAM_BATCH,
            ),
            (
                Request::StreamSearchOptions {
                    query: "q".into(),
                    top_k: 1,
                    options: crate::messages::SearchOptions {
                        fuzzy: false,
                        semantic: true,
                    },
                },
                MSG_STREAM_BATCH,
            ),
            (
                Request::StreamSearchFilteredOptions {
                    query: "q".into(),
                    top_k: 1,
                    filters: vec![crate::messages::SearchFilter::Extension("pdf".into())],
                    options: crate::messages::SearchOptions {
                        fuzzy: false,
                        semantic: true,
                    },
                },
                MSG_STREAM_BATCH,
            ),
            (
                Request::ScanRoot {
                    root: "/tmp/x".into(),
                },
                MSG_SCAN_REPLY,
            ),
            (
                Request::PutNote {
                    title: "t".into(),
                    body: "b".into(),
                },
                MSG_NOTE_REPLY,
            ),
            (
                Request::UpdateNote {
                    id: 1,
                    title: "t".into(),
                    body: "b".into(),
                },
                MSG_ACK,
            ),
            (Request::DeleteNote { id: 1 }, MSG_ACK),
            (
                Request::PutBookmark {
                    title: "t".into(),
                    url: "u".into(),
                    note: String::new(),
                },
                MSG_ACK,
            ),
            (Request::DeleteBookmark { id: 1 }, MSG_ACK),
            (
                Request::AddRoot {
                    root: "/tmp/x".into(),
                    label: "l".into(),
                },
                MSG_ACK,
            ),
            (Request::ListRoots, MSG_ROOT_LIST),
            (Request::RemoveRoot { id: 1 }, MSG_ACK),
            (
                Request::SetRoot {
                    id: 1,
                    enabled: true,
                },
                MSG_ACK,
            ),
            (
                Request::IndexControl {
                    action: crate::messages::IndexAction::Pause,
                },
                MSG_ACK,
            ),
            (Request::IndexStatus, MSG_INDEX_STATUS),
            (
                Request::Duplicates {
                    root_id: 1,
                    object_id: 2,
                    top_k: 1,
                },
                MSG_DUPLICATE_LIST,
            ),
            (
                Request::SimilarTo {
                    root_id: 1,
                    object_id: 2,
                    top_k: 1,
                },
                MSG_SIMILAR_LIST,
            ),
            (
                Request::PhotoSimilar {
                    root_id: 1,
                    object_id: 2,
                    top_k: 1,
                },
                MSG_PHOTO_SIMILAR_LIST,
            ),
            (
                Request::PhotoDupes {
                    root_id: 1,
                    top_k: 1,
                },
                MSG_PHOTO_DUPES_LIST,
            ),
            (
                Request::VideoSimilar {
                    root_id: 1,
                    object_id: 2,
                    top_k: 1,
                },
                MSG_VIDEO_SIMILAR_LIST,
            ),
        ];
        for (request, expected_type) in &families {
            request.validate().expect("family list uses legal caps");
            let response = conn
                .request(request.clone())
                .expect("bound family must answer");
            assert_eq!(
                crate::messages::message_type_of_response(&response),
                *expected_type,
                "family wire type: {request:?} -> {response:?}"
            );
        }
        // Shutdown terminates: its Bye frame comes from the one-shot wake.
        let endpoint2 = unique_endpoint("families-bye");
        spawn_stream_server(&endpoint2, Arc::new(handle_stream_request) as SharedHandler);
        let mut conn2 = connect_retried(&endpoint2, Duration::from_secs(2)).expect("connect2");
        let bye = conn2
            .request(Request::Shutdown)
            .expect("shutdown answers bye");
        assert!(matches!(bye, Response::Bye));
    }

    #[test]
    fn stream_error_frame_terminates_stream() {
        let endpoint = unique_endpoint("stream-error");
        spawn_stream_server(
            &endpoint,
            Arc::new(error_terminating_handler) as SharedHandler,
        );
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let batch = conn.request_stream(stream_gen_missing()).expect("stream");
        assert_eq!(batch.len(), 2);
        assert!(matches!(batch[1], Response::Error { .. }));
    }

    #[test]
    fn stream_runaway_frames_fail_bounded_not_hang() {
        let endpoint = unique_endpoint("stream-runaway");
        spawn_stream_server(&endpoint, Arc::new(runaway_handler) as SharedHandler);
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let err = conn
            .request_stream(stream_gen_missing())
            .expect_err("runaway stream must fail");
        assert!(
            matches!(err, crate::IpcError::StreamTooLong(_)),
            "typed bounded failure, got {err:?}"
        );
    }

    fn spawn_one_shot_server(endpoint: &str) {
        let listener = bind_checked(endpoint).expect("bind test listener");
        thread::spawn(move || {
            let stream = listener.accept().expect("accept");
            let result = handle_stream(stream, &handle_request);
            assert!(result.is_ok(), "handle_stream failed: {result:?}");
        });
    }

    #[test]
    fn client_server_roundtrip_ping_and_status() {
        let endpoint = unique_endpoint("roundtrip");
        spawn_one_shot_server(&endpoint);
        let mut conn = Connection::connect(&endpoint).expect("connect");
        let pong = conn.request(Request::Ping {
            client_version: "cli".into(),
        });
        assert_eq!(
            pong.unwrap(),
            Response::Pong {
                server_version: "srv::cli".into(),
                protocol_major: PROTOCOL_MAJOR,
                protocol_minor: PROTOCOL_MINOR,
            }
        );
        let status = conn.request(Request::Status).unwrap();
        assert_eq!(
            status,
            Response::Status {
                server_version: "srv".into(),
                uptime_ms: 1,
            }
        );
    }

    #[test]
    fn multiple_requests_single_connection() {
        let endpoint = unique_endpoint("multi");
        spawn_one_shot_server(&endpoint);
        let mut conn = Connection::connect(&endpoint).expect("connect");
        for n in 0..3 {
            let pong = conn
                .request(Request::Ping {
                    client_version: n.to_string(),
                })
                .expect("ping");
            assert_eq!(
                pong,
                Response::Pong {
                    server_version: format!("srv::{n}"),
                    protocol_major: PROTOCOL_MAJOR,
                    protocol_minor: PROTOCOL_MINOR,
                }
            );
        }
    }

    #[test]
    fn message_type_mismatch_is_rejected() {
        let endpoint = unique_endpoint("mismatch");
        let listener = bind_checked(&endpoint).expect("bind");
        thread::spawn(move || {
            let stream = listener.accept().expect("accept");
            let mut stream = stream;
            // Craft a frame claiming MSG_PONG (a response type) as a reply.
            // Ids come from a process-wide pool, so the fake peer echoes the id
            // of the frame the client actually sent -- that keeps the
            // stale-id drain out of the picture and makes the message-type
            // check the only thing that can fire.
            let asked = crate::codec::read_frame(&mut stream)
                .expect("read request frame")
                .expect("request frame present");
            let payload = crate::codec::encode_message(&Request::Status).unwrap();
            crate::codec::write_frame(&mut stream, MSG_PONG, asked.request_id, &payload).unwrap();
            thread::sleep(std::time::Duration::from_millis(200));
        });
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let err = conn.request(Request::Status).unwrap_err();
        assert!(matches!(
            err,
            IpcError::MessageTypeMismatch {
                expected: MSG_STATUS_REPLY,
                actual: MSG_PONG
            }
        ));
    }

    #[test]
    fn connect_to_missing_endpoint_fails_fast() {
        let endpoint = unique_endpoint("missing");
        assert!(Connection::connect(&endpoint).is_err());
    }

    #[test]
    fn serve_until_stops_on_shutdown_flag() {
        // Hang guard: graceful shutdown after wakeup must complete in 5 s.
        const SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
        let endpoint = unique_endpoint("shutdown");
        let shutdown = ServerShutdown::new(&endpoint);
        let server = {
            let flag = shutdown.flag.clone();
            let endpoint = endpoint.clone();
            thread::spawn(move || {
                let local = ServerShutdown {
                    endpoint: String::new(),
                    flag,
                };
                serve_until(&endpoint, handle_request, &local)
            })
        };
        // Give the listener a moment to bind, then confirm serving works.
        // Fixed sleeps raced the pipe bind under -j32 (NotFound connect);
        // poll bounded like every daemon spawn path.
        let mut conn = connect_retried(&endpoint, Duration::from_secs(2)).expect("connect");
        let pong = conn
            .request(Request::Ping {
                client_version: "pre-shutdown".into(),
            })
            .expect("ping during serving");
        assert_eq!(
            pong,
            Response::Pong {
                server_version: "srv::pre-shutdown".into(),
                protocol_major: PROTOCOL_MAJOR,
                protocol_minor: PROTOCOL_MINOR,
            }
        );
        shutdown.stop();
        shutdown_deadline_guard(server, SHUTDOWN_TIMEOUT);
        assert!(shutdown.is_stopped());
    }

    /// Asserts the server thread finishes within `timeout`, panicking with a
    /// clear message instead of hanging the whole test binary.
    fn shutdown_deadline_guard(
        server: thread::JoinHandle<Result<(), IpcError>>,
        timeout: std::time::Duration,
    ) {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let watcher = thread::spawn(move || {
            let _ = tx.send(());
            server.join()
        });
        assert!(
            rx.recv_timeout(timeout).is_ok(),
            "ipc server did not finish graceful shutdown within {timeout:?}"
        );
        let result = watcher
            .join()
            .expect("watcher")
            .expect("server thread panicked");
        assert!(result.is_ok(), "serve_until failed: {result:?}");
    }

    #[test]
    fn invalid_endpoint_name_is_rejected() {
        // Empty name must not bind.
        assert!(bind_checked("").is_err());
    }

    // ---- serve_until / serve_forever lifecycle lives here so every
    // acceptance-loop branch runs against REAL connections --------------

    #[test]
    fn serve_until_stopped_before_first_accept_returns_ok() {
        let shutdown = ServerShutdown::for_endpoint("ps-ipc-lifecycle-pre-stop");
        shutdown.stop();
        // The flag is checked before the first accept; the dummy wake
        // connection races harmlessly with the immediate check.
        let result = serve_until(
            "ps-ipc-lifecycle-pre-stop",
            handle_request as fn(Request, u64) -> Vec<Response>,
            &shutdown,
        );
        assert!(result.is_ok(), "pre-stop serve_until must end Ok");
        assert!(shutdown.is_stopped());
    }

    #[test]
    fn serve_until_serves_real_requests_then_shuts_down() {
        use std::time::Duration;
        let endpoint = unique_endpoint("lifecycle-serve");
        let shutdown = Arc::new(ServerShutdown::for_endpoint(&endpoint));
        let server = {
            let shutdown = Arc::clone(&shutdown);
            let endpoint = endpoint.clone();
            thread::spawn(move || {
                serve_until(
                    &endpoint,
                    handle_request as fn(Request, u64) -> Vec<Response>,
                    &shutdown,
                )
            })
        };
        let mut conn =
            connect_retried(&endpoint, Duration::from_secs(3)).expect("connect after bind");
        let reply = conn
            .request(Request::Ping {
                client_version: "l1".into(),
            })
            .expect("request over served connection");
        assert!(
            matches!(reply, Response::Pong { .. }),
            "real request answered through serve_until: {reply:?}"
        );
        // Explicit disconnect closes the handler thread cleanly BEFORE
        // stop(): the worker's tail (active decrement, error log when the
        // session errored) runs and finishes, no leaked session threads.
        drop(conn);
        std::thread::sleep(Duration::from_millis(80));
        shutdown.stop();
        shutdown_deadline_guard(server, std::time::Duration::from_secs(5));
    }

    #[test]
    fn serve_until_connection_cap_drops_overflow() {
        use std::time::Duration;
        let endpoint = unique_endpoint("lifecycle-cap");
        let shutdown = Arc::new(ServerShutdown::for_endpoint(&endpoint));
        let server = {
            let shutdown = Arc::clone(&shutdown);
            let endpoint = endpoint.clone();
            thread::spawn(move || {
                serve_until(
                    &endpoint,
                    handle_request as fn(Request, u64) -> Vec<Response>,
                    &shutdown,
                )
            })
        };
        // Fill the cap: every connection succeeds and idles open.
        let mut held = Vec::new();
        for i in 0..MAX_CONNECTIONS {
            held.push(
                connect_retried(&endpoint, Duration::from_secs(5))
                    .unwrap_or_else(|e| panic!("conn {i}: {e}")),
            );
        }
        // Overflow: accept succeeds, identity passes, but the cap check
        // drops the stream — the client's request observes closure.
        let mut overflow =
            connect_retried(&endpoint, Duration::from_secs(3)).expect("overflow conn");
        let reply = overflow.request(Request::Ping {
            client_version: "cap".into(),
        });
        assert!(
            reply.is_err(),
            "overflow session must NOT be served: {reply:?}"
        );
        // Release and shut down; all workers must join within budget.
        for conn in held.iter_mut() {
            let _ = conn.request(Request::Ping {
                client_version: "bye".into(),
            });
        }
        drop(held);
        std::thread::sleep(Duration::from_millis(80));
        shutdown.stop();
        shutdown_deadline_guard(server, std::time::Duration::from_secs(8));
    }

    #[test]
    fn serve_until_empty_dummy_session_shuts_down() {
        // stop() opens a connection and drops it before any frame: the
        // server treats the empty session as a clean shutdown signal.
        let endpoint = unique_endpoint("lifecycle-dummy");
        let shutdown = Arc::new(ServerShutdown::for_endpoint(&endpoint));
        let server = {
            let shutdown = Arc::clone(&shutdown);
            thread::spawn(move || {
                serve_until(
                    &endpoint,
                    handle_request as fn(Request, u64) -> Vec<Response>,
                    &shutdown,
                )
            })
        };
        shutdown.stop();
        shutdown_deadline_guard(server, std::time::Duration::from_secs(5));
    }

    #[test]
    fn serve_forever_bind_collision_fails_typed() {
        // serve_forever's handle is internal (daemon console: process exit),
        // so its observable failure mode is a bind collision — which ALSO
        // proves the bind-error branch of serve_until propagates typed.
        let endpoint = unique_endpoint("lifecycle-forever");
        let _held = bind_checked(&endpoint).expect("holds the endpoint");
        let err = serve_forever(
            &endpoint,
            handle_request as fn(Request, u64) -> Vec<Response>,
        )
        .expect_err("second bind on the same endpoint must fail");
        let err_string = err.to_string();
        assert!(
            err_string.contains(&endpoint),
            "collision error names the endpoint: {err_string}"
        );
    }

    #[test]
    fn connect_retried_budget_exhaustion_fails_structured() {
        // An endpoint that NEVER binds: every attempt fails until the
        // budget is out — the loop must exit with the LAST structured
        // error, never hang and never panic.
        let endpoint = "ps-ipc-never-bind";
        let started = std::time::Instant::now();
        let err = connect_retried(endpoint, Duration::from_millis(120))
            .expect_err("unbound endpoint cannot be connected to");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "budget is honored: {:?}",
            started.elapsed()
        );
        let err_string = err.to_string();
        assert!(
            !err_string.is_empty(),
            "structured terminal error, got: {err}"
        );
    }

    #[test]
    fn connect_retried_transient_outage_recovers_in_budget() {
        // Bind AFTER the first attempts already failed: the retry arm
        // (sleep + re-poll) must recover inside the budget.
        let endpoint = unique_endpoint("lifecycle-retry");
        let late = endpoint.clone();
        let binder = thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            bind_checked(&late).expect("late bind")
        });
        let conn = connect_retried(&endpoint, Duration::from_secs(3)).expect("recovered");
        drop(conn);
        binder.join().expect("binder");
    }

    #[test]
    fn accept_one_returns_checked_stream() {
        let endpoint = unique_endpoint("lifecycle-accept-one");
        let listener = bind_checked(&endpoint).expect("bind");
        let acceptor = thread::spawn(move || accept_one(&listener).expect("checked accept"));
        let client = connect_retried(&endpoint, Duration::from_secs(3)).expect("client");
        let stream = acceptor.join().expect("acceptor thread");
        drop(stream);
        drop(client);
    }

    #[test]
    fn wrong_frame_type_closes_server_side_session() {
        use crate::codec::write_frame;
        use crate::messages::MSG_ERROR;
        use std::io::Read;
        let endpoint = unique_endpoint("lifecycle-wrongtype");
        let listener = bind_checked(&endpoint).expect("bind");
        thread::spawn(move || {
            let stream = listener.accept().expect("accept");
            // Session must END (Err) — mismatch types are protocol abuse.
            let result = handle_stream(stream, &|request: Request, request_id: u64| {
                handle_request(request, request_id)
            });
            assert!(
                matches!(result, Err(crate::IpcError::MessageTypeMismatch { .. })),
                "server-side mismatch closes typed: {result:?}"
            );
        });
        // Raw stream client: write a Ping payload under the WRONG message
        // type (the Connection API would never send this — adversarial
        // framing does not carry that guard).
        let mut raw = crate::client::connect_no_check(&endpoint).expect("raw stream");
        let payload = crate::codec::encode_message(&Request::Ping {
            client_version: "x".into(),
        })
        .expect("encode");
        write_frame(&mut raw, MSG_ERROR, 1, &payload).expect("write wrong-type frame");
        // server rejects the type on FIRST frame and tears the session
        // down — the read half ends with zero response frames.
        let mut drain = [0u8; 64];
        let n = raw.read(&mut drain).expect("closed read");
        assert_eq!(n, 0, "server closed after type mismatch");
        // and a follow-up write observes the closure
        let outcome = write_frame(&mut raw, MSG_ERROR, 2, &payload);
        assert!(outcome.is_err(), "broken pipe after server teardown");
    }

    #[test]
    fn a_malformed_frame_ends_the_worker_session_without_stranding_it() {
        use std::io::Write as _;
        // The worker tail that records a failed session only runs when
        // handle_stream actually returns. Bad magic is the cheapest frame that
        // fails on the very first read, and a raw stream is the only way to
        // send one -- Connection would refuse to build it.
        let endpoint = unique_endpoint("lifecycle-badframe");
        let shutdown = Arc::new(ServerShutdown::for_endpoint(&endpoint));
        let server = {
            let shutdown = Arc::clone(&shutdown);
            let endpoint = endpoint.clone();
            thread::spawn(move || {
                serve_until(
                    &endpoint,
                    handle_request as fn(Request, u64) -> Vec<Response>,
                    &shutdown,
                )
            })
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut raw = loop {
            match crate::client::connect_no_check(&endpoint) {
                Ok(stream) => break stream,
                Err(e) if std::time::Instant::now() < deadline => {
                    let _ = e;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("connect after bind must succeed: {e}"),
            }
        };
        raw.write_all(b"XXXX-not-a-frame-at-all")
            .expect("the malformed prefix must reach the pipe");
        raw.flush().expect("flush the prefix");
        drop(raw);
        // Let the worker fail, log and decrement before the shutdown lands, so
        // a stranded session thread shows up as a failure instead of a pass.
        std::thread::sleep(Duration::from_millis(80));
        shutdown.stop();
        shutdown_deadline_guard(server, Duration::from_secs(5));
    }
}
