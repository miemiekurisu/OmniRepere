pub mod client;
pub mod codec;
pub mod messages;
pub mod server;
#[cfg(windows)]
pub mod win_sec;

pub use client::{Connection, connect_within, next_request_id, request_within};
pub use codec::{IpcError, MAX_PAYLOAD_LEN, PROTOCOL_MAJOR, PROTOCOL_MINOR};
pub use messages::{
    CollectionRefView, CollectionView, DocumentPreviewContent, DocumentPreviewSegment,
    DownloadSource, FileNoteView, FileTagView, GroupSample, HIGHLIGHT_SPANS_PER_EVIDENCE_MAX,
    HierarchyDir, IndexAction, IndexMode, IndexStatus, MAX_EVIDENCE_SECTION_LEN, MAX_EXTENSION_LEN,
    MAX_PREVIEW_CHARS, MAX_PREVIEW_IMAGE_SIDE, MAX_PREVIEW_SECTION_LEN, MAX_PREVIEW_SEGMENT_BOXES,
    MAX_PREVIEW_SEGMENTS, MAX_SEARCH_FILTER_EXPR_NODES, MAX_SEARCH_FILTERS, MAX_STREAM_FRAMES,
    MAX_TIME_NEIGHBOR_WINDOW_MS, MAX_TOP_K, MatchEvidence, ModelDownloadRow, ModelDownloadState,
    ModelLaneStatus, ModelStatus, ObjectHeavyStatus, PARSE_FAIL_PAGE_MAX, ParseFailureRow,
    PreviewLocator, PreviewMode, PreviewSegmentBox, PreviewSegmentGeometry, PreviewSource,
    PreviewStatus, ReanalyzeJobState, ReanalyzeJobStatus, Request, RequestValidationError,
    Response, RootInfo, RootStatus, SCENES_PER_EVIDENCE_MAX, SEARCH_HIT_DUPLICATE_SAMPLE_MAX,
    SceneView, ScheduleEntryView, SearchFilter, SearchFilterExpr, SearchHit, SearchOptions,
    SmartCollectionView, StreamPhase, evidence_kind,
};
pub use server::{Handler, MAX_CONNECTIONS, ServerShutdown, serve_forever, serve_until};
