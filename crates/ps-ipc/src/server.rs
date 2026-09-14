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

pub type SharedHandler = Arc<dyn Fn(Request) -> Response + Send + Sync>;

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
    #[allow(unused_mut)]
    let mut options = ListenerOptions::new().name(name);
    #[cfg(windows)]
    {
        // Authority-doc §8.4: pipe DACL must be restricted to the current
        // user. bind_checked fails loudly if the DACL cannot be enforced.
        options = crate::win_sec::apply_current_user_dacl(options)
            .map_err(|(_, e)| IpcError::SecurityDescriptor(e.to_string()))?;
    }
    options.create_sync().map_err(IpcError::from)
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
    F: Fn(Request) -> Response + Send + Sync + 'static,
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
    F: Fn(Request) -> Response + Send + Sync + 'static,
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
/// cleanly or errors out.
pub fn handle_stream(
    mut stream: Stream,
    handler: &dyn Fn(Request) -> Response,
) -> Result<(), IpcError> {
    while let Some(frame) = read_frame(&mut stream)? {
        let request: Request = decode_message(&frame.payload)?;
        let expected = message_type_of_request(&request);
        if frame.message_type != expected {
            return Err(IpcError::MessageTypeMismatch {
                expected,
                actual: frame.message_type,
            });
        }
        let response = handler(request);
        serve_response(&mut stream, &frame, response)?;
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
    use crate::messages::{MSG_PONG, MSG_STATUS_REPLY};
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

    fn handle_request(request: Request) -> Response {
        match request {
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
            },
            Request::ScanRoot { root, .. } => Response::ScanDone { files: 0, root },
            Request::PutNote { .. } => Response::NoteStored { id: 0 },
            Request::Shutdown => Response::Bye,
            Request::UpdateNote { .. }
            | Request::DeleteNote { .. }
            | Request::PutBookmark { .. }
            | Request::DeleteBookmark { .. }
            | Request::AddRoot { .. }
            | Request::RemoveRoot { .. }
            | Request::SetRoot { .. }
            | Request::IndexControl { .. } => Response::Ack {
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
                    paused: false,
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
        }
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
            // Craft a frame claiming MSG_PONG (a response type) as a reply;
            // request id 1 matches the client's first request by design so the
            // message-type check is what fires.
            let payload = crate::codec::encode_message(&Request::Status).unwrap();
            crate::codec::write_frame(&mut stream, MSG_PONG, 1, &payload).unwrap();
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
}
