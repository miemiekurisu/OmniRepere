use serde::{Deserialize, Serialize};

pub const MSG_PING: u16 = 1;
pub const MSG_STATUS: u16 = 2;
pub const MSG_PONG: u16 = 3;
pub const MSG_STATUS_REPLY: u16 = 4;
pub const MSG_SHUTDOWN: u16 = 5;
pub const MSG_BYE: u16 = 6;
// Wire format unchanged (ADR-IPC-WIRE-001); new message registry entries
// only extend the payload vocabulary with postcard enums.
pub const MSG_SEARCH: u16 = 7;
pub const MSG_SEARCH_REPLY: u16 = 8;
pub const MSG_SCAN_ROOT: u16 = 9;
pub const MSG_SCAN_REPLY: u16 = 10;
pub const MSG_PUT_NOTE: u16 = 11;
pub const MSG_NOTE_REPLY: u16 = 12;
pub const MSG_ERROR: u16 = 13;

/// Hard caps enforced by both ends (bounded resources, doc §6).
pub const MAX_QUERY_LEN: usize = 4096;
pub const MAX_TOP_K: usize = 10_000;
pub const MAX_PATH_LEN: usize = 32_767;
pub const MAX_NOTE_BODY: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub object_id: u64,
    pub score: f64,
    pub kind: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Ping { client_version: String },
    Status,
    Shutdown,
    Search { query: String, top_k: usize },
    ScanRoot { root: String },
    PutNote { title: String, body: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Response {
    Pong {
        server_version: String,
        protocol_major: u16,
        protocol_minor: u16,
    },
    Status {
        server_version: String,
        uptime_ms: u64,
    },
    Bye,
    SearchFound {
        generation: u64,
        hits: Vec<SearchHit>,
    },
    ScanDone {
        files: u64,
        root: String,
    },
    NoteStored {
        id: i64,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestValidationError {
    QueryTooLong(usize),
    TopKTooLarge(usize),
    PathTooLong(usize),
    NoteTooLarge(usize),
    EmptyQuery,
    EmptyPath,
    EmptyTitle,
}

impl Request {
    /// Bounded-resource validation every gateway must enforce.
    pub fn validate(&self) -> Result<(), RequestValidationError> {
        match self {
            Request::Ping { .. } | Request::Status | Request::Shutdown => Ok(()),
            Request::Search { query, top_k } => {
                if query.is_empty() {
                    return Err(RequestValidationError::EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(RequestValidationError::QueryTooLong(query.len()));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(RequestValidationError::TopKTooLarge(*top_k));
                }
                Ok(())
            }
            Request::ScanRoot { root } => {
                if root.is_empty() {
                    return Err(RequestValidationError::EmptyPath);
                }
                if root.len() > MAX_PATH_LEN {
                    return Err(RequestValidationError::PathTooLong(root.len()));
                }
                Ok(())
            }
            Request::PutNote { title, body } => {
                if title.is_empty() {
                    return Err(RequestValidationError::EmptyTitle);
                }
                if body.len() > MAX_NOTE_BODY {
                    return Err(RequestValidationError::NoteTooLarge(body.len()));
                }
                Ok(())
            }
        }
    }
}

pub fn message_type_of_request(request: &Request) -> u16 {
    match request {
        Request::Ping { .. } => MSG_PING,
        Request::Status => MSG_STATUS,
        Request::Shutdown => MSG_SHUTDOWN,
        Request::Search { .. } => MSG_SEARCH,
        Request::ScanRoot { .. } => MSG_SCAN_ROOT,
        Request::PutNote { .. } => MSG_PUT_NOTE,
    }
}

pub fn message_type_of_response(response: &Response) -> u16 {
    match response {
        Response::Pong { .. } => MSG_PONG,
        Response::Status { .. } => MSG_STATUS_REPLY,
        Response::Bye => MSG_BYE,
        Response::SearchFound { .. } => MSG_SEARCH_REPLY,
        Response::ScanDone { .. } => MSG_SCAN_REPLY,
        Response::NoteStored { .. } => MSG_NOTE_REPLY,
        Response::Error { .. } => MSG_ERROR,
    }
}

pub fn expected_response_type(request: &Request) -> u16 {
    match request {
        Request::Ping { .. } => MSG_PONG,
        Request::Status => MSG_STATUS_REPLY,
        Request::Shutdown => MSG_BYE,
        Request::Search { .. } => MSG_SEARCH_REPLY,
        Request::ScanRoot { .. } => MSG_SCAN_REPLY,
        Request::PutNote { .. } => MSG_NOTE_REPLY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_types_are_distinct_stable_values() {
        assert_eq!(message_type_of_request(&Request::Status), MSG_STATUS);
        assert_eq!(
            message_type_of_request(&Request::Ping {
                client_version: "0.1.0".into()
            }),
            MSG_PING
        );
        assert_eq!(
            message_type_of_request(&Request::Search {
                query: "x".into(),
                top_k: 10
            }),
            MSG_SEARCH
        );
        assert_ne!(MSG_PING, MSG_STATUS);
        assert_ne!(MSG_PONG, MSG_STATUS_REPLY);
        assert_ne!(MSG_SEARCH, MSG_SEARCH_REPLY);
    }

    #[test]
    fn request_response_roundtrip() {
        let req = Request::Search {
            query: "摩托".into(),
            top_k: 20,
        };
        let bytes = postcard::to_allocvec(&req).unwrap();
        let back: Request = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back, req);

        let resp = Response::SearchFound {
            generation: 3,
            hits: vec![SearchHit {
                object_id: 7,
                score: 1.5,
                kind: "file".into(),
                name: "a.txt".into(),
                path: "D:/a.txt".into(),
            }],
        };
        let bytes = postcard::to_allocvec(&resp).unwrap();
        let back: Response = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back, resp);
    }

    #[test]
    fn invalid_payload_decode_fails() {
        // Garbage bytes must not panic anywhere in the stack.
        let result: Result<Response, _> = postcard::from_bytes(&[0xFF; 16]);
        assert!(result.is_err());
    }

    #[test]
    fn boundary_validation() {
        let huge = "a".repeat(MAX_QUERY_LEN + 1);
        assert!(matches!(
            Request::Search {
                query: huge,
                top_k: 10
            }
            .validate(),
            Err(RequestValidationError::QueryTooLong(_))
        ));
        let border = "a".repeat(MAX_QUERY_LEN);
        assert!(
            Request::Search {
                query: border,
                top_k: 10
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::Search {
                query: "x".into(),
                top_k: 0
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(0))
        ));
        assert!(
            Request::Search {
                query: "x".into(),
                top_k: 1
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::Search {
                query: "x".into(),
                top_k: MAX_TOP_K + 1
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(_))
        ));
        assert!(
            Request::Search {
                query: "x".into(),
                top_k: MAX_TOP_K
            }
            .validate()
            .is_ok()
        );
        assert!(
            Request::ScanRoot {
                root: String::new()
            }
            .validate()
            .is_err()
        );
        assert!(
            Request::PutNote {
                title: String::new(),
                body: "b".into()
            }
            .validate()
            .is_err()
        );
    }
}
