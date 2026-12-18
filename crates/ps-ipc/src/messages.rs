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
// Business-projector mutations (collection/schedule/settings). Existing
// message ids stay frozen; these entries extend the request vocabulary.
pub const MSG_PUT_COLLECTION: u16 = 38;
pub const MSG_DELETE_COLLECTION: u16 = 39;
pub const MSG_PUT_SCHEDULE: u16 = 40;
pub const MSG_DELETE_SCHEDULE: u16 = 41;
pub const MSG_PUT_SETTING: u16 = 42;
pub const MSG_DELETE_SETTING: u16 = 43;
pub const MSG_PHOTO_PREVIEW: u16 = 44;
pub const MSG_PHOTO_PREVIEW_PATH: u16 = 45;
pub const MSG_PHOTO_METADATA_SEARCH: u16 = 46;
pub const MSG_PHOTO_METADATA_LIST: u16 = 47;
pub const MSG_SEARCH_FILTERED: u16 = 48;
pub const MSG_BUSINESS_BACKUP: u16 = 49;
pub const MSG_BUSINESS_RESTORE: u16 = 50;
pub const MSG_CAPABILITIES: u16 = 51;
pub const MSG_CAPABILITIES_LIST: u16 = 52;
pub const MSG_CANCEL_SEARCH: u16 = 53;
pub const MSG_SEARCH_PAGE: u16 = 54;
pub const MSG_SEARCH_PAGE_FOUND: u16 = 55;
pub const MSG_CONTENT_GROUP: u16 = 56;
pub const MSG_CONTENT_GROUP_LIST: u16 = 57;
/// Batch 4C-v1: directory-level aggregation of one fused query.
pub const MSG_HIERARCHY_DIRS: u16 = 58;
/// Reply rows for [`Request::HierarchyDirs`].
pub const MSG_HIERARCHY_DIR_LIST: u16 = 59;
/// doc §25.3: upsert the short note attached to one file path.
pub const MSG_PUT_FILE_NOTE: u16 = 60;
/// doc §25.3: read the note attached to one file path.
pub const MSG_GET_FILE_NOTE: u16 = 61;
/// doc §25.3: remove the note attached to one file path.
pub const MSG_DELETE_FILE_NOTE: u16 = 62;
/// Reply carrying the file note (or `None`) for [`Request::GetFileNote`].
pub const MSG_FILE_NOTE_REPLY: u16 = 63;
/// doc §25.2: list all collections with member counts.
pub const MSG_LIST_COLLECTIONS: u16 = 64;
/// Reply rows for [`Request::ListCollections`] / [`Request::GetFileCollections`].
pub const MSG_COLLECTION_LIST: u16 = 65;
/// doc §25.2: add one file reference to a collection.
pub const MSG_ADD_FILE_TO_COLLECTION: u16 = 66;
/// doc §25.2: remove one file reference from a collection.
pub const MSG_REMOVE_FILE_FROM_COLLECTION: u16 = 67;
/// doc §25.2: which collections reference a file path.
pub const MSG_GET_FILE_COLLECTIONS: u16 = 68;
/// doc §25.2: create a collection (answers [`Response::CollectionStored`]).
pub const MSG_CREATE_COLLECTION: u16 = 69;
/// Reply carrying the id of a freshly created collection.
pub const MSG_COLLECTION_STORED: u16 = 70;
/// Reply rows for [`Request::GetFileCollections`] (lightweight references).
pub const MSG_FILE_COLLECTIONS_LIST: u16 = 71;
/// doc §25.2: the member file paths inside one collection (window list).
pub const MSG_LIST_COLLECTION_FILES: u16 = 72;
/// Reply rows for [`Request::ListCollectionFiles`].
pub const MSG_COLLECTION_FILES_LIST: u16 = 73;
/// doc §29: invalidate all regenerable preview files in the ingest-owned
/// cache. This answers [`Response::Ack`].
pub const MSG_CLEAR_PREVIEW_CACHE: u16 = 74;
/// doc §29: remove every note (including file-note bindings).
pub const MSG_CLEAR_NOTES: u16 = 75;
/// doc §29: remove every bookmark. This answers [`Response::Ack`].
pub const MSG_CLEAR_BOOKMARKS: u16 = 76;
/// Search-settings-aware streaming request; replies use MSG_STREAM_BATCH.
pub const MSG_STREAM_SEARCH_OPTIONS: u16 = 77;
/// Search-settings-aware filtered search; replies use MSG_SEARCH_REPLY.
pub const MSG_SEARCH_FILTERED_OPTIONS: u16 = 78;
/// doc §25.2: list bounded schedule rows in start-time order.
pub const MSG_LIST_SCHEDULE: u16 = 79;
/// Reply rows for [`Request::ListSchedule`].
pub const MSG_SCHEDULE_LIST: u16 = 80;
/// Read-only model lane availability for Settings diagnostics.
pub const MSG_MODEL_STATUS: u16 = 81;
/// Reply rows for [`Request::ModelStatus`].
pub const MSG_MODEL_STATUS_REPLY: u16 = 82;
/// doc §56: list persisted dynamic query definitions.
pub const MSG_LIST_SMART_COLLECTIONS: u16 = 83;
/// Reply rows for [`Request::ListSmartCollections`].
pub const MSG_SMART_COLLECTION_LIST: u16 = 84;
/// Create/update a dynamic query definition; answers [`Response::Ack`].
pub const MSG_PUT_SMART_COLLECTION: u16 = 85;
/// Delete a dynamic query definition; answers [`Response::Ack`].
pub const MSG_DELETE_SMART_COLLECTION: u16 = 86;
/// Boolean-filter search; replies use MSG_SEARCH_REPLY.
pub const MSG_SEARCH_FILTERED_EXPR: u16 = 87;
/// Same-time file neighbours around one indexed object; replies use
/// MSG_SIMILAR_LIST because the row shape and GUI consumption are identical.
pub const MSG_TIME_NEIGHBORS: u16 = 88;
/// doc §25.1: set or clear a one-per-file favorite; answers [`Response::Ack`].
pub const MSG_PUT_FILE_FAVORITE: u16 = 89;
/// doc §25.1: read whether a path is favorite.
pub const MSG_GET_FILE_FAVORITE: u16 = 90;
/// Reply carrying favorite state for [`Request::GetFileFavorite`].
pub const MSG_FILE_FAVORITE_REPLY: u16 = 91;
/// Streaming request carrying structured hard filters; replies use
/// MSG_STREAM_BATCH.
pub const MSG_STREAM_SEARCH_FILTERED_OPTIONS: u16 = 96;
/// GUI preference read request; replies use MSG_SETTING.
pub const MSG_GET_SETTING: u16 = 97;
/// GUI preference value reply (value is `None` when not persisted).
pub const MSG_SETTING: u16 = 98;
/// doc §68: add one searchable tag to a path; answers [`Response::Ack`].
pub const MSG_PUT_FILE_TAG: u16 = 92;
/// doc §68: remove one tag from a path; answers [`Response::Ack`].
pub const MSG_DELETE_FILE_TAG: u16 = 93;
/// doc §68: read the deterministic tag list attached to a path.
pub const MSG_GET_FILE_TAGS: u16 = 94;
/// Reply carrying the tag list for [`Request::GetFileTags`].
pub const MSG_FILE_TAGS_REPLY: u16 = 95;
// v22: paged search that carries the GUI's explicit search options, so a
// client that turned semantic fusion off keeps that choice across pages.
// The v21 `SearchPage` frame stays byte-identical for older clients.
pub const MSG_SEARCH_PAGE_OPTIONS: u16 = 99;
// v23: per-object deep-analysis state (KI-2026-11-01-08). A dedicated request
// is required because neither the durable pending row nor the queue alone can
// distinguish "never queued" from "finished".
pub const MSG_OBJECT_STATUS: u16 = 100;
pub const MSG_OBJECT_STATUS_REPLY: u16 = 101;
// v26 (PR-2 of the RC document-hit preview plan): one bounded, cancellable
// document text preview for the row the user actually selected. The request is
// owned by the query plane so a slow document read can never block an index
// write, and the reply is capped by MAX_PREVIEW_CHARS.
pub const MSG_DOCUMENT_PREVIEW: u16 = 102;
pub const MSG_DOCUMENT_PREVIEW_REPLY: u16 = 103;
// v31 (PR-5.0, KI-CAP-1): re-extract exactly one indexed object in place. The
// job is durable and idempotent, so re-requesting an object already queued or
// already done costs one state read instead of another extraction.
pub const MSG_REANALYZE_OBJECT: u16 = 104;
pub const MSG_REANALYZE_OBJECT_REPLY: u16 = 105;
// v33 (KI-2026-11-14-05/06): cancel one in-flight document preview by its
// frame request id. Distinct from MSG_CANCEL_SEARCH so a cancelled preview
// never consumes a search-cancellation slot; the reply is MSG_ACK.
pub const MSG_CANCEL_DOCUMENT_PREVIEW: u16 = 106;
// v37 (KI-DOC-OBS-1 / KI-2026-11-18-01): read-only enumeration of durable
// parse-failure rows plus read-only re-analysis job state. Both answer
// questions a diagnostic must not pay an extraction for.
pub const MSG_PARSE_FAILURES: u16 = 107;
pub const MSG_PARSE_FAILURE_LIST: u16 = 108;
pub const MSG_REANALYZE_STATUS_QUERY: u16 = 109;
// v39: in-app model installation. Start/cancel are ingest-owned writes;
// status is a read-only snapshot. Separate frames keep the model catalog
// out of the search wire family entirely.
pub const MSG_MODEL_DOWNLOAD_START: u16 = 110;
pub const MSG_MODEL_DOWNLOAD_CANCEL: u16 = 111;
pub const MSG_MODEL_DOWNLOAD_STATUS: u16 = 112;
pub const MSG_MODEL_DOWNLOAD_STATUS_REPLY: u16 = 113;

/// Hard page cap for `Request::ParseFailures`. One page is bounded by
/// `rows * (row + path)` so the reply stays well inside `MAX_PAYLOAD_LEN`.
pub const PARSE_FAIL_PAGE_MAX: u32 = 256;

/// Hard cursor ceiling for paged search (§7A.2 bounded queries): deeper
/// offset pages must be narrowed by filters, not walked blindly.
pub const MAX_SEARCH_PAGE_CURSOR: u64 = 100_000;
pub const MAX_PHOTO_RADIUS_M: u32 = 1_000_000;
pub const MAX_GPS_E7: i32 = 1_800_000_000;
pub const MAX_SEARCH_FILTERS: usize = 16;
/// Hard node ceiling for a wire filter expression. It matches the search
/// backend node ceiling without making ps-ipc depend on ps-search.
pub const MAX_SEARCH_FILTER_EXPR_NODES: usize = 64;
pub const MAX_EXTENSION_LEN: usize = 64;
/// Maximum bytes in an optional Smart Collection view tag.
pub const MAX_SMART_VIEW_LEN: usize = 32;
/// Hard half-window for time neighbours: the widest GUI preset is one week.
pub const MAX_TIME_NEIGHBOR_WINDOW_MS: i64 = 302_400_000;
/// Hard byte ceiling for the text of one document preview reply. The RC plan
/// asks for 4-8 KiB; the daemon never sends more, so a hostile or buggy peer
/// cannot turn one row selection into an unbounded allocation.
pub const MAX_PREVIEW_CHARS: usize = 8_192;
/// Hard cap on segments per preview reply (plan: at most 3 relevant passages).
pub const MAX_PREVIEW_SEGMENTS: usize = 3;
/// Hard cap on OCR line rectangles per preview passage. A passage usually
/// spans one page or one text block; 32 lines is enough to frame the
/// matched region without letting a corrupt map turn one reply into a
/// bitmap of thousands of rectangles.
pub const MAX_PREVIEW_SEGMENT_BOXES: usize = 32;
/// Source images larger than this are not mapped: the GUI raster it draws
/// is far smaller, and the cap keeps corrupt geometry out of the client.
pub const MAX_PREVIEW_IMAGE_SIDE: u32 = 65_535;
/// Section locators are short human labels ("chapter 3"), never paths.
pub const MAX_PREVIEW_SECTION_LEN: usize = 256;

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
pub const MAX_BUSINESS_TEXT_LEN: usize = MAX_NOTE_BODY;
pub const MAX_EXCLUDE_RULES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Forced full rescan of one root: drops that root's indexed artifacts
    /// only, then lets the maintenance service re-attach and rebuild it.
    RescanRoot(i64),
    /// Merge-join one root against the filesystem without dropping state.
    /// Changed files re-extract normally; missing files are removed.
    ReconcileRoot(i64),
    /// Backend-owned hidden-file indexing switch. Applying a change arms
    /// every live root's reconcile so newly included or newly excluded
    /// files converge through the normal bounded maintenance path.
    SetIncludeHidden(bool),
    /// Backend-owned directory exclusion policy. The engine canonicalizes
    /// rules once, prunes full scans, and drops watcher events under any
    /// excluded directory. A changed policy arms reconcile on every root.
    SetExcludeDirs(Vec<String>),
    /// User-selected resource-policy mode. `Auto` removes the override so
    /// the governor follows live battery/CPU/memory signals again.
    SetIndexMode(IndexMode),
    /// Runtime analysis-lane policy. Values are backend-bounded; changes
    /// affect future files and do not start an implicit full rescan.
    SetAnalysisLanes {
        l2: bool,
        l2_clip: bool,
        video_frames: bool,
        video_asr_seconds: u64,
        concepts: bool,
    },
    /// KI-2026-11-14-01 idle-only indexing policy. `idle_probe_interval_secs`
    /// is clamped to the hard 5-minute floor at the engine; the toggle takes
    /// effect on the next maintenance tick without an implicit rescan.
    SetIdlePolicy {
        idle_only: bool,
        idle_probe_interval_secs: u64,
    },
}

/// Bounded user-facing background-work policy. Manual Pause/Resume remains a
/// separate gate so restoring Auto does not accidentally resume a paused index.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IndexMode {
    #[default]
    Auto,
    Quiet,
    Fast,
}

impl IndexMode {
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Quiet => "quiet",
            Self::Fast => "fast",
        }
    }

    #[must_use]
    pub fn from_tag(tag: &str) -> Self {
        match tag {
            "quiet" => Self::Quiet,
            "fast" => Self::Fast,
            _ => Self::Auto,
        }
    }
}

/// Structured hard filter used by `Request::SearchFiltered`/`SearchPage`.
/// Semantics (§7A.2): a repeated ANY variant ORs within itself; different
/// variants AND. `Extension` constrains the indexed file planes directly;
/// the metadata filters (`RootId`/`Kind`/`MTime*`/`Size*`) are evaluated
/// by the engine against business/state truth — time/size are file-row
/// facts, so they restrict hits to `file` kinds by construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchFilter {
    /// ASCII extension, lowercased by the engine (`path_extension`
    /// normalization); repeatable → OR.
    Extension(String),
    /// Indexed-root restriction (files only); repeatable → OR.
    RootId(u64),
    /// Object-kind restriction, member of the fixed kind vocabulary
    /// (`file|note|bookmark|collection|schedule|setting`); repeatable → OR.
    Kind(String),
    /// Inclusive mtime window start (epoch ms); repeats AND via max().
    MTimeStart(i64),
    /// Inclusive mtime window end (epoch ms); repeats AND via min().
    MTimeEnd(i64),
    /// Inclusive size window start (bytes); repeats AND via max().
    SizeMin(u64),
    /// Inclusive size window end (bytes); repeats AND via min().
    SizeMax(u64),
    /// Directory-prefix restriction (doc §17.1 所在位置): every hit path
    /// must live under this directory (recursive, boundary-exact). AND with
    /// the other filter lanes; requires the engine's `path_raw` index lane
    /// (a pre-`path_raw` index answers with a reindex error, never silent
    /// empty results).
    PathPrefix(String),
    /// Directory-prefix exclusion: remove every hit whose path lives under
    /// this directory. Repeats AND (each exclusion must not hold); requires
    /// the same `path_raw` lane as positive prefix filtering.
    NotPathPrefix(String),
    /// Relation restriction (doc §15.2 关系): retain only file rows in a
    /// content group with at least one additional copy. Repeats are
    /// idempotent and AND with all other lanes.
    HasDuplicates,
    /// Relation restriction (doc §15.2 关系): retain only file rows backed
    /// by a business-plane file note. Repeats are idempotent and AND with
    /// all other lanes.
    HasNotes,
    /// Relation restriction (doc §15.2 关系): retain only file rows in any
    /// business-plane collection. Repeats are idempotent and AND with all
    /// other lanes.
    InAnyCollection,
    /// Source restriction: retain objects with OCR-derived content. Repeats
    /// are idempotent and AND with all other lanes.
    HasOcr,
    /// Source restriction: retain objects with ASR transcript content.
    /// Repeats are idempotent and AND with all other lanes.
    HasAsr,
    /// Source restriction: retain objects with image/video semantic text
    /// (concept/caption lanes). Repeats are idempotent and AND with all
    /// other lanes.
    HasImageSemantic,
}

impl SearchFilter {
    /// True when the filter needs the writer's per-object `FileRecord`
    /// facts (size/mtime). Only the ingest plane's EngineState carries
    /// them; the query mirror keeps an empty state plane, where the
    /// allowlist build would see zero rows and answer a silent empty set.
    /// Routing callers use this to forward such a search to the ingest
    /// daemon instead of serving it locally.
    #[must_use]
    pub fn requires_file_metadata(&self) -> bool {
        matches!(
            self,
            Self::MTimeStart(_) | Self::MTimeEnd(_) | Self::SizeMin(_) | Self::SizeMax(_)
        )
    }
}

/// Bounded Boolean AST over SearchFilter. All and Any require at least one
/// child; Not is combined with the lexical query by the engine. This is a
/// separate wire type so the protocol never depends on backend enums.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchFilterExpr {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Leaf(SearchFilter),
}

impl SearchFilterExpr {
    /// True when any leaf needs the writer's per-object `FileRecord` facts.
    /// Same explicit-stack walk as `node_count`, with the same hard bound:
    /// an over-budget payload answers `true` (forward it) rather than
    /// growing the walk unbounded.
    #[must_use]
    pub fn requires_file_metadata(&self) -> bool {
        let mut pending = Vec::with_capacity(MAX_SEARCH_FILTER_EXPR_NODES);
        pending.push(self);
        let mut seen = 0usize;
        while let Some(expression) = pending.pop() {
            seen = seen.saturating_add(1);
            if seen > MAX_SEARCH_FILTER_EXPR_NODES {
                return true;
            }
            match expression {
                Self::Leaf(filter) => {
                    if filter.requires_file_metadata() {
                        return true;
                    }
                }
                Self::Not(child) => pending.push(child),
                Self::All(children) | Self::Any(children) => {
                    if pending.len().saturating_add(children.len()) > MAX_SEARCH_FILTER_EXPR_NODES {
                        return true;
                    }
                    pending.extend(children);
                }
            }
        }
        false
    }

    /// Explicit-stack traversal, matching the backend AST bound: malformed
    /// or deeply nested payload can never recurse or allocate unbounded.
    #[must_use]
    pub fn node_count(&self) -> usize {
        let mut nodes = 0usize;
        let mut pending = Vec::with_capacity(MAX_SEARCH_FILTER_EXPR_NODES);
        pending.push(self);
        while let Some(expression) = pending.pop() {
            nodes = nodes.saturating_add(1);
            if nodes > MAX_SEARCH_FILTER_EXPR_NODES {
                return usize::MAX;
            }
            match expression {
                Self::Leaf(_) => {}
                Self::Not(child) => pending.push(child),
                Self::All(children) | Self::Any(children) => {
                    if !children.is_empty() {
                        pending.extend(children);
                    }
                }
            }
            if pending.len() >= MAX_SEARCH_FILTER_EXPR_NODES {
                return usize::MAX;
            }
        }
        nodes
    }

    /// Reject a tree over the shared node budget. One walk enforces both
    /// caps -- total nodes and the pending frontier -- so nothing here can
    /// iterate or allocate past [`MAX_SEARCH_FILTER_EXPR_NODES`].
    pub fn validate(&self) -> Result<(), RequestValidationError> {
        let mut nodes = 0usize;
        let mut pending = Vec::with_capacity(MAX_SEARCH_FILTER_EXPR_NODES);
        pending.push(self);
        while let Some(expression) = pending.pop() {
            nodes = nodes.saturating_add(1);
            if nodes > MAX_SEARCH_FILTER_EXPR_NODES {
                return Err(RequestValidationError::SearchFilterExprTooLarge);
            }
            match expression {
                Self::Leaf(filter) => {
                    validate_search_filters(std::slice::from_ref(filter))?;
                }
                Self::Not(child) => pending.push(child),
                Self::All(children) | Self::Any(children) => {
                    if children.is_empty() {
                        return Err(RequestValidationError::EmptySearchFilterGroup);
                    }
                    pending.extend(children);
                }
            }
            if pending.len() >= MAX_SEARCH_FILTER_EXPR_NODES {
                return Err(RequestValidationError::SearchFilterExprTooLarge);
            }
        }
        Ok(())
    }
}
/// Engine-known object kinds (display vocabulary of `SearchHit.kind`).
pub const SEARCH_FILTER_KINDS: [&str; 6] = [
    "file",
    "note",
    "bookmark",
    "collection",
    "schedule",
    "setting",
];

/// Batch 2F: first-screen duplicate evidence rides on the hit itself, while
/// the full group stays one cheap `Request::Duplicates` click away.
pub const SEARCH_HIT_DUPLICATE_SAMPLE_MAX: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSample {
    pub object_id: u64,
    pub name: String,
    pub path: String,
}

/// Stable evidence-kind keys carried on the wire (doc §11.2/§32). The GUI
/// maps each key to its localized label ("正文" / "文件名" / ...).
pub mod evidence_kind {
    /// Matched in the stored file name.
    pub const NAME: &str = "name";
    /// Matched in the stored path.
    pub const PATH: &str = "path";
    /// Matched in the stored extension.
    pub const EXTENSION: &str = "extension";
    /// Matched in the extracted body text (TextStore-backed snippet).
    pub const BODY: &str = "body";
    /// Matched in a hierarchical section label (chapter/scene, Batch 4C).
    pub const SECTION: &str = "section";
    /// Matched in OCR-derived text (photo OCR / scanned-PDF OCR,
    /// ADR-MODEL-002): its own field so hits are labeled "OCR"
    /// (doc §11.2/§32) instead of the misleading generic "正文".
    pub const OCR: &str = "ocr";
    /// Semantic-recall row (vector plane) without lexical evidence.
    pub const SEMANTIC: &str = "semantic";
    /// Folder row folded from path-only matches (see `ps_engine::folder_fold`):
    /// the query matched an ancestor directory name, not the file itself, so
    /// the row stands for the directory and is rendered with a folder icon.
    pub const FOLDER: &str = "folder";
}

/// One bounded piece of match evidence: the single most explanatory matched
/// field plus a short snippet around the first hit (doc §11.2/§32). The
/// snippet is capped at ~120 chars; empty when no text is available.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MatchEvidence {
    /// Evidence kind key (see [`evidence_kind`]): "name" / "path" /
    /// "extension" / "body" / "section" / "ocr" / "semantic".
    pub kind: String,
    /// Bounded snippet centered on the first match; empty when unavailable.
    #[serde(default)]
    pub snippet: String,
    /// Additional matches beyond the primary one, for "另有 N 处匹配"
    /// (doc §32). u16 keeps the wire cost bounded.
    #[serde(default)]
    pub extra_matches: u16,
    /// doc §40.2/§40.3: the best matching video scene's start second when
    /// the front-most content segment came from a timed lane (subtitle or
    /// ASR). `None` for untimed lanes and non-media hits — the row then
    /// honestly omits the "最佳命中 hh:mm:ss" line.
    #[serde(default)]
    pub best_ts_secs: Option<u32>,
    /// doc §40.2: the bounded matched-scene list (subtitle/ASR) for one
    /// video hit, sorted by start second; empty for other kinds. The GUI
    /// shows only the count until the user expands (§40.2 "展开后才列出
    /// 场景"). Capped by [`SCENES_PER_EVIDENCE_MAX`].
    #[serde(default)]
    pub scenes: Vec<SceneView>,
    /// doc §12.2/§18.3: 1-based PDF page holding the first body hit when
    /// the front-most content segment came from the PDF page lane
    /// (`page-N` section). `None` for other kinds and pre-reindex
    /// unstored-section indexes — the row then honestly omits the
    /// "第 N 页" line.
    #[serde(default)]
    pub page_no: Option<u32>,
    /// PR-4: 1-based PPTX slide in verified playback order (`slide-N`
    /// section). `None` for non-PPTX and flat-fallback decks — the row then
    /// honestly omits the "第 N 张幻灯片" line.
    #[serde(default)]
    pub slide_no: Option<u32>,
    /// v30: the front-most content hit's human-readable section label
    /// (`chapter-2:初雪` from the Batch 4C heading lane, EPUB chapters, and
    /// any other labeled lane). `None` when the label is a machine anchor
    /// that already has a typed field (`page-N` / `slide-N`), when the hit
    /// came from the object plane only, or when the label exceeds
    /// [`MAX_EVIDENCE_SECTION_LEN`]. The GUI forwards it verbatim as
    /// `PreviewLocator::Section`, so the Tier-1 re-parse can open the exact
    /// chapter instead of a whole-body prefix.
    #[serde(default)]
    pub section: Option<String>,
    /// v40 (A2): server-proven match spans inside `snippet`, as UTF-8 byte
    /// ranges `[start, end)` relative to the snippet string. The GUI paints
    /// these as exact (red) hits instead of re-deriving them from the query,
    /// which is what made CJK highlighting drift. Empty when the peer has no
    /// spans (name/path evidence, semantic rows, a pre-v40 daemon) and the
    /// GUI falls back to its local approximation. Bounded by
    /// [`HIGHLIGHT_SPANS_PER_EVIDENCE_MAX`], sorted, non-overlapping and
    /// char-boundary aligned.
    #[serde(default)]
    pub highlight_spans: Vec<(u32, u32)>,
}

/// Hard cap on server-proven highlight spans carried by one
/// [`MatchEvidence`]. Keeps the aligned evidence sidecar bounded per hit.
pub const HIGHLIGHT_SPANS_PER_EVIDENCE_MAX: usize = 32;

/// One matched video scene over the wire (doc §40.2): the start second
/// inside the media timeline plus the scene label and a bounded text
/// sample. Text is capped at the engine; the list itself is capped by
/// [`SCENES_PER_EVIDENCE_MAX`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneView {
    /// Scene start second in the media timeline.
    pub start_s: u32,
    /// Hierarchical label (`scene-3`) or empty for flat ASR windows.
    pub label: String,
    /// Bounded scene text (subtitle dialogue / ASR window transcript).
    pub text: String,
}

/// Hard cap on matched scenes shipped inside one [`MatchEvidence`]; keeps
/// the aligned evidence vec bounded for a many-scene video (doc §40.2).
pub const SCENES_PER_EVIDENCE_MAX: usize = 16;

/// Hard cap on the section label carried by one [`MatchEvidence`]. It is the
/// same byte bound the preview request enforces (`MAX_PREVIEW_SECTION_LEN`),
/// so any label a hit hands the GUI can always be sent back as a
/// `PreviewLocator::Section`; longer labels degrade to `None` rather than
/// producing a locator the daemon would reject.
pub const MAX_EVIDENCE_SECTION_LEN: usize = MAX_PREVIEW_SECTION_LEN;

/// Explicit behavior controls for a stream search. Defaults preserve the
/// historical engine contract: fuzzy is a bounded empty-result fallback and
/// semantic fusion is the terminal refinement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchOptions {
    pub fuzzy: bool,
    pub semantic: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            fuzzy: true,
            semantic: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub object_id: u64,
    pub score: f64,
    pub kind: String,
    pub name: String,
    pub path: String,
    /// Additional known copies for this content, capped at 64. With group
    /// overflow, `64` means "at least 64 additional copies", not exact.
    #[serde(default)]
    pub duplicates: u16,
    /// ContentIdentity token used to fetch the full duplicate group.
    #[serde(default)]
    pub group_token: Option<[u8; 32]>,
    /// A bounded sample of other copies for first-screen rendering.
    #[serde(default)]
    pub duplicate_sample: Vec<GroupSample>,
    /// Why this result appeared (doc §11.2/§32): the best single evidence
    /// plus the count of further matches. `None` when no evidence was
    /// derivable. In-process transport only: the engine fills it, the IPC
    /// boundary extracts it into the message-level aligned `evidence` vec
    /// so the `SearchHit` wire shape stays byte-identical across versions
    /// (postcard structs read exactly their own field count, so a
    /// per-element trailing field would misalign `Vec<SearchHit>` element
    /// 2+ for older clients — ADR-IPC-WIRE-003).
    #[serde(skip)]
    pub evidence: Option<MatchEvidence>,
    /// File size at indexing time; `None` for non-files and older engines.
    #[serde(default)]
    pub indexed_size: Option<u64>,
    /// File mtime (ms) at indexing time; `None` for non-files and older
    /// engines. The GUI compares this snapshot with live filesystem stat.
    #[serde(default)]
    pub indexed_mtime_ms: Option<u64>,
    /// v40 (A3): how many other rows are near-duplicates of this one, derived
    /// from the published simhash neighbour plane (Hamming distance at most
    /// `SIMHASH_HAMMING_MAX` over extracted body text). `0` when no neighbour
    /// data exists for the object (non-text content, a pre-v40 mirror, or a
    /// corpus beyond the bounded publish budget).
    #[serde(default)]
    pub similar: u16,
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
    /// §53: the source is currently offline (NAS/NFS disconnect, network
    /// loss). While offline the engine keeps serving the existing index;
    /// the UI joins this per-root flag against result paths to render
    /// "source currently offline". Additive trailing field: older clients
    /// ignore it (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub offline: bool,
    /// §53: monotonic-ms when the source went offline (0 when online).
    #[serde(default)]
    pub offline_since_ms: u64,
    /// Honest census denominator for this root: `files_visited +
    /// files_skipped` published by the most recent *complete* census. Zero
    /// while unknown, truncated, denied, or deferred, so the Settings
    /// progress line falls back to `indexed + pending`. Same additivity rule
    /// as `offline_since_ms`: older clients ignore these trailing fields
    /// (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub expected_files: u64,
    /// Entries the same census skipped by policy (hidden/dot names,
    /// symlinks/reparse points, exclusion rules, mid-scan races).
    /// Display-only; unrelated to `permission_denied_skipped` OS denials.
    #[serde(default)]
    pub skipped_files: u64,
    /// Session-cumulative oversized-file identity resolutions handled by the
    /// head/tail sample lane (computed or stat-identical reuse). Without this
    /// a large-media root could show `0` hashes while sampling normally.
    /// Additive trailing field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub hash_samples: u64,
    /// Session-cumulative hash attempts whose file read failed (full digest
    /// or sample). Non-zero means identity was not established for that
    /// entry; the daemon logs every failure at WARN. Additive trailing field
    /// (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub hash_failures: u64,
    /// Entries in `skipped_files` pruned by an exclude rule. The Settings
    /// diagnostics line reports this separately so a deliberate policy prune
    /// is not mistaken for hidden files or permission errors. Appended after
    /// the v41 hash pair; a v43 decoder gates it on PROTOCOL_MINOR 43 so a v42
    /// daemon's shorter RootStatus still decodes.
    #[serde(default)]
    pub excluded_files: u64,
}

/// Older daemons cannot report [`IndexStatus::heavy_enabled`]; absence must
/// never read as "deep analysis disabled".
const fn default_heavy_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexStatus {
    pub roots: Vec<RootStatus>,
    pub object_docs: u64,
    pub content_docs: u64,
    pub pending_changes: u64,
    pub paused: bool,
    /// Jobs currently held by the bounded heavy queue. Older clients ignore
    /// this additive trailing v3 field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub heavy_pending: u64,
    /// Committed generations of the object/content lexical planes as
    /// published by the ingest process (doc §74 generation publication,
    /// GP-1). Read-only query mirrors initialize from these watermarks on
    /// open, so cross-process `generation_id` stays monotone and queryd can
    /// observe index evolution (§22.2 upgrade semantics). Additive trailing
    /// fields: older clients ignore them (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub object_generation: u64,
    #[serde(default)]
    pub content_generation: u64,
    /// Current backend hidden-file indexing policy (trailing v3 field).
    #[serde(default)]
    pub include_hidden: bool,
    /// Current backend exclude rules in canonical display order (trailing
    /// v3 field). Older clients ignore it (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub exclude_dirs: Vec<String>,
    /// User-selected governor mode, not the signal-driven effective tier
    /// (trailing v3 field). Older clients ignore it (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub index_mode: IndexMode,
    /// Latest battery signal used by the governor: `Some(true)` while
    /// discharging, `Some(false)` on external power, `None` when unknown.
    #[serde(default)]
    pub on_battery: Option<bool>,
    /// Latest Shell fullscreen/presentation signal used by the governor.
    /// `None` means the platform did not answer.
    #[serde(default)]
    pub user_uninterruptible: Option<bool>,
    /// Current runtime analysis-lane policy (trailing v17 fields).
    #[serde(default)]
    pub l2: bool,
    #[serde(default)]
    pub l2_clip: bool,
    #[serde(default)]
    pub video_frames: bool,
    #[serde(default)]
    pub video_asr_seconds: u64,
    #[serde(default)]
    pub concepts: bool,
    /// KI-2026-11-01-02: `true` when the backlog census hit its page budget,
    /// so `heavy_pending` is a lower bound ("at least N") rather than an
    /// exact depth. Trailing additive field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub heavy_pending_saturated: bool,
    /// Jobs the heavy worker has popped but not finished. They still hold
    /// their durable pending row, so this is a liveness signal layered on
    /// top of `heavy_pending`, not a part of it. Trailing additive field.
    #[serde(default)]
    pub heavy_in_flight: u64,
    /// Whether this plane can run deep analysis at all. Defaults to `true`
    /// for older daemons that cannot answer. Trailing additive field.
    #[serde(default = "default_heavy_enabled")]
    pub heavy_enabled: bool,
    /// KI-2026-11-08: durable heavy completions, the numerator of the
    /// separated deep-analysis progress. The denominator is
    /// `heavy_done + heavy_pending`: a finished job drops its pending row as
    /// it writes the marker, so the ranges never overlap and `heavy_in_flight`
    /// must not be added again. Trailing additive field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub heavy_done: u64,
    /// `true` when the completion census hit its page budget, so
    /// `heavy_done` is a lower bound ("at least N"). Trailing additive field.
    #[serde(default)]
    pub heavy_done_saturated: bool,
    /// KI-2026-11-08: `true` when every enabled, reachable source root has
    /// published a complete census denominator. While false, the per-root
    /// counters are a partial sum (roots register asynchronously at startup),
    /// so a client must not divide by `sum(expected_files)`. Trailing
    /// additive field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub census_settled: bool,
    /// KI-DOC-OBS-1: durable rows for documents ingest could not extract.
    /// Non-zero means those files are searchable by name only; the Settings
    /// diagnostics surface it so the cause is visible without debug logs.
    /// Trailing additive field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub parse_failures: u64,
    /// `true` when the parse-failure census hit its page budget, so
    /// `parse_failures` is a lower bound ("at least N"). Trailing field.
    #[serde(default)]
    pub parse_failures_saturated: bool,
    /// KI-DOC-OBS-1: extraction failures accumulated by this daemon process.
    /// Unlike `parse_failures` this counter is not durable: a transient
    /// failure that a later retry recovered still counts for the session.
    #[serde(default)]
    pub extract_errors_session: u64,
    /// KI-2026-11-14-01: idle-only indexing policy in force. Trailing
    /// additive field (ADR-IPC-WIRE-003); older clients ignore it.
    #[serde(default)]
    pub idle_only: bool,
    /// `true` when ingest is parked by the idle gate right now. The GUI
    /// renders "等待系统空闲（CPU xx%）" from this plus `cpu_busy_percent`.
    /// Trailing additive field.
    #[serde(default)]
    pub idle_wait: bool,
    /// Cached host CPU busy percentage from the last idle probe
    /// (0..=100); `None` before the first sample or when unreadable.
    /// Trailing additive field.
    #[serde(default)]
    pub cpu_busy_percent: Option<u8>,
    /// Effective idle-probe cadence after clamping (300..=3600 seconds).
    /// Trailing additive field.
    #[serde(default)]
    pub idle_probe_interval_secs: u64,
    /// KI-2026-11-01-10: jobs evicted from the bounded heavy queue under cap
    /// pressure in this process. A growing value means the live scan outran
    /// the worker; affected roots were armed for reconcile. Trailing
    /// additive field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub heavy_dropped_oldest: u64,
    /// KI-2026-11-08-01: legacy-row sample backfill (head/tail XXH3 for
    /// oversized files). `sample_backfill_pending_roots` counts enabled roots
    /// whose durable cursor has not latched `done`;
    /// `sample_backfill_roots_total` is the denominator. Both are zero when no
    /// root runtime is attached (and an older daemon sends neither byte), so
    /// clients must treat `total == 0` as "unknown", never as "complete".
    /// Trailing additive field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub sample_backfill_pending_roots: u64,
    #[serde(default)]
    pub sample_backfill_roots_total: u64,
    /// Heavy-lane backfill (pending rows for media objects the async lanes
    /// never saw). Same contract as the sample counters: absent/corrupt
    /// cursors read as pending, only enabled roots are counted, and
    /// `total == 0` means "unknown", never "complete". Trailing additive
    /// field (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub heavy_backfill_pending_roots: u64,
    #[serde(default)]
    pub heavy_backfill_roots_total: u64,
    /// v44: FFmpeg/FFprobe discovery outcome for the optional media lanes.
    /// `media_tools_known` is false when the daemon predates v44, so a client
    /// can distinguish "not reported" from "not found". Paths are display-only,
    /// bounded, and omitted when empty or over-long. Trailing additive fields
    /// (ADR-IPC-WIRE-003).
    #[serde(default)]
    pub media_tools_known: bool,
    #[serde(default)]
    pub ffmpeg_available: bool,
    #[serde(default)]
    pub ffprobe_available: bool,
    #[serde(default)]
    pub ffmpeg_path: Option<String>,
    #[serde(default)]
    pub ffprobe_path: Option<String>,
}

/// `heavy_enabled` defaults to `true`: an all-zero status must never read as
/// "deep analysis disabled" (KI-2026-11-01-02).
impl Default for IndexStatus {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            object_docs: 0,
            content_docs: 0,
            pending_changes: 0,
            paused: false,
            heavy_pending: 0,
            object_generation: 0,
            content_generation: 0,
            include_hidden: false,
            exclude_dirs: Vec::new(),
            index_mode: IndexMode::default(),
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
            census_settled: false,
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
        }
    }
}

/// One model lane's honest availability. `ready` means the daemon can use
/// it now or open it on demand; `enabled` records whether the lane is
/// switched on at all, so an intentionally disabled lane (for example VLM
/// with LLM analysis off) is never mistaken for a missing artifact.
/// `detail` stays display-only and bounded by the small fixed vocabulary
/// produced by the engine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelLaneStatus {
    pub ready: bool,
    pub enabled: bool,
    pub detail: String,
}

/// Fixed set of model lanes reported by the daemon. Availability is state
/// at reply time; heavy lanes may be lazily loaded later.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelStatus {
    pub bge: ModelLaneStatus,
    pub ocr: ModelLaneStatus,
    pub det: ModelLaneStatus,
    pub clip: ModelLaneStatus,
    pub vlm: ModelLaneStatus,
    pub asr: ModelLaneStatus,
}

/// Where the daemon should fetch model bytes from. `kind` is the fixed
/// vocabulary `modelscope` / `huggingface`; `mirror_template` is only read for
/// `huggingface` and must contain `{repo}`, `{revision}` and `{path}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadSource {
    pub kind: String,
    pub mirror_template: String,
}

impl Default for DownloadSource {
    fn default() -> Self {
        Self {
            kind: "modelscope".to_owned(),
            mirror_template: String::new(),
        }
    }
}

/// One download row. States are order-independent snapshots: a caller polls
/// `ModelDownloadStatus` and must not infer progress from message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelDownloadState {
    Queued,
    Downloading,
    Verifying,
    Done,
    Failed,
    Cancelled,
    /// The artifact is neither installed on disk nor admitted to the download
    /// queue in this process.  Distinct from `Queued`: a fresh install must not
    /// report every catalog row as an in-flight job.  Appended last so the
    /// existing postcard ordinals stay stable.
    Missing,
}

/// Bounded progress row. `total` is the expected artifact size, `done` the
/// durable bytes already on disk (`resume_bytes` is the prefix reused from a
/// previous attempt). `message` is short display text, never a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDownloadRow {
    pub id: String,
    pub state: ModelDownloadState,
    pub done: u64,
    pub total: u64,
    pub resume_bytes: u64,
    pub message: String,
}

impl ModelDownloadRow {
    #[must_use]
    pub fn queued(id: &str, total: u64, resume_bytes: u64) -> Self {
        Self {
            id: id.to_owned(),
            state: ModelDownloadState::Queued,
            done: resume_bytes,
            total,
            resume_bytes,
            message: String::new(),
        }
    }

    /// A catalog artifact that is not installed and not queued: the panel must
    /// render it as an action, not as in-flight work.
    #[must_use]
    pub fn missing(id: &str, total: u64, resume_bytes: u64) -> Self {
        Self {
            id: id.to_owned(),
            state: ModelDownloadState::Missing,
            done: resume_bytes,
            total,
            resume_bytes,
            message: String::new(),
        }
    }
}

/// Hard wire bounds for download requests. The catalog has far fewer ids than
/// this; the caps exist so a malformed frame cannot materialise work.
pub const MAX_DOWNLOAD_IDS: usize = 32;
pub const MAX_DOWNLOAD_ID_LEN: usize = 64;
pub const MAX_MIRROR_TEMPLATE_LEN: usize = 512;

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
    /// doc §25.3: upsert the short note attached to `path` (one note per
    /// file). Answers [`Response::NoteStored`].
    PutFileNote {
        path: String,
        title: String,
        body: String,
    },
    /// doc §25.3: the note attached to `path`, if any. Answers
    /// [`Response::FileNote`].
    GetFileNote {
        path: String,
    },
    /// doc §25.3: remove the note attached to `path`. Answers
    /// [`Response::Ack`].
    DeleteFileNote {
        path: String,
    },
    /// doc §25.1: set/clear the one-per-file favorite binding. Answers
    /// [`Response::Ack`].
    PutFileFavorite {
        path: String,
        favorite: bool,
    },
    /// doc §25.1: whether `path` is favorite. Answers
    /// [`Response::FileFavorite`].
    GetFileFavorite {
        path: String,
    },
    /// doc §68: add one bounded user tag. Answers [`Response::Ack`].
    PutFileTag {
        path: String,
        tag: String,
    },
    /// doc §68: remove one exact tag. Answers [`Response::Ack`].
    DeleteFileTag {
        path: String,
        tag: String,
    },
    /// doc §68: all tags for one path. Answers [`Response::FileTags`].
    GetFileTags {
        path: String,
    },
    /// doc §25.2: all collections with member counts. Answers
    /// [`Response::CollectionList`].
    ListCollections,
    /// doc §25.2: the collections that reference `path`. Answers
    /// [`Response::FileCollections`].
    GetFileCollections {
        path: String,
    },
    /// doc §25.2: add one logical file reference to a collection. Answers
    /// [`Response::Ack`].
    AddFileToCollection {
        collection_id: i64,
        path: String,
    },
    /// doc §25.2: remove one logical file reference from a collection.
    /// Answers [`Response::Ack`].
    RemoveFileFromCollection {
        collection_id: i64,
        path: String,
    },
    /// doc §25.2: create a collection. Answers
    /// [`Response::CollectionStored`] (the legacy `PutCollection` keeps its
    /// Ack so old clients stay on the wire contract).
    CreateCollection {
        title: String,
        description: String,
    },
    /// doc §56 Smart Collection: persist a live query definition. Re-saving
    /// the same title updates it atomically.
    PutSmartCollection {
        title: String,
        query: String,
        filter: Option<String>,
        view: Option<String>,
        type_filter: Option<String>,
        builder: Option<String>,
        builder_expr: Option<String>,
    },
    /// List persisted dynamic query definitions.
    ListSmartCollections,
    DeleteSmartCollection {
        id: i64,
    },
    /// doc §25.2: the member file paths inside one collection, insertion
    /// order. Answers [`Response::CollectionFilesList`].
    ListCollectionFiles {
        collection_id: i64,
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
    /// from the identity plane (full BLAKE3 digests under the hash cap, else
    /// the oversized head/tail sample; same-volume preference).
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
    /// Search-settings-aware streaming query. A separate wire variant (not
    /// trailing fields on `StreamSearch`) preserves the old client/daemon
    /// frame shapes.
    StreamSearchOptions {
        query: String,
        top_k: usize,
        options: SearchOptions,
    },
    PutCollection {
        title: String,
        description: String,
    },
    DeleteCollection {
        id: i64,
    },
    PutSchedule {
        title: String,
        starts_at_ms: i64,
        ends_at_ms: Option<i64>,
        note: String,
    },
    /// List schedule entries, ordered by start time then id. The reply is
    /// hard-capped by the daemon rather than paging an unbounded history.
    ListSchedule,
    DeleteSchedule {
        id: i64,
    },
    PutSetting {
        key: String,
        value: String,
    },
    DeleteSetting {
        key: String,
    },
    PhotoPreview {
        path: String,
    },
    PhotoMetadataSearch {
        root_id: u64,
        capture_start_ms: Option<i64>,
        capture_end_ms: Option<i64>,
        gps_lat_e7: Option<i32>,
        gps_lon_e7: Option<i32>,
        radius_m: Option<u32>,
        sharpness_min: Option<u8>,
        sharpness_max: Option<u8>,
        exposure_min: Option<u8>,
        exposure_max: Option<u8>,
        top_k: usize,
    },
    SearchFiltered {
        query: String,
        top_k: usize,
        filters: Vec<SearchFilter>,
    },
    /// Search-settings-aware filtered query. A separate wire variant
    /// preserves the old `SearchFiltered` client/daemon frame shape.
    SearchFilteredOptions {
        query: String,
        top_k: usize,
        filters: Vec<SearchFilter>,
        options: SearchOptions,
    },
    /// Boolean-filter search. A separate wire variant preserves the old
    /// SearchFiltered and SearchFilteredOptions frame shapes.
    SearchFilteredExpr {
        query: String,
        top_k: usize,
        filters: Vec<SearchFilter>,
        filter_expr: Option<SearchFilterExpr>,
        options: SearchOptions,
    },
    /// doc §17.3/§59.4: indexed files whose mtime is within `window_ms`
    /// (half-window) of `object_id` in one source root. `window_ms` is
    /// bounded so a hostile client cannot request an unbounded full-index
    /// scan through a "neighbour" request.
    TimeNeighbors {
        root_id: u64,
        object_id: u64,
        window_ms: i64,
        top_k: usize,
    },
    /// Business-plane snapshot (Batch 0B gate). Target file must not exist;
    /// the daemon serializes this against business writes.
    BackupBusiness {
        path: String,
    },
    /// Replace the live business DB with a previously written snapshot.
    /// Validates the source before the destructive swap; the caller owns
    /// the backup file (it is not deleted by the daemon).
    RestoreBusiness {
        path: String,
    },
    /// Protocol capability discovery (§7A.4): the reply lists server-side
    /// features so CLI/GUI/third-party clients can gate their UI honestly.
    Capabilities,
    /// Ask the daemon to cancel a still-running search that was issued under
    /// the frame request id `request_id`. The cancelled connection receives
    /// a terminal error for its search; this request itself answers Ack
    /// (cancelled) or Ack (no active search with that id).
    CancelSearch {
        request_id: u64,
    },
    /// One bounded page of a paged search (§7A.2 `search(q, filters,
    /// cursor)`). `cursor` is the zero-based offset into the CURRENT ranked
    /// result set; pages re-query live (each page is consistent with its own
    /// generation, cross-page shifts are expected and documented). Terminal
    /// page answers `next_cursor: None`.
    SearchPage {
        query: String,
        top_k: usize,
        filters: Vec<SearchFilter>,
        cursor: u64,
    },
    /// Batch 2F: expand the full duplicate set behind one folded search row.
    /// `token` is the ContentIdentity returned in `SearchHit` (a full BLAKE3
    /// digest, or the domain-separated oversized sample token); callers never
    /// need to know the hidden member's root/object coordinates to fetch the
    /// whole bounded group.
    ContentGroup {
        token: [u8; 32],
        top_k: usize,
    },
    /// Batch 4C-v1 hierarchical view (doc Batch 4C): aggregate one fused
    /// query by parent directory, answering "which folders hold the
    /// strongest evidence" without a separate index. Read-only search
    /// family: same query bounds and the same fetch envelope as
    /// [`Request::Search`]. `top_k` bounds BOTH the child hits that are
    /// aggregated (the Search fetch window) and the number of returned
    /// directory rows — so the rows describe that window, not the whole
    /// corpus: a folder whose children all rank below the window cannot
    /// appear, by design (v1 keeps one bounded fetch per query).
    HierarchyDirs {
        query: String,
        top_k: usize,
    },
    /// doc §29: remove every derived preview cache entry. The request is
    /// owned by the ingest process and answers [`Response::Ack`].
    ClearPreviewCache,
    /// doc §29: remove every standalone and file-attached note. Owned by
    /// ingest because the business write and index projection are one unit.
    ClearNotes,
    /// doc §29: remove every bookmark. Owned by ingest for the same reason.
    ClearBookmarks,
    /// Read-only model lane status for Settings diagnostics.
    ModelStatus,
    /// Streaming query with structured hard filters. A separate wire variant
    /// preserves every existing request frame shape. Replies use the same
    /// bounded Start→Lexical→Fused burst as `StreamSearchOptions`.
    StreamSearchFilteredOptions {
        query: String,
        top_k: usize,
        filters: Vec<SearchFilter>,
        options: SearchOptions,
    },
    /// Read one bounded user preference without exposing the whole settings
    /// table. GUI preferences remain backend authority through this API.
    GetSetting {
        key: String,
    },
    /// Paged search with explicit options (ADR-IPC-WIRE-006). A separate
    /// variant keeps the v21 `SearchPage` frame shape frozen: older clients
    /// keep sending it and the engine serves them the historical defaults.
    SearchPageOptions {
        query: String,
        top_k: usize,
        filters: Vec<SearchFilter>,
        cursor: u64,
        options: SearchOptions,
    },
    /// KI-2026-11-01-08: read the heavy-lane state of one indexed object.
    /// Answers [`Response::ObjectStatus`]. Owned by ingest: the durable
    /// pending row and the completion markers live in the writer's state
    /// store, which the read-only mirror does not carry.
    ObjectStatus {
        root_id: u64,
        object_id: u64,
    },
    /// Bounded document text preview for one selected row (PR-2). Answers
    /// [`Response::DocumentPreviewContent`].
    ///
    /// The gateway treats `path` as display data, never as an authority: it
    /// re-checks `(root_id, object_id, path, size, mtime)` against the index
    /// generation before reading a single segment. A mismatch answers
    /// [`PreviewStatus::Stale`] instead of returning the new file's text.
    DocumentPreview {
        /// Indexed root that owns the row. Zero means "resolve from the
        /// object": the search wire carries no root id, and an `ObjectId`
        /// names exactly one physical path, so the daemon scans its bounded
        /// live-root list instead of trusting a caller-supplied guess.
        root_id: u64,
        object_id: u64,
        path: String,
        /// Index-generation size; `None` means "no identity guard on size".
        expected_size: Option<u64>,
        /// Index-generation mtime (epoch ms).
        expected_mtime_ms: Option<i64>,
        /// Exact indexed segment to read back, when the hit carried one.
        segment_id: Option<u64>,
        /// Where the caller believes the hit lives; the reply re-verifies it.
        locator: PreviewLocator,
        mode: PreviewMode,
        /// Requested text budget; `1..=MAX_PREVIEW_CHARS`.
        max_chars: u32,
    },
    /// PR-5.0 / KI-CAP-1: re-extract one already-indexed object in place.
    /// Answers [`Response::ReanalyzeStatus`].
    ///
    /// `root_id == 0` means "resolve from the object", the same bounded
    /// live-root scan [`Request::DocumentPreview`] uses: an `ObjectId` names
    /// exactly one physical path, so the caller never has to guess the root.
    /// The engine re-verifies that the stored path still hashes to
    /// `object_id` and still lives under the root; a mismatch becomes a
    /// failed job rather than a silent extraction of a different file.
    ///
    /// Cost note: the executor performs one targeted full upsert (decode plus
    /// L0/L1/L2 fan-out), not only the L2 caption segment, so requests are
    /// drained at a bounded rate and can never block search.
    ReanalyzeObject {
        root_id: u64,
        object_id: u64,
    },
    /// KI-2026-11-14-05: cancel a still-running document preview issued under
    /// the frame request id `request_id`. Answers Ack whether or not a live
    /// preview exists (stale ids are harmless); the cancelled preview itself
    /// always receives its normal terminal reply frame.
    CancelDocumentPreview {
        request_id: u64,
    },
    /// KI-2026-11-18-01: read-only queue state for one object. Same reply
    /// shape as [`Request::ReanalyzeObject`], but this variant never enqueues
    /// or re-arms: polling "did my request finish?" must not cost work.
    ReanalyzeStatusQuery {
        root_id: u64,
        object_id: u64,
    },
    /// KI-DOC-OBS-1: read-only enumeration of durable parse-failure rows.
    /// Answers [`Response::ParseFailureList`].
    ///
    /// Rows live in the ingest-owned state plane (the read-only mirror does
    /// not carry them), so this request is served by the ingest daemon. The
    /// scan is bounded three ways: one root prefix, `limit` clamped to
    /// [`PARSE_FAIL_PAGE_MAX`], and an ascending `object_id` cursor so a
    /// caller walks the plane in pages instead of materialising it.
    ParseFailures {
        /// Real root id; zero is a caller bug because the plane is keyed by
        /// root first and a global scan would be unbounded.
        root_id: u64,
        /// Last `object_id` already delivered; `None` starts at the prefix.
        cursor: Option<u64>,
        /// Requested page size, clamped to `1..=PARSE_FAIL_PAGE_MAX`.
        limit: u32,
    },
    /// Queue the given catalog artifacts for a resumable background download.
    /// Answered with [`Response::Ack`]; progress comes from
    /// [`Request::ModelDownloadStatus`].
    ModelDownloadStart {
        ids: Vec<String>,
        source: DownloadSource,
    },
    /// Cancel queued or in-flight downloads. Partial files are kept so a
    /// later start resumes instead of re-downloading from zero.
    ModelDownloadCancel {
        ids: Vec<String>,
    },
    /// Read-only snapshot of every known download row.
    ModelDownloadStatus,
}

/// Point-in-time heavy-lane evidence for one `(root, object)` pair.
///
/// `indexed` is the authoritative "the file has a FileRecord". The remaining
/// flags are lane evidence:
///
/// - `durable_pending` is the shared `b'h'` backlog row. It covers work that
///   is queued in memory, dropped by the bounded queue, or held in flight;
///   it cannot distinguish photo from video because the row carries no kind.
/// - `pending_*` / `in_flight_*` come from the live bounded queue.
/// - `done_*` are durable completion markers written only on success. Their
///   absence is NOT proof of failure: objects analysed before v23 have no
///   marker, so a caller must treat "no pending, no marker" as unknown rather
///   than as "never analysed".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectHeavyStatus {
    pub root_id: u64,
    pub object_id: u64,
    pub indexed: bool,
    pub durable_pending: bool,
    pub pending_photo: bool,
    pub pending_video: bool,
    pub in_flight_photo: bool,
    pub in_flight_video: bool,
    pub done_photo: bool,
    pub done_video: bool,
}

/// Wire state of one targeted re-analysis job (PR-5.0).
///
/// `Absent` is deliberately distinct from `Pending`: no accepted request means
/// the object was never asked for, which must not be rendered as "queued".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReanalyzeJobState {
    Absent,
    Pending,
    Done,
    Failed,
}

/// Queue evidence for [`Request::ReanalyzeObject`].
///
/// `error_code` is the persisted backend code (`0` when the job is not
/// failed); it is intentionally not an enum so a newer daemon can report a
/// cause this client does not know without failing the frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReanalyzeJobStatus {
    pub root_id: u64,
    pub object_id: u64,
    /// A durable queue row exists for `(root_id, object_id)`.
    pub queued: bool,
    pub state: ReanalyzeJobState,
    pub error_code: u8,
    /// Per-root counters, bounded by the queue's own hard cap.
    pub root_pending: u32,
    pub root_done: u32,
    pub root_failed: u32,
}

/// One durable parse-failure row as reported by [`Request::ParseFailures`].
///
/// `class` is the raw on-disk byte (0 Retryable, 1 Permanent, 2 Config) so a
/// newer daemon can report a class this client does not know; callers render
/// unknown codes verbatim instead of failing the frame.
///
/// `stale` means the row predates the running parser (`parser_ver < current`)
/// and will be re-armed automatically; a stale row is evidence of a past
/// failure, not of a present one. `file_present` proves the `FileRecord`
/// still exists, so a row with `file_present == false` is a GC candidate
/// rather than a live failure. `path` is display data read from the object
/// projection; a missing projection yields `None` and never an invented path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseFailureRow {
    pub root_id: u64,
    pub object_id: u64,
    pub parser_ver: u32,
    pub class: u8,
    pub attempt_count: u32,
    pub retry_after_ms: u64,
    pub stale: bool,
    pub file_present: bool,
    pub path: Option<String>,
}

/// Where a document hit verifiably lives inside one file (PR-2, Tier 1).
///
/// `None` is a first-class answer: the RC index can prove a PDF page and, once
/// PR-4 lands, a PPTX slide and an XLSX sheet, but DOCX has no visual page
/// without layout reconstruction and XLSX has no cell address yet. A
/// fabricated position is worse than no position, so callers must render
/// "body related" instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewLocator {
    /// 1-based PDF page number.
    Page(u32),
    /// 1-based slide number in presentation order (not the ZIP entry number).
    Slide(u32),
    /// A verified human-readable section label ("chapter 3", "appendix B").
    Section(String),
    /// No verified position; the text is still real, the location is unknown.
    None,
}

/// Which preview the caller asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewMode {
    /// Bounded text around the best verified position (the RC capability).
    TextContext,
    /// One rasterised page (PR-3). A v26 daemon answers
    /// [`PreviewStatus::Unsupported`] rather than failing the frame, so a
    /// client that advertises the feature still degrades transparently.
    RenderPage,
}

/// Which authority produced the text of one preview reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewSource {
    /// The exact indexed segment, read back through the TextStore.
    ///
    /// Reserved until the index carries a segment->byte-range map (PR-5);
    /// a daemon must not use this label for a whole-body read.
    Segment,
    /// A bounded on-demand re-parse of a file whose identity still matches.
    Reparse,
    /// The bounded snippet the search hit already carried (last resort).
    Evidence,
    /// The beginning of the object's indexed body, read back from the
    /// TextStore. The text is real and belongs to this object, but it is not
    /// proven to contain the matched passage, so every segment carries
    /// [`PreviewLocator::None`] and `more_segments` stays 0 (unknown).
    BodyPrefix,
}

/// Terminal state of one document preview request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewStatus {
    /// `segments` carries verified text.
    Ok,
    /// The `(root_id, object_id)` pair is not in this generation's index.
    NotIndexed,
    /// The identity guard failed: size or mtime no longer match the index.
    Stale,
    /// The format carried no extractable text in this build.
    ///
    /// This is only an answer when the parser actually ran: a file the index
    /// deliberately skipped (per-file byte cap, or a persisted parse failure
    /// row such as a corrupt PDF xref) reports [`Self::ExtractSkipped`]
    /// instead, because "no text" would be a claim about the file that the
    /// index cannot support (KI-2026-11-16-02).
    NoText,
    /// The requested [`PreviewMode`] is not implemented by this daemon.
    Unsupported,
    /// Extraction was skipped or failed, so this generation holds no body text
    /// for the file — not evidence that the file has none (wire v34).
    ///
    /// The daemon proves it with the persisted per-object parse-failure row
    /// (§59) that the indexer writes when `extract()` errors, including the
    /// oversize-prefix PDF path where the xref at EOF is unreachable. The GUI
    /// tells the user the body is unavailable for indexing reasons and offers
    /// the original file instead of a false "no text in this format".
    ExtractSkipped,
}

/// One verified text passage. `locator` describes THIS passage, so a reply can
/// mix "page 17" evidence with "body related" evidence without lying.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentPreviewSegment {
    pub locator: PreviewLocator,
    pub text: String,
    /// Source-pixel OCR overlay for this passage (PR-5.2, wire v32).
    ///
    /// Only passages read back from a segment that measured its OCR
    /// geometry (scanned PDF page, photo OCR lane) carry one; every other
    /// passage leaves it `None`, which the GUI renders as "no highlight"
    /// rather than an empty frame.
    #[serde(default)]
    pub geometry: Option<PreviewSegmentGeometry>,
}

/// One OCR line rectangle in the source image's pixel space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewSegmentBox {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// Bounded overlay of one preview passage: the decoded image size the boxes
/// were measured in plus at most
/// [`MAX_PREVIEW_SEGMENT_BOXES`] line rectangles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewSegmentGeometry {
    pub image_width: u32,
    pub image_height: u32,
    pub boxes: Vec<PreviewSegmentBox>,
}

/// Bounded document text preview for one selected row.
///
/// Invariants enforced by every gateway: `segments.len() <=
/// MAX_PREVIEW_SEGMENTS`, the sum of segment text bytes is `<=
/// MAX_PREVIEW_CHARS`, `more_segments` counts matches that did not fit, and
/// `source` is present exactly when `status == PreviewStatus::Ok`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentPreviewContent {
    pub object_id: u64,
    pub path: String,
    pub status: PreviewStatus,
    pub source: Option<PreviewSource>,
    pub segments: Vec<DocumentPreviewSegment>,
    /// Matching segments outside this reply's bound (0 when unknown).
    pub more_segments: u32,
}

/// One directory row of [`Response::HierarchyDirList`]: the strongest child
/// evidence under that directory plus how many hits fell into the window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HierarchyDir {
    /// Parent directory of the aggregated hits (display projection;
    /// identity stays on object ids, doc §34).
    pub path: String,
    /// Highest child score inside this directory.
    pub max_score: f64,
    /// Child hits inside the queried window (bounded by `top_k`).
    pub hits: u32,
}

/// One file note as returned over the wire (doc §25.3). Identity is the
/// binding id; `path` is the file the note is attached to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileNoteView {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub body: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Bounded tag set attached to one file path. The daemon returns tags in
/// deterministic lexicographic order so the native GUI cannot flicker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileTagView {
    pub path: String,
    pub tags: Vec<String>,
}

/// One schedule row as returned over the wire. The list response is
/// engine-bounded, so a stale/hostile daemon cannot make the GUI allocate
/// an unbounded history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleEntryView {
    pub id: i64,
    pub title: String,
    pub starts_at_ms: i64,
    pub ends_at_ms: Option<i64>,
    pub note: String,
}

/// One collection as returned over the wire (doc §25.2): the logical
/// reference set plus its current member count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectionView {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub member_count: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A collection reference for one file (doc §25.2 "哪个收藏里有这个文件"):
/// identity + display only — counts and timestamps belong to the panel view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectionRefView {
    pub id: i64,
    pub title: String,
    pub description: String,
}

/// A dynamic collection is a persisted query definition. Results are always
/// re-executed, so the view intentionally has no member/result count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartCollectionView {
    pub id: i64,
    pub title: String,
    pub query: String,
    pub filter: Option<String>,
    pub view: Option<String>,
    pub type_filter: Option<String>,
    pub builder: Option<String>,
    pub builder_expr: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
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
        /// Per-hit match evidence aligned by index with `hits` (doc §11.2/§32).
        /// Additive trailing field: older clients ignore it (ADR-IPC-WIRE-003).
        #[serde(default)]
        evidence: Vec<Option<MatchEvidence>>,
    },
    /// One page of a paged search (§7A.2): `next_cursor` is `Some(offset)`
    /// while deeper hits exist, `None` on the terminal page.
    SearchPageFound {
        generation: u64,
        hits: Vec<SearchHit>,
        next_cursor: Option<u64>,
        /// Per-hit match evidence aligned by index with `hits` (doc §11.2/§32).
        /// Additive trailing field: older clients ignore it (ADR-IPC-WIRE-003).
        #[serde(default)]
        evidence: Vec<Option<MatchEvidence>>,
        /// Size of the full ranking this page was cut from, capped by
        /// `MAX_TOP_K`.  A paged client shows it as the result total instead of
        /// guessing from the page in hand (ADR-IPC-WIRE-005).
        #[serde(default)]
        total: u64,
    },
    /// One frame of a streaming search reply (see [`StreamPhase`]). The
    /// terminal `Fused` frame ends the stream; its hits carry the final
    /// rank the GUI should settle on (stable `object_id` keys).
    StreamBatch {
        seq: u8,
        phase: StreamPhase,
        generation: u64,
        hits: Vec<SearchHit>,
        /// Per-hit match evidence aligned by index with `hits` (doc §11.2/§32).
        /// Additive trailing field: older clients ignore it (ADR-IPC-WIRE-003).
        #[serde(default)]
        evidence: Vec<Option<MatchEvidence>>,
    },
    ScanDone {
        files: u64,
        root: String,
    },
    NoteStored {
        id: i64,
    },
    /// doc §25.3: the note attached to a file path, or `None` when the path
    /// has no note yet.
    FileNote {
        note: Option<FileNoteView>,
    },
    /// Favorite state for [`Request::GetFileFavorite`].
    FileFavorite {
        favorite: bool,
    },
    /// Tags for [`Request::GetFileTags`].
    FileTags {
        tags: FileTagView,
    },
    /// doc §25.2: all collections (or the subset referencing one file).
    CollectionList {
        collections: Vec<CollectionView>,
    },
    /// doc §25.2: the collections referencing one file path.
    FileCollections {
        collections: Vec<CollectionRefView>,
    },
    /// doc §25.2: the id of a freshly created collection.
    CollectionStored {
        id: i64,
    },
    /// Bounded dynamic query definitions, newest update first.
    SmartCollectionList {
        collections: Vec<SmartCollectionView>,
    },
    /// doc §25.2: the member file paths inside one collection.
    CollectionFilesList {
        files: Vec<String>,
    },
    /// Bounded schedule rows ordered by start time then id.
    ScheduleList {
        entries: Vec<ScheduleEntryView>,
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
    PreviewPath {
        path: String,
    },
    /// Photo metadata plane answer; `score` is capture epoch milliseconds
    /// when date-filtered, otherwise GPS distance in metres when location
    /// filtered.
    PhotoMetadataList {
        generation: u64,
        hits: Vec<SearchHit>,
    },
    /// Capability list for the running daemon (see `Request::Capabilities`).
    CapabilitiesList {
        capabilities: Vec<String>,
    },
    ContentGroupList {
        generation: u64,
        token: [u8; 32],
        hits: Vec<SearchHit>,
    },
    /// Directory rows for [`Request::HierarchyDirs`].
    HierarchyDirList {
        generation: u64,
        query: String,
        dirs: Vec<HierarchyDir>,
    },
    /// Model lane availability for [`Request::ModelStatus`].
    ModelStatus {
        status: ModelStatus,
    },
    /// Bounded GUI preference value for [`Request::GetSetting`].
    Setting {
        key: String,
        value: Option<String>,
    },
    /// Heavy-lane state for [`Request::ObjectStatus`].
    ObjectStatus {
        status: ObjectHeavyStatus,
    },
    /// Bounded document text for [`Request::DocumentPreview`].
    DocumentPreviewContent {
        content: DocumentPreviewContent,
    },
    /// Durable queue state for [`Request::ReanalyzeObject`] and
    /// [`Request::ReanalyzeStatusQuery`].
    ReanalyzeStatus {
        status: ReanalyzeJobStatus,
    },
    /// One bounded page of durable parse-failure rows for
    /// [`Request::ParseFailures`].
    ///
    /// `next_cursor` is `None` only when this root's prefix is exhausted, so
    /// a caller walks the plane page by page without materialising it.
    ParseFailureList {
        generation: u64,
        rows: Vec<ParseFailureRow>,
        next_cursor: Option<u64>,
    },
    /// Snapshot for [`Request::ModelDownloadStatus`].
    ModelDownloadStatus {
        rows: Vec<ModelDownloadRow>,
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
    KeyTooLong(usize),
    EmptyKey,
    TextTooLarge(usize),
    InvalidId(i64),
    InvalidScheduleRange,
    PhotoMetadataFilterRequired,
    InvalidGpsE7(i32),
    InvalidPhotoRadius(u32),
    /// Quality band edges are inclusive; min above max is a caller bug.
    SharpnessRangeReversed,
    ExposureRangeReversed,
    TooManySearchFilters(usize),
    InvalidExtensionFilter,
    ExtensionTooLong(usize),
    SearchFilterExprTooLarge,
    TimeWindowTooLarge(i64),
    EmptySearchFilterGroup,
    CursorTooDeep(u64),
    UnknownFilterKind(String),
    FilterKindTooLong(usize),
    MtimeRangeReversed,
    SizeRangeReversed,
    /// Path-prefix filter was empty, too long, or carried a NUL byte.
    InvalidPathPrefixFilter,
    TooManyExcludeRules(usize),
    InvalidExcludeRule,
    TagTooLarge(usize),
    /// `max_chars` must stay inside `1..=MAX_PREVIEW_CHARS`; zero would make
    /// the reply carry a `PreviewStatus::Ok` with no text at all.
    PreviewCharsOutOfRange(u32),
    /// `PreviewLocator::Section` labels are display text, so an empty or
    /// oversized label is a caller bug rather than a rendering choice.
    InvalidPreviewSection,
    /// `Page(0)` / `Slide(0)` are not real positions (pages are 1-based).
    InvalidPreviewLocator,
    /// `limit` must stay inside `1..=PARSE_FAIL_PAGE_MAX`; zero would make
    /// "no rows" indistinguishable from "the page cap rejected the request".
    ParseFailLimitOutOfRange(u32),
    /// A download request must name at least one artifact.
    EmptyDownloadIds,
    TooManyDownloadIds(usize),
    /// Ids are catalog keys: lowercase ASCII, digits and `_`, bounded length.
    InvalidDownloadId(String),
    DuplicateDownloadId(String),
    /// Source kind must be `modelscope` or `huggingface`.
    InvalidDownloadSource(String),
    /// The mirror template must be http(s), bounded, and carry exactly one
    /// `{repo}`, `{revision}` and `{path}` with no unknown placeholder.
    InvalidMirrorTemplate,
}

/// Kind strings are fixed vocabulary; the bound only rejects absurd input
/// before the membership check reports the real problem.
pub const MAX_FILTER_KIND_LEN: usize = 32;
/// Tags are deliberately smaller than notes: they are facets, not descriptions.
pub const MAX_FILE_TAG_LEN: usize = 128;

impl Request {
    /// Bounded-resource validation every gateway must enforce.
    pub fn validate(&self) -> Result<(), RequestValidationError> {
        use RequestValidationError::*;
        match self {
            Request::Ping { .. }
            | Request::Status
            | Request::Shutdown
            | Request::ListRoots
            | Request::IndexStatus
            | Request::Capabilities
            | Request::ClearPreviewCache => Ok(()),
            Request::CancelSearch { request_id } => {
                if *request_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                Ok(())
            }
            Request::Search { query, top_k }
            | Request::StreamSearch { query, top_k }
            | Request::StreamSearchOptions { query, top_k, .. }
            | Request::HierarchyDirs { query, top_k } => {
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
            Request::ClearNotes | Request::ClearBookmarks | Request::ModelStatus => Ok(()),
            Request::ModelDownloadStart { ids, source } => {
                validate_download_ids(ids)?;
                validate_download_source(source)
            }
            Request::ModelDownloadCancel { ids } => validate_download_ids(ids),
            Request::ModelDownloadStatus => Ok(()),
            // Object ids start at 1; zero is not a real identity and would
            // make a typo look like a valid "not indexed" answer.
            Request::ObjectStatus { object_id, .. } => {
                if *object_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                Ok(())
            }
            // `root_id == 0` is the documented "resolve from object" form
            // (PR-2); only the object is a hard identity, so it is not read
            // here at all.
            Request::DocumentPreview {
                root_id: _,
                object_id,
                path,
                locator,
                max_chars,
                ..
            } => {
                if *object_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                validate_path(path)?;
                if *max_chars == 0 || *max_chars as usize > MAX_PREVIEW_CHARS {
                    return Err(RequestValidationError::PreviewCharsOutOfRange(*max_chars));
                }
                match locator {
                    PreviewLocator::Page(page) if *page == 0 => {
                        Err(RequestValidationError::InvalidPreviewLocator)
                    }
                    PreviewLocator::Slide(slide) if *slide == 0 => {
                        Err(RequestValidationError::InvalidPreviewLocator)
                    }
                    PreviewLocator::Section(label)
                        if label.is_empty() || label.len() > MAX_PREVIEW_SECTION_LEN =>
                    {
                        Err(RequestValidationError::InvalidPreviewSection)
                    }
                    _ => Ok(()),
                }
            }
            // Same identity rule as `ObjectStatus`: object ids start at 1.
            Request::ReanalyzeObject { object_id, .. } => {
                if *object_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                Ok(())
            }
            // Same identity rule as `CancelSearch`: zero is the "no request"
            // sentinel and must never reach the preview registry.
            Request::CancelDocumentPreview { request_id } => {
                if *request_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                Ok(())
            }
            // Same identity rule as `ReanalyzeObject`: a zero root means
            // "resolve from the object" and a zero object is a caller bug.
            Request::ReanalyzeStatusQuery { object_id, .. } => {
                if *object_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                Ok(())
            }
            // The plane is keyed by root, so a zero root would be a global
            // scan; `limit` is an explicit page budget the caller must state.
            Request::ParseFailures { root_id, limit, .. } => {
                if *root_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                if *limit == 0 || *limit > PARSE_FAIL_PAGE_MAX {
                    return Err(RequestValidationError::ParseFailLimitOutOfRange(*limit));
                }
                Ok(())
            }
            Request::PutFileNote { path, title, body } => {
                validate_path(path)?;
                if title.is_empty() {
                    return Err(EmptyTitle);
                }
                if body.len() > MAX_NOTE_BODY {
                    return Err(NoteTooLarge(body.len()));
                }
                Ok(())
            }
            Request::GetFileNote { path } | Request::DeleteFileNote { path } => validate_path(path),
            Request::PutFileFavorite { path, .. } | Request::GetFileFavorite { path } => {
                validate_path(path)
            }
            Request::PutFileTag { path, tag } | Request::DeleteFileTag { path, tag } => {
                validate_path(path)?;
                if tag.is_empty() {
                    return Err(EmptyTitle);
                }
                if tag.len() > MAX_FILE_TAG_LEN {
                    return Err(TagTooLarge(tag.len()));
                }
                Ok(())
            }
            Request::GetFileTags { path } => validate_path(path),
            Request::ListCollections => Ok(()),
            Request::GetFileCollections { path } => validate_path(path),
            Request::AddFileToCollection {
                collection_id,
                path,
            }
            | Request::RemoveFileFromCollection {
                collection_id,
                path,
            } => {
                validate_positive_id(*collection_id)?;
                validate_path(path)
            }
            Request::CreateCollection { title, description } => {
                validate_short_title(title)?;
                validate_business_text(description)?;
                Ok(())
            }
            Request::PutSmartCollection {
                title,
                query,
                filter,
                view,
                type_filter,
                builder,
                builder_expr,
            } => {
                validate_short_title(title)?;
                if query.is_empty() {
                    return Err(RequestValidationError::EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(RequestValidationError::QueryTooLong(query.len()));
                }
                if let Some(filter) = filter {
                    if filter.is_empty() {
                        return Err(EmptyQuery);
                    }
                    if filter.len() > MAX_QUERY_LEN {
                        return Err(QueryTooLong(filter.len()));
                    }
                }
                if let Some(view) = view {
                    if view.is_empty() {
                        return Err(EmptyQuery);
                    }
                    if view.len() > MAX_SMART_VIEW_LEN {
                        return Err(KeyTooLong(view.len()));
                    }
                }
                for snapshot in [type_filter, builder, builder_expr].into_iter().flatten() {
                    if snapshot.is_empty() {
                        return Err(EmptyQuery);
                    }
                    if snapshot.len() > MAX_QUERY_LEN {
                        return Err(QueryTooLong(snapshot.len()));
                    }
                }
                Ok(())
            }
            Request::ListSmartCollections => Ok(()),
            Request::DeleteSmartCollection { id } => validate_positive_id(*id),
            Request::ListCollectionFiles { collection_id } => validate_positive_id(*collection_id),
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
            Request::RemoveRoot { .. } | Request::SetRoot { .. } => Ok(()),
            Request::IndexControl {
                action: IndexAction::SetExcludeDirs(rules),
            } => {
                if rules.len() > MAX_EXCLUDE_RULES {
                    return Err(TooManyExcludeRules(rules.len()));
                }
                for rule in rules {
                    if rule.is_empty()
                        || rule.contains('\0')
                        || rule.len() > MAX_PATH_LEN
                        || !std::path::Path::new(rule).is_absolute()
                    {
                        return Err(InvalidExcludeRule);
                    }
                }
                Ok(())
            }
            Request::IndexControl {
                action: IndexAction::ReconcileRoot(id),
            } => validate_positive_id(*id),
            Request::IndexControl {
                action: IndexAction::RescanRoot(id),
            } => validate_positive_id(*id),
            Request::IndexControl { .. } => Ok(()),
            // Object-only form (ADR-IPC-WIRE-003 / PR-2): the search wire
            // carries no root id, so a preview fallback may only know the
            // object. The engine resolves the owning live root; a zero object
            // id is still a caller bug. `Duplicates` and `SimilarTo` both
            // resolve the owner in the engine, so they accept root 0; the
            // remaining root-plane siblings scan one root's plane and keep
            // requiring a real root id.
            Request::Duplicates {
                object_id, top_k, ..
            } => {
                if *object_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                Ok(())
            }
            Request::SimilarTo { top_k, .. } => {
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                Ok(())
            }
            Request::PhotoSimilar { root_id, top_k, .. }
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
            Request::TimeNeighbors {
                root_id,
                object_id: _,
                window_ms,
                top_k,
            } => {
                if *root_id == 0 {
                    return Err(EmptyPath);
                }
                if *window_ms <= 0 || *window_ms > MAX_TIME_NEIGHBOR_WINDOW_MS {
                    return Err(TimeWindowTooLarge(*window_ms));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                Ok(())
            }
            Request::PutCollection { title, description } => {
                validate_short_title(title)?;
                validate_business_text(description)?;
                Ok(())
            }
            Request::DeleteCollection { id } => validate_positive_id(*id),
            Request::PutSchedule {
                title,
                starts_at_ms,
                ends_at_ms,
                note,
            } => {
                validate_short_title(title)?;
                validate_business_text(note)?;
                if ends_at_ms.is_some_and(|end| end < *starts_at_ms) {
                    return Err(InvalidScheduleRange);
                }
                Ok(())
            }
            Request::DeleteSchedule { id } => validate_positive_id(*id),
            Request::ListSchedule => Ok(()),
            Request::PutSetting { key, value } => {
                validate_key(key)?;
                validate_business_text(value)?;
                Ok(())
            }
            Request::GetSetting { key } => validate_key(key),
            Request::DeleteSetting { key } => validate_key(key),
            Request::PhotoPreview { path } => validate_path(path),
            Request::PhotoMetadataSearch {
                root_id,
                capture_start_ms,
                capture_end_ms,
                gps_lat_e7,
                gps_lon_e7,
                radius_m,
                sharpness_min,
                sharpness_max,
                exposure_min,
                exposure_max,
                top_k,
            } => {
                if *root_id == 0 {
                    return Err(EmptyPath);
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                if capture_start_ms.is_none()
                    && capture_end_ms.is_none()
                    && gps_lat_e7.is_none()
                    && gps_lon_e7.is_none()
                    && radius_m.is_none()
                    && sharpness_min.is_none()
                    && sharpness_max.is_none()
                    && exposure_min.is_none()
                    && exposure_max.is_none()
                {
                    return Err(PhotoMetadataFilterRequired);
                }
                if sharpness_min.is_some()
                    && sharpness_max.is_some_and(|max| max < sharpness_min.unwrap_or(0))
                {
                    return Err(SharpnessRangeReversed);
                }
                if exposure_min.is_some()
                    && exposure_max.is_some_and(|max| max < exposure_min.unwrap_or(0))
                {
                    return Err(ExposureRangeReversed);
                }
                if capture_start_ms.is_some()
                    && capture_end_ms.is_some_and(|end| end < capture_start_ms.unwrap_or(i64::MIN))
                {
                    return Err(InvalidScheduleRange);
                }
                validate_gps_e7(*gps_lat_e7, 90)?;
                validate_gps_e7(*gps_lon_e7, 180)?;
                if gps_lat_e7.is_some() != gps_lon_e7.is_some() {
                    return Err(PhotoMetadataFilterRequired);
                }
                if radius_m.is_some() && gps_lat_e7.is_none() {
                    return Err(PhotoMetadataFilterRequired);
                }
                if gps_lat_e7.is_some() && radius_m.is_none() {
                    return Err(PhotoMetadataFilterRequired);
                }
                if radius_m.is_some_and(|radius| radius == 0 || radius > MAX_PHOTO_RADIUS_M) {
                    return Err(InvalidPhotoRadius(radius_m.unwrap_or(0)));
                }
                Ok(())
            }
            Request::SearchFiltered {
                query,
                top_k,
                filters,
            } => {
                if query.is_empty() {
                    return Err(EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(QueryTooLong(query.len()));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                if filters.len() > MAX_SEARCH_FILTERS {
                    return Err(TooManySearchFilters(filters.len()));
                }
                validate_search_filters(filters)
            }
            Request::SearchFilteredOptions {
                query,
                top_k,
                filters,
                ..
            } => {
                if query.is_empty() {
                    return Err(EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(QueryTooLong(query.len()));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                if filters.len() > MAX_SEARCH_FILTERS {
                    return Err(TooManySearchFilters(filters.len()));
                }
                validate_search_filters(filters)
            }
            Request::StreamSearchFilteredOptions {
                query,
                top_k,
                filters,
                ..
            } => {
                if query.is_empty() {
                    return Err(EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(QueryTooLong(query.len()));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                if filters.len() > MAX_SEARCH_FILTERS {
                    return Err(TooManySearchFilters(filters.len()));
                }
                validate_search_filters(filters)
            }
            Request::SearchFilteredExpr {
                query,
                top_k,
                filters,
                filter_expr,
                ..
            } => {
                if query.is_empty() {
                    return Err(EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(QueryTooLong(query.len()));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                if filters.len() > MAX_SEARCH_FILTERS {
                    return Err(TooManySearchFilters(filters.len()));
                }
                validate_search_filters(filters)?;
                if let Some(expression) = filter_expr {
                    expression.validate()?;
                }
                Ok(())
            }
            Request::BackupBusiness { path } | Request::RestoreBusiness { path } => {
                validate_path(path)
            }
            Request::SearchPage {
                query,
                top_k,
                filters,
                cursor,
            }
            | Request::SearchPageOptions {
                query,
                top_k,
                filters,
                cursor,
                options: _,
            } => {
                if query.is_empty() {
                    return Err(EmptyQuery);
                }
                if query.len() > MAX_QUERY_LEN {
                    return Err(QueryTooLong(query.len()));
                }
                if *top_k == 0 || *top_k > MAX_TOP_K {
                    return Err(TopKTooLarge(*top_k));
                }
                if filters.len() > MAX_SEARCH_FILTERS {
                    return Err(TooManySearchFilters(filters.len()));
                }
                validate_search_filters(filters)?;
                if *cursor > MAX_SEARCH_PAGE_CURSOR {
                    return Err(CursorTooDeep(*cursor));
                }
                Ok(())
            }
            Request::ContentGroup { top_k, .. } => {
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

fn validate_download_ids(ids: &[String]) -> Result<(), RequestValidationError> {
    if ids.is_empty() {
        return Err(RequestValidationError::EmptyDownloadIds);
    }
    if ids.len() > MAX_DOWNLOAD_IDS {
        return Err(RequestValidationError::TooManyDownloadIds(ids.len()));
    }
    for (index, id) in ids.iter().enumerate() {
        let shaped = !id.is_empty()
            && id.len() <= MAX_DOWNLOAD_ID_LEN
            && id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
        if !shaped {
            return Err(RequestValidationError::InvalidDownloadId(id.clone()));
        }
        // At most 32 ids, so a quadratic duplicate check is cheaper than a
        // HashSet allocation on this cold path.
        if ids[index + 1..].iter().any(|other| other == id) {
            return Err(RequestValidationError::DuplicateDownloadId(id.clone()));
        }
    }
    Ok(())
}

fn validate_download_source(source: &DownloadSource) -> Result<(), RequestValidationError> {
    match source.kind.as_str() {
        "modelscope" => Ok(()),
        "huggingface" => validate_mirror_template(&source.mirror_template),
        other => Err(RequestValidationError::InvalidDownloadSource(
            other.to_owned(),
        )),
    }
}

fn validate_mirror_template(template: &str) -> Result<(), RequestValidationError> {
    if template.len() > MAX_MIRROR_TEMPLATE_LEN
        || !(template.starts_with("https://") || template.starts_with("http://"))
    {
        return Err(RequestValidationError::InvalidMirrorTemplate);
    }
    for placeholder in ["{repo}", "{revision}", "{path}"] {
        if template.matches(placeholder).count() != 1 {
            return Err(RequestValidationError::InvalidMirrorTemplate);
        }
    }
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('}') else {
            return Err(RequestValidationError::InvalidMirrorTemplate);
        };
        if !matches!(&rest[..end], "repo" | "revision" | "path") {
            return Err(RequestValidationError::InvalidMirrorTemplate);
        }
        rest = &rest[end + 1..];
    }
    Ok(())
}

fn validate_short_title(title: &str) -> Result<(), RequestValidationError> {
    if title.is_empty() {
        return Err(RequestValidationError::EmptyTitle);
    }
    if title.len() > MAX_LABEL_LEN {
        return Err(RequestValidationError::LabelTooLong(title.len()));
    }
    Ok(())
}

fn validate_business_text(text: &str) -> Result<(), RequestValidationError> {
    if text.len() > MAX_BUSINESS_TEXT_LEN {
        return Err(RequestValidationError::TextTooLarge(text.len()));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), RequestValidationError> {
    if key.is_empty() {
        return Err(RequestValidationError::EmptyKey);
    }
    if key.len() > MAX_LABEL_LEN {
        return Err(RequestValidationError::KeyTooLong(key.len()));
    }
    Ok(())
}

fn validate_positive_id(id: i64) -> Result<(), RequestValidationError> {
    if id <= 0 {
        return Err(RequestValidationError::InvalidId(id));
    }
    Ok(())
}

fn validate_gps_e7(value: Option<i32>, max: i32) -> Result<(), RequestValidationError> {
    let max_e7 = max.checked_mul(10_000_000).expect("static GPS max");
    if value.is_some_and(|v| v < -max_e7 || v > max_e7) {
        return Err(RequestValidationError::InvalidGpsE7(value.unwrap_or(0)));
    }
    Ok(())
}

fn validate_extension_filter(extension: &str) -> Result<(), RequestValidationError> {
    if extension.is_empty()
        || extension.contains(['/', '\\', '.'])
        || extension
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(RequestValidationError::InvalidExtensionFilter);
    }
    if extension.len() > MAX_EXTENSION_LEN {
        return Err(RequestValidationError::ExtensionTooLong(extension.len()));
    }
    Ok(())
}

/// Shared hard-filter validation for `SearchFiltered`/`SearchPage`.
/// Per-variant shape checks here; cross-variant range consistency checked
/// once after the loop (repeated range edges AND via the restrictive edge).
fn validate_search_filters(filters: &[SearchFilter]) -> Result<(), RequestValidationError> {
    let mut mtime_start: Option<i64> = None;
    let mut mtime_end: Option<i64> = None;
    let mut size_min: Option<u64> = None;
    let mut size_max: Option<u64> = None;
    for filter in filters {
        match filter {
            SearchFilter::Extension(extension) => validate_extension_filter(extension)?,
            SearchFilter::RootId(root_id) => {
                if *root_id == 0 {
                    return Err(RequestValidationError::InvalidId(0));
                }
            }
            SearchFilter::Kind(kind) => {
                // Bound the raw token before it is lowered and allocated.
                // The allow-list below is finite and rejects every token it
                // does not contain, so a length cap checked after the list can
                // never fire; it has to be in front to be a real bound.
                if kind.len() > MAX_FILTER_KIND_LEN {
                    return Err(RequestValidationError::FilterKindTooLong(kind.len()));
                }
                let normalized = kind.to_ascii_lowercase();
                if normalized.is_empty() || !SEARCH_FILTER_KINDS.contains(&normalized.as_str()) {
                    return Err(RequestValidationError::UnknownFilterKind(kind.clone()));
                }
            }
            SearchFilter::MTimeStart(ms) => {
                mtime_start = Some(mtime_start.map_or(*ms, |acc| acc.max(*ms)))
            }
            SearchFilter::MTimeEnd(ms) => {
                mtime_end = Some(mtime_end.map_or(*ms, |acc| acc.min(*ms)))
            }
            SearchFilter::SizeMin(bytes) => {
                size_min = Some(size_min.map_or(*bytes, |acc| acc.max(*bytes)))
            }
            SearchFilter::SizeMax(bytes) => {
                size_max = Some(size_max.map_or(*bytes, |acc| acc.min(*bytes)))
            }
            SearchFilter::PathPrefix(prefix) => {
                if prefix.trim().is_empty() || prefix.len() > MAX_PATH_LEN || prefix.contains('\0')
                {
                    return Err(RequestValidationError::InvalidPathPrefixFilter);
                }
            }
            SearchFilter::NotPathPrefix(prefix) => {
                if prefix.trim().is_empty() || prefix.len() > MAX_PATH_LEN || prefix.contains('\0')
                {
                    return Err(RequestValidationError::InvalidPathPrefixFilter);
                }
            }
            SearchFilter::HasDuplicates
            | SearchFilter::HasNotes
            | SearchFilter::InAnyCollection
            | SearchFilter::HasOcr
            | SearchFilter::HasAsr
            | SearchFilter::HasImageSemantic => {}
        }
    }
    if let (Some(start), Some(end)) = (mtime_start, mtime_end)
        && start > end
    {
        return Err(RequestValidationError::MtimeRangeReversed);
    }
    if let (Some(min), Some(max)) = (size_min, size_max)
        && min > max
    {
        return Err(RequestValidationError::SizeRangeReversed);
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
        Request::PutFileNote { .. } => MSG_PUT_FILE_NOTE,
        Request::GetFileNote { .. } => MSG_GET_FILE_NOTE,
        Request::DeleteFileNote { .. } => MSG_DELETE_FILE_NOTE,
        Request::PutFileFavorite { .. } => MSG_PUT_FILE_FAVORITE,
        Request::GetFileFavorite { .. } => MSG_GET_FILE_FAVORITE,
        Request::PutFileTag { .. } => MSG_PUT_FILE_TAG,
        Request::DeleteFileTag { .. } => MSG_DELETE_FILE_TAG,
        Request::GetFileTags { .. } => MSG_GET_FILE_TAGS,
        Request::ListCollections => MSG_LIST_COLLECTIONS,
        Request::GetFileCollections { .. } => MSG_GET_FILE_COLLECTIONS,
        Request::AddFileToCollection { .. } => MSG_ADD_FILE_TO_COLLECTION,
        Request::RemoveFileFromCollection { .. } => MSG_REMOVE_FILE_FROM_COLLECTION,
        Request::CreateCollection { .. } => MSG_CREATE_COLLECTION,
        Request::ListCollectionFiles { .. } => MSG_LIST_COLLECTION_FILES,
        Request::PutSmartCollection { .. } => MSG_PUT_SMART_COLLECTION,
        Request::ListSmartCollections => MSG_LIST_SMART_COLLECTIONS,
        Request::DeleteSmartCollection { .. } => MSG_DELETE_SMART_COLLECTION,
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
        Request::StreamSearchOptions { .. } => MSG_STREAM_SEARCH_OPTIONS,
        Request::PutCollection { .. } => MSG_PUT_COLLECTION,
        Request::DeleteCollection { .. } => MSG_DELETE_COLLECTION,
        Request::PutSchedule { .. } => MSG_PUT_SCHEDULE,
        Request::ListSchedule => MSG_LIST_SCHEDULE,
        Request::ModelStatus => MSG_MODEL_STATUS,
        Request::DeleteSchedule { .. } => MSG_DELETE_SCHEDULE,
        Request::PutSetting { .. } => MSG_PUT_SETTING,
        Request::DeleteSetting { .. } => MSG_DELETE_SETTING,
        Request::GetSetting { .. } => MSG_GET_SETTING,
        Request::SearchPageOptions { .. } => MSG_SEARCH_PAGE_OPTIONS,
        Request::PhotoPreview { .. } => MSG_PHOTO_PREVIEW,
        Request::PhotoMetadataSearch { .. } => MSG_PHOTO_METADATA_SEARCH,
        Request::SearchFiltered { .. } => MSG_SEARCH_FILTERED,
        Request::SearchFilteredOptions { .. } => MSG_SEARCH_FILTERED_OPTIONS,
        Request::SearchFilteredExpr { .. } => MSG_SEARCH_FILTERED_EXPR,
        Request::StreamSearchFilteredOptions { .. } => MSG_STREAM_SEARCH_FILTERED_OPTIONS,
        Request::TimeNeighbors { .. } => MSG_TIME_NEIGHBORS,
        Request::BackupBusiness { .. } => MSG_BUSINESS_BACKUP,
        Request::RestoreBusiness { .. } => MSG_BUSINESS_RESTORE,
        Request::Capabilities => MSG_CAPABILITIES,
        Request::CancelSearch { .. } => MSG_CANCEL_SEARCH,
        Request::SearchPage { .. } => MSG_SEARCH_PAGE,
        Request::ContentGroup { .. } => MSG_CONTENT_GROUP,
        Request::HierarchyDirs { .. } => MSG_HIERARCHY_DIRS,
        Request::ClearPreviewCache => MSG_CLEAR_PREVIEW_CACHE,
        Request::ClearNotes => MSG_CLEAR_NOTES,
        Request::ClearBookmarks => MSG_CLEAR_BOOKMARKS,
        Request::ObjectStatus { .. } => MSG_OBJECT_STATUS,
        Request::DocumentPreview { .. } => MSG_DOCUMENT_PREVIEW,
        Request::ReanalyzeObject { .. } => MSG_REANALYZE_OBJECT,
        Request::CancelDocumentPreview { .. } => MSG_CANCEL_DOCUMENT_PREVIEW,
        Request::ReanalyzeStatusQuery { .. } => MSG_REANALYZE_STATUS_QUERY,
        Request::ParseFailures { .. } => MSG_PARSE_FAILURES,
        Request::ModelDownloadStart { .. } => MSG_MODEL_DOWNLOAD_START,
        Request::ModelDownloadCancel { .. } => MSG_MODEL_DOWNLOAD_CANCEL,
        Request::ModelDownloadStatus => MSG_MODEL_DOWNLOAD_STATUS,
    }
}

pub fn message_type_of_response(response: &Response) -> u16 {
    match response {
        Response::Pong { .. } => MSG_PONG,
        Response::Status { .. } => MSG_STATUS_REPLY,
        Response::Bye => MSG_BYE,
        Response::SearchFound { .. } => MSG_SEARCH_REPLY,
        Response::StreamBatch { .. } => MSG_STREAM_BATCH,
        Response::SearchPageFound { .. } => MSG_SEARCH_PAGE_FOUND,
        Response::ScanDone { .. } => MSG_SCAN_REPLY,
        Response::NoteStored { .. } => MSG_NOTE_REPLY,
        Response::FileNote { .. } => MSG_FILE_NOTE_REPLY,
        Response::FileFavorite { .. } => MSG_FILE_FAVORITE_REPLY,
        Response::FileTags { .. } => MSG_FILE_TAGS_REPLY,
        Response::CollectionList { .. } => MSG_COLLECTION_LIST,
        Response::FileCollections { .. } => MSG_FILE_COLLECTIONS_LIST,
        Response::CollectionStored { .. } => MSG_COLLECTION_STORED,
        Response::CollectionFilesList { .. } => MSG_COLLECTION_FILES_LIST,
        Response::SmartCollectionList { .. } => MSG_SMART_COLLECTION_LIST,
        Response::ScheduleList { .. } => MSG_SCHEDULE_LIST,
        Response::Error { .. } => MSG_ERROR,
        Response::Ack { .. } => MSG_ACK,
        Response::RootList { .. } => MSG_ROOT_LIST,
        Response::IndexInfo { .. } => MSG_INDEX_STATUS,
        Response::DuplicateList { .. } => MSG_DUPLICATE_LIST,
        Response::SimilarList { .. } => MSG_SIMILAR_LIST,
        Response::PhotoSimilarList { .. } => MSG_PHOTO_SIMILAR_LIST,
        Response::PhotoDupesList { .. } => MSG_PHOTO_DUPES_LIST,
        Response::VideoSimilarList { .. } => MSG_VIDEO_SIMILAR_LIST,
        Response::PreviewPath { .. } => MSG_PHOTO_PREVIEW_PATH,
        Response::PhotoMetadataList { .. } => MSG_PHOTO_METADATA_LIST,
        Response::CapabilitiesList { .. } => MSG_CAPABILITIES_LIST,
        Response::ContentGroupList { .. } => MSG_CONTENT_GROUP_LIST,
        Response::HierarchyDirList { .. } => MSG_HIERARCHY_DIR_LIST,
        Response::ModelStatus { .. } => MSG_MODEL_STATUS_REPLY,
        Response::Setting { .. } => MSG_SETTING,
        Response::ObjectStatus { .. } => MSG_OBJECT_STATUS_REPLY,
        Response::DocumentPreviewContent { .. } => MSG_DOCUMENT_PREVIEW_REPLY,
        Response::ReanalyzeStatus { .. } => MSG_REANALYZE_OBJECT_REPLY,
        Response::ParseFailureList { .. } => MSG_PARSE_FAILURE_LIST,
        Response::ModelDownloadStatus { .. } => MSG_MODEL_DOWNLOAD_STATUS_REPLY,
    }
}

pub fn expected_response_type(request: &Request) -> u16 {
    match request {
        Request::Ping { .. } => MSG_PONG,
        Request::Status => MSG_STATUS_REPLY,
        Request::Shutdown => MSG_BYE,
        Request::Search { .. } => MSG_SEARCH_REPLY,
        Request::StreamSearch { .. } => MSG_STREAM_BATCH,
        Request::StreamSearchOptions { .. } => MSG_STREAM_BATCH,
        Request::StreamSearchFilteredOptions { .. } => MSG_STREAM_BATCH,
        Request::ScanRoot { .. } => MSG_SCAN_REPLY,
        Request::PutNote { .. } => MSG_NOTE_REPLY,
        Request::UpdateNote { .. } => MSG_ACK,
        Request::DeleteNote { .. } => MSG_ACK,
        Request::PutFileNote { .. } => MSG_NOTE_REPLY,
        Request::GetFileNote { .. } => MSG_FILE_NOTE_REPLY,
        Request::DeleteFileNote { .. } => MSG_ACK,
        Request::PutFileFavorite { .. } => MSG_ACK,
        Request::GetFileFavorite { .. } => MSG_FILE_FAVORITE_REPLY,
        Request::PutFileTag { .. } => MSG_ACK,
        Request::DeleteFileTag { .. } => MSG_ACK,
        Request::GetFileTags { .. } => MSG_FILE_TAGS_REPLY,
        Request::ListCollections => MSG_COLLECTION_LIST,
        Request::GetFileCollections { .. } => MSG_FILE_COLLECTIONS_LIST,
        Request::AddFileToCollection { .. } => MSG_ACK,
        Request::RemoveFileFromCollection { .. } => MSG_ACK,
        Request::CreateCollection { .. } => MSG_COLLECTION_STORED,
        Request::ListCollectionFiles { .. } => MSG_COLLECTION_FILES_LIST,
        Request::PutSmartCollection { .. } => MSG_ACK,
        Request::ListSmartCollections => MSG_SMART_COLLECTION_LIST,
        Request::DeleteSmartCollection { .. } => MSG_ACK,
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
        Request::PhotoPreview { .. } => MSG_PHOTO_PREVIEW_PATH,
        Request::PhotoMetadataSearch { .. } => MSG_PHOTO_METADATA_LIST,
        Request::SearchFiltered { .. } => MSG_SEARCH_REPLY,
        Request::SearchFilteredOptions { .. } | Request::SearchFilteredExpr { .. } => {
            MSG_SEARCH_REPLY
        }
        Request::TimeNeighbors { .. } => MSG_SIMILAR_LIST,
        Request::SearchPage { .. } | Request::SearchPageOptions { .. } => MSG_SEARCH_PAGE_FOUND,
        Request::Capabilities => MSG_CAPABILITIES_LIST,
        Request::CancelSearch { .. } => MSG_ACK,
        Request::ContentGroup { .. } => MSG_CONTENT_GROUP_LIST,
        Request::HierarchyDirs { .. } => MSG_HIERARCHY_DIR_LIST,
        Request::ClearPreviewCache => MSG_ACK,
        Request::ClearNotes | Request::ClearBookmarks => MSG_ACK,
        Request::ModelStatus => MSG_MODEL_STATUS_REPLY,
        Request::ObjectStatus { .. } => MSG_OBJECT_STATUS_REPLY,
        Request::DocumentPreview { .. } => MSG_DOCUMENT_PREVIEW_REPLY,
        Request::ReanalyzeObject { .. } => MSG_REANALYZE_OBJECT_REPLY,
        Request::CancelDocumentPreview { .. } => MSG_ACK,
        Request::ReanalyzeStatusQuery { .. } => MSG_REANALYZE_OBJECT_REPLY,
        Request::ParseFailures { .. } => MSG_PARSE_FAILURE_LIST,
        Request::ModelDownloadStart { .. } | Request::ModelDownloadCancel { .. } => MSG_ACK,
        Request::ModelDownloadStatus => MSG_MODEL_DOWNLOAD_STATUS_REPLY,
        Request::ListSchedule => MSG_SCHEDULE_LIST,
        Request::PutCollection { .. }
        | Request::DeleteCollection { .. }
        | Request::PutSchedule { .. }
        | Request::DeleteSchedule { .. }
        | Request::PutSetting { .. }
        | Request::DeleteSetting { .. }
        | Request::BackupBusiness { .. }
        | Request::RestoreBusiness { .. } => MSG_ACK,
        Request::GetSetting { .. } => MSG_SETTING,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_filter_metadata_wire_validation_and_bounds() {
        use crate::SearchFilter as F;
        // All metadata variants survive the wire byte-exact.
        let filters = [
            F::RootId(3),
            F::Kind(String::from("File")),
            F::MTimeStart(-7),
            F::MTimeEnd(i64::MAX),
            F::SizeMin(0),
            F::SizeMax(u64::MAX),
        ];
        // Vec (postcard-LENGTH-prefixed seq) — wire form these filters
        // actually travel in; a bare array keeps no length marker.
        let filters_vec: Vec<F> = filters.to_vec();
        let bytes = postcard::to_allocvec(&filters_vec).unwrap();
        assert_eq!(postcard::from_bytes::<Vec<F>>(&bytes).unwrap(), filters_vec);
        // RootId(0) is not a real root.
        assert_eq!(
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 5,
                filters: vec![F::RootId(0)],
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        );
        // Unknown kind vocabulary → typed error; known kinds (any case) pass.
        let unknown = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::Kind(String::from("movie"))],
        };
        assert_eq!(
            unknown.validate(),
            Err(RequestValidationError::UnknownFilterKind(String::from(
                "movie"
            )))
        );
        let known = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::Kind(String::from("SETTING"))],
        };
        assert_eq!(known.validate(), Ok(()));
        // Range edges AND across repeats via the restrictive edge; a
        // contradiction is a typed error (Boundary±1 style: 1000/1000 ok,
        // 1001/1000 reversed).
        let ok_window = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::MTimeStart(1000), F::MTimeEnd(1000)],
        };
        assert_eq!(ok_window.validate(), Ok(()));
        let reversed = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::MTimeStart(1000), F::MTimeEnd(999)],
        };
        assert_eq!(
            reversed.validate(),
            Err(RequestValidationError::MtimeRangeReversed)
        );
        // Repeats reduce to the restrictive edge BEFORE the pair check.
        let contradictory = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::SizeMin(100), F::SizeMin(500), F::SizeMax(300)],
        };
        // doc §17.1 PathPrefix: real prefixes pass, empty/NUL/oversize are
        // rejected typed.
        let ok_prefix = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::PathPrefix("D:/Pictures/上海野生动物园".into())],
        };
        assert_eq!(ok_prefix.validate(), Ok(()));
        let ok_not_prefix = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::NotPathPrefix("D:/Pictures/上海野生动物园".into())],
        };
        assert_eq!(ok_not_prefix.validate(), Ok(()));
        for bad in [
            F::PathPrefix("   ".into()),
            F::PathPrefix("a\0b".into()),
            F::PathPrefix("x".repeat(super::MAX_PATH_LEN + 1)),
            F::NotPathPrefix("   ".into()),
            F::NotPathPrefix("a\0b".into()),
            F::NotPathPrefix("x".repeat(super::MAX_PATH_LEN + 1)),
        ] {
            assert_eq!(
                Request::SearchFiltered {
                    query: "q".into(),
                    top_k: 5,
                    filters: vec![bad.clone()],
                }
                .validate(),
                Err(RequestValidationError::InvalidPathPrefixFilter),
                "must reject {bad:?}"
            );
        }
        assert_eq!(
            contradictory.validate(),
            Err(RequestValidationError::SizeRangeReversed)
        );
        let size_boundary = Request::SearchFiltered {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::SizeMin(300), F::SizeMax(300)],
        };
        assert_eq!(size_boundary.validate(), Ok(()));
        // SearchPage shares the validation surface.
        let page_unknown = Request::SearchPage {
            query: "q".into(),
            top_k: 5,
            filters: vec![F::Kind(String::from("?"))],
            cursor: 0,
        };
        assert!(matches!(
            page_unknown.validate(),
            Err(RequestValidationError::UnknownFilterKind(_))
        ));
    }

    #[test]
    fn file_metadata_requirement_is_time_size_only_and_expr_aware() {
        use crate::SearchFilter as F;
        for filter in [
            F::MTimeStart(0),
            F::MTimeEnd(0),
            F::SizeMin(0),
            F::SizeMax(u64::MAX),
        ] {
            assert!(
                filter.requires_file_metadata(),
                "must need FileRecord facts: {filter:?}"
            );
        }
        for filter in [
            F::Extension("pdf".into()),
            F::RootId(1),
            F::Kind("file".into()),
            F::PathPrefix("D:/x".into()),
            F::NotPathPrefix("D:/y".into()),
            F::HasDuplicates,
            F::HasNotes,
            F::InAnyCollection,
            F::HasOcr,
            F::HasAsr,
            F::HasImageSemantic,
        ] {
            assert!(
                !filter.requires_file_metadata(),
                "must stay mirror-answerable: {filter:?}"
            );
        }
        let local = SearchFilterExpr::All(vec![
            SearchFilterExpr::Leaf(F::Extension("pdf".into())),
            SearchFilterExpr::Any(vec![SearchFilterExpr::Leaf(F::Kind("file".into()))]),
        ]);
        assert!(!local.requires_file_metadata());
        assert!(
            SearchFilterExpr::Not(Box::new(SearchFilterExpr::Leaf(F::SizeMax(10))))
                .requires_file_metadata()
        );
        // Deep nesting inside the node bound still finds the leaf.
        let mut nested = SearchFilterExpr::Leaf(F::MTimeStart(5));
        for _ in 0..(super::MAX_SEARCH_FILTER_EXPR_NODES - 1) {
            nested = SearchFilterExpr::Not(Box::new(nested));
        }
        assert!(nested.requires_file_metadata());
        // Over-budget payloads never reach the wire; the walk answers true
        // (forward it) instead of growing without bound.
        let mut over = SearchFilterExpr::Leaf(F::Extension("pdf".into()));
        for _ in 0..(super::MAX_SEARCH_FILTER_EXPR_NODES + 8) {
            over = SearchFilterExpr::Not(Box::new(over));
        }
        assert!(over.requires_file_metadata());
    }

    #[test]
    fn boolean_filter_expr_validation_and_wire_roundtrip() {
        use crate::SearchFilter as F;
        let expression = SearchFilterExpr::All(vec![
            SearchFilterExpr::Leaf(F::PathPrefix("D:/Work".into())),
            SearchFilterExpr::Any(vec![
                SearchFilterExpr::Leaf(F::Extension("pdf".into())),
                SearchFilterExpr::Leaf(F::Extension("docx".into())),
            ]),
            SearchFilterExpr::Not(Box::new(SearchFilterExpr::Leaf(F::NotPathPrefix(
                "D:/Archive".into(),
            )))),
        ]);
        assert_eq!(expression.node_count(), 7);
        let request = Request::SearchFilteredExpr {
            query: "report".into(),
            top_k: 5,
            filters: vec![],
            filter_expr: Some(expression.clone()),
            options: SearchOptions::default(),
        };
        assert_eq!(request.validate(), Ok(()));
        assert_eq!(message_type_of_request(&request), MSG_SEARCH_FILTERED_EXPR);
        assert_eq!(MSG_SEARCH_FILTERED_EXPR, 87);
        assert_eq!(expected_response_type(&request), MSG_SEARCH_REPLY);
        let bytes = postcard::to_allocvec(&request).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);

        for empty in [SearchFilterExpr::All(vec![]), SearchFilterExpr::Any(vec![])] {
            assert_eq!(
                empty.validate(),
                Err(RequestValidationError::EmptySearchFilterGroup)
            );
        }

        let nested = |depth: usize| {
            (0..depth).fold(
                SearchFilterExpr::Leaf(F::Extension("pdf".into())),
                |expression, _| SearchFilterExpr::Not(Box::new(expression)),
            )
        };
        assert_eq!(nested(MAX_SEARCH_FILTER_EXPR_NODES - 1).node_count(), 64);
        assert_eq!(nested(MAX_SEARCH_FILTER_EXPR_NODES - 1).validate(), Ok(()));
        assert_eq!(
            nested(MAX_SEARCH_FILTER_EXPR_NODES).node_count(),
            usize::MAX
        );
        assert_eq!(
            nested(MAX_SEARCH_FILTER_EXPR_NODES).validate(),
            Err(RequestValidationError::SearchFilterExprTooLarge)
        );
        assert_eq!(
            nested(MAX_SEARCH_FILTER_EXPR_NODES + 32).node_count(),
            usize::MAX
        );
        assert_eq!(
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: 5,
                filters: vec![],
                filter_expr: Some(SearchFilterExpr::Leaf(F::Extension(".pdf".into()))),
                options: SearchOptions::default(),
            }
            .validate(),
            Err(RequestValidationError::InvalidExtensionFilter)
        );
    }

    #[test]
    fn search_page_wire_validation_and_cursor_bounds() {
        let page = |cursor: u64| Request::SearchPage {
            query: "摩托车".into(),
            top_k: 20,
            filters: vec![],
            cursor,
        };
        assert_eq!(message_type_of_request(&page(3)), MSG_SEARCH_PAGE);
        assert_eq!(expected_response_type(&page(3)), MSG_SEARCH_PAGE_FOUND);
        // Boundary: cursor MAX..MAX+1 (§6.5).
        assert_eq!(page(MAX_SEARCH_PAGE_CURSOR).validate(), Ok(()));
        assert!(matches!(
            page(MAX_SEARCH_PAGE_CURSOR + 1).validate(),
            Err(crate::RequestValidationError::CursorTooDeep(_))
        ));
        // page size contract mirrors SearchReply.
        let huge = Request::SearchPage {
            query: "q".into(),
            top_k: MAX_TOP_K + 1,
            filters: vec![],
            cursor: 0,
        };
        assert!(matches!(
            huge.validate(),
            Err(crate::RequestValidationError::TopKTooLarge(_))
        ));
        // Wire roundtrip keeps next_cursor typing.
        let resp = Response::SearchPageFound {
            generation: 9,
            hits: vec![],
            next_cursor: Some(40),
            evidence: vec![],
            total: 401,
        };
        assert_eq!(message_type_of_response(&resp), MSG_SEARCH_PAGE_FOUND);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);
    }

    #[test]
    fn cancel_search_wire_validation_and_id_bounds() {
        assert_eq!(
            message_type_of_request(&Request::CancelSearch { request_id: 5 }),
            MSG_CANCEL_SEARCH
        );
        assert_eq!(
            expected_response_type(&Request::CancelSearch { request_id: 5 }),
            MSG_ACK
        );
        assert_eq!(
            Request::CancelSearch { request_id: 0 }.validate(),
            Err(RequestValidationError::InvalidId(0))
        );
        // request_id is the §8.3 frame id space, not identity-capped.
        let max_id = u64::MAX;
        assert_eq!(
            Request::CancelSearch { request_id: max_id }.validate(),
            Ok(())
        );
        let bytes = postcard::to_allocvec(&Request::CancelSearch { request_id: max_id }).unwrap();
        assert_eq!(
            postcard::from_bytes::<Request>(&bytes).unwrap(),
            Request::CancelSearch { request_id: max_id }
        );
    }

    #[test]
    fn cancel_document_preview_wire_validation_and_id_bounds() {
        let req = Request::CancelDocumentPreview { request_id: 7 };
        assert_eq!(message_type_of_request(&req), MSG_CANCEL_DOCUMENT_PREVIEW);
        assert_eq!(expected_response_type(&req), MSG_ACK);
        // Mirrors CancelSearch: zero is the "no frame id" sentinel (S8.3).
        assert_eq!(
            Request::CancelDocumentPreview { request_id: 0 }.validate(),
            Err(RequestValidationError::InvalidId(0))
        );
        assert_eq!(
            Request::CancelDocumentPreview { request_id: 1 }.validate(),
            Ok(())
        );
        let max_id = u64::MAX;
        assert_eq!(
            Request::CancelDocumentPreview { request_id: max_id }.validate(),
            Ok(())
        );
        let bytes = postcard::to_allocvec(&req).unwrap();
        // Appended after ReanalyzeObject so existing postcard indices stay
        // stable; the GUI/decoder contract pins this value.
        assert_eq!(bytes[0], 70, "CancelDocumentPreview postcard index");
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
    }

    #[test]
    fn set_idle_policy_action_roundtrip_and_validation() {
        for idle_only in [false, true] {
            for interval in [0u64, 1, 300, 3600, u64::MAX] {
                let action = IndexAction::SetIdlePolicy {
                    idle_only,
                    idle_probe_interval_secs: interval,
                };
                // The wire layer accepts any u64; the engine clamps to
                // [300, 3600] so persistence round-trips what was applied.
                let bytes = postcard::to_allocvec(&action).expect("encode idle policy");
                assert_eq!(
                    postcard::from_bytes::<IndexAction>(&bytes).expect("decode idle policy"),
                    action
                );
            }
        }
        let request = Request::IndexControl {
            action: IndexAction::SetIdlePolicy {
                idle_only: true,
                idle_probe_interval_secs: 600,
            },
        };
        assert_eq!(message_type_of_request(&request), MSG_INDEX_CONTROL);
        assert_eq!(expected_response_type(&request), MSG_ACK);
        assert_eq!(request.validate(), Ok(()));
    }

    #[test]
    fn capabilities_wire_roundtrip() {
        let resp = Response::CapabilitiesList {
            capabilities: vec!["stream".into(), "filters".into()],
        };
        assert_eq!(message_type_of_response(&resp), MSG_CAPABILITIES_LIST);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);
        assert_eq!(
            message_type_of_request(&Request::Capabilities),
            MSG_CAPABILITIES
        );
        assert_eq!(
            expected_response_type(&Request::Capabilities),
            MSG_CAPABILITIES_LIST
        );
        assert_eq!(Request::Capabilities.validate(), Ok(()));
    }

    #[test]
    fn model_status_wire_validation_and_roundtrip() {
        assert_eq!(
            message_type_of_request(&Request::ModelStatus),
            MSG_MODEL_STATUS
        );
        assert_eq!(
            expected_response_type(&Request::ModelStatus),
            MSG_MODEL_STATUS_REPLY
        );
        assert_eq!(Request::ModelStatus.validate(), Ok(()));
        assert_eq!(
            postcard::from_bytes::<Request>(&postcard::to_allocvec(&Request::ModelStatus).unwrap())
                .unwrap(),
            Request::ModelStatus
        );

        let lane = |ready: bool, enabled: bool, detail: &str| ModelLaneStatus {
            ready,
            enabled,
            detail: detail.into(),
        };
        let resp = Response::ModelStatus {
            status: ModelStatus {
                bge: lane(true, true, "已装载"),
                ocr: lane(false, false, "未启用"),
                det: lane(true, true, "工件就绪，按需装载"),
                clip: lane(false, true, "CLIP工件缺失"),
                vlm: lane(false, true, "VLM工件缺失"),
                asr: lane(true, true, "已装载"),
            },
        };
        assert_eq!(message_type_of_response(&resp), MSG_MODEL_STATUS_REPLY);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);
    }

    #[test]
    fn clear_preview_cache_wire_roundtrip() {
        assert_eq!(
            message_type_of_request(&Request::ClearPreviewCache),
            MSG_CLEAR_PREVIEW_CACHE
        );
        assert_eq!(expected_response_type(&Request::ClearPreviewCache), MSG_ACK);
        assert_eq!(Request::ClearPreviewCache.validate(), Ok(()));
        let bytes = postcard::to_allocvec(&Request::ClearPreviewCache).unwrap();
        assert_eq!(
            postcard::from_bytes::<Request>(&bytes).unwrap(),
            Request::ClearPreviewCache
        );
    }

    #[test]
    fn clear_business_data_wire_roundtrip() {
        for request in [Request::ClearNotes, Request::ClearBookmarks] {
            assert_eq!(
                message_type_of_request(&request),
                if request == Request::ClearNotes {
                    MSG_CLEAR_NOTES
                } else {
                    MSG_CLEAR_BOOKMARKS
                }
            );
            assert_eq!(expected_response_type(&request), MSG_ACK);
            assert_eq!(request.validate(), Ok(()));
            let bytes = postcard::to_allocvec(&request).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
        }
    }

    #[test]
    fn content_group_wire_and_topk_boundaries() {
        let token = [0x5au8; 32];
        let req = Request::ContentGroup { token, top_k: 64 };
        assert_eq!(message_type_of_request(&req), MSG_CONTENT_GROUP);
        assert_eq!(expected_response_type(&req), MSG_CONTENT_GROUP_LIST);
        assert_eq!(req.validate(), Ok(()));
        assert_eq!(
            Request::ContentGroup {
                token,
                top_k: MAX_TOP_K
            }
            .validate(),
            Ok(())
        );
        assert!(matches!(
            Request::ContentGroup {
                token,
                top_k: MAX_TOP_K + 1
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(value)) if value == MAX_TOP_K + 1
        ));
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);

        let resp = Response::ContentGroupList {
            generation: 7,
            token,
            hits: vec![SearchHit {
                object_id: 11,
                kind: "file".into(),
                name: "copy".into(),
                path: "/r/copy".into(),
                duplicates: 2,
                group_token: Some(token),
                ..SearchHit::default()
            }],
        };
        assert_eq!(message_type_of_response(&resp), MSG_CONTENT_GROUP_LIST);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);
    }

    #[test]
    fn business_backup_restore_wire_and_validation() {
        for req in [
            Request::BackupBusiness {
                path: "_tmp/backup/business.db.bak".into(),
            },
            Request::RestoreBusiness {
                path: "_tmp/backup/business.db.bak".into(),
            },
        ] {
            let bytes = postcard::to_allocvec(&req).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
            assert_eq!(req.validate(), Ok(()));
        }
        assert_eq!(
            message_type_of_request(&Request::BackupBusiness { path: "x".into() }),
            MSG_BUSINESS_BACKUP
        );
        assert_eq!(
            message_type_of_request(&Request::RestoreBusiness { path: "x".into() }),
            MSG_BUSINESS_RESTORE
        );
        assert_eq!(
            expected_response_type(&Request::BackupBusiness { path: "x".into() }),
            MSG_ACK
        );
        for bad in [
            Request::BackupBusiness {
                path: String::new(),
            },
            Request::RestoreBusiness {
                path: " ".repeat(MAX_PATH_LEN + 1),
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn search_filtered_wire_validation_and_filter_bounds() {
        let req = Request::SearchFiltered {
            query: "摩托车".into(),
            top_k: 20,
            filters: vec![
                SearchFilter::Extension("mp4".into()),
                SearchFilter::Extension("pdf".into()),
            ],
        };
        assert_eq!(message_type_of_request(&req), MSG_SEARCH_FILTERED);
        assert_eq!(expected_response_type(&req), MSG_SEARCH_REPLY);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
        assert_eq!(req.validate(), Ok(()));

        let req = Request::SearchFilteredOptions {
            query: "摩托车".into(),
            top_k: 20,
            filters: vec![
                SearchFilter::Extension("mp4".into()),
                SearchFilter::Extension("pdf".into()),
            ],
            options: SearchOptions::default(),
        };
        assert_eq!(message_type_of_request(&req), MSG_SEARCH_FILTERED_OPTIONS);
        assert_eq!(expected_response_type(&req), MSG_SEARCH_REPLY);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
        assert_eq!(req.validate(), Ok(()));

        let too_many = Request::SearchFiltered {
            query: "x".into(),
            top_k: 1,
            filters: vec![SearchFilter::Extension("txt".into()); MAX_SEARCH_FILTERS + 1],
        };
        assert_eq!(
            too_many.validate(),
            Err(RequestValidationError::TooManySearchFilters(
                MAX_SEARCH_FILTERS + 1
            ))
        );
        for extension in [
            String::new(),
            ".txt".into(),
            "a/b".into(),
            "a\\b".into(),
            "a b".into(),
            "a\nb".into(),
            "x".repeat(MAX_EXTENSION_LEN + 1),
        ] {
            let bad = Request::SearchFiltered {
                query: "x".into(),
                top_k: 1,
                filters: vec![SearchFilter::Extension(extension)],
            };
            assert!(bad.validate().is_err());
        }
        let boundary = Request::SearchFiltered {
            query: "x".into(),
            top_k: 1,
            filters: vec![SearchFilter::Extension("x".repeat(MAX_EXTENSION_LEN))],
        };
        assert_eq!(boundary.validate(), Ok(()));
    }

    #[test]
    fn relation_filters_round_trip_and_validate() {
        for request in [
            Request::SearchFiltered {
                query: "x".into(),
                top_k: 1,
                filters: vec![
                    SearchFilter::HasDuplicates,
                    SearchFilter::HasNotes,
                    SearchFilter::InAnyCollection,
                ],
            },
            Request::SearchFilteredOptions {
                query: "x".into(),
                top_k: 1,
                filters: vec![
                    SearchFilter::HasDuplicates,
                    SearchFilter::HasNotes,
                    SearchFilter::InAnyCollection,
                ],
                options: SearchOptions::default(),
            },
        ] {
            assert_eq!(request.validate(), Ok(()));
            let bytes = postcard::to_allocvec(&request).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
        }
    }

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
                ..SearchHit::default()
            }],
            evidence: vec![None],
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
                ..SearchHit::default()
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
                ..SearchHit::default()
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

    /// ADR-IPC-WIRE-003 / PR-2 family: the search wire carries no root id, so
    /// `Duplicates` and `SimilarTo` must accept an object-only request, while
    /// a zero object id is still a caller bug for `Duplicates`. The
    /// plane-scoped siblings keep requiring a real root id, and every `top_k`
    /// edge stays bounded.
    #[test]
    fn duplicates_validates_object_only_form_and_bounds_top_k() {
        let req = Request::Duplicates {
            root_id: 0,
            object_id: 42,
            top_k: 10,
        };
        assert_eq!(message_type_of_request(&req), MSG_DUPLICATES);
        assert_eq!(expected_response_type(&req), MSG_DUPLICATE_LIST);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
        assert_eq!(
            req.validate().map_err(|_| ()),
            Ok(()),
            "object-only duplicate lookups are the preview fallback"
        );

        // Boundary ladder: 1 / MAX_TOP_K accepted, 0 and MAX_TOP_K + 1 rejected.
        for top_k in [1, MAX_TOP_K] {
            assert!(
                Request::Duplicates {
                    root_id: 0,
                    object_id: 42,
                    top_k,
                }
                .validate()
                .is_ok(),
                "top_k {top_k} is inside the bound"
            );
        }
        for top_k in [0, MAX_TOP_K + 1] {
            assert!(matches!(
                Request::Duplicates {
                    root_id: 0,
                    object_id: 42,
                    top_k,
                }
                .validate(),
                Err(RequestValidationError::TopKTooLarge(_))
            ));
        }
        assert!(matches!(
            Request::Duplicates {
                root_id: 0,
                object_id: 0,
                top_k: 1,
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        ));
        // A real root id keeps working unchanged.
        assert!(
            Request::Duplicates {
                root_id: 7,
                object_id: 42,
                top_k: 10,
            }
            .validate()
            .is_ok()
        );

        // `SimilarTo` joined the object-only family: its engine path resolves
        // the owning live root, so the wire accepts root 0 and bounds only
        // top_k. Regression: the GUI similar-group worker sends root 0.
        assert!(
            Request::SimilarTo {
                root_id: 0,
                object_id: 42,
                top_k: 10,
            }
            .validate()
            .is_ok(),
            "object-only similar lookups resolve the owning live root"
        );
        for top_k in [1, MAX_TOP_K] {
            assert!(
                Request::SimilarTo {
                    root_id: 0,
                    object_id: 42,
                    top_k,
                }
                .validate()
                .is_ok(),
                "top_k {top_k} is inside the bound"
            );
        }
        for top_k in [0, MAX_TOP_K + 1] {
            assert!(matches!(
                Request::SimilarTo {
                    root_id: 0,
                    object_id: 42,
                    top_k,
                }
                .validate(),
                Err(RequestValidationError::TopKTooLarge(_))
            ));
        }
        // The plane-scoped siblings still refuse the object-only form.
        for bad in [
            Request::PhotoSimilar {
                root_id: 0,
                object_id: 42,
                top_k: 10,
            },
            Request::VideoSimilar {
                root_id: 0,
                object_id: 42,
                top_k: 10,
            },
            Request::PhotoDupes {
                root_id: 0,
                top_k: 10,
            },
        ] {
            assert!(matches!(
                bad.validate(),
                Err(RequestValidationError::EmptyPath)
            ));
        }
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
            hash_samples: 7,
            hash_failures: 3,
            offline: true,
            offline_since_ms: 1_234,
            expected_files: 4,
            skipped_files: 1,
            excluded_files: 1,
        };
        let bytes = postcard::to_allocvec(&status).unwrap();
        assert_eq!(postcard::from_bytes::<RootStatus>(&bytes).unwrap(), status);
        // §53 additive fields ride the same trailing-field wire rule as
        // `heavy_pending` (ADR-IPC-WIRE-003): an OLDER client reading this
        // NEWER frame decodes its 9-field prefix and ignores the trailing
        // offline bytes, so the payload stays readable across versions.
        // (The reverse direction — a new client reading an old frame — is
        // unsupported by postcard and never was.)
        let newer = postcard::to_allocvec(&status).unwrap();
        let (
            id,
            path,
            enabled,
            needs_reconcile,
            indexed_files,
            watcher_alive,
            perm,
            reuses,
            computes,
        ) = postcard::from_bytes::<(i64, String, bool, bool, u64, bool, u64, u64, u64)>(&newer)
            .unwrap();
        assert_eq!(
            (
                id,
                path,
                enabled,
                needs_reconcile,
                indexed_files,
                watcher_alive,
                perm,
                reuses,
                computes
            ),
            (3, "/p".to_string(), true, false, 5, true, 2, 11, u64::MAX)
        );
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
    fn file_note_validation_and_wire_roundtrip() {
        // Path and title are required; body is bounded by MAX_NOTE_BODY.
        assert!(matches!(
            Request::PutFileNote {
                path: String::new(),
                title: "t".into(),
                body: "b".into(),
            }
            .validate(),
            Err(RequestValidationError::EmptyPath)
        ));
        let long_path = "p".repeat(MAX_PATH_LEN + 1);
        assert!(matches!(
            Request::GetFileNote { path: long_path }.validate(),
            Err(RequestValidationError::PathTooLong(_))
        ));
        assert!(matches!(
            Request::PutFileNote {
                path: r"D:\x".into(),
                title: String::new(),
                body: "b".into(),
            }
            .validate(),
            Err(RequestValidationError::EmptyTitle)
        ));
        assert!(matches!(
            Request::PutFileNote {
                path: r"D:\x".into(),
                title: "t".into(),
                body: "b".repeat(MAX_NOTE_BODY + 1),
            }
            .validate(),
            Err(RequestValidationError::NoteTooLarge(_))
        ));
        let ok = Request::PutFileNote {
            path: r"D:\x".into(),
            title: "t".into(),
            body: "b".repeat(MAX_NOTE_BODY),
        };
        assert!(ok.validate().is_ok());

        // Wire round-trips: request and reply survive postcard unchanged.
        let req: Request = ok;
        let req_back: Request =
            postcard::from_bytes(&postcard::to_allocvec(&req).unwrap()).unwrap();
        assert_eq!(req_back, req);
        let view = FileNoteView {
            id: 7,
            path: r"D:\docs\a.txt".into(),
            title: "注意".into(),
            body: "正文".into(),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        for resp in [
            Response::FileNote { note: None },
            Response::FileNote { note: Some(view) },
        ] {
            let back: Response =
                postcard::from_bytes(&postcard::to_allocvec(&resp).unwrap()).unwrap();
            assert_eq!(back, resp);
        }
        assert_eq!(
            message_type_of_request(&Request::DeleteFileNote {
                path: r"D:\x".into(),
            }),
            MSG_DELETE_FILE_NOTE
        );
        assert_eq!(
            message_type_of_request(&Request::GetFileNote {
                path: r"D:\x".into(),
            }),
            MSG_GET_FILE_NOTE
        );
    }

    #[test]
    fn file_favorite_and_tag_wire_and_validation() {
        assert!(
            Request::PutFileFavorite {
                path: r"D:\x".into(),
                favorite: true
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::GetFileFavorite {
                path: String::new()
            }
            .validate(),
            Err(RequestValidationError::EmptyPath)
        ));
        let long_path = "p".repeat(MAX_PATH_LEN + 1);
        assert!(matches!(
            Request::GetFileFavorite { path: long_path }.validate(),
            Err(RequestValidationError::PathTooLong(_))
        ));

        assert!(
            Request::PutFileTag {
                path: r"D:\x".into(),
                tag: "汽车".into()
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::PutFileTag {
                path: r"D:\x".into(),
                tag: String::new()
            }
            .validate(),
            Err(RequestValidationError::EmptyTitle)
        ));
        assert!(matches!(
            Request::DeleteFileTag {
                path: r"D:\x".into(),
                tag: "x".repeat(MAX_FILE_TAG_LEN + 1)
            }
            .validate(),
            Err(RequestValidationError::TagTooLarge(too_large)) if too_large == MAX_FILE_TAG_LEN + 1
        ));
        assert!(
            Request::PutFileTag {
                path: r"D:\x".into(),
                tag: "x".repeat(MAX_FILE_TAG_LEN)
            }
            .validate()
            .is_ok()
        );

        for (request, request_type, response_type) in [
            (
                Request::PutFileFavorite {
                    path: r"D:\x".into(),
                    favorite: false,
                },
                MSG_PUT_FILE_FAVORITE,
                MSG_ACK,
            ),
            (
                Request::GetFileFavorite {
                    path: r"D:\x".into(),
                },
                MSG_GET_FILE_FAVORITE,
                MSG_FILE_FAVORITE_REPLY,
            ),
            (
                Request::PutFileTag {
                    path: r"D:\x".into(),
                    tag: "汽车".into(),
                },
                MSG_PUT_FILE_TAG,
                MSG_ACK,
            ),
            (
                Request::DeleteFileTag {
                    path: r"D:\x".into(),
                    tag: "汽车".into(),
                },
                MSG_DELETE_FILE_TAG,
                MSG_ACK,
            ),
            (
                Request::GetFileTags {
                    path: r"D:\x".into(),
                },
                MSG_GET_FILE_TAGS,
                MSG_FILE_TAGS_REPLY,
            ),
        ] {
            let bytes = postcard::to_allocvec(&request).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
            assert_eq!(message_type_of_request(&request), request_type);
            assert_eq!(expected_response_type(&request), response_type);
        }

        for (response, response_type) in [
            (
                Response::FileFavorite { favorite: true },
                MSG_FILE_FAVORITE_REPLY,
            ),
            (
                Response::FileTags {
                    tags: FileTagView {
                        path: r"D:\x".into(),
                        tags: vec!["AI".into(), "汽车".into()],
                    },
                },
                MSG_FILE_TAGS_REPLY,
            ),
        ] {
            let bytes = postcard::to_allocvec(&response).unwrap();
            assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), response);
            assert_eq!(message_type_of_response(&response), response_type);
        }
    }

    #[test]
    fn collection_requests_validate_and_roundtrip() {
        // CreateCollection: title required, description bounded.
        assert!(matches!(
            Request::CreateCollection {
                title: String::new(),
                description: String::new(),
            }
            .validate(),
            Err(RequestValidationError::EmptyTitle)
        ));
        assert!(matches!(
            Request::CreateCollection {
                title: "t".into(),
                description: "d".repeat(MAX_BUSINESS_TEXT_LEN + 1),
            }
            .validate(),
            Err(RequestValidationError::TextTooLarge(_))
        ));
        // Member ops: positive collection id + non-empty bounded path.
        assert!(matches!(
            Request::AddFileToCollection {
                collection_id: 0,
                path: r"D:\x".into(),
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        ));
        assert!(matches!(
            Request::RemoveFileFromCollection {
                collection_id: 1,
                path: String::new(),
            }
            .validate(),
            Err(RequestValidationError::EmptyPath)
        ));
        assert!(
            Request::GetFileCollections {
                path: r"D:\x".into(),
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::ListCollectionFiles { collection_id: 0 }.validate(),
            Err(RequestValidationError::InvalidId(0))
        ));
        assert!(
            Request::ListCollectionFiles { collection_id: 1 }
                .validate()
                .is_ok()
        );
        assert!(matches!(
            Request::PutSmartCollection {
                title: String::new(),
                query: "q".into(),
                filter: None,
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::EmptyTitle)
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: String::new(),
                filter: None,
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::EmptyQuery)
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".repeat(MAX_QUERY_LEN + 1),
                filter: None,
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::QueryTooLong(_))
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".into(),
                filter: Some(String::new()),
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::EmptyQuery)
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".into(),
                filter: Some("f".repeat(MAX_QUERY_LEN + 1)),
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::QueryTooLong(_))
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".into(),
                filter: None,
                view: Some(String::new()),
                type_filter: None,
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::EmptyQuery)
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".into(),
                filter: None,
                view: Some("v".repeat(MAX_SMART_VIEW_LEN + 1)),
                type_filter: None,
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::KeyTooLong(_))
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".into(),
                filter: None,
                view: None,
                type_filter: Some(String::new()),
                builder: None,
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::EmptyQuery)
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".into(),
                filter: None,
                view: None,
                type_filter: None,
                builder: Some("b".repeat(MAX_QUERY_LEN + 1)),
                builder_expr: None,
            }
            .validate(),
            Err(RequestValidationError::QueryTooLong(_))
        ));
        assert!(matches!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "q".into(),
                filter: None,
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: Some("e".repeat(MAX_QUERY_LEN + 1)),
            }
            .validate(),
            Err(RequestValidationError::QueryTooLong(_))
        ));
        assert!(matches!(
            Request::DeleteSmartCollection { id: 0 }.validate(),
            Err(RequestValidationError::InvalidId(0))
        ));
        assert!(Request::ListSmartCollections.validate().is_ok());
        assert!(
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "mtime:>today".into(),
                filter: Some(r#"{"extension":"png"}"#.into()),
                view: Some("details".into()),
                type_filter: Some(r#"{"extension":"png"}"#.into()),
                builder: Some(r#"{"conditions":[]}"#.into()),
                builder_expr: Some(r#"{"all":[]}"#.into()),
            }
            .validate()
            .is_ok()
        );
        for request in [
            Request::PutSmartCollection {
                title: "recent".into(),
                query: "mtime:>today".into(),
                filter: Some(r#"{"extension":"png"}"#.into()),
                view: Some("details".into()),
                type_filter: Some(r#"{"extension":"png"}"#.into()),
                builder: Some(r#"{"conditions":[]}"#.into()),
                builder_expr: Some(r#"{"all":[]}"#.into()),
            },
            Request::ListSmartCollections,
            Request::DeleteSmartCollection { id: 2 },
        ] {
            let bytes = postcard::to_allocvec(&request).unwrap();
            let back: Request = postcard::from_bytes(&bytes).unwrap();
            assert_eq!(back, request);
        }
        assert_eq!(
            message_type_of_request(&Request::ListSmartCollections),
            MSG_LIST_SMART_COLLECTIONS
        );
        assert_eq!(
            message_type_of_response(&Response::SmartCollectionList {
                collections: Vec::new(),
            }),
            MSG_SMART_COLLECTION_LIST
        );
        assert_eq!(
            expected_response_type(&Request::PutSmartCollection {
                title: "recent".into(),
                query: "mtime:>today".into(),
                filter: None,
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            }),
            MSG_ACK
        );
        assert!(Request::ListCollections.validate().is_ok());

        // Wire round-trips.
        let req: Request = Request::AddFileToCollection {
            collection_id: 3,
            path: r"D:\docs\a.txt".into(),
        };
        let back: Request = postcard::from_bytes(&postcard::to_allocvec(&req).unwrap()).unwrap();
        assert_eq!(back, req);
        let view = CollectionView {
            id: 3,
            title: "电影".into(),
            description: "待看".into(),
            member_count: 2,
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        for resp in [
            Response::CollectionList {
                collections: vec![],
            },
            Response::CollectionList {
                collections: vec![view.clone()],
            },
            Response::FileCollections {
                collections: vec![CollectionRefView {
                    id: 3,
                    title: "电影".into(),
                    description: "待看".into(),
                }],
            },
            Response::CollectionStored { id: 3 },
            Response::CollectionFilesList {
                files: vec![r"D:\docs\a.txt".into()],
            },
        ] {
            let back: Response =
                postcard::from_bytes(&postcard::to_allocvec(&resp).unwrap()).unwrap();
            assert_eq!(back, resp);
        }
    }

    #[test]
    fn new_message_types_are_distinct_stable_values() {
        for (left, right) in
            (MSG_PING..=MSG_HIERARCHY_DIR_LIST).zip((MSG_PING + 1)..=MSG_HIERARCHY_DIR_LIST)
        {
            assert_ne!(left, right);
        }
        for id in [
            MSG_PUT_FILE_NOTE,
            MSG_GET_FILE_NOTE,
            MSG_DELETE_FILE_NOTE,
            MSG_FILE_NOTE_REPLY,
            MSG_LIST_COLLECTIONS,
            MSG_COLLECTION_LIST,
            MSG_ADD_FILE_TO_COLLECTION,
            MSG_REMOVE_FILE_FROM_COLLECTION,
            MSG_GET_FILE_COLLECTIONS,
            MSG_CREATE_COLLECTION,
            MSG_COLLECTION_STORED,
            MSG_FILE_COLLECTIONS_LIST,
            MSG_LIST_COLLECTION_FILES,
            MSG_COLLECTION_FILES_LIST,
            MSG_CLEAR_PREVIEW_CACHE,
        ] {
            assert!((MSG_PING..=MSG_HIERARCHY_DIR_LIST).all(|seen| seen != id));
        }
        let all_new = [
            MSG_PUT_FILE_NOTE,
            MSG_GET_FILE_NOTE,
            MSG_DELETE_FILE_NOTE,
            MSG_FILE_NOTE_REPLY,
            MSG_LIST_COLLECTIONS,
            MSG_COLLECTION_LIST,
            MSG_ADD_FILE_TO_COLLECTION,
            MSG_REMOVE_FILE_FROM_COLLECTION,
            MSG_GET_FILE_COLLECTIONS,
            MSG_CREATE_COLLECTION,
            MSG_COLLECTION_STORED,
            MSG_FILE_COLLECTIONS_LIST,
            MSG_LIST_COLLECTION_FILES,
            MSG_COLLECTION_FILES_LIST,
            MSG_CLEAR_PREVIEW_CACHE,
        ];
        for (index, id) in all_new.iter().enumerate() {
            assert!(all_new[..index].iter().all(|seen| seen != id));
        }
        assert_eq!(
            message_type_of_request(&Request::HierarchyDirs {
                query: "q".into(),
                top_k: 1
            }),
            MSG_HIERARCHY_DIRS
        );
        assert_eq!(
            message_type_of_request(&Request::PutFileNote {
                path: r"D:\docs\a.txt".into(),
                title: "t".into(),
                body: "b".into(),
            }),
            MSG_PUT_FILE_NOTE
        );
        assert_eq!(
            expected_response_type(&Request::PutFileNote {
                path: r"D:\docs\a.txt".into(),
                title: "t".into(),
                body: "b".into(),
            }),
            MSG_NOTE_REPLY
        );
        assert_eq!(
            expected_response_type(&Request::GetFileNote {
                path: r"D:\docs\a.txt".into(),
            }),
            MSG_FILE_NOTE_REPLY
        );
        assert_eq!(
            expected_response_type(&Request::DeleteFileNote {
                path: r"D:\docs\a.txt".into(),
            }),
            MSG_ACK
        );
        assert_eq!(
            message_type_of_response(&Response::FileNote { note: None }),
            MSG_FILE_NOTE_REPLY
        );
        assert_eq!(
            message_type_of_request(&Request::ListCollections),
            MSG_LIST_COLLECTIONS
        );
        assert_eq!(
            message_type_of_request(&Request::GetFileCollections {
                path: r"D:\a.txt".into(),
            }),
            MSG_GET_FILE_COLLECTIONS
        );
        assert_eq!(
            message_type_of_request(&Request::AddFileToCollection {
                collection_id: 1,
                path: r"D:\a.txt".into(),
            }),
            MSG_ADD_FILE_TO_COLLECTION
        );
        assert_eq!(
            message_type_of_request(&Request::RemoveFileFromCollection {
                collection_id: 1,
                path: r"D:\a.txt".into(),
            }),
            MSG_REMOVE_FILE_FROM_COLLECTION
        );
        assert_eq!(
            message_type_of_request(&Request::CreateCollection {
                title: "t".into(),
                description: String::new(),
            }),
            MSG_CREATE_COLLECTION
        );
        assert_eq!(
            expected_response_type(&Request::ListCollections),
            MSG_COLLECTION_LIST
        );
        assert_eq!(
            expected_response_type(&Request::GetFileCollections {
                path: r"D:\a.txt".into(),
            }),
            MSG_FILE_COLLECTIONS_LIST
        );
        assert_eq!(
            expected_response_type(&Request::CreateCollection {
                title: "t".into(),
                description: String::new(),
            }),
            MSG_COLLECTION_STORED
        );
        assert_eq!(
            message_type_of_request(&Request::ListCollectionFiles { collection_id: 1 }),
            MSG_LIST_COLLECTION_FILES
        );
        assert_eq!(
            expected_response_type(&Request::ListCollectionFiles { collection_id: 1 }),
            MSG_COLLECTION_FILES_LIST
        );
        assert_eq!(
            message_type_of_response(&Response::CollectionList {
                collections: vec![],
            }),
            MSG_COLLECTION_LIST
        );
        assert_eq!(
            message_type_of_response(&Response::FileCollections {
                collections: vec![],
            }),
            MSG_FILE_COLLECTIONS_LIST
        );
        assert_eq!(
            message_type_of_response(&Response::CollectionFilesList { files: vec![] }),
            MSG_COLLECTION_FILES_LIST
        );
        assert_eq!(
            message_type_of_response(&Response::CollectionStored { id: 1 }),
            MSG_COLLECTION_STORED
        );
        assert_eq!(
            expected_response_type(&Request::HierarchyDirs {
                query: "q".into(),
                top_k: 1
            }),
            MSG_HIERARCHY_DIR_LIST
        );
        assert_eq!(
            message_type_of_response(&Response::HierarchyDirList {
                generation: 0,
                query: "q".into(),
                dirs: Vec::new()
            }),
            MSG_HIERARCHY_DIR_LIST
        );
        assert_eq!(
            message_type_of_request(&Request::ContentGroup {
                token: [0; 32],
                top_k: 1
            }),
            MSG_CONTENT_GROUP
        );
        assert_eq!(
            expected_response_type(&Request::ContentGroup {
                token: [0; 32],
                top_k: 1
            }),
            MSG_CONTENT_GROUP_LIST
        );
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
                    hash_samples: 0,
                    hash_failures: 0,
                    offline: false,
                    offline_since_ms: 0,
                    expected_files: 0,
                    skipped_files: 0,
                    excluded_files: 0,
                }],
                object_docs: 99,
                content_docs: 300,
                pending_changes: 5,
                heavy_pending: 3,
                paused: false,
                exclude_dirs: Vec::new(),
                object_generation: 42,
                content_generation: 77,
                include_hidden: false,
                index_mode: IndexMode::Auto,
                on_battery: None,
                user_uninterruptible: None,
                l2: true,
                l2_clip: false,
                video_frames: true,
                video_asr_seconds: 600,
                concepts: true,
                heavy_pending_saturated: false,
                heavy_in_flight: 1,
                heavy_enabled: true,
                heavy_done: 7,
                heavy_done_saturated: false,
                census_settled: true,
                parse_failures: 2,
                parse_failures_saturated: false,
                extract_errors_session: 3,
                idle_only: false,
                idle_wait: false,
                cpu_busy_percent: Some(12),
                idle_probe_interval_secs: 300,
                heavy_dropped_oldest: 41,
                sample_backfill_pending_roots: 2,
                sample_backfill_roots_total: 5,
                heavy_backfill_pending_roots: 1,
                heavy_backfill_roots_total: 3,
                media_tools_known: true,
                ffmpeg_available: true,
                ffprobe_available: false,
                ffmpeg_path: Some("/usr/bin/ffmpeg".to_owned()),
                ffprobe_path: None,
            },
        };
        let resp_back: Response =
            postcard::from_bytes(&postcard::to_allocvec(&resp).unwrap()).unwrap();
        assert_eq!(resp_back, resp);
    }

    #[test]
    fn index_status_generation_fields_are_additive_trailing() {
        let status = IndexStatus {
            roots: vec![RootStatus {
                id: 7,
                path: "/gen".into(),
                enabled: true,
                needs_reconcile: false,
                indexed_files: 1,
                watcher_alive: true,
                permission_denied_skipped: 0,
                hash_reuses: 0,
                hash_computes: 0,
                hash_samples: 0,
                hash_failures: 0,
                offline: false,
                offline_since_ms: 0,
                expected_files: 0,
                skipped_files: 0,
                excluded_files: 0,
            }],
            object_docs: 1,
            content_docs: 2,
            pending_changes: 3,
            heavy_pending: 4,
            paused: false,
            include_hidden: true,
            exclude_dirs: vec!["C:/excluded".to_owned()],
            object_generation: u64::MAX,
            content_generation: 88,
            index_mode: IndexMode::Fast,
            on_battery: Some(true),
            user_uninterruptible: Some(false),
            l2: false,
            l2_clip: true,
            video_frames: false,
            video_asr_seconds: 10,
            concepts: false,
            heavy_pending_saturated: true,
            heavy_in_flight: 9,
            heavy_enabled: false,
            heavy_done: u64::MAX,
            heavy_done_saturated: true,
            census_settled: true,
            parse_failures: u64::MAX,
            parse_failures_saturated: true,
            extract_errors_session: u64::MAX,
            idle_only: true,
            idle_wait: true,
            cpu_busy_percent: Some(255),
            idle_probe_interval_secs: 3_600,
            heavy_dropped_oldest: u64::MAX,
            sample_backfill_pending_roots: u64::MAX,
            sample_backfill_roots_total: u64::MAX,
            heavy_backfill_pending_roots: u64::MAX,
            heavy_backfill_roots_total: u64::MAX,
            media_tools_known: true,
            ffmpeg_available: false,
            ffprobe_available: true,
            ffmpeg_path: None,
            ffprobe_path: Some("C:/tpa/ffprobe.exe".to_owned()),
        };
        let bytes = postcard::to_allocvec(&status).unwrap();
        assert_eq!(postcard::from_bytes::<IndexStatus>(&bytes).unwrap(), status);
        // A client from before the policy field decodes through
        // `heavy_pending` and ignores every later v3 field
        // (ADR-IPC-WIRE-003).
        let (
            roots,
            object_docs,
            content_docs,
            pending_changes,
            paused,
            heavy_pending,
            object_generation,
        ) = postcard::from_bytes::<(Vec<RootStatus>, u64, u64, u64, bool, u64, u64)>(&bytes)
            .unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].id, 7);
        assert_eq!(
            (
                object_docs,
                content_docs,
                pending_changes,
                paused,
                heavy_pending,
                object_generation
            ),
            (1, 2, 3, false, 4, u64::MAX)
        );
    }

    #[test]
    fn hidden_file_policy_action_roundtrips() {
        for include_hidden in [false, true] {
            let request = Request::IndexControl {
                action: IndexAction::SetIncludeHidden(include_hidden),
            };
            let bytes = postcard::to_allocvec(&request).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
        }
    }

    #[test]
    fn analysis_lane_action_roundtrips() {
        let request = Request::IndexControl {
            action: IndexAction::SetAnalysisLanes {
                l2: true,
                l2_clip: false,
                video_frames: true,
                video_asr_seconds: u64::MAX,
                concepts: false,
            },
        };
        let bytes = postcard::to_allocvec(&request).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
    }

    #[test]
    fn reconcile_root_action_roundtrips_and_validates_id() {
        let request = Request::IndexControl {
            action: IndexAction::ReconcileRoot(7),
        };
        let bytes = postcard::to_allocvec(&request).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
        assert!(request.validate().is_ok());
        assert!(matches!(
            Request::IndexControl {
                action: IndexAction::ReconcileRoot(0)
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        ));
    }

    #[test]
    fn rescan_root_action_roundtrips_and_validates_id() {
        let request = Request::IndexControl {
            action: IndexAction::RescanRoot(7),
        };
        let bytes = postcard::to_allocvec(&request).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
        assert!(request.validate().is_ok());
        assert!(matches!(
            Request::IndexControl {
                action: IndexAction::RescanRoot(0)
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        ));
    }

    #[test]
    fn exclude_policy_action_roundtrips() {
        let request = Request::IndexControl {
            action: IndexAction::SetExcludeDirs(vec!["C:/skip".into(), "D:/材料".into()]),
        };
        let bytes = postcard::to_allocvec(&request).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
    }

    #[test]
    fn index_mode_tags_roundtrip_and_unknown_falls_back_to_auto() {
        for mode in [IndexMode::Auto, IndexMode::Quiet, IndexMode::Fast] {
            assert_eq!(IndexMode::from_tag(mode.tag()), mode);
            let request = Request::IndexControl {
                action: IndexAction::SetIndexMode(mode),
            };
            let bytes = postcard::to_allocvec(&request).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
        }
        assert_eq!(IndexMode::from_tag("unknown"), IndexMode::Auto);
    }

    #[test]
    fn exclude_policy_validation_covers_count_and_rule_boundaries() {
        let root = if cfg!(windows) { "C:/" } else { "/" };
        let valid = |count: usize| {
            (0..count)
                .map(|index| format!("{root}excluded-{index}"))
                .collect::<Vec<_>>()
        };
        assert!(
            Request::IndexControl {
                action: IndexAction::SetExcludeDirs(valid(0))
            }
            .validate()
            .is_ok()
        );
        assert!(
            Request::IndexControl {
                action: IndexAction::SetExcludeDirs(valid(MAX_EXCLUDE_RULES))
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::IndexControl {
                action: IndexAction::SetExcludeDirs(valid(MAX_EXCLUDE_RULES + 1))
            }
            .validate(),
            Err(RequestValidationError::TooManyExcludeRules(count)) if count == MAX_EXCLUDE_RULES + 1
        ));
        for rule in [
            String::new(),
            "relative/path".to_owned(),
            "C:/nul\0path".to_owned(),
            "x".repeat(MAX_PATH_LEN + 1),
        ] {
            assert!(matches!(
                Request::IndexControl {
                    action: IndexAction::SetExcludeDirs(vec![rule])
                }
                .validate(),
                Err(RequestValidationError::InvalidExcludeRule)
            ));
        }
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
    fn stream_search_options_validates_and_roundtrips() {
        for options in [
            SearchOptions::default(),
            SearchOptions {
                fuzzy: true,
                semantic: false,
            },
            SearchOptions {
                fuzzy: false,
                semantic: true,
            },
            SearchOptions {
                fuzzy: false,
                semantic: false,
            },
        ] {
            assert!(
                Request::StreamSearchOptions {
                    query: "斑马".into(),
                    top_k: 1,
                    options,
                }
                .validate()
                .is_ok()
            );
            assert!(matches!(
                Request::StreamSearchOptions {
                    query: String::new(),
                    top_k: 1,
                    options,
                }
                .validate(),
                Err(RequestValidationError::EmptyQuery)
            ));
            assert!(matches!(
                Request::StreamSearchOptions {
                    query: "a".into(),
                    top_k: 0,
                    options,
                }
                .validate(),
                Err(RequestValidationError::TopKTooLarge(0))
            ));
            let request = Request::StreamSearchOptions {
                query: "斑马".into(),
                top_k: MAX_TOP_K,
                options,
            };
            let bytes = postcard::to_allocvec(&request).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), request);
            assert_eq!(message_type_of_request(&request), MSG_STREAM_SEARCH_OPTIONS);
            assert_eq!(expected_response_type(&request), MSG_STREAM_BATCH);
        }
    }

    #[test]
    fn stream_message_types_are_distinct_and_typed() {
        assert_eq!(MSG_STREAM_SEARCH, MSG_VIDEO_SIMILAR_LIST + 1);
        assert_eq!(MSG_STREAM_BATCH, MSG_STREAM_SEARCH + 1);
        assert_eq!(MSG_STREAM_SEARCH_OPTIONS, MSG_CLEAR_BOOKMARKS + 1);
        assert_eq!(MSG_SEARCH_FILTERED_OPTIONS, MSG_STREAM_SEARCH_OPTIONS + 1);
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
            evidence: vec![],
        };
        assert_eq!(message_type_of_response(&resp), MSG_STREAM_BATCH);
        for (left, right) in (MSG_PING..=MSG_STREAM_BATCH).zip((MSG_PING + 1)..=MSG_STREAM_BATCH) {
            assert_ne!(left, right);
        }
    }

    #[test]
    fn business_projection_wire_and_validation() {
        let requests = [
            Request::PutCollection {
                title: "电影".into(),
                description: "摩托车".into(),
            },
            Request::DeleteCollection { id: 7 },
            Request::PutSchedule {
                title: "评审".into(),
                starts_at_ms: 100,
                ends_at_ms: Some(200),
                note: "下午".into(),
            },
            Request::DeleteSchedule { id: 8 },
            Request::PutSetting {
                key: "theme".into(),
                value: "dark".into(),
            },
            Request::DeleteSetting {
                key: "theme".into(),
            },
            Request::GetSetting {
                key: "theme".into(),
            },
        ];
        let expected_types = [
            MSG_PUT_COLLECTION,
            MSG_DELETE_COLLECTION,
            MSG_PUT_SCHEDULE,
            MSG_DELETE_SCHEDULE,
            MSG_PUT_SETTING,
            MSG_DELETE_SETTING,
            MSG_GET_SETTING,
        ];
        assert_eq!(MSG_STREAM_BATCH + 1, MSG_PUT_COLLECTION);
        assert_eq!(MSG_PUT_COLLECTION + 1, MSG_DELETE_COLLECTION);
        assert_eq!(MSG_DELETE_COLLECTION + 1, MSG_PUT_SCHEDULE);
        assert_eq!(MSG_PUT_SCHEDULE + 1, MSG_DELETE_SCHEDULE);
        assert_eq!(MSG_DELETE_SCHEDULE + 1, MSG_PUT_SETTING);
        assert_eq!(MSG_PUT_SETTING + 1, MSG_DELETE_SETTING);
        for (request, msg_type) in requests.iter().zip(expected_types) {
            assert_eq!(message_type_of_request(request), msg_type);
            assert_eq!(
                expected_response_type(request),
                if matches!(request, Request::GetSetting { .. }) {
                    MSG_SETTING
                } else {
                    MSG_ACK
                }
            );
            let bytes = postcard::to_allocvec(request).unwrap();
            assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), *request);
            assert!(request.validate().is_ok(), "{request:?}");
        }
        for (left, right) in
            (MSG_PING..=MSG_DELETE_SETTING).zip((MSG_PING + 1)..=MSG_DELETE_SETTING)
        {
            assert_ne!(left, right);
        }
        let get_setting = Request::GetSetting {
            key: "theme".into(),
        };
        assert_eq!(message_type_of_request(&get_setting), MSG_GET_SETTING);
        assert_eq!(expected_response_type(&get_setting), MSG_SETTING);
        let setting = Response::Setting {
            key: "theme".into(),
            value: Some("dark".into()),
        };
        assert_eq!(message_type_of_response(&setting), MSG_SETTING);
        let setting_bytes = postcard::to_allocvec(&setting).unwrap();
        assert_eq!(
            postcard::from_bytes::<Response>(&setting_bytes).unwrap(),
            setting
        );

        let max_label = "a".repeat(MAX_LABEL_LEN);
        let max_text = "x".repeat(MAX_BUSINESS_TEXT_LEN);
        assert!(
            Request::PutCollection {
                title: max_label.clone(),
                description: max_text.clone(),
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::PutCollection {
                title: max_label.clone(),
                description: "x".repeat(MAX_BUSINESS_TEXT_LEN + 1),
            }
            .validate(),
            Err(RequestValidationError::TextTooLarge(_))
        ));
        assert!(matches!(
            Request::PutCollection {
                title: "x".repeat(MAX_LABEL_LEN + 1),
                description: max_text.clone(),
            }
            .validate(),
            Err(RequestValidationError::LabelTooLong(_))
        ));
        assert!(matches!(
            Request::PutCollection {
                title: String::new(),
                description: max_text.clone(),
            }
            .validate(),
            Err(RequestValidationError::EmptyTitle)
        ));
        assert!(
            Request::PutSetting {
                key: max_label.clone(),
                value: max_text.clone(),
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::PutSetting {
                key: "k".repeat(MAX_LABEL_LEN + 1),
                value: max_text.clone(),
            }
            .validate(),
            Err(RequestValidationError::KeyTooLong(_))
        ));
        assert!(matches!(
            Request::PutSetting {
                key: String::new(),
                value: max_text.clone(),
            }
            .validate(),
            Err(RequestValidationError::EmptyKey)
        ));
        assert!(matches!(
            Request::PutSetting {
                key: "k".into(),
                value: "x".repeat(MAX_BUSINESS_TEXT_LEN + 1),
            }
            .validate(),
            Err(RequestValidationError::TextTooLarge(_))
        ));
        assert!(matches!(
            Request::DeleteSetting { key: String::new() }.validate(),
            Err(RequestValidationError::EmptyKey)
        ));
        assert!(matches!(
            Request::PutSchedule {
                title: "x".into(),
                starts_at_ms: 100,
                ends_at_ms: Some(99),
                note: String::new(),
            }
            .validate(),
            Err(RequestValidationError::InvalidScheduleRange)
        ));
        assert!(
            Request::PutSchedule {
                title: "x".into(),
                starts_at_ms: 100,
                ends_at_ms: Some(100),
                note: max_text.clone(),
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            Request::DeleteCollection { id: 0 }.validate(),
            Err(RequestValidationError::InvalidId(0))
        ));
        assert!(matches!(
            Request::DeleteSchedule { id: -1 }.validate(),
            Err(RequestValidationError::InvalidId(-1))
        ));
    }

    #[test]
    fn schedule_list_wire_roundtrip() {
        let entries = vec![ScheduleEntryView {
            id: 1,
            title: "review".into(),
            starts_at_ms: 100,
            ends_at_ms: Some(200),
            note: "road movie".into(),
        }];
        let request = Request::ListSchedule;
        let response = Response::ScheduleList { entries };
        assert_eq!(message_type_of_request(&request), MSG_LIST_SCHEDULE);
        assert_eq!(expected_response_type(&request), MSG_SCHEDULE_LIST);
        assert_eq!(message_type_of_response(&response), MSG_SCHEDULE_LIST);
        assert!(request.validate().is_ok());
        let request_bytes = postcard::to_allocvec(&request).unwrap();
        assert_eq!(
            postcard::from_bytes::<Request>(&request_bytes).unwrap(),
            request
        );
        let response_bytes = postcard::to_allocvec(&response).unwrap();
        assert_eq!(
            postcard::from_bytes::<Response>(&response_bytes).unwrap(),
            response
        );
    }

    #[test]
    fn stream_batch_wire_roundtrip() {
        let hit = SearchHit {
            object_id: 0x88_00_00_00_01,
            score: 2.25,
            kind: "file".into(),
            name: "照片.jpg".into(),
            path: "/tmp/照片.jpg".into(),
            ..SearchHit::default()
        };
        for phase in [StreamPhase::Start, StreamPhase::Lexical, StreamPhase::Fused] {
            let batch = Response::StreamBatch {
                seq: 7,
                phase,
                generation: 33,
                hits: vec![hit.clone()],
                evidence: vec![None],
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

    #[test]
    fn indexed_hit_metadata_roundtrips() {
        let mut hit = SearchHit {
            object_id: 9,
            score: 1.0,
            kind: "file".into(),
            name: "a.txt".into(),
            path: "/a.txt".into(),
            ..SearchHit::default()
        };
        hit.indexed_size = Some(42);
        hit.indexed_mtime_ms = Some(123_456);
        let bytes = postcard::to_allocvec(&hit).unwrap();
        assert_eq!(postcard::from_bytes::<SearchHit>(&bytes).unwrap(), hit);
    }

    #[test]
    fn photo_preview_wire_and_validation() {
        let req = Request::PhotoPreview {
            path: "/photos/摩托车.jpg".into(),
        };
        assert_eq!(message_type_of_request(&req), MSG_PHOTO_PREVIEW);
        assert_eq!(expected_response_type(&req), MSG_PHOTO_PREVIEW_PATH);
        assert_eq!(MSG_PHOTO_PREVIEW, MSG_DELETE_SETTING + 1);
        assert_eq!(MSG_PHOTO_PREVIEW_PATH, MSG_PHOTO_PREVIEW + 1);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);

        let resp = Response::PreviewPath {
            path: "/data/previews/0000000000000001.jpg".into(),
        };
        assert_eq!(message_type_of_response(&resp), MSG_PHOTO_PREVIEW_PATH);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);

        assert!(matches!(
            Request::PhotoPreview {
                path: String::new()
            }
            .validate(),
            Err(RequestValidationError::EmptyPath)
        ));
        assert!(matches!(
            Request::PhotoPreview {
                path: "a".repeat(MAX_PATH_LEN + 1)
            }
            .validate(),
            Err(RequestValidationError::PathTooLong(_))
        ));
        assert!(
            Request::PhotoPreview {
                path: "a".repeat(MAX_PATH_LEN)
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn photo_metadata_search_wire_and_validation() {
        let req = Request::PhotoMetadataSearch {
            root_id: 9,
            capture_start_ms: Some(100),
            capture_end_ms: Some(200),
            gps_lat_e7: Some(312_300_000),
            gps_lon_e7: Some(1_214_700_000),
            radius_m: Some(10_000),
            sharpness_min: None,
            sharpness_max: None,
            exposure_min: None,
            exposure_max: None,
            top_k: 3,
        };
        assert_eq!(message_type_of_request(&req), MSG_PHOTO_METADATA_SEARCH);
        assert_eq!(expected_response_type(&req), MSG_PHOTO_METADATA_LIST);
        assert_eq!(MSG_PHOTO_METADATA_SEARCH, MSG_PHOTO_PREVIEW_PATH + 1);
        assert_eq!(MSG_PHOTO_METADATA_LIST, MSG_PHOTO_METADATA_SEARCH + 1);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);

        let resp = Response::PhotoMetadataList {
            generation: 7,
            hits: vec![SearchHit {
                object_id: 1,
                score: 100.0,
                kind: "photo-metadata".into(),
                name: "照片.jpg".into(),
                path: "/photos/照片.jpg".into(),
                ..SearchHit::default()
            }],
        };
        assert_eq!(message_type_of_response(&resp), MSG_PHOTO_METADATA_LIST);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);

        assert!(matches!(
            Request::PhotoMetadataSearch {
                root_id: 0,
                capture_start_ms: Some(1),
                capture_end_ms: None,
                gps_lat_e7: None,
                gps_lon_e7: None,
                radius_m: None,
                sharpness_min: None,
                sharpness_max: None,
                exposure_min: None,
                exposure_max: None,
                top_k: 1,
            }
            .validate(),
            Err(RequestValidationError::EmptyPath)
        ));
        assert!(matches!(
            Request::PhotoMetadataSearch {
                root_id: 1,
                capture_start_ms: Some(1),
                capture_end_ms: None,
                gps_lat_e7: None,
                gps_lon_e7: None,
                radius_m: None,
                sharpness_min: None,
                sharpness_max: None,
                exposure_min: None,
                exposure_max: None,
                top_k: 0,
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(0))
        ));
        assert!(matches!(
            Request::PhotoMetadataSearch {
                root_id: 1,
                capture_start_ms: None,
                capture_end_ms: None,
                gps_lat_e7: None,
                gps_lon_e7: None,
                radius_m: None,
                sharpness_min: None,
                sharpness_max: None,
                exposure_min: None,
                exposure_max: None,
                top_k: 1,
            }
            .validate(),
            Err(RequestValidationError::PhotoMetadataFilterRequired)
        ));
        assert!(matches!(
            photo_date_request(Some(100), Some(99)).validate(),
            Err(RequestValidationError::InvalidScheduleRange)
        ));
        assert!(matches!(
            photo_gps_request(Some(0), None, Some(1)).validate(),
            Err(RequestValidationError::PhotoMetadataFilterRequired)
        ));
        assert!(matches!(
            photo_gps_request(Some(MAX_PHOTO_RADIUS_M), Some(900_000_001), Some(1)).validate(),
            Err(RequestValidationError::InvalidGpsE7(900_000_001))
        ));
        assert!(matches!(
            photo_gps_request(Some(MAX_PHOTO_RADIUS_M + 1), Some(1), Some(1)).validate(),
            Err(RequestValidationError::InvalidPhotoRadius(_))
        ));
        assert!(photo_date_request(Some(100), Some(200)).validate().is_ok());
        assert!(
            photo_gps_request(Some(MAX_PHOTO_RADIUS_M), Some(1), Some(1))
                .validate()
                .is_ok()
        );
    }

    fn photo_date_request(start_ms: Option<i64>, end_ms: Option<i64>) -> Request {
        Request::PhotoMetadataSearch {
            root_id: 1,
            capture_start_ms: start_ms,
            capture_end_ms: end_ms,
            gps_lat_e7: None,
            gps_lon_e7: None,
            radius_m: None,
            sharpness_min: None,
            sharpness_max: None,
            exposure_min: None,
            exposure_max: None,
            top_k: 1,
        }
    }

    fn photo_gps_request(
        radius_m: Option<u32>,
        lat_e7: Option<i32>,
        lon_e7: Option<i32>,
    ) -> Request {
        Request::PhotoMetadataSearch {
            root_id: 1,
            capture_start_ms: None,
            capture_end_ms: None,
            gps_lat_e7: lat_e7,
            gps_lon_e7: lon_e7,
            radius_m,
            sharpness_min: None,
            sharpness_max: None,
            exposure_min: None,
            exposure_max: None,
            top_k: 1,
        }
    }

    #[test]
    fn photo_quality_band_wire_roundtrip_and_reversed_ranges() {
        // Band-only request is a valid filter family of its own; fields
        // survive the wire byte-exact; u8 0/255 edges stay in range.
        let req = Request::PhotoMetadataSearch {
            root_id: 4,
            capture_start_ms: None,
            capture_end_ms: None,
            gps_lat_e7: None,
            gps_lon_e7: None,
            radius_m: None,
            sharpness_min: Some(1),
            sharpness_max: Some(100),
            exposure_min: Some(0),
            exposure_max: Some(255),
            top_k: 2,
        };
        assert_eq!(message_type_of_request(&req), MSG_PHOTO_METADATA_SEARCH);
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
        assert_eq!(req.validate(), Ok(()));

        let sharp_reversed = Request::PhotoMetadataSearch {
            root_id: 4,
            capture_start_ms: None,
            capture_end_ms: None,
            gps_lat_e7: None,
            gps_lon_e7: None,
            radius_m: None,
            sharpness_min: Some(90),
            sharpness_max: Some(80),
            exposure_min: None,
            exposure_max: None,
            top_k: 2,
        };
        assert_eq!(
            sharp_reversed.validate(),
            Err(RequestValidationError::SharpnessRangeReversed)
        );
        let exposure_reversed = Request::PhotoMetadataSearch {
            root_id: 4,
            capture_start_ms: None,
            capture_end_ms: None,
            gps_lat_e7: None,
            gps_lon_e7: None,
            radius_m: None,
            sharpness_min: None,
            sharpness_max: None,
            exposure_min: Some(200),
            exposure_max: Some(199),
            top_k: 2,
        };
        assert_eq!(
            exposure_reversed.validate(),
            Err(RequestValidationError::ExposureRangeReversed)
        );
        // Equal edges are an inclusive single-point band, not reversed.
        let point_band = Request::PhotoMetadataSearch {
            root_id: 4,
            capture_start_ms: None,
            capture_end_ms: None,
            gps_lat_e7: None,
            gps_lon_e7: None,
            radius_m: None,
            sharpness_min: Some(50),
            sharpness_max: Some(50),
            exposure_min: None,
            exposure_max: None,
            top_k: 2,
        };
        assert_eq!(point_band.validate(), Ok(()));
    }

    /// Batch 4C-v1: the directory-aggregation family shares the Search
    /// validation contract (§6.5 Boundary±1 on both bounds) and must
    /// survive the postcard wire in both directions.
    #[test]
    fn hierarchy_dirs_wire_and_query_topk_boundaries() {
        let req = Request::HierarchyDirs {
            query: "斑马 照片".into(),
            top_k: 10,
        };
        assert_eq!(message_type_of_request(&req), MSG_HIERARCHY_DIRS);
        assert_eq!(expected_response_type(&req), MSG_HIERARCHY_DIR_LIST);
        assert_eq!(req.validate(), Ok(()));

        // Empty query is rejected exactly like Search.
        assert!(matches!(
            Request::HierarchyDirs {
                query: String::new(),
                top_k: 1
            }
            .validate(),
            Err(RequestValidationError::EmptyQuery)
        ));

        // Query length Boundary±1 around MAX_QUERY_LEN.
        let at_limit = "q".repeat(MAX_QUERY_LEN);
        assert_eq!(
            Request::HierarchyDirs {
                query: "q".repeat(MAX_QUERY_LEN - 1),
                top_k: 1
            }
            .validate(),
            Ok(()),
            "one below the query ceiling is legal"
        );
        assert_eq!(
            Request::HierarchyDirs {
                query: at_limit.clone(),
                top_k: 1
            }
            .validate(),
            Ok(()),
            "exactly at the query ceiling is legal"
        );
        assert!(matches!(
            Request::HierarchyDirs {
                query: format!("{at_limit}x"),
                top_k: 1
            }
            .validate(),
            Err(RequestValidationError::QueryTooLong(len)) if len == MAX_QUERY_LEN + 1
        ));

        // Top-K Boundary±1 around the ceiling, plus the zero floor.
        assert!(matches!(
            Request::HierarchyDirs {
                query: "q".into(),
                top_k: 0
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(0))
        ));
        assert_eq!(
            Request::HierarchyDirs {
                query: "q".into(),
                top_k: MAX_TOP_K - 1
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            Request::HierarchyDirs {
                query: "q".into(),
                top_k: MAX_TOP_K
            }
            .validate(),
            Ok(())
        );
        assert!(matches!(
            Request::HierarchyDirs {
                query: "q".into(),
                top_k: MAX_TOP_K + 1
            }
            .validate(),
            Err(RequestValidationError::TopKTooLarge(value)) if value == MAX_TOP_K + 1
        ));

        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);

        let resp = Response::HierarchyDirList {
            generation: 9,
            query: "斑马".into(),
            dirs: vec![
                HierarchyDir {
                    path: "/照片/二〇二四".into(),
                    max_score: 0.875,
                    hits: 3,
                },
                HierarchyDir {
                    path: String::new(),
                    max_score: f64::MAX,
                    hits: u32::MAX,
                },
            ],
        };
        assert_eq!(message_type_of_response(&resp), MSG_HIERARCHY_DIR_LIST);
        let bytes = postcard::to_allocvec(&resp).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);
    }

    /// ADR-IPC-WIRE-003 for the message-level `evidence` sidecar: the
    /// engine keeps `SearchHit` byte-identical (evidence is a `serde(skip)`
    /// in-process field) and ships one aligned `Vec<Option<MatchEvidence>>`
    /// as a TRAILING field of the search reply variants. An OLDER client
    /// decodes the variant prefix (`variant, generation, hits`) and stops
    /// before the trailing bytes (postcard reads exactly its own field
    /// count), so mixed binaries keep working in the supported direction.
    #[test]
    fn search_evidence_sidecar_is_additive_trailing() {
        let resp = Response::SearchFound {
            generation: 9,
            hits: vec![
                SearchHit {
                    object_id: 11,
                    score: 2.5,
                    kind: "file".into(),
                    name: "a.txt".into(),
                    path: "/a.txt".into(),
                    ..SearchHit::default()
                },
                SearchHit {
                    object_id: 22,
                    ..SearchHit::default()
                },
            ],
            evidence: vec![
                Some(MatchEvidence {
                    kind: "body".into(),
                    snippet: "match here".into(),
                    extra_matches: 3,
                    ..Default::default()
                }),
                None,
            ],
        };
        let bytes = postcard::to_allocvec(&resp).unwrap();
        // current shape round-trips
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), resp);
        // OLDER client: variant index, generation, hits — stops before the
        // trailing evidence bytes (ADR-IPC-WIRE-003).
        let (variant, generation, hits) =
            postcard::from_bytes::<(usize, u64, Vec<SearchHit>)>(&bytes).unwrap();
        assert_eq!(variant, search_found_variant_index());
        assert_eq!(generation, 9);
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].object_id, hits[0].name.as_str()), (11, "a.txt"));
        assert_eq!(hits[1].object_id, 22);
    }

    /// doc §40.2/§40.3: the video-scene fields ride the additive trailing
    /// slot of `MatchEvidence`; full round-trip plus the `None`-degrade for
    /// untimed lanes.
    #[test]
    fn match_evidence_video_scene_fields_roundtrip_and_degrade() {
        let with_scenes = MatchEvidence {
            kind: evidence_kind::BODY.into(),
            snippet: "对白".into(),
            extra_matches: 2,
            best_ts_secs: Some(1_114),
            page_no: None,
            slide_no: None,
            section: None,
            scenes: vec![
                SceneView {
                    start_s: 1_114,
                    label: "scene-3".into(),
                    text: "对白样本".into(),
                },
                SceneView {
                    start_s: 3_340,
                    label: "scene-8".into(),
                    text: "第二个场景".into(),
                },
            ],
            highlight_spans: Vec::new(),
        };
        let bytes = postcard::to_allocvec(&with_scenes).unwrap();
        assert_eq!(
            postcard::from_bytes::<MatchEvidence>(&bytes).unwrap(),
            with_scenes
        );
        // The PDF page anchor round-trips like the scene fields and stays
        // additive for old clients (doc §12.2/§18.3).
        let paged = MatchEvidence {
            kind: evidence_kind::BODY.into(),
            snippet: "保险".into(),
            extra_matches: 0,
            page_no: Some(17),
            slide_no: None,
            ..Default::default()
        };
        let bytes = postcard::to_allocvec(&paged).unwrap();
        assert_eq!(
            postcard::from_bytes::<MatchEvidence>(&bytes).unwrap(),
            paged
        );
        let plain = MatchEvidence {
            page_no: None,
            slide_no: None,
            ..Default::default()
        };
        let bytes = postcard::to_allocvec(&plain).unwrap();
        assert_eq!(
            postcard::from_bytes::<MatchEvidence>(&bytes).unwrap(),
            plain
        );
        // Untimed lanes keep the honest `None`/empty shape on the wire.
        let plain = MatchEvidence {
            kind: evidence_kind::NAME.into(),
            ..Default::default()
        };
        let bytes = postcard::to_allocvec(&plain).unwrap();
        let back = postcard::from_bytes::<MatchEvidence>(&bytes).unwrap();
        assert_eq!(back, plain);
        assert!(back.best_ts_secs.is_none());
        assert!(back.scenes.is_empty());
    }

    /// v30: the human-readable section label rides the trailing slot. A v29
    /// client decodes the identical prefix through `slide_no` and never
    /// touches the new byte tail (ADR-IPC-WIRE-003 additive rule).
    #[test]
    fn match_evidence_section_roundtrip_and_legacy_prefix_compat() {
        let labeled = MatchEvidence {
            kind: evidence_kind::SECTION.into(),
            snippet: "初雪".into(),
            extra_matches: 1,
            section: Some("chapter-2:初雪".into()),
            ..Default::default()
        };
        let bytes = postcard::to_allocvec(&labeled).expect("encode section evidence");
        assert_eq!(
            postcard::from_bytes::<MatchEvidence>(&bytes).unwrap(),
            labeled
        );
        // `postcard` is not self-describing, so a v29 reader stops after the
        // `slide_no` slot and never touches the v30 tail.
        type V29Prefix = (
            String,
            String,
            u16,
            Option<u32>,
            Vec<SceneView>,
            Option<u32>,
            Option<u32>,
        );
        let legacy = postcard::from_bytes::<V29Prefix>(&bytes).expect("v29 prefix decodes");
        assert_eq!(legacy.0, evidence_kind::SECTION);
        assert_eq!(legacy.1, "初雪");
        assert_eq!(legacy.2, 1);
        assert_eq!(legacy.3, None);
        assert!(legacy.4.is_empty());
        assert_eq!(legacy.5, None);
        assert_eq!(legacy.6, None);

        // `None` keeps the pre-v30 tail shape: the optional slot encodes as
        // a single zero byte and round-trips unchanged.
        let plain = MatchEvidence {
            kind: evidence_kind::BODY.into(),
            ..Default::default()
        };
        let plain_bytes = postcard::to_allocvec(&plain).unwrap();
        assert_eq!(
            postcard::from_bytes::<MatchEvidence>(&plain_bytes).unwrap(),
            plain
        );
    }

    #[test]
    fn search_filter_source_variants_roundtrip() {
        let filters = vec![
            SearchFilter::HasOcr,
            SearchFilter::HasAsr,
            SearchFilter::HasImageSemantic,
        ];
        let bytes = postcard::to_allocvec(&filters).expect("encode source filters");
        let back =
            postcard::from_bytes::<Vec<SearchFilter>>(&bytes).expect("decode source filters");
        assert_eq!(back, filters);
    }

    /// Index of [`Response::SearchFound`] in the enum, mirroring postcard's
    /// varint variant index so the compat test stays independent of serde.
    fn search_found_variant_index() -> usize {
        let resp = Response::SearchFound {
            generation: 0,
            hits: vec![],
            evidence: vec![],
        };
        postcard::to_allocvec(&resp).unwrap()[0] as usize
    }

    #[test]
    fn object_status_request_validates_and_maps_to_one_reply() {
        let request = Request::ObjectStatus {
            root_id: 3,
            object_id: 9,
        };
        assert_eq!(request.validate(), Ok(()));
        assert_eq!(message_type_of_request(&request), MSG_OBJECT_STATUS);
        assert_eq!(expected_response_type(&request), MSG_OBJECT_STATUS_REPLY);

        // Object ids start at 1; zero would look like a valid "not indexed".
        assert_eq!(
            Request::ObjectStatus {
                root_id: 3,
                object_id: 0,
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        );

        let status = ObjectHeavyStatus {
            root_id: 3,
            object_id: 9,
            indexed: true,
            durable_pending: true,
            pending_photo: false,
            pending_video: true,
            in_flight_photo: false,
            in_flight_video: true,
            done_photo: true,
            done_video: false,
        };
        let response = Response::ObjectStatus {
            status: status.clone(),
        };
        assert_eq!(message_type_of_response(&response), MSG_OBJECT_STATUS_REPLY);
        let bytes = postcard::to_allocvec(&response).expect("encode object status");
        assert_eq!(
            postcard::from_bytes::<Response>(&bytes).expect("decode object status"),
            response
        );
        // Every flag is independent: an all-false snapshot survives the wire
        // as false, never as a defaulted true.
        let empty = ObjectHeavyStatus {
            root_id: 3,
            object_id: 9,
            indexed: false,
            durable_pending: false,
            pending_photo: false,
            pending_video: false,
            in_flight_photo: false,
            in_flight_video: false,
            done_photo: false,
            done_video: false,
        };
        let empty_response = Response::ObjectStatus { status: empty };
        let bytes = postcard::to_allocvec(&empty_response).expect("encode empty status");
        assert_eq!(
            postcard::from_bytes::<Response>(&bytes).expect("decode empty status"),
            empty_response
        );
    }

    #[test]
    fn document_preview_request_identity_and_bounds_validation() {
        let make = |root_id: u64,
                    object_id: u64,
                    path: String,
                    locator: PreviewLocator,
                    max_chars: u32| Request::DocumentPreview {
            root_id,
            object_id,
            path,
            expected_size: None,
            expected_mtime_ms: None,
            segment_id: None,
            locator,
            mode: PreviewMode::TextContext,
            max_chars,
        };

        // root 0 is the documented "resolve from the object" form; an explicit
        // root is equally valid because the reply re-verifies the identity.
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.txt"),
                PreviewLocator::None,
                64
            )
            .validate(),
            Ok(())
        );
        assert_eq!(
            make(
                3,
                1,
                String::from("D:/docs/a.txt"),
                PreviewLocator::None,
                64
            )
            .validate(),
            Ok(())
        );
        // Object ids start at 1 on both request forms.
        assert_eq!(
            make(
                0,
                0,
                String::from("D:/docs/a.txt"),
                PreviewLocator::None,
                64
            )
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        );
        // max_chars is 1..=MAX_PREVIEW_CHARS: Boundary-1 / Boundary / +1.
        assert_eq!(
            make(0, 1, String::from("D:/docs/a.txt"), PreviewLocator::None, 0).validate(),
            Err(RequestValidationError::PreviewCharsOutOfRange(0))
        );
        assert_eq!(
            make(0, 1, String::from("D:/docs/a.txt"), PreviewLocator::None, 1).validate(),
            Ok(())
        );
        let max_chars = u32::try_from(MAX_PREVIEW_CHARS).expect("preview cap fits u32");
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.txt"),
                PreviewLocator::None,
                max_chars
            )
            .validate(),
            Ok(())
        );
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.txt"),
                PreviewLocator::None,
                max_chars + 1
            )
            .validate(),
            Err(RequestValidationError::PreviewCharsOutOfRange(
                max_chars + 1
            ))
        );
        // Page and slide numbers are 1-based; zero is not a position.
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.pdf"),
                PreviewLocator::Page(0),
                64
            )
            .validate(),
            Err(RequestValidationError::InvalidPreviewLocator)
        );
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.pdf"),
                PreviewLocator::Page(1),
                64
            )
            .validate(),
            Ok(())
        );
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.pdf"),
                PreviewLocator::Page(u32::MAX),
                64
            )
            .validate(),
            Ok(())
        );
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.pptx"),
                PreviewLocator::Slide(0),
                64
            )
            .validate(),
            Err(RequestValidationError::InvalidPreviewLocator)
        );
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.pptx"),
                PreviewLocator::Slide(1),
                64
            )
            .validate(),
            Ok(())
        );
        // Section labels are display text: empty and oversize are caller bugs.
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.docx"),
                PreviewLocator::Section(String::new()),
                64
            )
            .validate(),
            Err(RequestValidationError::InvalidPreviewSection)
        );
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.docx"),
                PreviewLocator::Section("x".repeat(MAX_PREVIEW_SECTION_LEN)),
                64
            )
            .validate(),
            Ok(())
        );
        assert_eq!(
            make(
                0,
                1,
                String::from("D:/docs/a.docx"),
                PreviewLocator::Section("x".repeat(MAX_PREVIEW_SECTION_LEN + 1)),
                64
            )
            .validate(),
            Err(RequestValidationError::InvalidPreviewSection)
        );
        // The path travels as display data but stays bounded.
        assert_eq!(
            make(0, 1, String::new(), PreviewLocator::None, 64).validate(),
            Err(RequestValidationError::EmptyPath)
        );
        assert_eq!(
            make(0, 1, "x".repeat(MAX_PATH_LEN), PreviewLocator::None, 64).validate(),
            Ok(())
        );
        assert_eq!(
            make(0, 1, "x".repeat(MAX_PATH_LEN + 1), PreviewLocator::None, 64).validate(),
            Err(RequestValidationError::PathTooLong(MAX_PATH_LEN + 1))
        );
    }

    #[test]
    fn document_preview_request_accepts_render_page_mode() {
        let request = Request::DocumentPreview {
            root_id: 0,
            object_id: 7,
            path: String::from("D:/docs/a.pdf"),
            expected_size: Some(4),
            expected_mtime_ms: Some(-1),
            segment_id: Some(0),
            locator: PreviewLocator::Page(2),
            mode: PreviewMode::RenderPage,
            max_chars: MAX_PREVIEW_CHARS as u32,
        };
        assert_eq!(request.validate(), Ok(()));
    }

    #[test]
    fn document_preview_frames_round_trip_with_their_message_types() {
        let request = Request::DocumentPreview {
            root_id: 0,
            object_id: 42,
            path: String::from("D:/docs/报告.docx"),
            expected_size: Some(1_048_576),
            expected_mtime_ms: Some(1_700_000_000_000),
            segment_id: Some(3),
            locator: PreviewLocator::Section(String::from("第三章")),
            mode: PreviewMode::TextContext,
            max_chars: 512,
        };
        assert_eq!(message_type_of_request(&request), MSG_DOCUMENT_PREVIEW);
        assert_eq!(expected_response_type(&request), MSG_DOCUMENT_PREVIEW_REPLY);
        let bytes = postcard::to_allocvec(&request).expect("encode document preview request");
        assert_eq!(
            postcard::from_bytes::<Request>(&bytes).expect("decode document preview request"),
            request
        );

        let ok = Response::DocumentPreviewContent {
            content: DocumentPreviewContent {
                object_id: 42,
                path: String::from("D:/docs/报告.docx"),
                status: PreviewStatus::Ok,
                source: Some(PreviewSource::Segment),
                segments: vec![
                    DocumentPreviewSegment {
                        locator: PreviewLocator::Section(String::from("第三章")),
                        text: String::from("正文片段"),
                        geometry: Some(PreviewSegmentGeometry {
                            image_width: 1600,
                            image_height: 2200,
                            boxes: vec![
                                PreviewSegmentBox {
                                    x0: 10,
                                    y0: 20,
                                    x1: 300,
                                    y1: 48,
                                },
                                PreviewSegmentBox {
                                    x0: 12,
                                    y0: 56,
                                    x1: 420,
                                    y1: 88,
                                },
                            ],
                        }),
                    },
                    DocumentPreviewSegment {
                        locator: PreviewLocator::None,
                        text: String::from("第二段"),
                        geometry: None,
                    },
                ],
                more_segments: 4,
            },
        };
        assert_eq!(message_type_of_response(&ok), MSG_DOCUMENT_PREVIEW_REPLY);
        let bytes = postcard::to_allocvec(&ok).expect("encode document preview reply");
        assert_eq!(
            postcard::from_bytes::<Response>(&bytes).expect("decode document preview reply"),
            ok
        );

        let body_prefix = Response::DocumentPreviewContent {
            content: DocumentPreviewContent {
                object_id: 42,
                path: String::from("D:/docs/报告.docx"),
                status: PreviewStatus::Ok,
                source: Some(PreviewSource::BodyPrefix),
                segments: vec![DocumentPreviewSegment {
                    locator: PreviewLocator::None,
                    text: String::from("正文开头"),
                    geometry: None,
                }],
                more_segments: 0,
            },
        };
        let bytes = postcard::to_allocvec(&body_prefix).expect("encode body-prefix reply");
        assert_eq!(
            postcard::from_bytes::<Response>(&bytes).expect("decode body-prefix reply"),
            body_prefix
        );

        let not_indexed = Response::DocumentPreviewContent {
            content: DocumentPreviewContent {
                object_id: 42,
                path: String::from("D:/docs/报告.docx"),
                status: PreviewStatus::NotIndexed,
                source: None,
                segments: Vec::new(),
                more_segments: 0,
            },
        };
        let bytes = postcard::to_allocvec(&not_indexed).expect("encode not-indexed reply");
        assert_eq!(
            postcard::from_bytes::<Response>(&bytes).expect("decode not-indexed reply"),
            not_indexed
        );
    }

    #[test]
    fn parse_failure_observation_wire_is_read_only_and_bounded() {
        // Declaration order is the wire discriminant, so pin the appended pair:
        // inserting anything in front of them must fail here, not against a live
        // daemon mid-query.
        let status = Request::ReanalyzeStatusQuery {
            root_id: 7,
            object_id: 1234,
        };
        assert_eq!(message_type_of_request(&status), MSG_REANALYZE_STATUS_QUERY);
        assert_eq!(expected_response_type(&status), MSG_REANALYZE_OBJECT_REPLY);
        assert_eq!(postcard::to_allocvec(&status).unwrap()[0], 71);

        let failures = Request::ParseFailures {
            root_id: 7,
            cursor: Some(1234),
            limit: PARSE_FAIL_PAGE_MAX,
        };
        assert_eq!(message_type_of_request(&failures), MSG_PARSE_FAILURES);
        assert_eq!(expected_response_type(&failures), MSG_PARSE_FAILURE_LIST);
        assert_eq!(postcard::to_allocvec(&failures).unwrap()[0], 72);

        // A zero object is a caller bug; a zero root is legal because it means
        // "resolve the owning root from the object projection".
        assert_eq!(
            Request::ReanalyzeStatusQuery {
                root_id: 7,
                object_id: 0,
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        );
        assert_eq!(
            Request::ReanalyzeStatusQuery {
                root_id: 0,
                object_id: 1,
            }
            .validate(),
            Ok(())
        );

        // limit 0 and 257 sit outside the protocol page width, 1 and 256 inside.
        for limit in [0u32, PARSE_FAIL_PAGE_MAX + 1] {
            assert_eq!(
                Request::ParseFailures {
                    root_id: 7,
                    cursor: None,
                    limit,
                }
                .validate(),
                Err(RequestValidationError::ParseFailLimitOutOfRange(limit))
            );
        }
        for limit in [1u32, PARSE_FAIL_PAGE_MAX] {
            assert_eq!(
                Request::ParseFailures {
                    root_id: 7,
                    cursor: None,
                    limit,
                }
                .validate(),
                Ok(())
            );
        }
        assert_eq!(
            Request::ParseFailures {
                root_id: 0,
                cursor: None,
                limit: 1,
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        );

        let page = Response::ParseFailureList {
            generation: 9,
            rows: vec![ParseFailureRow {
                root_id: 7,
                object_id: 1234,
                parser_ver: 3,
                class: 1,
                attempt_count: 2,
                retry_after_ms: 0,
                stale: true,
                file_present: false,
                path: None,
            }],
            next_cursor: Some(1234),
        };
        let bytes = postcard::to_allocvec(&page).unwrap();
        assert_eq!(postcard::from_bytes::<Response>(&bytes).unwrap(), page);
    }

    // ---- KI-2026-11-24-02: validation-surface closure ----
    // Every arm below is a gate the gateway relies on. An untested arm is an
    // arm a future edit can silently invert, so each one is pinned here with
    // the value below the cap, at the cap, and one past it.

    #[test]
    fn defaults_are_the_empty_shape_a_cold_client_observes() {
        let status = IndexStatus::default();
        assert!(status.roots.is_empty());
        assert_eq!(status.object_docs, 0);
        assert_eq!(status.content_docs, 0);
        assert_eq!(status.pending_changes, 0);
        assert!(!status.paused);
        assert_eq!(status.heavy_pending, 0);
        assert_eq!(status.object_generation, 0);
        assert_eq!(status.content_generation, 0);
        assert!(!status.include_hidden);
        assert!(status.exclude_dirs.is_empty());
        assert_eq!(status.index_mode, IndexMode::Auto);
        assert!(status.on_battery.is_none());
        assert!(status.user_uninterruptible.is_none());
        assert!(!status.l2);
        assert!(!status.l2_clip);
        assert!(!status.video_frames);
        assert_eq!(status.video_asr_seconds, 0);
        assert!(!status.concepts);
        assert!(!status.heavy_pending_saturated);
        assert_eq!(status.heavy_in_flight, 0);
        assert!(!status.heavy_done_saturated);
        assert!(!status.census_settled);
        assert_eq!(status.parse_failures, 0);
        assert!(!status.parse_failures_saturated);
        assert_eq!(status.extract_errors_session, 0);
        assert!(!status.idle_only);
        assert!(!status.idle_wait);
        assert!(status.cpu_busy_percent.is_none());
        assert_eq!(status.idle_probe_interval_secs, 300);
        assert_eq!(status.heavy_dropped_oldest, 0);
        assert_eq!(status.sample_backfill_pending_roots, 0);
        assert_eq!(status.sample_backfill_roots_total, 0);
        assert!(!status.media_tools_known);
        assert!(!status.ffmpeg_available);
        assert!(!status.ffprobe_available);
        assert!(status.ffmpeg_path.is_none());
        assert!(status.ffprobe_path.is_none());

        // The heavy lane is on unless a client opts out, and the serde default
        // a field-omitting consumer gets has to agree with Default::default().
        assert!(status.heavy_enabled);
        assert!(default_heavy_enabled());

        let source = DownloadSource::default();
        assert_eq!(source.kind, "modelscope");
        assert!(source.mirror_template.is_empty());
        assert_eq!(validate_download_source(&source), Ok(()));

        let row = ModelDownloadRow::queued("qwen_vlm", 1000, 250);
        assert_eq!(row.id, "qwen_vlm");
        assert_eq!(row.state, ModelDownloadState::Queued);
        assert_eq!(row.done, 250, "a resume prefix counts as done bytes");
        assert_eq!(row.total, 1000);
        assert_eq!(row.resume_bytes, 250);
        assert!(row.message.is_empty());

        // `Missing` is the fresh-install state: nothing on disk, nothing
        // queued.  A resume prefix is still reported as durable bytes.
        let missing = ModelDownloadRow::missing("bge_model", 900, 512);
        assert_eq!(missing.state, ModelDownloadState::Missing);
        assert_eq!(missing.done, 512);
        assert_eq!(missing.total, 900);
        assert_eq!(missing.resume_bytes, 512);
        assert!(missing.message.is_empty());
    }

    #[test]
    fn wide_filter_exprs_hit_the_node_budget_from_the_frontier_too() {
        // Deep nesting is covered elsewhere; the *wide* shape is the other way
        // a hostile payload reaches MAX_SEARCH_FILTER_EXPR_NODES, and it takes
        // the pending-frontier guard rather than the node counter.
        let leaf = || SearchFilterExpr::Leaf(SearchFilter::Extension("pdf".into()));
        let budget = super::MAX_SEARCH_FILTER_EXPR_NODES;

        let one_past = SearchFilterExpr::All((0..=budget).map(|_| leaf()).collect());
        assert!(one_past.requires_file_metadata());
        assert_eq!(one_past.node_count(), usize::MAX);
        assert_eq!(
            one_past.validate(),
            Err(RequestValidationError::SearchFilterExprTooLarge)
        );

        // Exactly the budget: the frontier guard is >=, so this is already
        // over the walk the backend is willing to build.
        let at_budget = SearchFilterExpr::All((0..budget).map(|_| leaf()).collect());
        assert_eq!(at_budget.node_count(), usize::MAX);
        assert_eq!(
            at_budget.validate(),
            Err(RequestValidationError::SearchFilterExprTooLarge)
        );

        // One below the budget walks clean, so the guard is not off by one.
        let under = SearchFilterExpr::All((0..budget - 1).map(|_| leaf()).collect());
        assert_eq!(under.node_count(), budget);
        assert_eq!(under.validate(), Ok(()));
        assert!(!under.requires_file_metadata());

        // A long Not chain exceeds the budget without ever widening the
        // frontier: that is the node-count guard inside validate.
        let mut chain = leaf();
        for _ in 0..budget {
            chain = SearchFilterExpr::Not(Box::new(chain));
        }
        assert_eq!(
            chain.validate(),
            Err(RequestValidationError::SearchFilterExprTooLarge)
        );
        assert_eq!(
            SearchFilterExpr::Any(vec![]).validate(),
            Err(RequestValidationError::EmptySearchFilterGroup)
        );
    }

    #[test]
    fn note_body_cap_is_enforced_by_create_and_update_alike() {
        let big = "x".repeat(MAX_NOTE_BODY + 1);
        let ok = "x".repeat(MAX_NOTE_BODY);
        assert_eq!(
            Request::PutNote {
                title: "t".into(),
                body: big.clone(),
            }
            .validate(),
            Err(RequestValidationError::NoteTooLarge(MAX_NOTE_BODY + 1))
        );
        assert_eq!(
            Request::PutNote {
                title: "t".into(),
                body: ok,
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            Request::PutNote {
                title: String::new(),
                body: big,
            }
            .validate(),
            Err(RequestValidationError::EmptyTitle)
        );
    }

    #[test]
    fn download_id_lists_are_bounded_shaped_and_deduplicated() {
        let start = |ids: Vec<String>| Request::ModelDownloadStart {
            ids,
            source: DownloadSource::default(),
        };
        assert_eq!(
            start(vec![]).validate(),
            Err(RequestValidationError::EmptyDownloadIds)
        );
        let shaped: Vec<String> = (0..MAX_DOWNLOAD_IDS)
            .map(|index| format!("m{index}"))
            .collect();
        assert_eq!(start(shaped.clone()).validate(), Ok(()));
        assert_eq!(
            Request::ModelDownloadCancel { ids: shaped }.validate(),
            Ok(())
        );
        assert_eq!(Request::ModelDownloadStatus.validate(), Ok(()));

        let one_too_many: Vec<String> = (0..=MAX_DOWNLOAD_IDS)
            .map(|index| format!("m{index}"))
            .collect();
        assert_eq!(
            start(one_too_many).validate(),
            Err(RequestValidationError::TooManyDownloadIds(
                MAX_DOWNLOAD_IDS + 1
            ))
        );

        let id = |s: &str| s.to_owned();
        assert_eq!(
            start(vec![id("")]).validate(),
            Err(RequestValidationError::InvalidDownloadId(String::new()))
        );
        assert_eq!(
            start(vec![id("Bad-Id")]).validate(),
            Err(RequestValidationError::InvalidDownloadId("Bad-Id".into()))
        );
        assert_eq!(
            start(vec![id("bad id")]).validate(),
            Err(RequestValidationError::InvalidDownloadId("bad id".into()))
        );
        let at_len = "a".repeat(MAX_DOWNLOAD_ID_LEN);
        assert_eq!(start(vec![at_len.clone()]).validate(), Ok(()));
        assert_eq!(
            start(vec![format!("{at_len}x")]).validate(),
            Err(RequestValidationError::InvalidDownloadId(format!(
                "{at_len}x"
            )))
        );
        assert_eq!(
            start(vec![id("dup"), id("dup")]).validate(),
            Err(RequestValidationError::DuplicateDownloadId("dup".into()))
        );
    }

    #[test]
    fn download_source_accepts_the_two_known_sites_only() {
        let source = |kind: &str, mirror: &str| Request::ModelDownloadStart {
            ids: vec!["m0".into()],
            source: DownloadSource {
                kind: kind.into(),
                mirror_template: mirror.into(),
            },
        };
        assert_eq!(source("modelscope", "").validate(), Ok(()));
        // A mirror is meaningless for ModelScope, but a hostile one must not
        // reach the downloader either way.
        assert_eq!(
            source("modelscope", "http://evil/{repo}/{revision}/{path}").validate(),
            Ok(())
        );
        assert_eq!(
            source("huggingface", "").validate(),
            Err(RequestValidationError::InvalidMirrorTemplate)
        );
        assert_eq!(
            source("hf", "").validate(),
            Err(RequestValidationError::InvalidDownloadSource("hf".into()))
        );
    }

    #[test]
    fn mirror_templates_are_scheme_and_placeholder_checked() {
        let check = |template: &str| {
            Request::ModelDownloadStart {
                ids: vec!["m0".into()],
                source: DownloadSource {
                    kind: "huggingface".into(),
                    mirror_template: template.into(),
                },
            }
            .validate()
        };
        let invalid = Err(RequestValidationError::InvalidMirrorTemplate);
        assert_eq!(
            check("https://mirror.invalid/{repo}/{revision}/{path}"),
            Ok(())
        );
        // Plain http is allowed on purpose: a LAN mirror is a legitimate use.
        assert_eq!(check("http://192.168.1.9/{path}/{revision}/{repo}"), Ok(()));
        assert_eq!(
            check("ftp://mirror.invalid/{repo}/{revision}/{path}"),
            invalid
        );
        assert_eq!(check(""), invalid);
        // Each placeholder exactly once, and nothing else in braces.
        assert_eq!(check("https://m/{revision}/{path}"), invalid);
        assert_eq!(check("https://m/{repo}/{repo}/{revision}/{path}"), invalid);
        assert_eq!(check("https://m/{repo}/{revision}/{path}/{tag}"), invalid);
        assert_eq!(check("https://m/{repo}/{revision}/{path"), invalid);
        // With all three placeholders present the brace scan is still the last
        // line of defence: a dangling brace has to fail, too.
        assert_eq!(check("https://m/{repo}/{revision}/{path}{x"), invalid);
        // Order and repetition of the known set are free.
        assert_eq!(check("https://m/{path}?r={revision}&x={repo}"), Ok(()));

        let prefix = "https://mirror.invalid/seg/";
        let suffix = "/{repo}/{revision}/{path}";
        let pad = MAX_MIRROR_TEMPLATE_LEN - prefix.len() - suffix.len();
        let at_limit = format!("{prefix}{}{suffix}", "a".repeat(pad));
        assert_eq!(at_limit.len(), MAX_MIRROR_TEMPLATE_LEN);
        assert_eq!(check(&at_limit), Ok(()));
        let one_past = format!("{at_limit}b");
        assert_eq!(one_past.len(), MAX_MIRROR_TEMPLATE_LEN + 1);
        assert_eq!(check(&one_past), invalid);
    }

    #[test]
    fn identity_carrying_requests_reject_zero_and_empty_paths() {
        assert_eq!(
            Request::ReanalyzeObject {
                root_id: 7,
                object_id: 0,
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        );
        assert_eq!(
            Request::ReanalyzeObject {
                root_id: 7,
                object_id: 1,
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            Request::GetFileTags {
                path: String::new()
            }
            .validate(),
            Err(RequestValidationError::EmptyPath)
        );
        assert_eq!(
            Request::GetFileTags {
                path: "D:\\a.txt".into(),
            }
            .validate(),
            Ok(())
        );
        let long_path = "d".repeat(MAX_PATH_LEN + 1);
        assert_eq!(
            Request::GetFileTags {
                path: long_path.clone()
            }
            .validate(),
            Err(RequestValidationError::PathTooLong(MAX_PATH_LEN + 1))
        );
        assert_eq!(
            Request::GetFileTags {
                path: "d".repeat(MAX_PATH_LEN),
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            Request::CreateCollection {
                title: "t".into(),
                description: String::new(),
            }
            .validate(),
            Ok(())
        );
    }

    #[test]
    fn time_neighbors_window_is_bounded_at_both_ends() {
        let request = |root_id: u64, window_ms: i64, top_k: usize| Request::TimeNeighbors {
            root_id,
            object_id: 4,
            window_ms,
            top_k,
        };
        assert_eq!(
            request(0, 1, 10).validate(),
            Err(RequestValidationError::EmptyPath)
        );
        assert_eq!(
            request(1, 0, 10).validate(),
            Err(RequestValidationError::TimeWindowTooLarge(0))
        );
        assert_eq!(
            request(1, -1, 10).validate(),
            Err(RequestValidationError::TimeWindowTooLarge(-1))
        );
        assert_eq!(request(1, 1, 10).validate(), Ok(()));
        assert_eq!(
            request(1, MAX_TIME_NEIGHBOR_WINDOW_MS, 10).validate(),
            Ok(())
        );
        assert_eq!(
            request(1, MAX_TIME_NEIGHBOR_WINDOW_MS + 1, 10).validate(),
            Err(RequestValidationError::TimeWindowTooLarge(
                MAX_TIME_NEIGHBOR_WINDOW_MS + 1
            ))
        );
        assert_eq!(
            request(1, 1, 0).validate(),
            Err(RequestValidationError::TopKTooLarge(0))
        );
        assert_eq!(
            request(1, 1, MAX_TOP_K + 1).validate(),
            Err(RequestValidationError::TopKTooLarge(MAX_TOP_K + 1))
        );
        assert_eq!(request(1, 1, MAX_TOP_K).validate(), Ok(()));
    }

    #[test]
    fn photo_metadata_geo_filters_have_to_be_a_complete_pair() {
        let geo = |lat: Option<i32>, lon: Option<i32>, radius: Option<u32>| {
            Request::PhotoMetadataSearch {
                root_id: 3,
                capture_start_ms: None,
                capture_end_ms: None,
                gps_lat_e7: lat,
                gps_lon_e7: lon,
                radius_m: radius,
                sharpness_min: None,
                sharpness_max: None,
                exposure_min: None,
                exposure_max: None,
                top_k: 10,
            }
        };
        assert_eq!(
            geo(Some(1), None, None).validate(),
            Err(RequestValidationError::PhotoMetadataFilterRequired)
        );
        assert_eq!(
            geo(None, Some(1), None).validate(),
            Err(RequestValidationError::PhotoMetadataFilterRequired)
        );
        assert_eq!(
            geo(None, None, Some(500)).validate(),
            Err(RequestValidationError::PhotoMetadataFilterRequired)
        );
        // A complete pair still has to say how wide the search is: a bare
        // point is not a filter the engine can execute.
        assert_eq!(
            geo(Some(1), Some(1), None).validate(),
            Err(RequestValidationError::PhotoMetadataFilterRequired)
        );
        assert_eq!(geo(Some(1), Some(1), Some(500)).validate(), Ok(()));
    }

    #[test]
    fn every_filtered_search_family_shares_one_gate() {
        let many = || {
            (0..=MAX_SEARCH_FILTERS)
                .map(|_| SearchFilter::Extension("pdf".into()))
                .collect::<Vec<_>>()
        };
        let options = SearchOptions::default();
        let cases: Vec<Request> = vec![
            Request::SearchFiltered {
                query: String::new(),
                top_k: 10,
                filters: vec![],
            },
            Request::SearchFiltered {
                query: "q".repeat(MAX_QUERY_LEN + 1),
                top_k: 10,
                filters: vec![],
            },
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 0,
                filters: vec![],
            },
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 10,
                filters: many(),
            },
            Request::SearchFilteredOptions {
                query: String::new(),
                top_k: 10,
                filters: vec![],
                options,
            },
            Request::SearchFilteredOptions {
                query: "q".repeat(MAX_QUERY_LEN + 1),
                top_k: 10,
                filters: vec![],
                options,
            },
            Request::SearchFilteredOptions {
                query: "q".into(),
                top_k: MAX_TOP_K + 1,
                filters: vec![],
                options,
            },
            Request::SearchFilteredOptions {
                query: "q".into(),
                top_k: 10,
                filters: many(),
                options,
            },
            Request::StreamSearchFilteredOptions {
                query: String::new(),
                top_k: 10,
                filters: vec![],
                options,
            },
            Request::StreamSearchFilteredOptions {
                query: "q".repeat(MAX_QUERY_LEN + 1),
                top_k: 10,
                filters: vec![],
                options,
            },
            Request::StreamSearchFilteredOptions {
                query: "q".into(),
                top_k: 0,
                filters: vec![],
                options,
            },
            Request::StreamSearchFilteredOptions {
                query: "q".into(),
                top_k: 10,
                filters: many(),
                options,
            },
            Request::SearchFilteredExpr {
                query: String::new(),
                top_k: 10,
                filters: vec![],
                filter_expr: None,
                options,
            },
            Request::SearchFilteredExpr {
                query: "q".repeat(MAX_QUERY_LEN + 1),
                top_k: 10,
                filters: vec![],
                filter_expr: None,
                options,
            },
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: MAX_TOP_K + 1,
                filters: vec![],
                filter_expr: None,
                options,
            },
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: 10,
                filters: many(),
                filter_expr: None,
                options,
            },
        ];
        let expected = [
            RequestValidationError::EmptyQuery,
            RequestValidationError::QueryTooLong(MAX_QUERY_LEN + 1),
            RequestValidationError::TopKTooLarge(0),
            RequestValidationError::TooManySearchFilters(MAX_SEARCH_FILTERS + 1),
            RequestValidationError::EmptyQuery,
            RequestValidationError::QueryTooLong(MAX_QUERY_LEN + 1),
            RequestValidationError::TopKTooLarge(MAX_TOP_K + 1),
            RequestValidationError::TooManySearchFilters(MAX_SEARCH_FILTERS + 1),
            RequestValidationError::EmptyQuery,
            RequestValidationError::QueryTooLong(MAX_QUERY_LEN + 1),
            RequestValidationError::TopKTooLarge(0),
            RequestValidationError::TooManySearchFilters(MAX_SEARCH_FILTERS + 1),
            RequestValidationError::EmptyQuery,
            RequestValidationError::QueryTooLong(MAX_QUERY_LEN + 1),
            RequestValidationError::TopKTooLarge(MAX_TOP_K + 1),
            RequestValidationError::TooManySearchFilters(MAX_SEARCH_FILTERS + 1),
        ];
        for (request, error) in cases.iter().zip(expected) {
            assert_eq!(request.validate(), Err(error), "{request:?}");
        }

        // A boolean expression request is only well formed when both halves
        // validate, and a request with no expression is the common case.
        assert_eq!(
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: 10,
                filters: vec![SearchFilter::Extension("pdf".into())],
                filter_expr: None,
                options,
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: 10,
                filters: vec![SearchFilter::RootId(0)],
                filter_expr: None,
                options,
            }
            .validate(),
            Err(RequestValidationError::InvalidId(0))
        );
        assert_eq!(
            Request::SearchFilteredExpr {
                query: "q".into(),
                top_k: 10,
                filters: vec![],
                filter_expr: Some(SearchFilterExpr::Any(vec![])),
                options,
            }
            .validate(),
            Err(RequestValidationError::EmptySearchFilterGroup)
        );
    }

    #[test]
    fn search_page_options_validates_exactly_like_search_page() {
        // ADR-IPC-WIRE-006 split the frame shape, not the gate: a v22 client
        // must not get a wider cursor, filter or query budget than a v21 one.
        let page = |query: &str, top_k: usize, filters: Vec<SearchFilter>, cursor: u64| {
            Request::SearchPageOptions {
                query: query.into(),
                top_k,
                filters,
                cursor,
                options: SearchOptions::default(),
            }
        };
        assert_eq!(
            page("", 10, vec![], 0).validate(),
            Err(RequestValidationError::EmptyQuery)
        );
        assert_eq!(
            page(&"q".repeat(MAX_QUERY_LEN + 1), 10, vec![], 0).validate(),
            Err(RequestValidationError::QueryTooLong(MAX_QUERY_LEN + 1))
        );
        assert_eq!(
            page("q", 10, vec![], MAX_SEARCH_PAGE_CURSOR).validate(),
            Ok(())
        );
        assert_eq!(
            page("q", 10, vec![SearchFilter::Extension("pdf".into())], 0).validate(),
            Ok(())
        );
        let many: Vec<SearchFilter> = (0..=MAX_SEARCH_FILTERS)
            .map(|_| SearchFilter::Extension("pdf".into()))
            .collect();
        assert_eq!(
            page("q", 10, many, 0).validate(),
            Err(RequestValidationError::TooManySearchFilters(
                MAX_SEARCH_FILTERS + 1
            ))
        );
    }

    #[test]
    fn filter_kind_cap_is_applied_before_the_allow_list() {
        // The allow-list is finite, so a length cap checked behind it could
        // never fire. It has to reject the raw token first, which also keeps
        // the lowercase allocation bounded.
        assert_eq!(
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 10,
                filters: vec![SearchFilter::Kind("x".repeat(MAX_FILTER_KIND_LEN + 1))],
            }
            .validate(),
            Err(RequestValidationError::FilterKindTooLong(
                MAX_FILTER_KIND_LEN + 1
            ))
        );
        assert_eq!(
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 10,
                filters: vec![SearchFilter::Kind("x".repeat(MAX_FILTER_KIND_LEN))],
            }
            .validate(),
            Err(RequestValidationError::UnknownFilterKind(
                "x".repeat(MAX_FILTER_KIND_LEN)
            ))
        );
        assert_eq!(
            Request::SearchFiltered {
                query: "q".into(),
                top_k: 10,
                filters: vec![
                    SearchFilter::Kind("Collection".into()),
                    SearchFilter::RootId(9)
                ],
            }
            .validate(),
            Ok(()),
            "a real kind is accepted case-insensitively and a non-zero \
             root filter is not an identity error"
        );
    }

    #[test]
    fn the_newer_wire_variants_map_to_their_frozen_message_types() {
        assert_eq!(
            message_type_of_request(&Request::SearchPageOptions {
                query: "q".into(),
                top_k: 10,
                filters: vec![],
                cursor: 0,
                options: SearchOptions::default(),
            }),
            MSG_SEARCH_PAGE_OPTIONS
        );
        for (request, expected) in [
            (
                Request::AddFileToCollection {
                    collection_id: 1,
                    path: "D:\\a.txt".into(),
                },
                MSG_ACK,
            ),
            (
                Request::RemoveFileFromCollection {
                    collection_id: 1,
                    path: "D:\\a.txt".into(),
                },
                MSG_ACK,
            ),
            (Request::ListSmartCollections, MSG_SMART_COLLECTION_LIST),
            (Request::DeleteSmartCollection { id: 1 }, MSG_ACK),
            (
                Request::TimeNeighbors {
                    root_id: 1,
                    object_id: 2,
                    window_ms: 1000,
                    top_k: 10,
                },
                MSG_SIMILAR_LIST,
            ),
            (
                Request::ReanalyzeObject {
                    root_id: 1,
                    object_id: 2,
                },
                MSG_REANALYZE_OBJECT_REPLY,
            ),
            (
                Request::ModelDownloadStart {
                    ids: vec!["m0".into()],
                    source: DownloadSource::default(),
                },
                MSG_ACK,
            ),
            (
                Request::ModelDownloadCancel {
                    ids: vec!["m0".into()],
                },
                MSG_ACK,
            ),
            (
                Request::ModelDownloadStatus,
                MSG_MODEL_DOWNLOAD_STATUS_REPLY,
            ),
        ] {
            assert_eq!(expected_response_type(&request), expected, "{request:?}");
        }

        let status = ReanalyzeJobStatus {
            root_id: 1,
            object_id: 2,
            queued: true,
            state: ReanalyzeJobState::Pending,
            error_code: 0,
            root_pending: 1,
            root_done: 0,
            root_failed: 0,
        };
        assert_eq!(
            message_type_of_response(&Response::ReanalyzeStatus { status }),
            MSG_REANALYZE_OBJECT_REPLY
        );
        assert_eq!(
            message_type_of_response(&Response::ParseFailureList {
                generation: 1,
                rows: vec![],
                next_cursor: None,
            }),
            MSG_PARSE_FAILURE_LIST
        );
        assert_eq!(
            message_type_of_response(&Response::ModelDownloadStatus { rows: vec![] }),
            MSG_MODEL_DOWNLOAD_STATUS_REPLY
        );
    }
}
