//! IpcClient — background workers that own all named-pipe traffic to the
//! query daemon (GUI authority doc §5: the GUI is a separate process and the
//! UI thread never blocks on IPC).
//!
//! Two workers share one reply channel:
//!
//! - the search worker keeps one long-lived connection, runs `StreamSearch`
//!   only, and forwards every frame the moment it lands together with the wire
//!   request id, so a superseded query can be cancelled (§8.5: a stale query
//!   or a slow semantic phase must never delay the fresh first batch);
//! - the auxiliary worker opens one connection per job for everything else
//!   (thumbs, preview, status, roots, cancels), so a slow search never queues
//!   a thumbnail behind it.
//!
//! Replies are pumped by the App on repaint via `try_recv`, and every answer
//! is accompanied by an event-driven UI wake (`start_with_wake`) so a batch
//! becomes visible on arrival rather than on the next drain tick.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};

use ps_ipc::Request;
use ps_ipc::client::is_stream_terminal;

/// How a job is read back from the daemon; also the worker routing key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// One response frame (ordinary request/response).
    One,
    /// The start→lexical→fused frame burst of `StreamSearch`.
    Stream,
}

/// A request sent to a worker. `tag` is the App-side correlation id.
///
/// `epoch` orders search jobs only (the App's query generation): the search
/// worker drops queued searches whose epoch is already superseded, because a
/// query nobody waits for must not delay the fresh one (§8.5). Auxiliary
/// jobs leave it at 0.
#[derive(Debug)]
pub struct Job {
    pub tag: u64,
    pub epoch: u64,
    pub request: Request,
}

/// Typed reply handed back to the App (no string-parsing of errors).
#[derive(Debug)]
pub enum JobReply {
    One {
        tag: u64,
        result: Result<Response, String>,
    },
    /// A search stream started; `request_id` is the wire id the App needs to
    /// cancel it when a newer query supersedes it (§8.5).
    StreamStarted { tag: u64, request_id: u64 },
    /// One frame of a search stream, handed over as soon as it arrives.
    /// `terminal` means nothing more follows for this tag: the fused batch, a
    /// typed error, or a stream that never started.
    Stream {
        tag: u64,
        result: Result<Response, String>,
        terminal: bool,
    },
}

pub use ps_ipc::Response;

/// Bounded in-flight guard for auxiliary jobs (bounded queues, AGENTS.md §36).
pub const MAX_IN_FLIGHT: usize = 64;

/// Search queue depth. The App keeps exactly one search in flight and cancels
/// it when superseded, so one running plus a couple queued is the honest
/// bound; anything deeper is a UI bug, not a backlog to absorb.
pub const MAX_SEARCH_QUEUED: usize = 4;

/// Tag for fire-and-forget traffic the App never correlates: the pending table
/// starts at tag 1, so replies tagged 0 fall through it by design.
pub const CANCEL_TAG: u64 = 0;

/// Event-driven wake for a reply that has just landed, so the UI asks for its
/// own repaint instead of noticing the batch on the next poll tick.
type Wake = Arc<dyn Fn() + Send + Sync + 'static>;

#[derive(Debug)]
pub struct IpcClient {
    aux_tx: SyncSender<Job>,
    search_tx: SyncSender<Job>,
    rx: Receiver<JobReply>,
}

impl IpcClient {
    /// Spawns both background workers and returns the client handle.
    ///
    /// `wake` is the event-driven UI channel (see [`Replier::push`]): every
    /// answer pushes one repaint, so a batch is visible on arrival instead of
    /// on the next drain tick. `None` keeps a poll-only client, which is what
    /// the tests use.
    pub fn start_with_wake(endpoint: String, wake: Option<Wake>) -> Self {
        // Bounded queues (AGENTS.md §36): `send` uses try_send and returns
        // false when a queue is full, so the UI thread never blocks on IPC.
        let (aux_tx, aux_rx) = mpsc::sync_channel(MAX_IN_FLIGHT);
        let (search_tx, search_rx) = mpsc::sync_channel(MAX_SEARCH_QUEUED);
        let (reply_tx, reply_rx) = mpsc::channel();
        let search_endpoint = endpoint.clone();
        let search_replier = Replier::new(reply_tx.clone(), wake.clone());
        std::thread::Builder::new()
            .name("ps-gui-ipc-search".into())
            .spawn(move || search_worker(search_endpoint, search_rx, search_replier))
            .expect("spawn gui ipc search worker");
        let replier = Replier::new(reply_tx, wake);
        std::thread::Builder::new()
            .name("ps-gui-ipc".into())
            .spawn(move || aux_worker(endpoint, aux_rx, replier))
            .expect("spawn gui ipc worker");
        Self {
            aux_tx,
            search_tx,
            rx: reply_rx,
        }
    }

    /// Bounded enqueue (`try_send`) routed by kind: search streams get their
    /// own worker, everything else the auxiliary one. Returns false when the
    /// queue is full or the worker is gone — the UI thread never blocks.
    pub fn send(&self, tag: u64, kind: JobKind, request: Request) -> bool {
        let tx = match kind {
            JobKind::One => &self.aux_tx,
            JobKind::Stream => &self.search_tx,
        };
        tx.try_send(Job {
            tag,
            epoch: 0,
            request,
        })
        .is_ok()
    }

    /// Enqueues a search stream carrying the App's query generation, which is
    /// what lets the worker skip queries that are already stale.
    pub fn send_search(&self, tag: u64, request: Request, epoch: u64) -> bool {
        self.search_tx
            .try_send(Job {
                tag,
                epoch,
                request,
            })
            .is_ok()
    }

    /// Asks the daemon to stop a superseded search (§8.5). It rides the
    /// auxiliary channel on purpose: the search connection is mid-stream and
    /// the daemon reads one frame per connection at a time, so a cancel only
    /// takes effect when it arrives over a *different* connection.
    pub fn cancel_search(&self, request_id: u64) -> bool {
        self.aux_tx
            .try_send(Job {
                tag: CANCEL_TAG,
                epoch: 0,
                request: Request::CancelSearch { request_id },
            })
            .is_ok()
    }

    /// Non-blocking drain of completed replies.
    pub fn try_recv(&self) -> Option<JobReply> {
        self.rx.try_recv().ok()
    }
}

/// One worker's reply channel together with the UI wake that belongs to it.
///
/// The wake is the point: a reply that only becomes visible on the next drain
/// tick costs a whole poll quantum of measured latency, which is how scenario Z
/// charged 20-50 ms of its 100 ms first-batch budget to the search timer while
/// the daemon itself answered in 4-6 ms (`ps benchmark` p50 on the dogfood
/// index).
struct Replier {
    tx: Sender<JobReply>,
    wake: Option<Wake>,
}

impl Replier {
    fn new(tx: Sender<JobReply>, wake: Option<Wake>) -> Self {
        Self { tx, wake }
    }

    /// Pushes one answer and wakes the UI waiting for it. False means the App
    /// is gone, which is the worker's cue to stop.
    fn push(&self, reply: JobReply) -> bool {
        if self.tx.send(reply).is_err() {
            return false;
        }
        if let Some(wake) = &self.wake {
            wake();
        }
        true
    }
}

fn aux_worker(endpoint: String, rx: Receiver<Job>, replier: Replier) {
    while let Ok(job) = rx.recv() {
        let reply = match run_one(&endpoint, &job.request) {
            Ok(response) => JobReply::One {
                tag: job.tag,
                result: Ok(response),
            },
            Err(e) => JobReply::One {
                tag: job.tag,
                result: Err(e.to_string()),
            },
        };
        if !replier.push(reply) {
            break; // App gone
        }
    }
}

/// Search worker: one connection for the worker lifetime, one stream at a
/// time, each frame forwarded the instant it arrives.
///
/// Reusing the connection is safe because `handle_stream` serialises requests
/// per connection, and it is what keeps a keystroke-rate query stream from
/// paying a pipe connect per search (§8.5 first-batch budget).
fn search_worker(endpoint: String, rx: Receiver<Job>, replier: Replier) {
    let mut idle: Option<ps_ipc::Connection> = None;
    while let Ok(job) = rx.recv() {
        // Drop queued searches a newer query already replaced (§8.5): running them
        // would only push the batch the UI waits for further into the future.
        // A skipped job never reached the daemon, so it needs no cancel.
        let mut job = job;
        while let Ok(newer) = rx.try_recv() {
            if newer.epoch > job.epoch {
                job = newer;
            }
        }
        let tag = job.tag;
        let mut connection = match open(&mut idle, &endpoint) {
            Ok(connection) => connection,
            Err(message) => {
                if !replier.push(JobReply::Stream {
                    tag,
                    result: Err(message),
                    terminal: true,
                }) {
                    return;
                }
                continue;
            }
        };
        let request_id = match connection.begin_stream(job.request) {
            Ok(request_id) => request_id,
            Err(e) => {
                // The write failed, so the pipe is not reusable: drop it and
                // let the next job reconnect.
                drop(connection);
                if !replier.push(JobReply::Stream {
                    tag,
                    result: Err(e.to_string()),
                    terminal: true,
                }) {
                    return;
                }
                continue;
            }
        };
        // No wake for a stream that has only started: it carries nothing the UI
        // paints, and the first frame behind it wakes the App anyway.
        if replier
            .tx
            .send(JobReply::StreamStarted { tag, request_id })
            .is_err()
        {
            return;
        }
        let mut frames = 0usize;
        let mut reusable = true;
        loop {
            frames += 1;
            match connection.read_stream_batch(request_id) {
                Ok(Some(response)) => {
                    // Bounded even against a daemon that never sends Fused.
                    let terminal =
                        is_stream_terminal(&response) || frames >= ps_ipc::MAX_STREAM_FRAMES;
                    if !replier.push(JobReply::Stream {
                        tag,
                        result: Ok(response),
                        terminal,
                    }) {
                        return;
                    }
                    if terminal {
                        break;
                    }
                }
                Ok(None) => {
                    reusable = false;
                    if !replier.push(JobReply::Stream {
                        tag,
                        result: Err("search stream closed by peer".into()),
                        terminal: true,
                    }) {
                        return;
                    }
                    break;
                }
                Err(e) => {
                    reusable = false;
                    if !replier.push(JobReply::Stream {
                        tag,
                        result: Err(e.to_string()),
                        terminal: true,
                    }) {
                        return;
                    }
                    break;
                }
            }
        }
        idle = reusable.then_some(connection);
    }
}

/// Hands out the worker's connection, reconnecting after a drop.
fn open(
    idle: &mut Option<ps_ipc::Connection>,
    endpoint: &str,
) -> Result<ps_ipc::Connection, String> {
    if let Some(connection) = idle.take() {
        return Ok(connection);
    }
    ps_ipc::Connection::connect(endpoint).map_err(|e| e.to_string())
}

fn run_one(endpoint: &str, request: &Request) -> Result<Response, ps_ipc::IpcError> {
    let mut conn = ps_ipc::Connection::connect(endpoint)?;
    conn.request(request.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spawns a detached loopback IPC server and blocks until it accepts
    /// connections. The server runs on its own thread (never joined here, so
    /// the test cannot deadlock); `shutdown.stop()` ends it. `ServerShutdown`
    /// is shared via `Arc` because it is not `Clone` and lives past spawn.
    fn loopback_server(
        handler: impl Fn(Request, u64) -> Vec<Response> + Send + Sync + 'static,
    ) -> (String, std::sync::Arc<ps_ipc::ServerShutdown>) {
        let endpoint = unique_endpoint();
        let shutdown = std::sync::Arc::new(ps_ipc::ServerShutdown::for_endpoint(&endpoint));
        let endpoint_thread = endpoint.clone();
        let shutdown_thread = shutdown.clone();
        std::thread::spawn(move || {
            let _ = ps_ipc::serve_until(&endpoint_thread, handler, shutdown_thread.as_ref());
        });
        let ready_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if ps_ipc::Connection::connect(&endpoint).is_ok() {
                break;
            }
            assert!(
                std::time::Instant::now() < ready_deadline,
                "ipc test server never became ready"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        (endpoint, shutdown)
    }

    /// Polls until the worker reports the wire request id for `tag` (bounded).
    /// The id is what the App needs to cancel a superseded search, so losing it
    /// is a real regression rather than an ignorable detail.
    fn wait_stream_started(client: &IpcClient, tag: u64, deadline_ms: u64) -> u64 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(deadline_ms);
        loop {
            if let Some(reply) = client.try_recv() {
                match reply {
                    JobReply::StreamStarted {
                        tag: got,
                        request_id,
                    } => {
                        assert_eq!(got, tag);
                        return request_id;
                    }
                    other => panic!("unexpected reply before stream start: {other:?}"),
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "stream start {tag} never arrived"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// Collects `(result, terminal)` pairs for `tag` until the terminal frame
    /// (bounded). A stream that fails before starting never reports an id and
    /// only yields frames, which is exactly what this helper asserts on.
    fn wait_stream_frames(
        client: &IpcClient,
        tag: u64,
        deadline_ms: u64,
    ) -> Vec<(Result<Response, String>, bool)> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(deadline_ms);
        let mut frames = Vec::new();
        loop {
            if let Some(reply) = client.try_recv() {
                match reply {
                    JobReply::Stream {
                        tag: got,
                        result,
                        terminal,
                    } => {
                        assert_eq!(got, tag);
                        frames.push((result, terminal));
                        if terminal {
                            return frames;
                        }
                    }
                    JobReply::StreamStarted { tag: got, .. } => assert_eq!(got, tag),
                    other => panic!("unexpected reply on stream {tag}: {other:?}"),
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "stream {tag} never reached a terminal frame"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn client_enqueues_and_receives_reply() {
        // Run a loopback server so the worker actually round-trips. A scoped
        // thread borrows the shutdown handle (ServerShutdown is not Clone) and
        // is joined implicitly when the scope exits.
        let endpoint = unique_endpoint();
        let shutdown = ps_ipc::ServerShutdown::for_endpoint(&endpoint);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _ = ps_ipc::serve_until(
                    &endpoint,
                    |req, _id| match req {
                        Request::Ping { .. } => vec![Response::Pong {
                            server_version: "t".into(),
                            protocol_major: 1,
                            protocol_minor: 0,
                        }],
                        _ => vec![Response::Error {
                            message: "unexpected".into(),
                        }],
                    },
                    &shutdown,
                );
            });
            // Wait until the server is actually accepting before the
            // single-shot worker dispatches, so it never races the bind
            // (a too-early connect fails with os error 2 on named pipes).
            let ready_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if ps_ipc::Connection::connect(&endpoint).is_ok() {
                    break;
                }
                assert!(
                    std::time::Instant::now() < ready_deadline,
                    "ipc test server never became ready"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let client = IpcClient::start_with_wake(endpoint.clone(), None);
            assert!(client.send(
                42,
                JobKind::One,
                Request::Ping {
                    client_version: "gui-test".into()
                }
            ));
            let mut got = None;
            for _ in 0..1000 {
                if let Some(JobReply::One { tag, result }) = client.try_recv() {
                    assert_eq!(tag, 42);
                    got = Some(result);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            match got {
                Some(Ok(Response::Pong { protocol_major, .. })) => assert_eq!(protocol_major, 1),
                other => panic!("expected Pong, got {other:?}"),
            }
            shutdown.stop();
        });
    }

    /// The whole point of the wake channel: an answer must be accompanied by a
    /// UI wake, otherwise the batch only becomes visible on the next drain tick
    /// and a 4-6 ms daemon answer costs the first batch a poll quantum.
    #[test]
    fn aux_answer_wakes_the_ui_exactly_once() {
        let (endpoint, shutdown) = loopback_server(|req, _id| match req {
            Request::Ping { .. } => vec![Response::Pong {
                server_version: "t".into(),
                protocol_major: 1,
                protocol_minor: 0,
            }],
            _ => vec![Response::Error {
                message: "unexpected".into(),
            }],
        });
        let wakes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&wakes);
        let client = IpcClient::start_with_wake(
            endpoint.clone(),
            Some(std::sync::Arc::new(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            })),
        );
        assert!(client.send(
            7,
            JobKind::One,
            Request::Ping {
                client_version: "gui-test".into()
            }
        ));
        let mut got = None;
        for _ in 0..4000 {
            if let Some(JobReply::One { tag, result }) = client.try_recv() {
                assert_eq!(tag, 7);
                got = Some(result);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            got.as_ref().is_some_and(|r| r.is_ok()),
            "expected Pong, got {got:?}"
        );
        // The wake is posted after the send, so wait for the count to catch up
        // rather than assuming it raced first; no further answer can arrive, so
        // the settled count is the honest one.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while wakes.load(std::sync::atomic::Ordering::Relaxed) < 1 {
            assert!(
                std::time::Instant::now() < deadline,
                "an answer landed with no UI wake"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            wakes.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "one answer is one wake"
        );
        shutdown.stop();
    }

    /// Each streamed batch wakes once, and the start frame - which carries
    /// nothing the UI paints - wakes not at all. Four wakes would mean the App
    /// pays for a pass that can only repaint the previous frame.
    #[test]
    fn stream_batches_wake_once_each_and_the_start_frame_does_not() {
        let (endpoint, shutdown) = loopback_server(|req, _id| match req {
            Request::StreamSearch { .. } => vec![
                Response::StreamBatch {
                    seq: 0,
                    phase: ps_ipc::StreamPhase::Start,
                    generation: 3,
                    hits: vec![],
                    evidence: vec![],
                },
                Response::StreamBatch {
                    seq: 1,
                    phase: ps_ipc::StreamPhase::Lexical,
                    generation: 3,
                    hits: vec![],
                    evidence: vec![],
                },
                Response::StreamBatch {
                    seq: 2,
                    phase: ps_ipc::StreamPhase::Fused,
                    generation: 3,
                    hits: vec![],
                    evidence: vec![],
                },
            ],
            _ => vec![Response::Error {
                message: "unexpected".into(),
            }],
        });
        let wakes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&wakes);
        let client = IpcClient::start_with_wake(
            endpoint.clone(),
            Some(std::sync::Arc::new(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            })),
        );
        assert!(client.send(
            9,
            JobKind::Stream,
            Request::StreamSearch {
                query: "x".into(),
                top_k: 5
            }
        ));
        assert_ne!(wait_stream_started(&client, 9, 8000), 0);
        let frames = wait_stream_frames(&client, 9, 8000);
        assert_eq!(frames.len(), 3);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while wakes.load(std::sync::atomic::Ordering::Relaxed) < frames.len() {
            assert!(
                std::time::Instant::now() < deadline,
                "a streamed batch landed with no UI wake"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            wakes.load(std::sync::atomic::Ordering::Relaxed),
            frames.len(),
            "one wake per batch, none for the start frame"
        );
        shutdown.stop();
    }

    #[test]
    fn offline_daemon_returns_typed_error() {
        let endpoint = unique_endpoint();
        let client = IpcClient::start_with_wake(endpoint.clone(), None);
        assert!(client.send(1, JobKind::One, Request::Status));
        let mut got = None;
        for _ in 0..2000 {
            if let Some(JobReply::One { tag, result }) = client.try_recv() {
                assert_eq!(tag, 1);
                assert!(result.is_err());
                got = Some(());
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(got.is_some(), "offline connect must fail eventually");
    }

    #[test]
    fn stream_offline_returns_typed_error() {
        let endpoint = unique_endpoint();
        let client = IpcClient::start_with_wake(endpoint.clone(), None);
        assert!(client.send(
            2,
            JobKind::Stream,
            Request::StreamSearch {
                query: "x".into(),
                top_k: 5
            }
        ));
        // The daemon is unreachable so the stream never starts: the worker
        // must hand back exactly one terminal typed error, which is what lets
        // the App drop its in-flight search state instead of hanging forever.
        let frames = wait_stream_frames(&client, 2, 8000);
        assert_eq!(frames.len(), 1, "offline stream yields one frame");
        let (result, terminal) = &frames[0];
        assert!(terminal, "the offline failure must be terminal");
        let message = result.as_ref().expect_err("offline stream must fail");
        assert!(!message.is_empty());
    }

    #[test]
    fn stream_job_round_trips_ok_batches() {
        let (endpoint, shutdown) = loopback_server(|req, _id| match req {
            Request::StreamSearch { .. } => vec![
                Response::StreamBatch {
                    seq: 0,
                    phase: ps_ipc::StreamPhase::Start,
                    generation: 7,
                    hits: vec![],
                    evidence: vec![],
                },
                Response::StreamBatch {
                    seq: 1,
                    phase: ps_ipc::StreamPhase::Lexical,
                    generation: 7,
                    hits: vec![],
                    evidence: vec![],
                },
                Response::StreamBatch {
                    seq: 2,
                    phase: ps_ipc::StreamPhase::Fused,
                    generation: 7,
                    hits: vec![],
                    evidence: vec![],
                },
            ],
            Request::Ping { .. } => vec![Response::Pong {
                server_version: "t".into(),
                protocol_major: 1,
                protocol_minor: 0,
            }],
            _ => vec![Response::Error {
                message: "unexpected".into(),
            }],
        });
        let client = IpcClient::start_with_wake(endpoint.clone(), None);
        assert!(client.send(
            7,
            JobKind::Stream,
            Request::StreamSearch {
                query: "x".into(),
                top_k: 10
            }
        ));
        let request_id = wait_stream_started(&client, 7, 8000);
        assert_ne!(request_id, 0, "the App needs a cancelable wire id");
        let frames = wait_stream_frames(&client, 7, 8000);
        assert_eq!(frames.len(), 3, "every batch is its own reply");
        assert!(
            frames[..2].iter().all(|(_, terminal)| !*terminal),
            "only the last frame may be terminal"
        );
        assert!(
            matches!(
                frames[0].0.as_ref().unwrap(),
                Response::StreamBatch { generation: 7, .. }
            ),
            "first batch carries the generation"
        );
        // The Fused terminal closes the stream so the worker does not hang.
        assert!(
            matches!(
                frames[2].0.as_ref().unwrap(),
                Response::StreamBatch {
                    phase: ps_ipc::StreamPhase::Fused,
                    ..
                }
            ),
            "stream must end on a Fused batch"
        );
        shutdown.stop();
    }

    #[test]
    fn one_job_maps_server_error_response() {
        // A server that replies `Response::Error` (not a transport failure)
        // must come back as `Ok(Response::Error { .. })` — the GUI pattern
        // matches on the typed variant, never on error strings.
        let (endpoint, shutdown) = loopback_server(|req, _id| match req {
            Request::Status => vec![Response::Error {
                message: "boom".into(),
            }],
            _ => vec![Response::Pong {
                server_version: "t".into(),
                protocol_major: 1,
                protocol_minor: 0,
            }],
        });
        let client = IpcClient::start_with_wake(endpoint.clone(), None);
        assert!(client.send(3, JobKind::One, Request::Status));
        let mut got = None;
        for _ in 0..2000 {
            if let Some(JobReply::One { tag, result }) = client.try_recv() {
                assert_eq!(tag, 3);
                got = Some(result);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        match got {
            Some(Ok(Response::Error { message })) => assert_eq!(message, "boom"),
            other => panic!("expected server Error response, got {other:?}"),
        }
        shutdown.stop();
    }

    /// Regression gate for the 715 ms first batch: a slow search stream must
    /// never queue an auxiliary job behind it. Before the split there was one
    /// worker and one connection, so a slow search delayed a thumbnail by the
    /// exact same amount.
    #[test]
    fn slow_search_stream_does_not_queue_auxiliary_jobs() {
        const SLOW_MS: u64 = 400;
        let (endpoint, shutdown) = loopback_server(|req, _id| match req {
            Request::StreamSearch { .. } => {
                std::thread::sleep(std::time::Duration::from_millis(SLOW_MS));
                vec![Response::StreamBatch {
                    seq: 0,
                    phase: ps_ipc::StreamPhase::Fused,
                    generation: 1,
                    hits: vec![],
                    evidence: vec![],
                }]
            }
            Request::Ping { .. } => vec![Response::Pong {
                server_version: "t".into(),
                protocol_major: 1,
                protocol_minor: 0,
            }],
            _ => vec![Response::Error {
                message: "unexpected".into(),
            }],
        });
        let client = IpcClient::start_with_wake(endpoint.clone(), None);
        assert!(client.send(
            11,
            JobKind::Stream,
            Request::StreamSearch {
                query: "x".into(),
                top_k: 5
            }
        ));
        // Let the search worker park inside the slow handler first.
        std::thread::sleep(std::time::Duration::from_millis(80));
        let sent = std::time::Instant::now();
        assert!(client.send(
            12,
            JobKind::One,
            Request::Ping {
                client_version: "gui-test".into()
            }
        ));
        loop {
            if let Some(JobReply::One { tag, result }) = client.try_recv() {
                assert_eq!(tag, 12);
                assert!(result.is_ok());
                assert!(
                    sent.elapsed() < std::time::Duration::from_millis(SLOW_MS / 2),
                    "auxiliary job queued behind the search stream: {:?}",
                    sent.elapsed()
                );
                break;
            }
            assert!(
                sent.elapsed() < std::time::Duration::from_secs(5),
                "auxiliary job never returned"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let frames = wait_stream_frames(&client, 11, 8000);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].1, "the slow stream still terminates");
        shutdown.stop();
    }

    /// A superseded query is cancelled with the daemon-side wire id over the
    /// auxiliary connection, tagged 0 so the ack never matches a pending entry
    /// the App tracks.
    #[test]
    fn cancel_search_reaches_the_daemon_and_is_untagged() {
        const WIRE_ID: u64 = 0x8000_0000_0000_0042;
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let recorded = std::sync::Arc::clone(&seen);
        let (endpoint, shutdown) = loopback_server(move |req, _id| match req {
            Request::CancelSearch { request_id } => {
                recorded.store(request_id, std::sync::atomic::Ordering::SeqCst);
                vec![Response::Ack {
                    message: "cancelled".into(),
                }]
            }
            _ => vec![Response::Error {
                message: "unexpected".into(),
            }],
        });
        let client = IpcClient::start_with_wake(endpoint.clone(), None);
        assert!(client.cancel_search(WIRE_ID));
        let mut tagged = None;
        for _ in 0..4000 {
            if let Some(JobReply::One { tag, result }) = client.try_recv() {
                tagged = Some((tag, result.is_ok()));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            seen.load(std::sync::atomic::Ordering::SeqCst),
            WIRE_ID,
            "the daemon must see the wire id the App captured"
        );
        let (tag, ok) = tagged.expect("cancel ack must come back");
        assert_eq!(tag, CANCEL_TAG);
        assert!(ok);
        shutdown.stop();
    }

    /// Both queues are bounded: `send` reports false instead of blocking the UI
    /// thread once a queue is full, and the two queues do not share capacity.
    #[test]
    fn send_reports_false_when_a_queue_is_full() {
        let (aux_tx, _aux_rx) = mpsc::sync_channel::<Job>(MAX_IN_FLIGHT);
        let (search_tx, _search_rx) = mpsc::sync_channel::<Job>(MAX_SEARCH_QUEUED);
        let (_reply_tx, reply_rx) = mpsc::channel();
        let client = IpcClient {
            aux_tx,
            search_tx,
            rx: reply_rx,
        };
        let ping = || Request::Ping {
            client_version: "x".into(),
        };
        for slot in 0..MAX_SEARCH_QUEUED {
            assert!(
                client.send(100 + slot as u64, JobKind::Stream, ping()),
                "search slot {slot} must be accepted"
            );
        }
        assert!(
            !client.send(999, JobKind::Stream, ping()),
            "the search queue must be bounded"
        );
        assert!(
            client.send(1000, JobKind::One, ping()),
            "the aux queue must not be drained by search jobs"
        );
    }

    /// A burst of keystrokes must not be serialised through the daemon: the
    /// worker keeps only the newest queued query, and a skipped query produces
    /// no reply (the App already dropped its pending tag when it superseded it).
    #[test]
    fn worker_skips_queued_searches_that_are_already_stale() {
        const SLOW_MS: u64 = 250;
        let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&runs);
        let (endpoint, shutdown) = loopback_server(move |req, _id| match req {
            Request::StreamSearch { .. } => {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(SLOW_MS));
                vec![Response::StreamBatch {
                    seq: 0,
                    phase: ps_ipc::StreamPhase::Fused,
                    generation: 1,
                    hits: vec![],
                    evidence: vec![],
                }]
            }
            _ => vec![Response::Error {
                message: "unexpected".into(),
            }],
        });
        let client = IpcClient::start_with_wake(endpoint.clone(), None);
        assert!(client.send_search(
            21,
            Request::StreamSearch {
                query: "a".into(),
                top_k: 5
            },
            1
        ));
        // Only queue behind a job the worker is actually running, otherwise the
        // drain would legitimately skip the first query as well.
        let running_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while runs.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < running_deadline,
                "the first search never reached the daemon"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // Queue depth behind the running job: epochs 2 and 3, newest wins.
        for (tag, epoch) in [(22u64, 2u64), (23u64, 3u64)] {
            assert!(client.send_search(
                tag,
                Request::StreamSearch {
                    query: "x".into(),
                    top_k: 5
                },
                epoch
            ));
        }
        let mut terminal_tags = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while terminal_tags.len() < 2 {
            if let Some(reply) = client.try_recv() {
                if let JobReply::Stream {
                    tag,
                    terminal: true,
                    ..
                } = reply
                {
                    terminal_tags.push(tag);
                }
            } else {
                assert!(
                    std::time::Instant::now() < deadline,
                    "only the newest queued search should answer: {terminal_tags:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        assert_eq!(terminal_tags, vec![21, 23], "epoch 2 must be skipped");
        assert_eq!(
            runs.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "the daemon must not run the stale query"
        );
        shutdown.stop();
    }

    fn unique_endpoint() -> String {
        format!(
            "ps-gui-ipc-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        )
    }
}
