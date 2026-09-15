use interprocess::local_socket::{GenericNamespaced, Stream, ToNsName as _, traits::Stream as _};

use crate::codec::{IpcError, decode_message, encode_message, read_frame, write_frame};
use crate::messages::{
    MAX_STREAM_FRAMES, MSG_ERROR, MSG_STREAM_BATCH, Request, Response, StreamPhase,
    expected_response_type, message_type_of_request,
};

#[derive(Debug)]
pub struct Connection {
    stream: Stream,
    next_request_id: u64,
}

/// Raw stream connect without session state; used for connection-liveness
/// probes and shutdown wake-up connections.
pub fn connect_no_check(endpoint_name: &str) -> Result<Stream, IpcError> {
    let name = endpoint_name
        .to_ns_name::<GenericNamespaced>()
        .map_err(|e| IpcError::EndpointName(format!("{endpoint_name}: {e}")))?;
    Stream::connect(name).map_err(IpcError::from)
}

impl Connection {
    pub fn connect(endpoint_name: &str) -> Result<Self, IpcError> {
        let stream = connect_no_check(endpoint_name)?;
        Ok(Self {
            stream,
            next_request_id: 1,
        })
    }
    pub fn request(&mut self, request: Request) -> Result<Response, IpcError> {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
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

    /// Streaming request (§7A.3/§38D.1): sends `request`, then reads
    /// frames until the terminal `Fused` batch arrives. Errors keep the
    /// typed taxonomy (no string parsing); a server that never ends its
    /// stream trips [`IpcError::StreamTooLong`] at
    /// [`MAX_STREAM_FRAMES`] frames — bounded reads, no client hang.
    pub fn request_stream(&mut self, request: Request) -> Result<Vec<Response>, IpcError> {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
        let payload = encode_message(&request)?;
        let expected_reply_type = expected_response_type(&request);
        debug_assert_eq!(
            expected_reply_type, MSG_STREAM_BATCH,
            "stream requests only"
        );
        write_frame(
            &mut self.stream,
            message_type_of_request(&request),
            request_id,
            &payload,
        )?;
        let mut batches = Vec::new();
        // Same session-drain contract as request(): foreign-id frames are
        // leftovers from this connection's previous request families.
        let mut stale_dropped = 0usize;
        loop {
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
            // MSG_ERROR is an allowed terminal for any request family.
            if frame.message_type != expected_reply_type && frame.message_type != MSG_ERROR {
                return Err(IpcError::MessageTypeMismatch {
                    expected: expected_reply_type,
                    actual: frame.message_type,
                });
            }
            let response: Response = decode_message(&frame.payload)?;
            let terminal = match &response {
                Response::Error { .. } => true,
                Response::StreamBatch { phase, .. } if *phase == StreamPhase::Fused => true,
                _ => false,
            };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{HEADER_LEN, MAX_PAYLOAD_LEN};
    use crate::messages::{MSG_PING, MSG_PONG, MSG_STATUS, MSG_STATUS_REPLY};

    #[test]
    fn header_len_is_stable() {
        assert_eq!(HEADER_LEN, 22);
        const _: () = assert!(MAX_PAYLOAD_LEN > 0);
    }

    #[test]
    fn request_id_increments_safely() {
        for (next, expected) in (1u64..).zip(1..=10u64) {
            assert_eq!(next, expected);
        }
        let wrapped = u64::MAX.saturating_add(1);
        assert_eq!(wrapped, u64::MAX);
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
}
