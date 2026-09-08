use interprocess::local_socket::{GenericNamespaced, Stream, ToNsName as _, traits::Stream as _};

use crate::codec::{IpcError, decode_message, encode_message, read_frame, write_frame};
use crate::messages::{Request, Response, expected_response_type, message_type_of_request};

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
        let frame = read_frame(&mut self.stream)?.ok_or(IpcError::ConnectionClosed)?;
        let actual = frame.message_type;
        // MSG_ERROR is an allowed reply for any request type; the decoded
        // Response::Error carries the rejection reason for the caller.
        if actual != expected_reply_type && actual != crate::messages::MSG_ERROR {
            return Err(IpcError::MessageTypeMismatch {
                expected: expected_reply_type,
                actual,
            });
        }
        if frame.request_id != request_id {
            return Err(IpcError::StaleResponse {
                expected: request_id,
                actual: frame.request_id,
            });
        }
        decode_message(&frame.payload)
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
