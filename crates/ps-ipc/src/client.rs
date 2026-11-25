use std::io;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::warn;

use interprocess::local_socket::{GenericNamespaced, Stream, ToNsName as _, traits::Stream as _};

use crate::codec::{IpcError, decode_message, encode_message, read_frame, write_frame};
use crate::messages::{
    MAX_STREAM_FRAMES, MSG_ERROR, MSG_STREAM_BATCH, Request, Response, StreamPhase,
    expected_response_type, message_type_of_request,
};

#[derive(Debug)]
pub struct Connection {
    stream: Stream,
    /// Foreign-id frames dropped since the current stream began
    /// (ADR-IPC-WIRE-002). Field state rather than a local counter so a
    /// frame-by-frame reader cannot be made to drain forever.
    stream_stale_dropped: usize,
}

/// Raw stream connect without session state; used for connection-liveness
/// probes and shutdown wake-up connections.
pub fn connect_no_check(endpoint_name: &str) -> Result<Stream, IpcError> {
    let name = endpoint_name
        .to_ns_name::<GenericNamespaced>()
        .map_err(|e| IpcError::EndpointName(format!("{endpoint_name}: {e}")))?;
    Stream::connect(name).map_err(IpcError::from)
}

/// Runs one blocking IPC attempt on a named worker thread and hands the caller
/// a result no later than `timeout`, whatever the peer is doing.
///
/// KI-2026-11-22-01: on Windows `interprocess` offers NO way to bound a
/// connect or a read -- `ConnectOptions::wait_mode` is ignored by the named
/// pipe backend (it always connects unbounded) and `set_recv_timeout` /
/// `set_send_timeout` answer `Unsupported` -- so a peer that accepts the
/// connection and then never replies parks the caller forever. A named thread
/// plus `Receiver::recv_timeout` is the only deadline that actually holds on
/// every supported platform.
///
/// The cost of a wedged peer is one parked thread per call (it exits as soon
/// as the blocked syscall finally returns) instead of an unbounded stall of
/// the calling thread. Only control/shutdown traffic uses this helper, and a
/// process issues a bounded number of those, so the threads one process can
/// leave parked stay bounded.
pub fn within<T, F>(label: &'static str, timeout: Duration, attempt: F) -> Result<T, IpcError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, IpcError> + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::channel();
    if let Err(e) = std::thread::Builder::new()
        .name(label.to_owned())
        .spawn(move || {
            let _ = sender.send(attempt());
        })
    {
        return Err(IpcError::Io(io::Error::other(e)));
    }
    match receiver.recv_timeout(timeout) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            warn!(
                label,
                ?timeout,
                "ipc attempt still blocked past its deadline"
            );
            Err(IpcError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{label} timed out after {timeout:?}"),
            )))
        }
        // Only reachable when `attempt` panicked before it could report.
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(IpcError::ConnectionClosed),
    }
}

/// [`Connection::connect`] with a deadline. Prefer this over the bare
/// `connect` on any path that must return: shutdown, health checks, CLI stops.
pub fn connect_within(endpoint_name: &str, timeout: Duration) -> Result<Connection, IpcError> {
    let endpoint = endpoint_name.to_owned();
    within("ps-ipc-connect-within", timeout, move || {
        Connection::connect(&endpoint)
    })
}

/// One-shot bounded request: connect, ask, read the reply, hang up -- and
/// never take longer than `timeout` to report that it failed.
pub fn request_within(
    endpoint_name: &str,
    request: &Request,
    timeout: Duration,
) -> Result<Response, IpcError> {
    let endpoint = endpoint_name.to_owned();
    let request = request.clone();
    within("ps-ipc-request-within", timeout, move || {
        let mut connection = Connection::connect(&endpoint)?;
        connection.request(request)
    })
}

/// Process-global request-id pool.
///
/// The daemon keys search cancellation by request id alone (see
/// `ps_engine::cancel_tokens`), and the wire id is *not* namespaced by
/// connection, so two connections inside one client process must never hand
/// out the same id -- otherwise a `CancelSearch` for a superseded query would
/// cancel an unrelated live query owned by a sibling worker thread.
static REQUEST_ID_POOL: AtomicU64 = AtomicU64::new(0);

/// Mixes wall-clock nanoseconds and pid into a per-process id base so two
/// client processes attached to one daemon do not share an id space either.
fn mix_request_seed(nanos: u64, pid: u32) -> u64 {
    let mut x = nanos ^ u64::from(pid).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AF7D_ED55_8CCD);
    x ^= x >> 29;
    x
}

/// Stable base for this process's ids (computed once).
fn request_id_base() -> u64 {
    static BASE: OnceLock<u64> = OnceLock::new();
    *BASE.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        mix_request_seed(nanos, std::process::id())
    })
}

/// Maps a monotonic sequence point into the process id space.
///
/// Bit 63 is always set: id 0 means "no request" on the wire, and pinning the
/// high bit makes that unreachable without a branch. Uniqueness comes from the
/// monotonic sequence, which only reuses ids after 2^63 requests.
fn request_id_from_seq(seq: u64) -> u64 {
    (request_id_base().wrapping_add(seq) & 0x7FFF_FFFF_FFFF_FFFF) | 0x8000_0000_0000_0000
}

/// Next process-unique request id (never 0).
pub fn next_request_id() -> u64 {
    let seq = REQUEST_ID_POOL.fetch_add(1, Ordering::Relaxed);
    request_id_from_seq(seq)
}

impl Connection {
    pub fn connect(endpoint_name: &str) -> Result<Self, IpcError> {
        let stream = connect_no_check(endpoint_name)?;
        Ok(Self {
            stream,
            stream_stale_dropped: 0,
        })
    }
    pub fn request(&mut self, request: Request) -> Result<Response, IpcError> {
        self.request_with_id(request, next_request_id())
    }

    /// Sends `request` under a caller-chosen wire id and returns its reply.
    ///
    /// A forwarding plane MUST use this: minting a fresh id would register
    /// daemon-side cancel tokens under an id the original client can never
    /// name, so `CancelDocumentPreview` would silently stop resolving after
    /// the hop. Id 0 is reserved on the wire and rejected.
    pub fn request_with_id(
        &mut self,
        request: Request,
        request_id: u64,
    ) -> Result<Response, IpcError> {
        if request_id == 0 {
            return Err(IpcError::InvalidRequestId);
        }
        let payload = encode_message(&request)?;
        let expected_reply_type = expected_response_type(&request);
        write_frame(
            &mut self.stream,
            message_type_of_request(&request),
            request_id,
            &payload,
        )?;
        // Session drain (ADR-IPC-WIRE-002): a mixed session (request +
        // request_stream on one connection) may find trailing frames of a
        // previous family still queued — any frame whose id is not ours
        // predates this request and is dropped, bounded by
        // MAX_STREAM_FRAMES so a misbehaving peer cannot make us read
        // forever (excess ⇒ StaleResponse, typed and bounded).
        let mut stale_dropped = 0usize;
        let frame = loop {
            let frame = read_frame(&mut self.stream)?.ok_or(IpcError::ConnectionClosed)?;
            if frame.request_id != request_id {
                stale_dropped += 1;
                if stale_dropped > MAX_STREAM_FRAMES {
                    return Err(IpcError::StaleResponse {
                        expected: request_id,
                        actual: frame.request_id,
                    });
                }
                continue;
            }
            break frame;
        };
        let actual = frame.message_type;
        // MSG_ERROR is an allowed reply for any request type; the decoded
        // Response::Error carries the rejection reason for the caller.
        if actual != expected_reply_type && actual != MSG_ERROR {
            return Err(IpcError::MessageTypeMismatch {
                expected: expected_reply_type,
                actual,
            });
        }
        decode_message(&frame.payload)
    }

    /// Starts a streaming request (§7A.3/§38D.1) and returns the wire id it
    /// carries, which the caller needs for `CancelSearch`. Pair with
    /// [`Connection::read_stream_batch`] to hand frames to the UI as they
    /// arrive -- [`Connection::request_stream`] only delivers the whole burst
    /// after the terminal frame, which would let a slow semantic phase delay
    /// the first lexical batch (authority doc §8.5).
    pub fn begin_stream(&mut self, request: Request) -> Result<u64, IpcError> {
        let request_id = next_request_id();
        let payload = encode_message(&request)?;
        debug_assert_eq!(
            expected_response_type(&request),
            MSG_STREAM_BATCH,
            "stream requests only"
        );
        write_frame(
            &mut self.stream,
            message_type_of_request(&request),
            request_id,
            &payload,
        )?;
        self.stream_stale_dropped = 0;
        Ok(request_id)
    }

    /// Reads one frame of the stream opened by [`Connection::begin_stream`].
    ///
    /// `Ok(None)` means the peer closed before sending more (the caller decides
    /// whether that was legal). Foreign-id frames are leftovers from earlier
    /// request families on this connection and are dropped, bounded by
    /// [`MAX_STREAM_FRAMES`] in total for the whole stream. Use
    /// [`is_stream_terminal`] on the reply to know when to stop.
    pub fn read_stream_batch(&mut self, request_id: u64) -> Result<Option<Response>, IpcError> {
        loop {
            let frame = match read_frame(&mut self.stream)? {
                Some(frame) => frame,
                None => return Ok(None),
            };
            if frame.request_id != request_id {
                self.stream_stale_dropped += 1;
                if self.stream_stale_dropped > MAX_STREAM_FRAMES {
                    return Err(IpcError::StaleResponse {
                        expected: request_id,
                        actual: frame.request_id,
                    });
                }
                continue;
            }
            // MSG_ERROR is an allowed terminal for any request family.
            if frame.message_type != MSG_STREAM_BATCH && frame.message_type != MSG_ERROR {
                return Err(IpcError::MessageTypeMismatch {
                    expected: MSG_STREAM_BATCH,
                    actual: frame.message_type,
                });
            }
            return decode_message(&frame.payload).map(Some);
        }
    }

    /// Reads the whole burst in one go (start→lexical→fused). Errors keep the
    /// typed taxonomy (no string parsing); a server that never ends its stream
    /// trips [`IpcError::StreamTooLong`] at [`MAX_STREAM_FRAMES`] frames —
    /// bounded reads, no client hang.
    pub fn request_stream(&mut self, request: Request) -> Result<Vec<Response>, IpcError> {
        let request_id = self.begin_stream(request)?;
        let mut batches = Vec::new();
        loop {
            let response = match self.read_stream_batch(request_id)? {
                Some(response) => response,
                None => return Err(IpcError::ConnectionClosed),
            };
            let terminal = is_stream_terminal(&response);
            batches.push(response);
            if terminal {
                return Ok(batches);
            }
            if batches.len() >= MAX_STREAM_FRAMES {
                return Err(IpcError::StreamTooLong(batches.len()));
            }
        }
    }
}

/// True when a stream frame ends the burst: the fused batch is the normal
/// terminal, a typed error ends it early.
pub fn is_stream_terminal(response: &Response) -> bool {
    match response {
        Response::Error { .. } => true,
        Response::StreamBatch { phase, .. } => *phase == StreamPhase::Fused,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{HEADER_LEN, MAX_PAYLOAD_LEN, PROTOCOL_MAJOR, PROTOCOL_MINOR};
    use crate::messages::{MSG_PING, MSG_PONG, MSG_STATUS, MSG_STATUS_REPLY};

    fn unique_endpoint(tag: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        format!("ps-ipc-client-{tag}-{}-{nanos}", std::process::id())
    }

    fn connect_retried(endpoint: &str) -> Connection {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            match Connection::connect(endpoint) {
                Ok(conn) => return conn,
                Err(e) if std::time::Instant::now() < deadline => {
                    let _ = &e;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("connect {endpoint}: {e}"),
            }
        }
    }

    fn pong_payload() -> Vec<u8> {
        encode_message(&Response::Pong {
            server_version: "test".into(),
            protocol_major: PROTOCOL_MAJOR,
            protocol_minor: PROTOCOL_MINOR,
        })
        .expect("encode pong")
    }

    fn stream_batch(seq: u8, phase: StreamPhase) -> Response {
        Response::StreamBatch {
            seq,
            phase,
            hits: Vec::new(),
            generation: 1,
            evidence: vec![],
        }
    }

    #[test]
    fn stream_terminal_is_fused_or_error_only() {
        assert!(!is_stream_terminal(&stream_batch(0, StreamPhase::Start)));
        assert!(!is_stream_terminal(&stream_batch(1, StreamPhase::Lexical)));
        assert!(is_stream_terminal(&stream_batch(2, StreamPhase::Fused)));
        assert!(is_stream_terminal(&Response::Error {
            message: "boom".into()
        }));
        assert!(!is_stream_terminal(&Response::Bye));
    }

    #[test]
    fn header_len_is_stable() {
        assert_eq!(HEADER_LEN, 22);
        const _: () = assert!(MAX_PAYLOAD_LEN > 0);
    }

    #[test]
    fn request_ids_are_unique_and_never_zero() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..10_000 {
            let id = next_request_id();
            assert_ne!(id, 0, "id 0 is reserved on the wire");
            assert!(seen.insert(id), "duplicate request id {id}");
        }
    }

    #[test]
    fn request_ids_disjoint_across_threads() {
        let mut handles = Vec::new();
        for _ in 0..4 {
            handles.push(std::thread::spawn(|| {
                (0..500).map(|_| next_request_id()).collect::<Vec<u64>>()
            }));
        }
        let mut seen = std::collections::HashSet::new();
        for handle in handles {
            for id in handle.join().expect("thread") {
                assert!(seen.insert(id), "duplicate request id across threads");
            }
        }
        assert_eq!(seen.len(), 4 * 500);
    }

    #[test]
    fn request_id_seed_is_deterministic_and_input_sensitive() {
        assert_eq!(mix_request_seed(1, 1), mix_request_seed(1, 1));
        assert_ne!(mix_request_seed(1, 1), mix_request_seed(2, 1));
        assert_ne!(mix_request_seed(1, 1), mix_request_seed(1, 2));
        assert_ne!(mix_request_seed(0, 0), mix_request_seed(0, 1));
    }

    #[test]
    fn request_id_base_is_stable_and_high_bit_pinned() {
        assert_eq!(request_id_base(), request_id_base());
        for seq in [0u64, 1, 4095, u64::MAX - 1, u64::MAX] {
            let id = request_id_from_seq(seq);
            assert_ne!(id, 0);
            assert_ne!(id & 0x8000_0000_0000_0000, 0);
        }
    }

    #[test]
    fn expected_response_pairs() {
        assert_eq!(
            expected_response_type(&Request::Ping {
                client_version: "v".into()
            }),
            MSG_PONG
        );
        assert_eq!(expected_response_type(&Request::Status), MSG_STATUS_REPLY);
        assert_ne!(MSG_PING, MSG_STATUS);
        assert_ne!(MSG_PONG, MSG_STATUS_REPLY);
    }

    #[test]
    fn request_message_type() {
        assert_eq!(message_type_of_request(&Request::Status), MSG_STATUS);
    }

    #[test]
    fn request_with_id_keeps_the_caller_id_on_the_wire_and_matches_the_reply() {
        use crate::server::{accept_one, bind_checked};
        let endpoint = unique_endpoint("keeps-id");
        let listener = bind_checked(&endpoint).expect("bind test listener");
        let peer = std::thread::spawn(move || {
            let mut stream = accept_one(&listener).expect("accept");
            let frame = read_frame(&mut stream)
                .expect("read request frame")
                .expect("request frame present");
            let payload = pong_payload();
            write_frame(&mut stream, MSG_PONG, frame.request_id, &payload).expect("write reply");
            frame
        });
        let mut conn = connect_retried(&endpoint);
        let response = conn
            .request_with_id(
                Request::Ping {
                    client_version: "test".into(),
                },
                4242,
            )
            .expect("ping reply");
        assert!(
            matches!(response, Response::Pong { .. }),
            "matching reply decodes: {response:?}"
        );
        let frame = peer.join().expect("peer thread");
        assert_eq!(
            frame.request_id, 4242,
            "the caller-chosen id must survive the wire"
        );
        assert_eq!(frame.message_type, MSG_PING);
        assert_eq!(
            decode_message::<Request>(&frame.payload).expect("decode request"),
            Request::Ping {
                client_version: "test".into()
            }
        );
    }

    #[test]
    fn request_with_id_zero_is_rejected_locally() {
        use crate::server::{accept_one, bind_checked};
        // Windows named pipes complete the client connect before the server
        // accepts the instance, so dropping the connection early would leave
        // the peer blocked in accept forever. Gate the request on an explicit
        // "server accepted" signal instead of relying on connect ordering.
        let endpoint = unique_endpoint("zero-id");
        let listener = bind_checked(&endpoint).expect("bind test listener");
        let (accepted_tx, accepted_rx) = std::sync::mpsc::channel();
        let peer = std::thread::spawn(move || {
            let mut stream = accept_one(&listener).expect("accept");
            accepted_tx.send(()).expect("signal accept");
            read_frame(&mut stream).map(|frame| frame.map(|f| f.request_id))
        });
        let mut conn = connect_retried(&endpoint);
        accepted_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("peer accepted the connection");
        let err = conn
            .request_with_id(
                Request::Ping {
                    client_version: "test".into(),
                },
                0,
            )
            .expect_err("id 0 is reserved on the wire");
        assert!(matches!(err, IpcError::InvalidRequestId), "{err:?}");
        // Dropping without a write proves the rejection happened before the
        // frame: the peer sees a clean EOF, not a zero-id request.
        drop(conn);
        let observed = peer.join().expect("peer thread").expect("clean read");
        assert!(
            observed.is_none(),
            "no request bytes were written: {observed:?}"
        );
    }

    #[test]
    fn request_with_id_still_drops_foreign_frames_before_its_reply() {
        use crate::server::{accept_one, bind_checked};
        let endpoint = unique_endpoint("stale-drain");
        let listener = bind_checked(&endpoint).expect("bind test listener");
        let peer = std::thread::spawn(move || {
            let mut stream = accept_one(&listener).expect("accept");
            // A leftover frame from an older request family on this session.
            let stale = pong_payload();
            write_frame(&mut stream, MSG_PONG, 4243, &stale).expect("write stale frame");
            let frame = read_frame(&mut stream)
                .expect("read request frame")
                .expect("request frame present");
            let payload = pong_payload();
            write_frame(&mut stream, MSG_PONG, frame.request_id, &payload).expect("write reply");
            frame.request_id
        });
        let mut conn = connect_retried(&endpoint);
        let response = conn
            .request_with_id(
                Request::Ping {
                    client_version: "test".into(),
                },
                4242,
            )
            .expect("reply after the stale frame is dropped");
        assert!(
            matches!(response, Response::Pong { .. }),
            "stale drain still resolves the matching id: {response:?}"
        );
        assert_eq!(peer.join().expect("peer thread"), 4242);
    }
}
