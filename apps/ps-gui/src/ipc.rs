//! IpcClient — dedicated background worker that owns all named-pipe traffic
//! to the query daemon (GUI authority doc §5: GUI is a separate process; the
//! UI thread never blocks on IPC).
//!
//! Every request runs on a fresh connection (bounded: one job in one
//! connection; no pooling = no stale-handle semantics). Replies are pumped
//! by the App on repaint via `try_recv`.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};

use ps_ipc::Request;

/// How a job is read back from the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// One response frame (ordinary request/response).
    One,
    /// The start→lexical→fused frame burst of `StreamSearch`.
    Stream,
}

/// A request sent to the worker. `tag` is the App-side correlation id.
#[derive(Debug)]
pub struct Job {
    pub tag: u64,
    pub kind: JobKind,
    pub request: Request,
}

/// Typed reply handed back to the App (no string-parsing of errors).
#[derive(Debug)]
pub enum JobReply {
    One {
        tag: u64,
        result: Result<Response, String>,
    },
    Stream {
        tag: u64,
        result: Result<Vec<Response>, String>,
    },
}

pub use ps_ipc::Response;

/// Bounded in-flight guard: refuse to enqueue when the worker queue already
/// holds this many jobs (bounded queues, AGENTS.md §36).
pub const MAX_IN_FLIGHT: usize = 64;

#[derive(Debug)]
pub struct IpcClient {
    tx: SyncSender<Job>,
    rx: Receiver<JobReply>,
}

impl IpcClient {
    /// Spawns the background worker and returns the client handle.
    pub fn start(endpoint: String) -> Self {
        // Bounded worker queue (AGENTS.md §36): `send` uses try_send and
        // returns false when the queue is full so the UI thread never blocks.
        let (job_tx, job_rx) = mpsc::sync_channel(MAX_IN_FLIGHT);
        let (reply_tx, reply_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("ps-gui-ipc".into())
            .spawn(move || worker(endpoint, job_rx, reply_tx))
            .expect("spawn gui ipc worker");
        Self {
            tx: job_tx,
            rx: reply_rx,
        }
    }

    /// Bounded enqueue (try_send): returns false when the queue is full or
    /// the worker has shut down — the UI thread never blocks on IPC.
    pub fn send(&self, tag: u64, kind: JobKind, request: Request) -> bool {
        self.tx.try_send(Job { tag, kind, request }).is_ok()
    }

    /// Non-blocking drain of completed replies.
    pub fn try_recv(&self) -> Option<JobReply> {
        self.rx.try_recv().ok()
    }
}

fn worker(endpoint: String, rx: Receiver<Job>, reply_tx: Sender<JobReply>) {
    while let Ok(job) = rx.recv() {
        let reply = match job.kind {
            JobKind::One => match run_one(&endpoint, &job.request) {
                Ok(response) => JobReply::One {
                    tag: job.tag,
                    result: Ok(response),
                },
                Err(e) => JobReply::One {
                    tag: job.tag,
                    result: Err(e.to_string()),
                },
            },
            JobKind::Stream => match run_stream(&endpoint, &job.request) {
                Ok(batches) => JobReply::Stream {
                    tag: job.tag,
                    result: Ok(batches),
                },
                Err(e) => JobReply::Stream {
                    tag: job.tag,
                    result: Err(e.to_string()),
                },
            },
        };
        if reply_tx.send(reply).is_err() {
            break; // App gone
        }
    }
}

fn run_one(endpoint: &str, request: &Request) -> Result<Response, ps_ipc::IpcError> {
    let mut conn = ps_ipc::Connection::connect(endpoint)?;
    conn.request(request.clone())
}

fn run_stream(endpoint: &str, request: &Request) -> Result<Vec<Response>, ps_ipc::IpcError> {
    let mut conn = ps_ipc::Connection::connect(endpoint)?;
    conn.request_stream(request.clone())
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

    /// Polls `try_recv` until a `JobReply::Stream` with the expected tag shows
    /// up (bounded); returns its result or panics after the deadline.
    fn wait_stream_reply(
        client: &IpcClient,
        tag: u64,
        deadline_ms: u64,
    ) -> Result<Vec<Response>, String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(deadline_ms);
        loop {
            if let Some(JobReply::Stream { tag: got, result }) = client.try_recv() {
                assert_eq!(got, tag);
                return result;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "stream reply {tag} never arrived"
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
            let client = IpcClient::start(endpoint.clone());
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

    #[test]
    fn offline_daemon_returns_typed_error() {
        let endpoint = unique_endpoint();
        let client = IpcClient::start(endpoint.clone());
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
        let client = IpcClient::start(endpoint.clone());
        assert!(client.send(
            2,
            JobKind::Stream,
            Request::StreamSearch {
                query: "x".into(),
                top_k: 5
            }
        ));
        // `request_stream` connects and reads for the Fused terminal, so an
        // unreachable daemon must surface as a typed `Err` on the stream arm.
        let err = wait_stream_reply(&client, 2, 8000).expect_err("offline stream must fail");
        assert!(!err.is_empty());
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
                },
                Response::StreamBatch {
                    seq: 1,
                    phase: ps_ipc::StreamPhase::Lexical,
                    generation: 7,
                    hits: vec![],
                },
                Response::StreamBatch {
                    seq: 2,
                    phase: ps_ipc::StreamPhase::Fused,
                    generation: 7,
                    hits: vec![],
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
        let client = IpcClient::start(endpoint.clone());
        assert!(client.send(
            7,
            JobKind::Stream,
            Request::StreamSearch {
                query: "x".into(),
                top_k: 10
            }
        ));
        let batches = wait_stream_reply(&client, 7, 8000).unwrap();
        assert_eq!(batches.len(), 3);
        assert!(
            matches!(batches[0], Response::StreamBatch { generation: 7, .. }),
            "first batch carries the generation"
        );
        // The Fused terminal closes the stream so the worker does not hang.
        assert!(
            matches!(
                batches.last(),
                Some(Response::StreamBatch {
                    phase: ps_ipc::StreamPhase::Fused,
                    ..
                })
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
        let client = IpcClient::start(endpoint.clone());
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
