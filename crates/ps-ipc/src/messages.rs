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
// Batch 1B/1C/1F: root management, incremental index control, business
// projection lifecycle. New entries only; existing values frozen.
pub const MSG_UPDATE_NOTE: u16 = 14;
pub const MSG_DELETE_NOTE: u16 = 15;
pub const MSG_PUT_BOOKMARK: u16 = 16;
pub const MSG_DELETE_BOOKMARK: u16 = 17;
pub const MSG_ADD_ROOT: u16 = 18;
pub const MSG_LIST_ROOTS: u16 = 19;
pub const MSG_REMOVE_ROOT: u16 = 20;
pub const MSG_SET_ROOT: u16 = 21;
pub const MSG_INDEX_CONTROL: u16 = 22;
pub const MSG_INDEX_STATUS: u16 = 23;
pub const MSG_ACK: u16 = 24;
pub const MSG_ROOT_LIST: u16 = 25;
pub const MSG_DUPLICATES: u16 = 26;
pub const MSG_DUPLICATE_LIST: u16 = 27;
pub const MSG_SIMILAR_TO: u16 = 28;
pub const MSG_SIMILAR_LIST: u16 = 29;
pub const MSG_PHOTO_SIMILAR: u16 = 30;
pub const MSG_PHOTO_SIMILAR_LIST: u16 = 31;
pub const MSG_PHOTO_DUPES: u16 = 32;
pub const MSG_PHOTO_DUPES_LIST: u16 = 33;
pub const MSG_VIDEO_SIMILAR: u16 = 34;
pub const MSG_VIDEO_SIMILAR_LIST: u16 = 35;
pub const MSG_STREAM_SEARCH: u16 = 36;
pub const MSG_STREAM_BATCH: u16 = 37;

/// Streaming query contract (authority doc §7A.3/§38D.1): one request,
/// a bounded frame burst carried by one handler call —
/// `Start`(empty, generation echo) → `Lexical`(initial lexical result,
/// sent as soon as the lexical planes finish) → `Fused`(final result,
/// supersedes scores under stable `object_id` keys). A client stops at
/// the first frame whose phase is `Fused`; anything later is a protocol
/// violation. Frame count stays bounded by construction (3), so the
/// handler remains a bounded producer on every connection thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamPhase {
    Start,
    Lexical,
    Fused,
}

/// Hard cap for one streaming reply, enforced by the client reader
/// (bounded resource, doc §6): a server may never keep a client reading
/// forever; `MAX_STREAM_FRAMES` frames without a `Fused` terminal is a
/// protocol violation.
pub const MAX_STREAM_FRAMES: usize = 16;

/// Hard caps enforced by both ends (bounded resources, doc §6).
pub const MAX_QUERY_LEN: usize = 4096;
pub const MAX_TOP_K: usize = 10_000;
pub const MAX_PATH_LEN: usize = 32_767;
pub const MAX_NOTE_BODY: usize = 256 * 1024;
pub const MAX_LABEL_LEN: usize = 256;
pub const MAX_URL_LEN: usize = 8_192;
pub const MAX_ROOTS: usize = 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IndexAction {
    /// Stop applying background changes; events still coalesce (bounded).
    Pause,
    /// Resume: reconcile flagged roots, then drain pending changes.
    Resume,
    /// Forced full rescan (test/diag lever): drops every per-root state
    /// row (cache) and arms reconcile, so every file re-runs the full
    /// extraction pipeline (content, OCR/L1, speech, vector) on the next
    /// maintenance ticks. Heavy by design; bounded work happens in the
    /// background, never inside the IPC handler.
    RescanAll,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub object_id: u64,
    pub score: f64,
    pub kind: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RootInfo {
    pub id: i64,
    pub path: String,
    pub label: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RootStatus {
    pub id: i64,
    pub path: String,
    pub enabled: bool,
    pub needs_reconcile: bool,
    pub indexed_files: u64,
    pub watcher_alive: bool,
    /// Entries skipped this session because the OS refused access. The
    /// daemon logs ACL advice; CLI renders a user-facing hint when > 0.
    pub permission_denied_skipped: u64,
    /// Session-cumulative BLAKE3 digest reuses (identity unchanged);
    /// each reuse saves one file-read hash cost.
    pub hash_reuses: u64,
    /// Session-cumulative BLAKE3 digest computes (new/changed content).
    pub hash_computes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexStatus {
    pub roots: Vec<RootStatus>,
    pub object_docs: u64,
    pub content_docs: u64,
    pub pending_changes: u64,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Ping {
        client_version: String,
    },
    Status,
    Shutdown,
    Search {
        query: String,
        top_k: usize,
    },
    ScanRoot {
        root: String,
    },
    PutNote {
        title: String,
        body: String,
    },
    UpdateNote {
        id: i64,
        title: String,
        body: String,
    },
    DeleteNote {
        id: i64,
    },
    PutBookmark {
        title: String,
        url: String,
        note: String,
    },
    DeleteBookmark {
        id: i64,
    },
    AddRoot {
        root: String,
        label: String,
    },
    ListRoots,
    RemoveRoot {
        id: i64,
    },
    SetRoot {
        id: i64,
        enabled: bool,
    },
    IndexControl {
        action: IndexAction,
    },
    IndexStatus,
    /// Batch 2A: confirmed-duplicate files of one indexed object, resolved
    /// from the identity plane (BLAKE3 digests, same-volume preference).
    Duplicates {
        root_id: u64,
        object_id: u64,
        top_k: usize,
    },
    /// Batch 2B: near-duplicate texts by 64-bit SimHash hamming distance.
    SimilarTo {
        root_id: u64,
        object_id: u64,
        top_k: usize,
    },
    /// Batch 2C: visually similar photos by 64-bit pHash hamming distance.
    PhotoSimilar {
        root_id: u64,
        object_id: u64,
        top_k: usize,
    },
    /// Batch 2C follow-up: all visually-similar photo pairs in one root
    /// plane, distance ascending (bounded row scan; engine-side cap).
    PhotoDupes {
        root_id: u64,
        top_k: usize,
    },
    /// 4B-3: videos sharing scene-keyframe pHashes in one root plane
    /// (best matching keyframe pair, distance = the best-pair hamming).
    VideoSimilar {
        root_id: u64,
        object_id: u64,
        top_k: usize,
    },
    /// Streaming query (§7A.3/§38D.1): reply arrives as 2..=3 frames —
    /// `Start` then `Lexical` (moved as soon as lexical-only ranking is
    /// final), then a terminal `Fused` batch. Read via
    /// `Connection::request_stream`.
    StreamSearch {
        query: String,
        top_k: usize,
    },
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
    /// One frame of a streaming search reply (see [`StreamPhase`]). The
    /// terminal `Fused` frame ends the stream; its hits carry the final
    /// rank the GUI should settle on (stable `object_id` keys).
    StreamBatch {
        seq: u8,
        phase: StreamPhase,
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
    /// Generic success reply for control-plane mutations.
    Ack {
        message: String,
    },
    RootList {
        roots: Vec<RootInfo>,
    },
    IndexInfo {
        status: IndexStatus,
    },
    /// Duplicates answer, one hit per confirmed twin (batch 2A).
    DuplicateList {
        generation: u64,
        hits: Vec<SearchHit>,
    },
    /// Similar answer, one hit per simhash-neighbour (batch 2B).
    SimilarList {
        generation: u64,
        hits: Vec<SearchHit>,
    },
    /// Photo answer, one hit per phash-neighbour (batch 2C).
    PhotoSimilarList {
        generation: u64,
        hits: Vec<SearchHit>,
    },
    /// Photo-dupe answer, one hit per similar pair; `score` carries the
    /// hamming distance of the pair (smaller = more similar).
    PhotoDupesList {
        generation: u64,
        hits: Vec<SearchHit>,
    },
    /// 4B-3 video answer: one hit per scene-keyframe phash-neighbour,
    /// `score` = the best matched keyframe-pair hamming distance.
    VideoSimilarList {
        generation: u64,
        hits: Vec<SearchHit>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestValidationError {
    QueryTooLong(usize),
    TopKTooLarge(usize),
    PathTooLong(usize),
    NoteTooLarge(usize),
    LabelTooLong(usize),
    UrlTooLong(usize),
    EmptyQuery,
    EmptyPath,
    EmptyTitle,
    EmptyUrl,
}

impl Request {
    /// Bounded-resource validation every gateway must enforce.
    pub fn validate(&self) -> Result<(), RequestValidationError> {
        use RequestValidationError::*;
        match self {
            Request::Ping { .. }
            | Request::Status
            | Request::Shutdown
            | Request::ListRoots
            | Request::IndexStatus => Ok(()),
            Request::Search { query, top_k } | Request::StreamSearch { query, top_k } => {
                if query.is_empty() {
                    return Err(EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(QueryTooLong(query.len()));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                Ok(())
            }
            Request::ScanRoot { root } => validate_path(root),
            Request::PutNote { title, body } => {
                if title.is_empty() {
                    return Err(EmptyTitle);
                }
                if body.len() > MAX_NOTE_BODY {
                    return Err(NoteTooLarge(body.len()));
                }
                Ok(())
            }
            Request::UpdateNote { title, body, .. } => {
                if title.is_empty() {
                    return Err(EmptyTitle);
                }
                if body.len() > MAX_NOTE_BODY {
                    return Err(NoteTooLarge(body.len()));
                }
                Ok(())
            }
            Request::DeleteNote { .. } | Request::DeleteBookmark { .. } => Ok(()),
            Request::PutBookmark { title, url, .. } => {
                if title.is_empty() {
                    return Err(EmptyTitle);
                }
                if url.is_empty() {
                    return Err(EmptyUrl);
                }
                if url.len() > MAX_URL_LEN {
                    return Err(UrlTooLong(url.len()));
                }
                Ok(())
            }
            Request::AddRoot { root, label } => {
                validate_path(root)?;
                if label.len() > MAX_LABEL_LEN {
                    return Err(LabelTooLong(label.len()));
                }
                Ok(())
            }
            Request::RemoveRoot { .. } | Request::SetRoot { .. } | Request::IndexControl { .. } => {
                Ok(())
            }
            Request::Duplicates { root_id, top_k, .. }
            | Request::SimilarTo { root_id, top_k, .. }
            | Request::PhotoSimilar { root_id, top_k, .. }
            | Request::PhotoDupes { root_id, top_k }
            | Request::VideoSimilar { root_id, top_k, .. } => {
                if *root_id == 0 {
                    return Err(EmptyPath);
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                Ok(())
            }
        }
    }
}

fn validate_path(root: &str) -> Result<(), RequestValidationError> {
    if root.is_empty() {
        return Err(RequestValidationError::EmptyPath);
    }
    if root.len() > MAX_PATH_LEN {
        return Err(RequestValidationError::PathTooLong(root.len()));
    }
    Ok(())
}

pub fn message_type_of_request(request: &Request) -> u16 {
    match request {
        Request::Ping { .. } => MSG_PING,
        Request::Status => MSG_STATUS,
        Request::Shutdown => MSG_SHUTDOWN,
        Request::Search { .. } => MSG_SEARCH,
        Request::ScanRoot { .. } => MSG_SCAN_ROOT,
        Request::PutNote { .. } => MSG_PUT_NOTE,
        Request::UpdateNote { .. } => MSG_UPDATE_NOTE,
        Request::DeleteNote { .. } => MSG_DELETE_NOTE,
        Request::PutBookmark { .. } => MSG_PUT_BOOKMARK,
        Request::DeleteBookmark { .. } => MSG_DELETE_BOOKMARK,
        Request::AddRoot { .. } => MSG_ADD_ROOT,
        Request::ListRoots => MSG_LIST_ROOTS,
        Request::RemoveRoot { .. } => MSG_REMOVE_ROOT,
        Request::SetRoot { .. } => MSG_SET_ROOT,
        Request::IndexControl { .. } => MSG_INDEX_CONTROL,
        Request::IndexStatus => MSG_INDEX_STATUS,
        Request::Duplicates { .. } => MSG_DUPLICATES,
        Request::SimilarTo { .. } => MSG_SIMILAR_TO,
        Request::PhotoSimilar { .. } => MSG_PHOTO_SIMILAR,
        Request::PhotoDupes { .. } => MSG_PHOTO_DUPES,
        Request::VideoSimilar { .. } => MSG_VIDEO_SIMILAR,
        Request::StreamSearch { .. } => MSG_STREAM_SEARCH,
    }
}

pub fn message_type_of_response(response: &Response) -> u16 {
    match response {
        Response::Pong { .. } => MSG_PONG,
        Response::Status { .. } => MSG_STATUS_REPLY,
        Response::Bye => MSG_BYE,
        Response::SearchFound { .. } => MSG_SEARCH_REPLY,
        Response::StreamBatch { .. } => MSG_STREAM_BATCH,
        Response::ScanDone { .. } => MSG_SCAN_REPLY,
        Response::NoteStored { .. } => MSG_NOTE_REPLY,
        Response::Error { .. } => MSG_ERROR,
        Response::Ack { .. } => MSG_ACK,
        Response::RootList { .. } => MSG_ROOT_LIST,
        Response::IndexInfo { .. } => MSG_INDEX_STATUS,
        Response::DuplicateList { .. } => MSG_DUPLICATE_LIST,
        Response::SimilarList { .. } => MSG_SIMILAR_LIST,
        Response::PhotoSimilarList { .. } => MSG_PHOTO_SIMILAR_LIST,
        Response::PhotoDupesList { .. } => MSG_PHOTO_DUPES_LIST,
        Response::VideoSimilarList { .. } => MSG_VIDEO_SIMILAR_LIST,
    }
}

pub fn expected_response_type(request: &Request) -> u16 {
    match request {
        Request::Ping { .. } => MSG_PONG,
        Request::Status => MSG_STATUS_REPLY,
        Request::Shutdown => MSG_BYE,
        Request::Search { .. } => MSG_SEARCH_REPLY,
        Request::StreamSearch { .. } => MSG_STREAM_BATCH,
        Request::ScanRoot { .. } => MSG_SCAN_REPLY,
        Request::PutNote { .. } => MSG_NOTE_REPLY,
        Request::UpdateNote { .. } => MSG_ACK,
        Request::DeleteNote { .. } => MSG_ACK,
        Request::PutBookmark { .. } => MSG_ACK,
        Request::DeleteBookmark { .. } => MSG_ACK,
        Request::AddRoot { .. } => MSG_ACK,
        Request::ListRoots => MSG_ROOT_LIST,
        Request::RemoveRoot { .. } => MSG_ACK,
        Request::SetRoot { .. } => MSG_ACK,
        Request::IndexControl { .. } => MSG_ACK,
        Request::IndexStatus => MSG_INDEX_STATUS,
        Request::Duplicates { .. } => MSG_DUPLICATE_LIST,
        Request::SimilarTo { .. } => MSG_SIMILAR_LIST,
        Request::PhotoSimilar { .. } => MSG_PHOTO_SIMILAR_LIST,
        Request::PhotoDupes { .. } => MSG_PHOTO_DUPES_LIST,
        Request::VideoSimilar { .. } => MSG_VIDEO_SIMILAR_LIST,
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
    fn photo_dupes_wire_roundtrip_and_validation() {
        let req = Request::PhotoDupes {
            root_id: 7,
            top_k: 25,
        };
        assert_eq!(message_type_of_request(&req), MSG_PHOTO_DUPES);
        assert_eq!(expected_response_type(&req), MSG_PHOTO_DUPES_LIST);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);

        let resp = Response::PhotoDupesList {
            generation: 9,
            hits: vec![SearchHit {
                object_id: 1,
                score: 4.0,
                kind: "photo-dupes".into(),
                name: "a.jpg".into(),
                path: "E:/a.jpg".into(),
            }],
        };
        assert_eq!(message_type_of_response(&resp), MSG_PHOTO_DUPES_LIST);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);

        // 4B-3 video-similar: distinct message ids, wire round trip and
        // the same bounded-resource edges as the other identity lanes.
        let req = Request::VideoSimilar {
            root_id: 7,
            object_id: 3,
            top_k: 25,
        };
        assert_eq!(message_type_of_request(&req), MSG_VIDEO_SIMILAR);
        assert_eq!(expected_response_type(&req), MSG_VIDEO_SIMILAR_LIST);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
        let resp = Response::VideoSimilarList {
            generation: 9,
            hits: vec![SearchHit {
                object_id: 2,
                score: 6.0,
                kind: "video-similar".into(),
                name: "b.mkv".into(),
                path: "E:/b.mkv".into(),
            }],
        };
        assert_eq!(message_type_of_response(&resp), MSG_VIDEO_SIMILAR_LIST);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);
        for bad in [
            Request::VideoSimilar {
                root_id: 1,
                object_id: 2,
                top_k: 0,
            },
            Request::VideoSimilar {
                root_id: 1,
                object_id: 2,
                top_k: usize::MAX,
            },
            Request::VideoSimilar {
                root_id: 0,
                object_id: 2,
                top_k: 5,
            },
        ] {
            assert!(bad.validate().is_err());
        }

        // bounded-resource edges: k=0 and k>cap reject, root_id=0 rejects
        assert!(matches!(
            Request::PhotoDupes {
                root_id: 1,
                top_k: 0
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(0))
        ));
        assert!(
            Request::PhotoDupes {
                root_id: 1,
                top_k: MAX_TOP_K + 1
            }
            .validate()
            .is_err()
        );
        assert!(
            Request::PhotoDupes {
                root_id: 0,
                top_k: 10
            }
            .validate()
            .is_err()
        );
        assert!(
            Request::PhotoDupes {
                root_id: 1,
                top_k: 1
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn root_status_hash_stats_roundtrip() {
        let status = RootStatus {
            id: 3,
            path: "/p".into(),
            enabled: true,
            needs_reconcile: false,
            indexed_files: 5,
            watcher_alive: true,
            permission_denied_skipped: 2,
            hash_reuses: 11,
            hash_computes: u64::MAX,
        };
        let bytes = postcard::to_allocvec(&status).unwrap();
        assert_eq!(postcard::from_bytes::<RootStatus>(&bytes).unwrap(), status);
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

    #[test]
    fn new_message_types_are_distinct_stable_values() {
        for (left, right) in (MSG_PING..=MSG_ROOT_LIST).zip((MSG_PING + 1)..=MSG_ROOT_LIST) {
            assert_ne!(left, right);
        }
        assert_eq!(
            message_type_of_request(&Request::IndexStatus),
            MSG_INDEX_STATUS
        );
        assert_eq!(
            message_type_of_request(&Request::IndexControl {
                action: IndexAction::Pause
            }),
            MSG_INDEX_CONTROL
        );
        assert_eq!(
            message_type_of_response(&Response::Ack {
                message: "ok".into()
            }),
            MSG_ACK
        );
        assert_eq!(
            expected_response_type(&Request::UpdateNote {
                id: 1,
                title: "t".into(),
                body: String::new()
            }),
            MSG_ACK
        );
    }

    #[test]
    fn control_plane_roundtrips() {
        let req = Request::AddRoot {
            root: "/home/user/books".into(),
            label: "books".into(),
        };
        let req_back: Request =
            postcard::from_bytes(&postcard::to_allocvec(&req).unwrap()).unwrap();
        assert_eq!(req_back, req);

        let resp = Response::IndexInfo {
            status: IndexStatus {
                roots: vec![RootStatus {
                    id: 1,
                    path: "/home/user/books".into(),
                    enabled: true,
                    needs_reconcile: false,
                    indexed_files: 99,
                    watcher_alive: true,
                    permission_denied_skipped: 0,
                    hash_reuses: 0,
                    hash_computes: 0,
                }],
                object_docs: 99,
                content_docs: 300,
                pending_changes: 5,
                paused: false,
            },
        };
        let resp_back: Response =
            postcard::from_bytes(&postcard::to_allocvec(&resp).unwrap()).unwrap();
        assert_eq!(resp_back, resp);
    }

    #[test]
    fn control_plane_validation_bounds() {
        // AddRoot label boundary: MAX_LABEL_LEN ok, +1 rejected
        let base = Request::AddRoot {
            root: "/x".into(),
            label: String::new(),
        };
        assert!(base.validate().is_ok());
        let long_ok = Request::AddRoot {
            root: "/x".into(),
            label: "l".repeat(MAX_LABEL_LEN),
        };
        assert!(long_ok.validate().is_ok());
        let long_bad = Request::AddRoot {
            root: "/x".into(),
            label: "l".repeat(MAX_LABEL_LEN + 1),
        };
        assert!(matches!(
            long_bad.validate(),
            Err(RequestValidationError::LabelTooLong(_))
        ));
        // bookmark url boundary + empty title/url
        assert!(
            Request::PutBookmark {
                title: "t".into(),
                url: "u".repeat(MAX_URL_LEN),
                note: String::new()
            }
            .validate()
            .is_ok()
        );
        assert!(
            Request::PutBookmark {
                title: "t".into(),
                url: "u".repeat(MAX_URL_LEN + 1),
                note: String::new()
            }
            .validate()
            .is_err()
        );
        assert!(
            Request::PutBookmark {
                title: String::new(),
                url: "u".into(),
                note: String::new()
            }
            .validate()
            .is_err()
        );
        // delete/update note ids validate vacuously (id magnitude is caller's)
        assert!(Request::DeleteNote { id: -1 }.validate().is_ok());
        // empty path on ScanRoot/AddRoot both rejected
        assert!(
            Request::AddRoot {
                root: String::new(),
                label: "l".into()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn validation_edge_arms_type() {
        // UpdateNote: empty title / body over cap
        assert!(
            Request::UpdateNote {
                id: 1,
                title: "t".into(),
                body: "x".repeat(MAX_NOTE_BODY + 1),
            }
            .validate()
            .is_err()
        );
        assert!(
            Request::UpdateNote {
                id: 1,
                title: String::new(),
                body: "b".into(),
            }
            .validate()
            .is_err()
        );
        // PutBookmark: empty url
        assert!(
            Request::PutBookmark {
                title: "t".into(),
                url: String::new(),
                note: String::new(),
            }
            .validate()
            .is_err()
        );
        // AddRoot: path over cap
        assert!(matches!(
            Request::AddRoot {
                root: "a".repeat(MAX_PATH_LEN + 1),
                label: "l".into(),
            }
            .validate(),
            Err(RequestValidationError::PathTooLong(_))
        ));
    }

    #[test]
    fn stream_search_validates_like_search() {
        assert!(
            Request::StreamSearch {
                query: "电视".into(),
                top_k: 10
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::StreamSearch {
                query: String::new(),
                top_k: 10
            }
            .validate(),
            Err(RequestValidationError::EmptyQuery)
        ));
        assert!(matches!(
            Request::StreamSearch {
                query: "a".repeat(MAX_QUERY_LEN + 1),
                top_k: 10
            }
            .validate(),
            Err(RequestValidationError::QueryTooLong(_))
        ));
        assert!(
            Request::StreamSearch {
                query: "a".repeat(MAX_QUERY_LEN),
                top_k: 10
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::StreamSearch {
                query: "a".into(),
                top_k: 0
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(0))
        ));
        assert!(matches!(
            Request::StreamSearch {
                query: "a".into(),
                top_k: MAX_TOP_K + 1
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(_))
        ));
        assert!(
            Request::StreamSearch {
                query: "a".into(),
                top_k: MAX_TOP_K
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn stream_message_types_are_distinct_and_typed() {
        assert_eq!(MSG_STREAM_SEARCH, MSG_VIDEO_SIMILAR_LIST + 1);
        assert_eq!(MSG_STREAM_BATCH, MSG_STREAM_SEARCH + 1);
        let req = Request::StreamSearch {
            query: "x".into(),
            top_k: 5,
        };
        assert_eq!(message_type_of_request(&req), MSG_STREAM_SEARCH);
        assert_eq!(expected_response_type(&req), MSG_STREAM_BATCH);
        let resp = Response::StreamBatch {
            seq: 1,
            phase: StreamPhase::Lexical,
            generation: 3,
            hits: Vec::new(),
        };
        assert_eq!(message_type_of_response(&resp), MSG_STREAM_BATCH);
        for (left, right) in (MSG_PING..=MSG_STREAM_BATCH).zip((MSG_PING + 1)..=MSG_STREAM_BATCH) {
            assert_ne!(left, right);
        }
    }

    #[test]
    fn stream_batch_wire_roundtrip() {
        let hit = SearchHit {
            object_id: 0x88_00_00_00_01,
            score: 2.25,
            kind: "file".into(),
            name: "照片.jpg".into(),
            path: "/tmp/照片.jpg".into(),
        };
        for phase in [StreamPhase::Start, StreamPhase::Lexical, StreamPhase::Fused] {
            let batch = Response::StreamBatch {
                seq: 7,
                phase,
                generation: 33,
                hits: vec![hit.clone()],
            };
            let bytes = postcard::to_allocvec(&batch).unwrap();
            let back: Response = postcard::from_bytes(&bytes).unwrap();
            assert_eq!(back, batch);
        }
        let req = Request::StreamSearch {
            query: "斑马 elephant".into(),
            top_k: 3,
        };
        let bytes = postcard::to_allocvec(&req).unwrap();
        let back: Request = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back, req);
    }
}
