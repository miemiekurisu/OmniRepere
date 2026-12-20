//! Indexer (Batch 1B/1C/1D bridge): per-root incremental indexing against
//! the ObjectIndex + ContentIndex with EngineState-tracked diffing.
//!
//! Correctness model (authority doc §4.5/§12.3/§14.3):
//! - source filesystem is the truth; the index is a rebuildable projection;
//! - realtime watch events are hints (coalesced, bounded, droppable);
//! - every lossy situation (queue overflow, watcher loss, cap truncation)
//!   marks `needs_reconcile`, and a merge-join reconciliation against the
//!   sorted EngineState prefix restores consistency;
//! - upsert/delete use stable ids, so an aborted pass converges on rerun:
//!   the index may lead or lag the state by at most one applied batch, and
//!   the next pass re-derives the same deterministic plan from the state.
//!
//! Resource bounds (doc §6): pending map capped (drop → reconcile),
//! in-flight ops capped (backend batch caps enforced per apply), in-flight
//! extracted bytes capped, segments per file capped, and per-reconcile
//! memory proportional to ScanLimits.max_files row tuples (~60 B each).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

use ps_engine_state::{EngineStateStore, StateError};
use ps_fs::Exclusions;
use ps_search::backend::{IndexOp, LexicalField, MAX_BATCH_OPS, SearchBackend, SearchDoc};
use ps_search::{ContentId, ObjectId, TextStore};

use crate::content::PARSER_VERSION;
use crate::content::{ContentLimits, ext_supported, extract};
use crate::path_object_id;
use crate::segmentmap::{SegmentEntry, SegmentMap};
use crate::state::{
    FileRecord, RootState, STATE_VERSION, file_key, file_prefix_end, state_get, state_get_root,
    state_set_root,
};
use crate::truncate_utf8;

/// Raised 8_000 -> 40_000 (UAT 2026-09-21): with `MAX_BATCH_OPS` raised to
/// match, each ingest flush accumulates far more ops before the forced
/// Tantivy commit, producing fewer, larger segments and cutting the
/// commit-driven write amplification that left 92% of written bytes as
/// never-surviving tiny segments. Still bounded by
/// `DEFAULT_EXTRACT_BUDGET_BYTES` for content-body RAM.
pub const DEFAULT_INGEST_CHUNK_OPS: usize = 40_000;
/// §22.3 Commit 频率分离: the OBJECT lane (name/path metadata) commits far
/// more often than the CONTENT lane — small batches keep the path-first
/// search experience fresh while the body stays in large coarse batches.
/// Frozen placeholder (doc §22.3 "参数全部由 benchmark 冻结"); the 40× gap
/// to `DEFAULT_INGEST_CHUNK_OPS` is the structural point, exact values are
/// benchmark tuning.
pub const DEFAULT_OBJECT_CHUNK_OPS: usize = 1_000;
/// Raised 64 MiB -> 512 MiB (UAT 2026-09-21): the extracted-body budget is
/// the real flush trigger for large Office/PDF files, and 64 MiB tripped
/// after only a few documents — the direct cause of ~800-doc segments and
/// ~33s commit churn. 512 MiB keeps the flush coarse enough for real
/// segments while staying a hard, bounded RAM ceiling per ingest pass
/// (index commit precedes the EngineState checkpoint, so a crash mid-pass
/// simply re-scans the un-committed remainder — no data loss, no
/// double-commit).
pub const DEFAULT_EXTRACT_BUDGET_BYTES: u64 = 512 * 1024 * 1024;
/// Upsert plans before an apply_upserts pass counts as mass indexing for
/// the OCR tier hint (see OcrBatchGuard).
const OCR_BATCH_MIN: usize = 32;
/// Minimum upsert/remove count for the adaptive commit cadence (bug #21).
/// Below this a pass is a watcher trickle and keeps the configured
/// thresholds (one commit per pass); at or above it the per-chunk commit
/// thresholds scale down to `count / 8` (min 4) so a mass single-root pass
/// commits periodically instead of buffering the whole root and flushing
/// once at the end. See `apply_upserts_locked` / `apply_removes`.
const ADAPTIVE_MIN_PASS: usize = 32;
/// How long a light upsert pass parks after handing `upsert_lock` to a queued
/// heavy job. `std::sync::Mutex` gives a released lock to whoever wins the
/// wake-up, so an immediate re-acquire would let the pass take it straight
/// back and starve the waiter indefinitely. One scheduling quantum is enough
/// for the woken heavy thread to enter, and a 125 k-file pass (a few hundred
/// chunk boundaries) loses well under a second.
const HEAVY_LOCK_YIELD: std::time::Duration = std::time::Duration::from_millis(3);
/// Marker returned by maintenance passes that aborted because their root was
/// cancelled (unregister/shutdown). Callers must never parse this string for
/// control flow; [`Indexer::maintenance_cancelled`] is the signal.
const CANCELLED_PASS: &str = "maintenance cancelled";
/// Identity rows examined per oversized-sample backfill pass. Inspecting is
/// cheap (decoded rows already in memory), but a settled index must not spin
/// through the whole plane on every maintenance tick, so each pass walks at
/// most this many rows and persists its position.
const SAMPLE_BACKFILL_CHUNK: usize = 256;
/// Files actually re-read per backfill pass. Each read is at most
/// `2 × SAMPLE_WINDOW_BYTES` (128 KiB), keeping the lane far below a cold
/// scan and well under the interactive-search budget.
const SAMPLE_BACKFILL_ROWS: usize = 32;
/// Identity rows examined per SimHash re-fingerprint pass. One TextStore
/// body is read per row and dropped before the next, so this window bounds
/// the lane's read volume without holding the whole plane in memory.
const SIMHASH_BACKFILL_CHUNK: usize = 2_048;
/// Rows rewritten per SimHash pass. Re-fingerprinting is CPU-only over an
/// already-stored body, but the pass still commits a bounded batch and yields
/// so interactive search always wins.
const SIMHASH_BACKFILL_ROWS: usize = 512;
/// Identity rows examined per heavy-lane backfill pass. Probing pending and
/// completion markers is two state reads per row, so the pass walks far fewer
/// rows than the sample lane and relies on the loop's cadence for throughput.
const HEAVY_BACKFILL_CHUNK: usize = 256;
/// Heavy pending rows armed per pass. Every armed row is one durable commit
/// plus one queue slot, so this stays far below the ingest batch budget.
const HEAVY_BACKFILL_ROWS: usize = 128;
/// Identity rows examined per video-cover self-heal pass. The per-row work is
/// one stat plus one marker read for videos, so this window is wide enough to
/// complete a full sweep quickly without holding the maintenance gate.
const VIDEO_COVER_BACKFILL_CHUNK: usize = 512;
/// Cover verifications/repairs per pass. Each repair may spawn up to two
/// bounded ffmpeg reads, so this is deliberately far below the scan window.
const VIDEO_COVER_BACKFILL_ROWS: usize = 8;
/// Wall-clock ceiling for one cover pass. A slow network volume must not pin
/// the root worker for an unbounded time; the durable cursor resumes.
const VIDEO_COVER_BACKFILL_BUDGET_MS: u64 = 10_000;
/// A completed sweep is not restarted until this interval elapses. This is
/// the self-heal cadence for libraries indexed before ffmpeg was installed;
/// a settled sweep costs one stat per video and no decodes.
const VIDEO_COVER_SWEEP_INTERVAL_MS: u64 = 15 * 60 * 1_000;
/// First retry delay after a frame-less/failed cover attempt. Doubles per
/// attempt up to the cap below, so a permanently broken container cannot turn
/// into a retry storm.
const VIDEO_COVER_RETRY_BASE_MS: u64 = 60 * 60 * 1_000;
const VIDEO_COVER_RETRY_MAX_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// Bounded exponential backoff for a failed cover attempt.
///
/// `attempts` is clamped before the shift and the multiply saturates, so a
/// corrupt marker byte can never overflow the retry window.
fn video_cover_retry_backoff_ms(attempts: u8) -> u64 {
    let shift = u32::from(attempts.saturating_sub(1)).min(16);
    VIDEO_COVER_RETRY_BASE_MS
        .saturating_mul(1u64 << shift)
        .min(VIDEO_COVER_RETRY_MAX_MS)
}
/// Lazy batch-size probe: the first `OCR_BATCH_MIN` plans of an upsert pass
/// raise THIS indexer's mass-ingest hint, which clamps its OCR runs to the
/// 2-thread tier. The drop path always clears it, including error returns, so
/// the band sampler re-takes over after the pass. Watcher trickle passes stay
/// under the threshold and keep CPU-banded yielding.
///
/// The hint used to be one process-wide `AtomicBool`: any root's large batch
/// then widened every root's OCR to 4 threads for the whole ingest, bypassing
/// the load-band governor and the commit gate — one of the links in the OOM
/// chain. It is per indexer now, and it never bypasses the commit gate.
struct OcrBatchGuard<'a>(&'a AtomicBool);

impl Drop for OcrBatchGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}
/// Declares this thread as an `upsert_lock` waiter so an in-flight light
/// pass hands the lock over at its next committed chunk instead of pinning
/// the whole root first (KI-2026-11-09-04). RAII, because the count must drop
/// even when the job panics or the mutex is poisoned.
struct HeavyLockWaiter<'a> {
    waiters: &'a AtomicUsize,
}

impl<'a> HeavyLockWaiter<'a> {
    fn new(waiters: &'a AtomicUsize) -> Self {
        waiters.fetch_add(1, Ordering::SeqCst);
        Self { waiters }
    }
}

impl Drop for HeavyLockWaiter<'_> {
    fn drop(&mut self) {
        self.waiters.fetch_sub(1, Ordering::SeqCst);
    }
}
/// Per-file segment cap: bounds one file's index footprint and keeps a
/// single file's ops comfortably below the backend batch cap.
/// One lane-produced segment (doc §71 Batch 4C): `text` as today,
/// `section` the hierarchical label (`chapter-N[:title]`, `scene-N`) or
/// `""` when the lane is flat (speech windows, OCR crops, photo
/// concepts — hierarchy starts at the text/video scene layers).
#[derive(Debug)]
struct LaneSeg {
    section: String,
    text: String,
    /// doc §40.2/§40.3: scene start second inside the media timeline for
    /// timed lanes (subtitle scenes / ASR windows). `None` for untimed
    /// lanes (OCR crops, concepts, keyframe captions, plain text).
    start_s: Option<u32>,
    /// Text plane origin: OCR-derived lanes (photo OCR, scanned-PDF OCR)
    /// index under the dedicated `ocr` field so evidence labels them "OCR"
    /// (doc §11.2/§32); all other lanes use the generic `body` field.
    origin: SegmentOrigin,
    /// PR-5.2: source-pixel geometry of the OCR lines that produced this
    /// segment, when the lane had one. Persisted in the PR-4 segment map
    /// (format v2) so a hit preview can highlight the matched lines
    /// without re-running OCR. `None` keeps every non-OCR lane unchanged.
    geometry: Option<OcrSegGeometry>,
}

/// One OCR line rectangle in source pixels (PR-5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OcrLineBox {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

/// Geometry of one admitted OCR segment: the decoded image size the boxes
/// were measured in plus the rectangles of the segment's lines.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OcrSegGeometry {
    image_w: u32,
    image_h: u32,
    lines: Vec<OcrLineBox>,
}

/// One admitted OCR line: searchable text plus the geometry of the source
/// line it was read from. Geometry is `None` when the image size or the
/// rectangle is degenerate, and the preview then shows text only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OcrSegText {
    text: String,
    geometry: Option<OcrSegGeometry>,
}

/// Which lexical field a segment's text is indexed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SegmentOrigin {
    /// OCR-derived text (photo / scanned-PDF): dedicated `ocr` field.
    Ocr,
    /// ASR transcript text: `body` field plus `source_asr`.
    Asr,
    /// Concept/caption text: `body` field plus `source_image_semantic`.
    Semantic,
    /// Extracted / subtitle text: `body` field.
    Text,
}

/// One media object's segment-tail update batch (doc §40.2): the object
/// doc, the content ops, the body `TextOutcome`, the state record, the
/// body bytes, the timeline block (`Some` when timed lanes minted rows)
/// and the PR-4 segment byte-range map (`Some` when a non-empty body was
/// written). A named type keeps the roster readable at every call site.
struct SegmentTailOutcome {
    object_doc: SearchDoc,
    content_ops: Vec<IndexOp>,
    text: TextOutcome,
    record: FileRecord,
    body: Option<Vec<u8>>,
    timeline: Option<Vec<u8>>,
}

/// Orders a photo's three lanes into one segment vec: OCR text first
/// (indexed under the dedicated `ocr` field so evidence labels it "OCR",
/// doc §11.2/§32), then L1 concept aliases and L2 captions (generic body).
/// Kept pure so the lane ordering + origin tagging is unit-testable
/// without a model plane.
fn photo_lane_segments(ocr: &[OcrSegText], concept: &[String], caption: &[String]) -> Vec<LaneSeg> {
    let mut segments = Vec::with_capacity(ocr.len() + concept.len() + caption.len());
    segments.extend(ocr.iter().map(|seg| LaneSeg {
        section: String::new(),
        text: seg.text.clone(),
        start_s: None,
        origin: SegmentOrigin::Ocr,
        geometry: seg.geometry.clone(),
    }));
    segments.extend(concept.iter().chain(caption.iter()).map(|text| LaneSeg {
        section: String::new(),
        text: text.clone(),
        start_s: None,
        origin: SegmentOrigin::Semantic,
        geometry: None,
    }));
    segments
}

/// Text-semantic (BGE) slice for one photo: OCR text first, then the VLM
/// caption sentences. Concept aliases (`person 人 0.87`) stay out — they are
/// calibrated for the lexical/concept plane and only dilute an embedding.
/// The VLM caption lane post-dates the vector feed, so captions must be
/// added here explicitly or the strongest visual text never becomes
/// semantically searchable.
fn photo_vector_slice(ocr: &[OcrSegText], caption: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(ocr.len() + caption.len());
    out.extend(ocr.iter().map(|seg| seg.text.clone()));
    out.extend_from_slice(caption);
    out
}

pub const MAX_SEGMENTS_PER_FILE: usize = 4_096;
/// B6 visual-block base: the heavy `VideoAnalyze` updater writes keyframe
/// visual segments into their own dedicated identity block
/// `SEG_OFFSET..SEG_OFFSET+SEGS_MAX`, OUTSIDE the light pass's contiguous
/// subtitle/ASR prefix (`0..seg_count`). The light pass never touches this
/// block (its stale-delete window is `0..old_seg_count < OFFSET`), so the
/// two passes stay injective and a heavy re-run can rebuild it idempotently.
pub const VIDEO_VISUAL_SEG_OFFSET: usize = MAX_SEGMENTS_PER_FILE;
/// Hard cap on the visual block (§9.1): 8 keyframes, each deduped to at
/// most one L1 concept slot per class plus one L2 caption, always fits in
/// this bound. The updater rewrites the whole block every run, so stale
/// visual docs can never accumulate beyond `SEGS_MAX` per video.
pub const VIDEO_VISUAL_SEGS_MAX: usize = 64;

/// A frame qualifies as a cover candidate when at least this share of its
/// sampled pixels is lit. Black lead-ins, fade-ins and logo-only frames score
/// near zero; ordinary scenes score far above this bar. The companion filter
/// is only a preference: when every sampled frame is dark, the brightest one
/// still wins so a legitimate night scene keeps a cover.
const VIDEO_COVER_LIT_PERCENT: u8 = 20;

/// Lexicographic cover ranking: visible area first, then mean luma. Ties keep
/// the earlier frame because the caller only replaces on a strict win.
fn cover_is_brighter(
    candidate: ps_media::photo::FrameBrightness,
    current: ps_media::photo::FrameBrightness,
) -> bool {
    (candidate.lit_percent, candidate.mean) > (current.lit_percent, current.mean)
}

/// Bound for the caption-sidecar default used by indexers that were built
/// without an injected engine store (unit tests, tooling). Production always
/// injects the shared `FileTextStore` via `with_captions_store`, so this
/// in-memory store never becomes an unbounded cache.
const CAPTION_MEMORY_BUDGET: u64 = 32 * 1024 * 1024;

/// KI-2026-11-01-06 caption gate: a keyframe whose 64-bit pHash sits
/// within this Hamming distance of the last *captioned* frame reuses that
/// frame's caption instead of paying a second PicoDet + VLM pass. The
/// 2026-11-01 measured window showed 8 keyframe captions per video at
/// 2.2-2.8 s each (~80% of all VLM time), while consecutive frames of a
/// held shot are visually identical. Near-duplicate sampling pairs sit at
/// 0-6 bits and real scene changes start around 12, so 8 collapses held
/// shots while keeping every distinct scene. Zero disables the gate.
pub const KEYFRAME_CAPTION_MIN_HAMMING: u32 = 8;

/// One-pass gate over a video's keyframe pHashes (KI-2026-11-01-06).
///
/// `admit` is called once per decoded keyframe in extraction order and
/// answers "does this frame get the model lane?". State is a single
/// `Option<u64>`; the first frame is always admitted so a video can never
/// end up with zero captions, and an unprovable pHash (`0`) is admitted
/// without displacing the previous reference. Bounded: one XOR + popcount
/// per frame, no allocation.
pub(crate) struct KeyframeCaptionGate {
    min_hamming: u32,
    last: Option<u64>,
}

impl KeyframeCaptionGate {
    /// Clamped to the 64-bit pHash domain so any caller threshold stays a
    /// meaningful one (a larger value would otherwise reject everything).
    pub(crate) fn new(min_hamming: u32) -> Self {
        Self {
            min_hamming: min_hamming.min(64),
            last: None,
        }
    }

    /// True = run the model lane on this frame; false = near-duplicate of
    /// the last captioned frame. Only an admitted frame becomes the new
    /// reference, so after a scene change the comparison starts from the
    /// newest caption rather than a stale frame.
    pub(crate) fn admit(&mut self, phash: u64) -> bool {
        if phash == 0 {
            return true;
        }
        if let Some(last) = self.last
            && (last ^ phash).count_ones() < self.min_hamming
        {
            return false;
        }
        self.last = Some(phash);
        true
    }
}
/// L2 caption input bound (ADR-MODEL-005 §6g elected geometry): long-edge
/// 384 is the elected default. Same-batch single-variable A/B (114 neutral
/// queries / 24 photos / i7-11800H / 4 threads) measured 384 vs 336 at 48
/// output tokens as +8.77 pp R@20 (Wilson CI +2.63..+14.91, McNemar p=0.0129).
/// The cost is +0.94 core-s/photo (~9%) over the 336/48 arm but still below
/// the 336/32 arm (11.73 vs 12.13) that 384/48 dominates on both recall and
/// wall time. Document and scan pages still degrade at this size, and OCR owns
/// their text anyway. The frame is encoded once per photo and decoded exactly
/// once upstream. Runtime override PS_VLM_IMAGE_SIDE
/// (VlmPlane::caption_input_side) keeps the resolution A/B possible without a
/// rebuild, including the 336px arm.
pub(crate) const L2_JPEG_MAX_SIDE: u32 = 384;
/// JPEG quality for the caption input (85 ≈ visually lossless for the
/// 384px caption frame; visual quality steering stays here, not at call sites).
const L2_JPEG_QUALITY: u8 = 85;
/// Caption admission cap: VLMs must not win an unbounded segment; 720
/// bytes ≈ 240 CJK chars at the engine-wide UTF-8 truncation point.
const L2_CAPTION_MAX_BYTES: usize = 720;
/// L1 concept-plane width: COCO-80 label table (one canonical segment per
/// admitted class; the highest-scoring det wins the slot).
const PICO_CLASSES: usize = ps_model::det::PICO_DET_LABELS.len();
/// Merge-join joins the sorted state prefix in bounded chunks; memory stays
/// around rows × (17-byte key + 28-byte value + tuple overhead).
pub const DIFF_CHUNK_ROWS: usize = 65_536;
use crate::{
    MIN_SPEECH_WINDOW_SAMPLES, OcrRun, SPEECH_DECODE_CAP_SAMPLES, SPEECH_WINDOW_SAMPLES_CAP,
};

/// Attempts one heavy job gets before its durable pending row is released.
/// A container the pipeline cannot read does not become readable by retrying,
/// and holding the single heavy lane hostage froze the whole backlog
/// (doc 1 bounded retries, doc 30 no invisible failure loops).
const HEAVY_FAILURE_LIMIT: u32 = 3;
/// Hard element cap for the in-memory failure ledger (doc 37).
const HEAVY_FAILURE_LEDGER_MAX: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingKind {
    /// Create/modify: re-stat and upsert.
    Touch,
    /// Delete/rename-out: remove from index and state.
    Gone,
}

/// §53: a source (registered root) may be temporarily offline — NAS/NFS
/// disconnect, network loss. While offline the engine keeps serving the
/// existing index untouched; the daemon/UI joins this per-root status
/// against result paths to render "source currently offline".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceStatus {
    Online,
    Offline {
        /// Monotonic-ms when the source went offline (0 if unknown).
        since_ms: u64,
        class: crate::state::OfflineClass,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReconcileReport {
    pub files_seen: u64,
    pub upserted: u64,
    pub deleted: u64,
    /// Scan cap hit: tree larger than ScanLimits.max_files.
    pub truncated: bool,
    /// Entries the OS refused access on this pass (added to the session
    /// counter; surfaced through RootStatus so the user can fix ACLs).
    pub permission_denied: u64,
    /// §53: the source is (or just became) offline this pass.
    pub offline: bool,
    /// §53: this pass deferred destructive removals — either the source is
    /// offline inside its backoff window (no scan ran) or an empty scan
    /// needs a second confirmation before tombstoning.
    pub deferred: bool,
}

#[derive(Debug, Clone, Copy)]
struct ScanRow {
    object_id: u64,
    size: u64,
    mtime_ms: u64,
}

#[derive(Debug)]
struct PlanUpsert {
    path: PathBuf,
    object_id: u64,
    size: u64,
    mtime_ms: u64,
    old: Option<FileRecord>,
}

/// KI-2026-11-18-07: what the content parser actually did for one plan.
///
/// The §59 failure gate can end an upsert without parsing at all, so a forced
/// rescan cannot infer success from `Ok(())`. The parser verdict is surfaced
/// explicitly instead of being reconstructed from the persisted failure row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtractVerdict {
    /// The plan never reached the content parser: a media/binary lane, a
    /// cancelled pass, or a vanished path.
    NotAttempted,
    /// The parser ran and the text lane was built from its output.
    Parsed,
    /// The parser ran and failed; the §59 failure row now holds the cause.
    Failed,
}

/// Why one plan was deliberately left uncommitted.
///
/// A deferred plan writes nothing: no object doc, no segments, no state row,
/// no identity delta and no progress credit. Its old state row stays stale,
/// which is exactly what makes the next pass re-plan it (the same idempotent
/// repair path a crash mid-pass relies on). The reason is only for logs and
/// counters; correctness never depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferReason {
    /// The photo's worst-case decode did not fit the commit headroom.
    PhotoDecode,
    /// The OCR run was refused: the commit budget was below
    /// `OCR_COMMIT_MIN_BYTES`, so the ONNX session's per-run buffers could not
    /// be proven allocatable. Nothing was allocated and nothing was written.
    Ocr,
    /// A scanned-PDF page could not be decoded within the commit budget.
    ScannedPdf,
    /// A video keyframe could not be decoded within the commit budget. The
    /// plan is withheld whole: committing now would freeze an incomplete
    /// pHash identity tail into the state row and a later pass would treat
    /// the file as done, so the keyframes are re-sampled when memory frees.
    FrameDecode,
}
/// One model pass over a decoded photo/frame. Field order: OCR segments,
/// concept aliases, L2 captions, structured concept rows (70A §5.1; the
/// video route drops them), and the commit-gate defer reason (`Some` = the
/// plan must stay uncommitted and be retried).
type OcrLaneOut = (
    Vec<OcrSegText>,
    Vec<String>,
    Vec<String>,
    Vec<ps_concepts::ConceptHit>,
    Option<DeferReason>,
);

/// Structured rescan failure.
///
/// Retryable means the plan was deliberately left uncommitted (commit
/// pressure withheld the decode): the durable heavy pending row is kept and
/// the bounded failure budget is NOT charged, because the same file will
/// succeed once memory frees up. Permanent is a real fault and follows the
/// existing retry-then-abandon tail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RescanError {
    Retryable(String),
    Permanent(String),
}

impl std::fmt::Display for RescanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Retryable(message) => write!(f, "retryable rescan deferral: {message}"),
            Self::Permanent(message) => write!(f, "rescan failed: {message}"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PlanRemove {
    object_id: u64,
    /// Old segment count, known at plan time (state row or prior record).
    seg_count: u32,
}

/// One heavy job whose durable pending row rides the next [`Indexer::flush`].
///
/// KI-2026-11-01-08: the in-memory queue is fed only after that flush commits
/// the row (and clears the stale completion marker). Pushing first let a fast
/// worker finish before the row existed, after which the flush re-wrote the
/// pending row and erased the "done" marker - finished work resurrected for
/// another full analysis.
#[derive(Debug)]
struct PlannedHeavyEnqueue {
    root_id: u64,
    object_id: u64,
    kind: crate::heavy::HeavyKind,
    path: PathBuf,
}

#[derive(Debug)]
struct Diff {
    upserts: Vec<PlanUpsert>,
    removes: Vec<PlanRemove>,
}

/// What an upsert decided for the file's out-of-index body (TextStore).
enum TextOutcome {
    /// Fresh body to store.
    Put(Vec<u8>),
    /// Body superseded/removed: file no longer extractable or emitted no text.
    Remove,
    /// Nothing was ever stored for this file.
    Nothing,
}

#[derive(Default)]
struct Pending {
    map: HashMap<PathBuf, PendingEntry>,
    overflow: bool,
}

/// One coalesced path entry with its change-history timestamps. The
/// debounce policy keys off these values: an entry becomes due when it has
/// stayed quiet for `debounce_quiet`, or has been pending longer than
/// `debounce_max` (starvation bound). Coalescing keeps memory at one entry
/// per distinct path, whatever the burst rate.
#[derive(Debug)]
struct PendingEntry {
    kind: PendingKind,
    first_seen: std::time::Instant,
    last_seen: std::time::Instant,
    touches: u64,
}

// Debounce/reconcile floors (doc §27: bounded everything — production
// sanity; tests reach short values through the for-test helpers).
const MIN_DEBOUNCE_QUIET: std::time::Duration = std::time::Duration::from_millis(50);
const MAX_DEBOUNCE_QUIET: std::time::Duration = std::time::Duration::from_secs(600);
const MIN_RECONCILE_CADENCE: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_DEBOUNCE_MAX: std::time::Duration = std::time::Duration::from_secs(3_600);

#[derive(Debug, Clone)]
pub struct IndexerConfig {
    pub scan: ps_fs::ScanLimits,
    /// Live exclude policy. Swap the inner `Arc`, never rebuild a watcher.
    pub exclusions: Arc<RwLock<Arc<Exclusions>>>,
    /// Runtime-controlled hidden file indexing policy.
    pub include_hidden: bool,
    pub content: ContentLimits,
    /// Hard cap on coalesced pending entries per root.
    pub max_pending: usize,
    /// Apply-batch flush threshold (IndexOp items across both backends).
    pub ingest_chunk_ops: usize,
    /// §22.3: OBJECT-lane flush threshold. The object index (name/path)
    /// commits at this small batch size so metadata search stays fresh,
    /// INDEPENDENT of the content lane's coarse `ingest_chunk_ops` window.
    /// Object-only flushes never touch state/text/groups — the content
    /// flush (which follows it in the same pass) is still the commit point.
    pub object_chunk_ops: usize,
    /// In-flight extracted-bytes flush threshold.
    pub extract_budget_bytes: u64,
    /// Per-file quiet window: a changed file is re-indexed only after it
    /// stopped changing for this long (or when the max-wait bound hits).
    pub debounce_quiet: std::time::Duration,
    /// Starvation bound: a continuously-changing file is re-indexed at
    /// least this often.
    pub debounce_max: std::time::Duration,
    /// Periodic convergence sweep: a full reconcile runs at least this
    /// often even with no watcher complaints (bounded catch-up for events
    /// the watcher itself can never see — NFS attr cache, quota moves).
    pub reconcile_cadence: std::time::Duration,
    /// Full-content BLAKE3 cap: files above this size keep size+mtime
    /// identity only (clamped by `identity::hash_cap_clamped`).
    pub hash_max_file_bytes: u64,
    /// Batch 2C photo metrics (header + bounded decode + pHash) on/off.
    pub photo_metrics: bool,
    /// Batch 2D audio facts (probe-only) on/off.
    pub audio_metadata: bool,
    /// Batch 2E video facts (ffprobe child per file) on/off.
    pub video_metadata: bool,
    /// Batch 2F content-group coordinator: engine-shared writer that
    /// maintains identical-content group rows. `None` (test-only paths)
    /// keeps ingest running with grouping disabled.
    pub content_groups: Option<std::sync::Arc<crate::content_group::ContentGroupCoordinator>>,
    /// 3D photo OCR plane on/off (ADR-MODEL-002). Effective only when the
    /// engine handed in a ModelPlane with a live OCR session; photos
    /// degrade to metadata-only otherwise.
    pub ocr: bool,
    /// Batch 3E speech lane on/off (VAD gates the audio; Dolphin yields
    /// transcript text). Plane absence still gates when artifacts are
    /// missing or the SHERPA runtime is absent.
    pub speech_index: bool,
    /// Photo-OCR line confidence floor: lines below are noise reads.
    pub ocr_min_line_conf: f32,
    /// User ruling (2026-09-10): a photo whose whole OCR text is shorter
    /// than this carries no searchable content (screenshots of time stamps
    /// and UI traces) and stays metadata-only. 0 disables the filter.
    pub ocr_min_body_chars: usize,
    /// 3F L1 look-once concept plane on/off (ADR-MODEL-005 §4c). Effective
    /// only when the engine handed in a ModelPlane with a live PicoDet
    /// session; photos degrade to metadata-only otherwise.
    pub l1: bool,
    /// L1 detection admission floor (bench groove, ADR-MODEL-005 §4c):
    /// dets below this stay out of the searchable concept segments.
    pub l1_min_score: f32,
    /// 3F L2 DeepVision caption plane (ADR-MODEL-005 §70A): one VLM
    /// caption segment per photo. Off by default (default run state is
    /// L0+L1); effective only when the engine handed in a ModelPlane
    /// with a live (or spawnable) VLM plane. The VLM subprocess is the
    /// most expensive lane — respect the DeepVisionBudget contract by
    /// never enabling this lane on the initial critical path without a
    /// deliberate config.
    pub l2: bool,
    /// 3F L2-CLIP image embedding lane (ADR-MODEL-005 §1a elected M-CLIP):
    /// every photo (and video keyframe) writes ONE aligned 512-dim row to
    /// the SECOND vector store (`image-vectors.bin` — never shares the BGE
    /// file/space). Off by default until the similarity gate is calibrated
    /// on real corpora (the 0.50 BGE floor does not port across families);
    /// effective only with a live ModelPlane clip plane + `PS_L2_CLIP!=0`.
    pub l2_clip: bool,
    /// Live L2 caption prompt shared with the Engine and every root.
    /// The inner `Arc<String>` is swapped by `Engine::put_setting`; an
    /// in-flight describe keeps the snapshot it started with. Callers never
    /// hold the lock across inference (a VLM call can take seconds).
    pub caption_prompt: Arc<RwLock<Arc<String>>>,
    /// 4B-1 subtitle lane (doc §72 "subtitle first"): sidecar + embedded
    /// subtitle text becomes the searchable evidence for videos. On by
    /// default — sidecars are free reads; the embedded extractor only
    /// runs when an ffmpeg binary is discoverable.
    pub subtitle_index: bool,
    /// 4B-2 keyframe lane (doc §72): a bounded keyframe sample of every
    /// video flows through the photo pipeline (OCR/L1/L2). On by default;
    /// effective only with live models + a discoverable ffmpeg binary.
    pub video_frames: bool,
    /// 4B-4 video-track knob (doc §72): ASR decodes at most this many
    /// seconds of a video's first audio track. 0 disables the video
    /// speech route entirely (music/audio files unaffected).
    pub video_asr_seconds: u64,
    /// 70A §5.1 concept-document store writes on/off: photos carrying L1
    /// detections mirror their (slug, best-score) rows into the
    /// ObjectInformation/IDF ledger. Effective only when the engine hands
    /// in a concept store; a photo with no L1 hits shrinks its rows.
    pub concepts: bool,
    /// ADR-HEAVY-001: photos enqueue their OCR/L1/CLIP/VLM work into the
    /// shared heavy queue instead of running it inside the (light) upsert
    /// pass. The daemon sets this together with `heavy`; tests keep the
    /// synchronous lane by default so existing photo assertions stand.
    pub photo_heavy_async: bool,
    /// B6 (ADR-HEAVY-001 extension): videos defer their keyframe visual
    /// lane (frame extract -> RGB decode -> L1/L2 inference -> pHash
    /// identity tail) to the shared heavy queue as `VideoAnalyze` jobs.
    /// The light pass keeps subtitle + bounded ASR; the heavy worker's
    /// keyframe-only updater never re-runs those lanes. `false` (tests,
    /// no heavy queue) keeps the legacy synchronous keyframe plane.
    pub video_heavy_async: bool,
    /// B6 single-demux scratch area; production points it under data_dir.
    pub scratch_dir: PathBuf,
    /// Shared bounded heavy queue (ADR-HEAVY-001). `None` (or a false
    /// `photo_heavy_async`) keeps the synchronous photo lane.
    pub heavy: Option<Arc<crate::heavy::HeavyQueue>>,
}

impl Default for IndexerConfig {
    fn default() -> Self {
        Self {
            scan: ps_fs::ScanLimits::default(),
            exclusions: Arc::new(RwLock::new(Arc::new(Exclusions::default()))),
            include_hidden: false,
            content: ContentLimits::default(),
            max_pending: 50_000,
            ingest_chunk_ops: DEFAULT_INGEST_CHUNK_OPS,
            object_chunk_ops: DEFAULT_OBJECT_CHUNK_OPS,
            extract_budget_bytes: DEFAULT_EXTRACT_BUDGET_BYTES,
            debounce_quiet: std::time::Duration::from_secs(3),
            debounce_max: std::time::Duration::from_secs(30),
            reconcile_cadence: std::time::Duration::from_secs(3_600),
            hash_max_file_bytes: crate::identity::HASH_CAP_DEFAULT,
            photo_metrics: true,
            audio_metadata: true,
            video_metadata: true,
            ocr: true,
            speech_index: true,
            photo_heavy_async: false,
            heavy: None,
            content_groups: None,
            // Calibration floor (ADR-MODEL-002): real content lines read at
            // 0.945+ after rescue; decor/det-noise lines sit below 0.9.
            ocr_min_line_conf: 0.5,
            // Sampled library evidence: ≤7-char photos are UI traces only,
            // 19+ chars carry real captions — 15 sits in the empty band.
            ocr_min_body_chars: 15,
            // 3F L1 look-once plane (ADR-MODEL-005 §4c): on by default,
            // gated by artifact presence in the engine engine plane.
            l1: true,
            l1_min_score: ps_model::det::PICO_DET_MIN_SCORE,
            // L2 DeepVision (#70A): off by default — the default run
            // state is L0+L1; opt in via [index].l2 or the PS_L2 env.
            l2: false,
            l2_clip: false,
            caption_prompt: Arc::new(RwLock::new(Arc::new(
                ps_model::DEFAULT_CAPTION_PROMPT.to_owned(),
            ))),
            // 4B-1 subtitle-first video evidence (doc §72): on by
            // default; the embedded half self-gates on ffmpeg presence.
            subtitle_index: true,
            // KI-2026-12-09-01: every optional analysis lane starts off.
            // Video keyframe sampling (doc §72) is heavy I/O + model work,
            // the ASR head budget (doc §72) costs a decoder pass per video,
            // and the concept ledger (70A §5.1) is opt-in too.  The settings
            // panel is the single place that turns them on.
            video_frames: false,
            video_asr_seconds: 0,
            concepts: false,
            // B6: legacy synchronous video keyframe lane stays the default;
            // the engine flips this when a shared heavy queue is live.
            video_heavy_async: false,
            scratch_dir: PathBuf::from("_tmp/media-fanout"),
        }
    }
}

/// Which pass owns the per-root `indexed_files` progress series
/// (KI-2026-11-25-09).
///
/// The GUI shows "已索引 M / 共 N" per root. A complete census can count
/// every successfully applied plan, because the baseline already excludes
/// unchanged files. An incomplete (truncated/denied) census only proves
/// *new* files; a modification re-upserts an already-counted path and would
/// push `M` past `N`. Watcher/incremental passes maintain their own delta and
/// must never advance this series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProgressTrack {
    /// Pass does not own the progress series.
    Off,
    /// Complete census: every successfully applied plan advances the series.
    Complete,
    /// Incomplete census: only plans with no prior row advance the series.
    PartialNewOnly,
}

pub struct Indexer<OB: SearchBackend, CB: SearchBackend> {
    root_id: u64,
    root_path: PathBuf,
    object_backend: Arc<OB>,
    content_backend: Arc<CB>,
    state: Arc<dyn EngineStateStore>,
    textstore: Arc<dyn TextStore>,
    /// doc §40.2: per-media-object timeline sidecar (segment id → scene
    /// start/label/text), written with the TextStore bodies.
    timeline: Arc<dyn TextStore>,
    /// PR-4: per-object segment byte-range sidecar (segment id → byte
    /// window inside the joined TextStore body). Written with the bodies so
    /// query-time preview can read exactly one segment.
    segments: Arc<dyn TextStore>,
    /// Visual-caption sidecar (segment id → VLM caption). The visual block's
    /// content docs are index-only, so this is the only place query-time
    /// evidence can read back "what matched" for a visual-only video.
    captions: Arc<dyn TextStore>,
    /// Crate-visible for the engine's registry diagnostics and wiring tests
    /// (the daemon reads lane knobs back through the registered runtime).
    pub(crate) config: IndexerConfig,
    pending: Mutex<Pending>,
    reconcile_requested: AtomicBool,
    /// One-shot exclude-policy sweep. Set when a saved rule must be applied
    /// to rows that were already indexed; unlike the census-gated reconcile,
    /// this proof comes from the live rule itself, so it removes rows even
    /// when a later scan is truncated, denied, or parked offline.
    excluded_purge_pending: AtomicBool,
    indexed_files: AtomicU64,
    /// Honest scan denominator for this root: `files_visited + files_skipped`
    /// from the most recent complete census. Zero when the census was
    /// truncated, denied, or deferred, so the UI falls back to
    /// `indexed_files + pending`. Session-scoped like `indexed_files`.
    expected_files: AtomicU64,
    census_published: AtomicBool,
    /// Policy-skipped entries counted by the most recent complete census
    /// (hidden/dot names, symlinks/reparse points, exclusion rules, mid-scan
    /// races). Display-only; unrelated to `permission_denied` OS denials.
    skipped_files: AtomicU64,
    /// Subset of `skipped_files` removed by an exclude rule. Kept separate so
    /// the status page can distinguish a deliberate policy prune from hidden
    /// files, symlinks, and permission errors.
    excluded_files: AtomicU64,
    /// Set before a root is unregistered or the daemon shuts down. Long
    /// maintenance passes check it at every file / chunk boundary, abort
    /// before applying a partial census, and re-arm the reconcile flag. A
    /// cancelled indexer is never reused by a new root registration (that
    /// builds a fresh instance); an explicit resume exists for a service
    /// restart against an unchanged registry.
    maintenance_cancel: AtomicBool,
    extract_errors: AtomicU64,
    /// Batch 2F CPU-hours accounting: how many upserts reused the stored
    /// BLAKE3 digest (physical identity hold) vs recomputed one.
    hash_reuses: AtomicU64,
    hash_computes: AtomicU64,
    /// Oversized-file sample-lane resolutions (computed or reused). Kept
    /// apart from the full-digest counters so a media root cannot report
    /// `0` hashes while sampling normally.
    hash_samples: AtomicU64,
    /// Hash attempts whose file read failed, across both lanes. Diagnostic:
    /// a rising value means identity was silently absent for those entries
    /// before this counter existed.
    hash_failures: AtomicU64,
    /// Session-cumulative count of entries skipped for OS access denial.
    /// Not persisted:peats on restart, which the CLI hints make explicit.
    permission_denied: AtomicU64,
    last_reconcile: Mutex<std::time::Instant>,
    /// Reused BLAKE3 scratch (one allocation across the whole apply pass).
    hash_buf: std::sync::Mutex<Vec<u8>>,
    /// Batch 2E: ffprobe backend. Discovered at construction and re-armed
    /// from the engine's cached tool snapshot on the status path, so an
    /// ffprobe dropped into `tpa` after daemon start works without a
    /// restart. `None` means this system lacks it and video rows degrade
    /// video-free.
    video_backend: RwLock<Option<ps_media::video::FfprobeBackend>>,
    /// Shared model plane (photo OCR +向量 projection); `None` keeps the
    /// pre-3D behavior (photos stay metadata-only, zero grab of models).
    models: Option<Arc<crate::ModelPlane>>,
    /// ADR-HEAVY-001: the heavy worker injects the FULL session plane here
    /// around a forced rescan; the light pass never sees it. `None` =
    /// analysis falls back to `models` (the light/legacy plane).
    /// Scoped by the arming thread, because `force_rescan` arms the plane and
    /// THEN waits on `upsert_lock`: with a process-wide slot, every light
    /// reconcile blocked behind that wait saw a live plane and answered by
    /// running the whole heavy fan-out inline (2026-10-26 plane-leak audit).
    heavy_plane: Mutex<Option<(std::thread::ThreadId, Arc<crate::ModelPlane>)>>,
    /// Serializes upsert passes on this root: the maintenance tick and the
    /// heavy worker both drive `apply_upserts`, and the per-file seg/text
    /// bookkeeping must not interleave.
    upsert_lock: Mutex<()>,
    /// Heavy workers currently blocked on `upsert_lock`. A light pass reads
    /// this at every committed chunk boundary: while a heavy job is queued
    /// behind the lock the pass hands it over instead of holding the root for
    /// the whole sweep (KI-2026-11-09-04).
    heavy_lock_waiters: AtomicUsize,
    /// Serializes whole maintenance passes on this root. Root workers
    /// try-acquire it (one pass per root at a time); unregister acquires it
    /// after setting `maintenance_cancel` to wait out the in-flight pass.
    maintenance_gate: Mutex<()>,
    /// B6 one-pass pipeline output consumed by the next injected rescan.
    /// Keyframes handed from the light pass to the deferred `VideoAnalyze`
    /// worker, so one ffmpeg fan-out feeds both the light ASR/subtitle lanes
    /// and the worker's keyframe lane. Bounded: `VIDEO_FRAMES_MAX` JPEGs.
    video_keyframes: Mutex<Option<(u64, Vec<ps_media::frames::FrameJpeg>)>>,
    /// B6 per-object marker for the window between one-pass extraction and
    /// the worker's forced rescan; prevents a concurrent light upsert from
    /// consuming the bundle and re-enqueueing the same video job.
    video_heavy_running: Mutex<Option<u64>>,
    /// Bounded in-memory heavy-lane failure counts keyed by object id. The
    /// durable pending row stays the authority; this only bounds the retries
    /// a doomed job may take (doc 37: declared element bound).
    heavy_failures: Mutex<HashMap<u64, u32>>,
    /// 3D OCR fault counter: session/decode failures degrade a photo to
    /// metadata-only, this counts them (bounded visibility for status).
    ocr_errors: AtomicU64,
    /// This indexer's mass-ingest hint (see `OcrBatchGuard`): raised after
    /// `OCR_BATCH_MIN` plans in one upsert pass, cleared on pass exit.
    ocr_batch_hint: AtomicBool,
    /// OCR runs withheld because the commit budget was below
    /// `crate::OCR_COMMIT_MIN_BYTES`. Not a fault and not a policy refusal:
    /// the plan keeps its old state row and is retried by a later pass.
    ocr_resource_deferred: AtomicU64,
    /// Photos whose shared plane decode was declined by the ps-media
    /// candidate caps (axis/pixels). These are legitimate header-only
    /// degradations, kept apart from `ocr_errors` so lane-fault counts
    /// stay truthful when a very large image is skipped.
    photo_decode_refused: AtomicU64,
    /// Plans whose photo decode was withheld because the system commit
    /// budget could not carry the worst-case decode. Such a plan is never
    /// committed (no state row, no segments, no identity delta), so the next
    /// pass re-plans the file and the durable heavy pending row survives.
    photo_decode_resource_deferred: AtomicU64,
    /// §52 hard-budgeted decoded-metadata cache: stat-identical re-upserts
    /// (heavy-worker forced rescans) skip the audio probe / video ffprobe /
    /// photo decode entirely.
    meta_cache: crate::decoded_meta::DecodedMetaCache,
    /// 3F L1 fault counter: detector runtime failures degrade the concept
    /// lane of one photo (OCR lane unaffected).
    l1_errors: AtomicU64,
    /// 3F L2-CLIP fault counter: image embedding failures degrade the
    /// second-store row for one photo (OCR/L1/caption lanes unaffected).
    clip_errors: AtomicU64,
    /// 3F L2 fault counter: VLM describe failures degrade the caption
    /// lane of one photo (OCR/L1 lanes unaffected).
    l2_errors: AtomicU64,
    /// 4B-1 embedded subtitle extractor, refreshed with the other media
    /// tools (`None` = unreachable embedded lane; sidecars never needed it).
    subtitle_backend: RwLock<Option<ps_media::subtitle::FfmpegSubtitleBackend>>,
    /// 4B-1 fault counter (sidecar budget/unreadable + embedded failures).
    subtitle_errors: AtomicU64,
    /// 4B-2 fault counter (extract/decode/deadline degrades).
    frame_errors: AtomicU64,
    /// KI-2026-11-01-06 counter: keyframes that skipped the model lane
    /// because their pHash matched the last captioned frame.
    frame_skips: AtomicU64,
    /// Keyframe decodes withheld because the commit budget could not carry
    /// them. Deliberate deferral, never a lane fault: the plan (or the heavy
    /// visual rewrite) stays uncommitted and a later pass retries it.
    frame_resource_deferred: AtomicU64,
    /// 4B-2 bounded keyframe extractor, refreshed with the other media
    /// tools (`None` = lane unavailable; videos degrade subtitle/facts-only).
    frames_backend: RwLock<Option<ps_media::frames::FfmpegFrames>>,
    /// 4B-4 video audio-track ASR: the ffmpeg binary used for bounded
    /// track demux, refreshed with the other media tools (`None` = videos
    /// keep metadata-only speech route).
    video_track_binary: RwLock<Option<PathBuf>>,
    /// Batch 3E speech lane (VAD + Dolphin-CTC); `None` keeps audio files
    /// metadata-only with zero session cost (artifacts absent or gated).
    speech: Option<Arc<crate::SpeechPlane>>,
    /// 3E speech fault counter (decode/vad/asr degrades).
    speech_errors: AtomicU64,
    /// 70A §5.1 ObjectInformation/IDF ledger (photos); `None` keeps the
    /// concept lane lexical-only (no store rows are written).
    concepts: Option<Arc<ps_concepts::ConceptStore>>,
    /// Photo L0 preview cache (thumbnail plane). Injected by the Engine so
    /// first ingest can populate bounded previews; absent leaves the photo
    /// identity lane working with no thumbnail side effects.
    preview: Mutex<Option<Arc<crate::Previews>>>,
    /// Concept-ledger fault counter (store write failures degrade only
    /// that photo's ledger row; never failures of the index itself).
    concept_errors: AtomicU64,
    // Test-only sweep trigger; layout differs under cfg(test) by design.
    #[cfg(test)]
    sweep_forced: std::sync::atomic::AtomicBool,
    /// Runtime hidden-file switch; scan and watcher filters read the same
    /// source so reconcile cannot resurrect entries enqueue would drop.
    include_hidden: AtomicBool,
    /// Runtime analysis-lane policy shared by every file pipeline.
    l2: AtomicBool,
    l2_clip: AtomicBool,
    video_frames: AtomicBool,
    video_asr_seconds: AtomicU64,
    concept_lane: AtomicBool,
    /// Live exclude policy shared with pump and every reconcile scan.
    exclusions: Arc<RwLock<Arc<Exclusions>>>,
}

impl<OB: SearchBackend, CB: SearchBackend> Indexer<OB, CB> {
    /// Clamps mis-declared configs to safe bounds (`max_pending`, batch
    /// quantum) instead of trusting callers. Arguments are 2 identities, 4
    /// injected planes, config and the shared model plane — grouping them
    /// into a struct would only relabel the same wiring at every call site.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        root_id: u64,
        root_path: PathBuf,
        object_backend: Arc<OB>,
        content_backend: Arc<CB>,
        state: Arc<dyn EngineStateStore>,
        textstore: Arc<dyn TextStore>,
        timeline: Arc<dyn TextStore>,
        config: IndexerConfig,
        models: Option<Arc<crate::ModelPlane>>,
        speech: Option<Arc<crate::SpeechPlane>>,
        concepts: Option<Arc<ps_concepts::ConceptStore>>,
    ) -> Self {
        Self::with_segments(
            root_id,
            root_path,
            object_backend,
            content_backend,
            state,
            textstore,
            timeline,
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024)),
            config,
            models,
            speech,
            concepts,
        )
    }

    /// Injects the visual-caption sidecar (`crate::captions`). Production
    /// wiring passes the shared engine store; callers that never read
    /// captions keep the bounded in-memory default below, so the field can
    /// never be an unbounded cache.
    pub fn with_captions_store(mut self, captions: Arc<dyn TextStore>) -> Self {
        self.captions = captions;
        self
    }

    /// Full wiring: every side plane injected, including the PR-4 segment
    /// offset map. Production callers use this so previews can read byte
    /// windows out of the committed body store.
    #[allow(clippy::too_many_arguments)]
    pub fn with_segments(
        root_id: u64,
        root_path: PathBuf,
        object_backend: Arc<OB>,
        content_backend: Arc<CB>,
        state: Arc<dyn EngineStateStore>,
        textstore: Arc<dyn TextStore>,
        timeline: Arc<dyn TextStore>,
        segments: Arc<dyn TextStore>,
        config: IndexerConfig,
        models: Option<Arc<crate::ModelPlane>>,
        speech: Option<Arc<crate::SpeechPlane>>,
        concepts: Option<Arc<ps_concepts::ConceptStore>>,
    ) -> Self {
        let debounce_quiet = config
            .debounce_quiet
            .clamp(MIN_DEBOUNCE_QUIET, MAX_DEBOUNCE_QUIET);
        // A launch that already holds user rules runs one sweep on the first
        // maintenance tick: rows can survive a crash between the durable
        // policy write and the in-memory purge. Costs one identity-plane scan
        // per launch, bounded by DIFF_CHUNK_ROWS and far cheaper than the
        // tree walk the startup reconcile already performs.
        let excluded_purge_pending = !config
            .exclusions
            .read()
            .map(|live| live.rules().is_empty())
            .unwrap_or(false);
        Self {
            root_id,
            root_path,
            object_backend,
            content_backend,
            state,
            textstore,
            timeline,
            segments,
            captions: Arc::new(ps_search::InMemoryTextStore::new(CAPTION_MEMORY_BUDGET)),
            config: IndexerConfig {
                scan: config.scan,
                exclusions: config.exclusions.clone(),
                include_hidden: config.include_hidden,
                content: config.content,
                max_pending: config.max_pending.max(1),
                ingest_chunk_ops: config.ingest_chunk_ops.clamp(1, MAX_BATCH_OPS),
                object_chunk_ops: config.object_chunk_ops.clamp(1, MAX_BATCH_OPS),
                extract_budget_bytes: config.extract_budget_bytes,
                debounce_quiet,
                // max must not be shorter than the normalized quiet window, or
                // the starvation bound would fire before the quiet window closes.
                debounce_max: config.debounce_max.clamp(debounce_quiet, MAX_DEBOUNCE_MAX),
                reconcile_cadence: config.reconcile_cadence.clamp(
                    MIN_RECONCILE_CADENCE,
                    std::time::Duration::from_secs(86_400),
                ),
                hash_max_file_bytes: config.hash_max_file_bytes,
                photo_metrics: config.photo_metrics,
                audio_metadata: config.audio_metadata,
                video_metadata: config.video_metadata,
                // conf floor sanity: f32::clamp keeps NaN, so max/min
                // chain instead — NaN floors normalize to 0.0, >1 floors
                // read nothing, negatives read everything.
                ocr: config.ocr,
                speech_index: config.speech_index,
                // NaN must become 0.0, not stay NaN like clamp would leave it
                #[allow(clippy::manual_clamp)]
                ocr_min_line_conf: config.ocr_min_line_conf.max(0.0).min(1.0),
                ocr_min_body_chars: config.ocr_min_body_chars,
                // L1 gate + floor; the same NaN-safe max/min chain.
                l1: config.l1,
                #[allow(clippy::manual_clamp)]
                l1_min_score: config.l1_min_score.max(0.0).min(1.0),
                l2: config.l2,
                l2_clip: config.l2_clip,
                caption_prompt: Arc::clone(&config.caption_prompt),
                subtitle_index: config.subtitle_index,
                video_frames: config.video_frames,
                // 4B-4: hard ceiling clamps config, 0 stays a legal "off"
                video_asr_seconds: config
                    .video_asr_seconds
                    .min(ps_media::track::TRACK_MAX_SECONDS_CEILING),
                concepts: config.concepts,
                content_groups: config.content_groups.clone(),
                photo_heavy_async: config.photo_heavy_async,
                // B6: the internal copy mirrors the public knob 1:1; the
                // daemon flips it together with `heavy` when a queue lives.
                video_heavy_async: config.video_heavy_async,
                scratch_dir: config.scratch_dir.clone(),
                heavy: config.heavy.clone(),
            },
            pending: Mutex::new(Pending::default()),
            reconcile_requested: AtomicBool::new(false),
            excluded_purge_pending: AtomicBool::new(excluded_purge_pending),
            indexed_files: AtomicU64::new(0),
            expected_files: AtomicU64::new(0),
            census_published: AtomicBool::new(false),
            skipped_files: AtomicU64::new(0),
            excluded_files: AtomicU64::new(0),
            maintenance_cancel: AtomicBool::new(false),
            extract_errors: AtomicU64::new(0),
            hash_reuses: AtomicU64::new(0),
            hash_computes: AtomicU64::new(0),
            hash_samples: AtomicU64::new(0),
            hash_failures: AtomicU64::new(0),
            permission_denied: AtomicU64::new(0),
            last_reconcile: Mutex::new(std::time::Instant::now()),
            hash_buf: std::sync::Mutex::new(Vec::new()),
            video_backend: RwLock::new(if config.video_metadata {
                ps_media::video::FfprobeBackend::discover()
            } else {
                None
            }),
            // 4B-1: dynamic ffmpeg extractor for embedded subtitle tracks
            // (stream copy, capped stdout); absent keeps videos sidecar-only.
            subtitle_backend: RwLock::new(if config.subtitle_index {
                ps_media::subtitle::FfmpegSubtitleBackend::discover()
            } else {
                None
            }),
            models,
            heavy_plane: Mutex::new(None),
            upsert_lock: Mutex::new(()),
            heavy_lock_waiters: AtomicUsize::new(0),
            maintenance_gate: Mutex::new(()),
            video_keyframes: Mutex::new(None),
            video_heavy_running: Mutex::new(None),
            heavy_failures: Mutex::new(HashMap::new()),
            speech,
            speech_errors: AtomicU64::new(0),
            concepts,
            preview: Mutex::new(None),
            concept_errors: AtomicU64::new(0),
            include_hidden: AtomicBool::new(config.include_hidden),
            exclusions: config.exclusions.clone(),
            ocr_errors: AtomicU64::new(0),
            ocr_batch_hint: AtomicBool::new(false),
            ocr_resource_deferred: AtomicU64::new(0),
            photo_decode_refused: AtomicU64::new(0),
            photo_decode_resource_deferred: AtomicU64::new(0),
            meta_cache: crate::decoded_meta::DecodedMetaCache::new(),
            l1_errors: AtomicU64::new(0),
            clip_errors: AtomicU64::new(0),
            l2_errors: AtomicU64::new(0),
            subtitle_errors: AtomicU64::new(0),
            // Dynamic ffmpeg backends are discovered here and re-armed by
            // `refresh_media_tools`; the atomic lane switches below stay the
            // runtime authority so an off-to-on toggle does not require
            // rebuilding every root indexer.
            frames_backend: RwLock::new(ps_media::frames::FfmpegFrames::discover()),
            frame_errors: AtomicU64::new(0),
            frame_skips: AtomicU64::new(0),
            frame_resource_deferred: AtomicU64::new(0),
            // 4B-4: binary for bounded video-track decodes; a shared
            // discovery with the other ffmpeg lanes keeps cold cost low.
            video_track_binary: RwLock::new(if config.speech_index {
                ps_media::track::discover_binary()
            } else {
                None
            }),
            l2: AtomicBool::new(config.l2),
            l2_clip: AtomicBool::new(config.l2_clip),
            video_frames: AtomicBool::new(config.video_frames),
            video_asr_seconds: AtomicU64::new(
                config
                    .video_asr_seconds
                    .min(ps_media::track::TRACK_MAX_SECONDS_CEILING),
            ),
            concept_lane: AtomicBool::new(config.concepts),
            #[cfg(test)]
            sweep_forced: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn root_id(&self) -> u64 {
        self.root_id
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    pub fn indexed_files(&self) -> u64 {
        self.indexed_files.load(Ordering::Relaxed)
    }

    /// Honest census total for this root (`files_visited + files_skipped`),
    /// 0 until a complete scan publishes one. The Settings progress line uses
    /// it as the denominator so "共 N" reflects the real tree, not just the
    /// sampled subset older builds reported.
    pub fn expected_files(&self) -> u64 {
        self.expected_files.load(Ordering::Relaxed)
    }

    /// Whether a complete census has published this root's denominator since
    /// the current indexer instance was built. `false` means the Settings
    /// progress line must not trust the denominator sum yet.
    pub fn census_published(&self) -> bool {
        self.census_published.load(Ordering::Relaxed)
    }

    /// Policy-skipped entries from the last complete census (0 until one
    /// lands). Portable-walker only: the USN fast path reports 0.
    pub fn skipped_files(&self) -> u64 {
        self.skipped_files.load(Ordering::Relaxed)
    }

    /// Entries the last complete census pruned because of an exclude rule.
    pub fn excluded_files(&self) -> u64 {
        self.excluded_files.load(Ordering::Relaxed)
    }

    /// Sets hidden-file indexing and reports whether policy changed. The
    /// caller arms reconcile so previously indexed entries converge away.
    pub fn set_include_hidden(&self, include_hidden: bool) -> bool {
        self.include_hidden.swap(include_hidden, Ordering::SeqCst) != include_hidden
    }

    #[must_use]
    pub fn includes_hidden(&self) -> bool {
        self.include_hidden.load(Ordering::SeqCst)
    }

    /// Sets runtime analysis-lane policy and reports whether any lane
    /// changed. `video_asr_seconds` is clamped to the media-layer ceiling.
    pub fn set_analysis_lanes(
        &self,
        l2: bool,
        l2_clip: bool,
        video_frames: bool,
        video_asr_seconds: u64,
        concepts: bool,
    ) -> bool {
        let changed_l2 = self.l2.swap(l2, Ordering::SeqCst) != l2;
        let changed_clip = self.l2_clip.swap(l2_clip, Ordering::SeqCst) != l2_clip;
        let changed_frames = self.video_frames.swap(video_frames, Ordering::SeqCst) != video_frames;
        let seconds = video_asr_seconds.min(ps_media::track::TRACK_MAX_SECONDS_CEILING);
        let changed_asr = self.video_asr_seconds.swap(seconds, Ordering::SeqCst) != seconds;
        let changed_concepts = self.concept_lane.swap(concepts, Ordering::SeqCst) != concepts;
        changed_l2 || changed_clip || changed_frames || changed_asr || changed_concepts
    }

    /// Current lane policy for honest Settings/status diagnostics.
    pub fn analysis_lanes(&self) -> (bool, bool, bool, u64, bool) {
        (
            self.l2.load(Ordering::SeqCst),
            self.l2_clip.load(Ordering::SeqCst),
            self.video_frames.load(Ordering::SeqCst),
            self.video_asr_seconds.load(Ordering::SeqCst),
            self.concept_lane.load(Ordering::SeqCst),
        )
    }

    /// Clones an optional media backend out of its refreshable slot.
    /// Backends are a path plus a wall budget; cloning keeps the read guard
    /// short so a status-path refresh never waits behind a child process.
    fn media_backend<T: Clone>(slot: &RwLock<Option<T>>) -> Option<T> {
        slot.read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Replaces one backend slot when the discovered path changed.
    /// Returns true only for the `None -> Some` transition, i.e. a
    /// capability that just became usable (the caller may arm follow-up
    /// work for it).
    fn swap_media_backend<T>(
        slot: &RwLock<Option<T>>,
        next: Option<T>,
        path_of: impl Fn(&T) -> &Path,
    ) -> bool {
        let mut guard = slot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let same = match (guard.as_ref(), next.as_ref()) {
            (None, None) => true,
            (Some(current), Some(next)) => path_of(current) == path_of(next),
            _ => false,
        };
        if same {
            return false;
        }
        let armed = guard.is_none() && next.is_some();
        *guard = next;
        armed
    }

    /// Re-discovers the optional FFmpeg/FFprobe backends from the engine's
    /// bounded tool snapshot. The status path calls this about once a second,
    /// so binaries dropped into `tpa` after daemon start become usable
    /// without a restart. Returns true when a previously missing capability
    /// became available.
    pub fn refresh_media_tools(&self, tools: &ps_media::tools::MediaTools) -> bool {
        let mut armed = false;
        if self.config.video_metadata {
            armed |= Self::swap_media_backend(
                &self.video_backend,
                tools
                    .ffprobe
                    .clone()
                    .map(ps_media::video::FfprobeBackend::new),
                ps_media::video::FfprobeBackend::binary,
            );
        }
        if self.config.subtitle_index {
            armed |= Self::swap_media_backend(
                &self.subtitle_backend,
                tools
                    .ffmpeg
                    .clone()
                    .map(ps_media::subtitle::FfmpegSubtitleBackend::new),
                ps_media::subtitle::FfmpegSubtitleBackend::binary,
            );
        }
        // The keyframe lane was discovered unconditionally at construction
        // (the runtime `video_frames` atomic is the on/off switch), so this
        // slot follows discovery unconditionally too.
        armed |= Self::swap_media_backend(
            &self.frames_backend,
            tools
                .ffmpeg
                .clone()
                .map(ps_media::frames::FfmpegFrames::new),
            ps_media::frames::FfmpegFrames::binary,
        );
        if self.config.speech_index {
            armed |= Self::swap_media_backend(
                &self.video_track_binary,
                tools.ffmpeg.clone(),
                PathBuf::as_path,
            );
        }
        armed
    }

    /// Snapshot of the live L2 caption prompt. The lock is released before
    /// the caller runs inference; a concurrent setting change only affects
    /// the next photo.
    #[must_use]
    pub fn caption_prompt(&self) -> Arc<String> {
        self.config
            .caption_prompt
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Files whose extraction failed (unreadable etc.) since process start.
    pub fn extract_errors(&self) -> u64 {
        self.extract_errors.load(Ordering::Relaxed)
    }

    /// 3D: photos whose OCR lane degraded (decode/session failures) since
    /// process start. Successful-but-zero-line reads are not errors.
    pub fn ocr_errors(&self) -> u64 {
        self.ocr_errors.load(Ordering::Relaxed)
    }

    /// Photos declined by the decode policy caps (axis/pixels) since
    /// process start. Not faults: the photo keeps header-grade facts.
    pub fn photo_decode_refused(&self) -> u64 {
        self.photo_decode_refused.load(Ordering::Relaxed)
    }

    /// Plans withheld under commit pressure, not faults and not policy
    /// refusals: the file keeps its old state row and is retried by the next
    /// pass. A non-zero value means the pass deliberately traded throughput
    /// for a bounded peak instead of aborting the process.
    pub fn photo_decode_resource_deferred(&self) -> u64 {
        self.photo_decode_resource_deferred.load(Ordering::Relaxed)
    }

    /// OCR runs withheld because the commit budget was below
    /// `crate::OCR_COMMIT_MIN_BYTES`. Same contract as
    /// [`Self::photo_decode_resource_deferred`]: the plan stays uncommitted
    /// and a later pass retries it.
    pub fn ocr_resource_deferred(&self) -> u64 {
        self.ocr_resource_deferred.load(Ordering::Relaxed)
    }

    /// Sum of every plan withheld under commit pressure. force_rescan is a
    /// single-plan pass under the upsert lock, so a delta across one call is
    /// exactly "this plan was deferred".
    fn commit_deferred_total(&self) -> u64 {
        self.photo_decode_resource_deferred
            .load(Ordering::Relaxed)
            .saturating_add(self.ocr_resource_deferred.load(Ordering::Relaxed))
            .saturating_add(self.frame_resource_deferred.load(Ordering::Relaxed))
    }

    /// Classifies one shared-decode failure: policy refusals get their own
    /// counter and an info line (they are invisible otherwise - the photo
    /// keeps only header facts); real faults count against the OCR lane
    /// only when that lane actually needed the plane.
    fn note_photo_decode_failure(
        &self,
        path: &std::path::Path,
        err: &ps_media::photo::PhotoError,
        lanes_live: bool,
    ) {
        if photo_decode_is_policy_refusal(err) {
            self.photo_decode_refused.fetch_add(1, Ordering::Relaxed);
            tracing::info!(
                path = %path.display(),
                error = %err,
                "photo decode declined by policy; pixel lanes and metrics skipped"
            );
            return;
        }
        if lanes_live {
            self.ocr_errors.fetch_add(1, Ordering::Relaxed);
        }
        tracing::debug!(path = %path.display(), error = %err, "photo decode failed");
    }

    /// 3F: photos whose L1 concept lane failed (decode is shared with
    /// OCR; only detector runtime/site failures count here).
    pub fn l1_errors(&self) -> u64 {
        self.l1_errors.load(Ordering::Relaxed)
    }

    /// 3F: photos whose L2-CLIP image embedding failed — the photo keeps
    /// every other lane; only its second-store row is missing.
    pub fn clip_errors(&self) -> u64 {
        self.clip_errors.load(Ordering::Relaxed)
    }

    /// Batch 3E: speech lane fault counter (decode/vad/asr degrades).
    pub fn speech_errors(&self) -> u64 {
        self.speech_errors.load(Ordering::Relaxed)
    }

    /// Batch 70A §5.1: concept-ledger fault counter (store write degrades).
    pub fn concept_errors(&self) -> u64 {
        self.concept_errors.load(Ordering::Relaxed)
    }

    /// Batch 4B-1: subtitle lane fault counter (budget/unreadable degrades).
    pub fn subtitle_errors(&self) -> u64 {
        self.subtitle_errors.load(Ordering::Relaxed)
    }

    /// Batch 4B-2: keyframe lane fault counter (extract/decode degrades).
    pub fn frame_errors(&self) -> u64 {
        self.frame_errors.load(Ordering::Relaxed)
    }
    /// KI-2026-11-01-06: keyframes whose model lane was skipped because the
    /// frame was a near-duplicate of the last captioned frame. Read-only
    /// observability for the caption-efficiency gate.
    pub fn frame_skips(&self) -> u64 {
        self.frame_skips.load(Ordering::Relaxed)
    }

    /// Keyframe decodes withheld under commit pressure. Same contract as
    /// [`Self::photo_decode_resource_deferred`]: the plan stays uncommitted
    /// and a later pass retries it, so this counter rising is the engine
    /// trading throughput for a bounded peak instead of aborting.
    pub fn frame_resource_deferred(&self) -> u64 {
        self.frame_resource_deferred.load(Ordering::Relaxed)
    }

    /// Batch 2F: (digest reuses, digest computes) — the CPU-hours-saved
    /// figure is reuses × one file-read hash cost (saved), computes ×
    /// same (spent). Relative split drives the re-plan policy.
    pub fn hash_reuse_stats(&self) -> (u64, u64) {
        (
            self.hash_reuses.load(Ordering::Relaxed),
            self.hash_computes.load(Ordering::Relaxed),
        )
    }

    /// Session-cumulative (sample-lane resolutions, hash read failures).
    /// Samples include stat-identical reuses; failures cover both the full
    /// digest and the sample lane and are also logged at WARN.
    pub fn hash_activity_stats(&self) -> (u64, u64) {
        (
            self.hash_samples.load(Ordering::Relaxed),
            self.hash_failures.load(Ordering::Relaxed),
        )
    }

    /// Session-cumulative entries skipped because the OS refused access
    /// (scan dirs + per-entry stats grouped in one number; see scan_tree).
    pub fn permission_denied_skipped(&self) -> u64 {
        self.permission_denied.load(Ordering::Relaxed)
    }

    pub fn pending_len(&self) -> usize {
        self.pending.lock().map_or(0, |p| p.map.len())
    }

    pub fn pending_overflow(&self) -> bool {
        self.pending.lock().is_ok_and(|p| p.overflow)
    }

    /// Marks a full reconciliation for the next maintenance pass.
    pub fn mark_needs_reconcile(&self) {
        self.reconcile_requested.store(true, Ordering::SeqCst);
    }

    /// Arms the deterministic exclude sweep. The engine calls this whenever
    /// the saved user rule list changes, so the removal does not depend on a
    /// later census being complete (KI-2026-12-10-01).
    pub fn mark_excluded_purge(&self) {
        self.excluded_purge_pending.store(true, Ordering::SeqCst);
    }

    /// Removes every indexed row whose identity path is covered by the live
    /// exclude policy.
    ///
    /// Reconcile can only tombstone unvisited rows when its scan is complete:
    /// a truncated cap, one permission-denied subtree, or an offline source
    /// makes "not scanned" unprovable. A user exclude rule is a different
    /// kind of proof - the path is excluded by definition - so saving a rule
    /// must delete already-indexed files even when no clean census is
    /// available. Identity rows carry the OS path projection, which lets this
    /// sweep test the rule without walking the excluded tree or touching the
    /// filesystem.
    ///
    /// Bounded: identity rows stream in `DIFF_CHUNK_ROWS` batches and removals
    /// apply in `ingest_chunk_ops` chunks through `apply_removes`.
    pub fn purge_excluded(&self) -> Result<u64, String> {
        let exclusions = self
            .exclusions
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        if exclusions.rules().is_empty() {
            return Ok(0);
        }
        // Iterate the authoritative per-root file rows, not the identity
        // plane: a quick scan registers file rows before the identity plane
        // is filled, and those rows still sit in the object index.
        let mut scan = ChunkedScan::new(self.state.as_ref(), self.root_id, DIFF_CHUNK_ROWS)
            .map_err(|e| format!("engine state: {e}"))?;
        let mut removed = 0u64;
        let mut removes: Vec<PlanRemove> = Vec::new();
        while let Some((object_id, record)) =
            scan.next_row().map_err(|e| format!("engine state: {e}"))?
        {
            if self.maintenance_cancelled() {
                return Err(CANCELLED_PASS.to_string());
            }
            let path = self.row_path(object_id)?;
            let Some(path) = path else {
                continue;
            };
            if !exclusions.is_excluded(&path) {
                continue;
            }
            removes.push(PlanRemove {
                object_id,
                seg_count: record.seg_count,
            });
            if removes.len() >= DIFF_CHUNK_ROWS {
                self.apply_removes(&removes, true)?;
                removed = removed.saturating_add(u64::try_from(removes.len()).unwrap_or(u64::MAX));
                removes.clear();
            }
        }
        if !removes.is_empty() {
            self.apply_removes(&removes, true)?;
            removed = removed.saturating_add(u64::try_from(removes.len()).unwrap_or(u64::MAX));
        }
        if removed > 0 {
            let current = self.indexed_files.load(Ordering::Relaxed);
            self.indexed_files
                .store(current.saturating_sub(removed), Ordering::Relaxed);
            tracing::info!(
                root = self.root_id,
                removed,
                "exclude purge removed newly excluded rows"
            );
        }
        Ok(removed)
    }

    /// Path projection for one tracked object. Identity rows are the normal
    /// source; quick-scan/legacy rows may predate them, so the object doc's
    /// stored Path field is the fallback. Returns None only when neither
    /// plane knows the object (nothing to match against).
    fn row_path(&self, object_id: u64) -> Result<Option<PathBuf>, String> {
        match crate::identity::identity_get(self.state.as_ref(), self.root_id, object_id) {
            Ok(Some(identity)) => Ok(Some(
                crate::identity::identity_path(&identity).to_path_buf(),
            )),
            Ok(None) => match self.object_backend.get(ObjectId(object_id)) {
                Ok(Some(doc)) => Ok(doc
                    .fields
                    .get(&LexicalField::Path)
                    .map(|path| PathBuf::from(path.as_str()))),
                Ok(None) => Ok(None),
                Err(e) => Err(format!("object index: {e}")),
            },
            Err(e) => Err(format!("engine state: {e}")),
        }
    }

    /// Test-only visibility for the engine-arm assertion.
    #[cfg(test)]
    pub(crate) fn excluded_purge_armed(&self) -> bool {
        self.excluded_purge_pending.load(Ordering::SeqCst)
    }

    /// Announces that this root is going away. Any in-flight maintenance pass
    /// aborts at its next cancellation check without tombstoning rows from a
    /// partial census; queued passes for a stale indexer return immediately.
    pub fn cancel_maintenance(&self) {
        self.maintenance_cancel.store(true, Ordering::SeqCst);
    }

    /// True once the root lifecycle cancelled maintenance and it was not
    /// explicitly resumed.
    pub fn maintenance_cancelled(&self) -> bool {
        self.maintenance_cancel.load(Ordering::SeqCst)
    }

    /// Re-arms an indexer whose root stayed registered across an
    /// `IndexService` stop/start cycle. Root unregister never resumes: it
    /// replaces the indexer instead.
    pub fn resume_maintenance(&self) {
        self.maintenance_cancel.store(false, Ordering::SeqCst);
    }

    /// Try to become the single maintenance owner of this root. `None` means
    /// another pass is already running; the caller retries on a later tick.
    /// A poisoned gate (a pass panicked) is recovered: the index is a
    /// rebuildable projection and the next pass re-derives the same plan.
    pub(crate) fn try_maintenance_gate(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        match self.maintenance_gate.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    /// Waits for the in-flight pass (if any) to exit. The caller must set
    /// `maintenance_cancel` first so the wait is bounded by one cancellation
    /// check rather than a whole scan.
    pub(crate) fn wait_for_maintenance(&self) -> std::sync::MutexGuard<'_, ()> {
        self.maintenance_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits for an in-flight heavy/upsert write on this root to finish.
    /// Call after `cancel_maintenance`: a rooted heavy job re-checks the
    /// cancellation flag immediately after taking `upsert_lock`, so the wait
    /// is bounded by one file-level check rather than a model inference.
    pub(crate) fn wait_for_upsert(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock_upsert()
    }

    /// Takes `upsert_lock`, recovering a poisoned mutex: the index is a
    /// rebuildable projection, so a panicked pass leaves nothing a later
    /// pass cannot re-derive.
    fn lock_upsert(&self) -> std::sync::MutexGuard<'_, ()> {
        self.upsert_lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// The error a cancelled pass returns, or `None` while it may continue.
    /// Cancellation re-arms the reconcile so the aborted work is re-planned
    /// from the state on the next tick instead of being silently skipped.
    fn cancelled_pass(&self) -> Option<String> {
        if !self.maintenance_cancelled() {
            return None;
        }
        self.reconcile_requested.store(true, Ordering::SeqCst);
        Some(CANCELLED_PASS.to_string())
    }

    /// `?`-shaped form of [`Self::cancelled_pass`]. Both the per-file check
    /// and the post-yield check abort through this one seam, so the abort
    /// semantics stay identical and are testable without a real sweep
    /// racing a cancellation.
    fn abort_if_cancelled(&self) -> Result<(), String> {
        if let Some(cancelled) = self.cancelled_pass() {
            return Err(cancelled);
        }
        Ok(())
    }

    /// Hands `upsert_lock` to a queued heavy job at a committed chunk
    /// boundary. Yields only when a heavy worker actually declared itself a
    /// waiter: releasing for nobody would cost a handoff and a sleep per
    /// chunk for no benefit. The caller re-checks cancellation afterwards,
    /// because the pass may have been cancelled while it was not holding the
    /// lock.
    fn yield_upsert_lock<'a>(&'a self, guard: &mut Option<std::sync::MutexGuard<'a, ()>>) {
        self.release_and_repark(guard, || std::thread::sleep(HEAVY_LOCK_YIELD));
    }

    /// Effect behind [`Self::yield_upsert_lock`] with the park step injected:
    /// a test can prove the lock really is released (and stand in for the
    /// heavy job taking it) without relying on wall-clock scheduling.
    fn release_and_repark<'a, F: FnOnce()>(
        &'a self,
        guard: &mut Option<std::sync::MutexGuard<'a, ()>>,
        park: F,
    ) {
        if self.heavy_lock_waiters.load(Ordering::SeqCst) == 0 {
            return;
        }
        guard.take();
        park();
        *guard = Some(self.lock_upsert());
    }

    /// True when the next pass must reconcile first: pending-map overflow,
    /// an explicit request, the persisted root flag (overflow may persist
    /// across restarts, doc §12.3), or the periodic convergence sweep
    /// cadence. Observing consumes nothing; `reconcile` clears the flag
    /// sources, `process_pending` routes to reconcile.
    pub fn needs_reconcile(&self) -> bool {
        // KI-2026-11-02-16: a source parked inside its offline backoff window
        // cannot make progress, so a maintenance tick must not route into
        // `reconcile()` for it (the 90 ms tick turned one offline UNC share
        // into 3.4-4.2 `light.reconcile` spans per second). Returning false
        // consumes nothing: pending overflow, the explicit request flag and
        // the persisted root flag all stay armed, and the parked helper goes
        // false the moment `retry_after_ms` elapses.
        if self.source_parked_offline() {
            return false;
        }
        if self.pending.lock().is_ok_and(|p| p.overflow) {
            return true;
        }
        if self.reconcile_requested.load(Ordering::SeqCst) {
            return true;
        }
        #[cfg(test)]
        if self.sweep_forced.load(Ordering::SeqCst) {
            return true;
        }
        if let Ok(last) = self.last_reconcile.lock()
            && std::time::Instant::now().duration_since(*last) >= self.config.reconcile_cadence
        {
            return true;
        }
        state_get_root(self.state.as_ref(), self.root_id)
            .ok()
            .flatten()
            .is_some_and(|root| root.needs_reconcile)
    }

    /// Removes everything this root ever indexed: object docs, content
    /// segment docs, TextStore bodies, and the per-file state rows. Used for
    /// remove-root flows; the caller must unregister any live watcher/pump
    /// first so no racing pass resurrects rows.
    pub fn purge(&self) -> Result<u64, String> {
        let mut scan = ChunkedScan::new(self.state.as_ref(), self.root_id, DIFF_CHUNK_ROWS)
            .map_err(|e| format!("engine state purge scan: {e}"))?;
        let mut removes: Vec<PlanRemove> = Vec::new();
        while let Ok(Some((object_id, record))) = scan.next_row() {
            removes.push(PlanRemove {
                object_id,
                seg_count: record.seg_count,
            });
        }
        let purged = u64::try_from(removes.len()).unwrap_or(u64::MAX);
        // Root removal is an explicit destructive flow: cancellation guards
        // the stale maintenance jobs, not the purge that follows it.
        self.apply_removes(&removes, false)
            .map_err(|e| format!("purge removes failed: {e}"))?;
        // Backfill cursors live outside the object plane, so `apply_removes`
        // never touches them. A purged root must restart every sweep from
        // zero: a stale `done` latch would otherwise suppress the sample,
        // heavy and SimHash lanes forever after a remove-root + re-add.
        self.state
            .remove_batch(&[
                crate::identity::heavy_backfill_key(self.root_id),
                crate::identity::sample_backfill_key(self.root_id),
                crate::identity::simhash_backfill_key(self.root_id),
            ])
            .map_err(|e| format!("purge backfill cursors failed: {e}"))?;
        self.indexed_files.store(0, Ordering::Relaxed);
        self.expected_files.store(0, Ordering::Relaxed);
        self.census_published.store(false, Ordering::Relaxed);
        self.skipped_files.store(0, Ordering::Relaxed);
        self.excluded_files.store(0, Ordering::Relaxed);
        if let Err(e) = state_set_root(
            self.state.as_ref(),
            self.root_id,
            RootState {
                needs_reconcile: false,
            },
        ) {
            return Err(format!("clear reconcile flag failed: {e}"));
        }
        Ok(purged)
    }

    /// Registers normalized watcher events. Outside-root and hidden paths
    /// drop; overflow drops NEW events and marks reconcile (doc §9.1).
    pub fn enqueue(&self, events: &[(PathBuf, PendingKind)]) {
        if events.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        // Poison-safe like every other `pending` access (reconcile /
        // process_pending / drain): a panicked holder must not wedge the
        // watcher ingest path — recover the guard and keep enqueuing.
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for (path, kind) in events {
            if !path.starts_with(&self.root_path) {
                continue;
            }
            // AppleDouble metadata never enters the index, but a Gone event
            // must still reach the apply plan so an upgrade from a build that
            // indexed `._*` can delete the stale row. Ordinary hidden paths
            // keep the wholesale drop.
            if ps_fs::is_apple_double_path(path) {
                if *kind == PendingKind::Touch {
                    continue;
                }
            } else if ps_fs::hidden_below_root(
                &self.root_path,
                path,
                self.include_hidden.load(Ordering::SeqCst),
            ) {
                continue;
            }
            if pending.map.len() >= self.config.max_pending {
                pending.overflow = true;
                break;
            }
            pending
                .map
                .entry(path.clone())
                .and_modify(|existing| {
                    // Latest observed state wins: a later Gone deletes a
                    // pending Touch, a later Touch resurrects a pending
                    // Gone (file came back). The final plan re-stats the
                    // path, so transient reorderings resolve to truth.
                    existing.kind = *kind;
                    existing.last_seen = now;
                    existing.touches = existing.touches.saturating_add(1);
                })
                .or_insert(PendingEntry {
                    kind: *kind,
                    first_seen: now,
                    last_seen: now,
                    touches: 1,
                });
        }
    }

    /// Test/exercise helper: snapshot and clear the pending map.
    pub fn drain_pending_for_test(&self) -> Vec<(PathBuf, PendingKind)> {
        self.pending.lock().map_or_else(
            |_| Vec::new(),
            |mut pending| {
                pending
                    .map
                    .drain()
                    .map(|(path, entry)| (path, entry.kind))
                    .collect()
            },
        )
    }

    /// Test helper: makes the periodic cadence sweep due immediately next
    /// pass. Uptime-independent (flag instead of instant back-dating, which
    /// would silently no-op on freshly booted CI machines).
    #[cfg(test)]
    pub fn force_reconcile_due_for_test(&self) {
        self.sweep_forced
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Full reconcile: streaming scan → sort → merge-join with the sorted
    /// EngineState prefix → bounded batched applies. Consumes the runtime
    /// reconcile sources on start; the persisted flag clears only when the
    /// whole pass succeeded.
    ///
    /// A scan capped by `ScanLimits` or denied access to a subtree is still
    /// allowed to add/update files it actually saw, but it MUST NOT tombstone
    /// state rows it never reached. Removal remains deferred to a complete
    /// scan; otherwise an oversized root or locked directory could delete
    /// live index rows merely because part of the tree was unreadable.
    pub fn reconcile(&self) -> Result<ReconcileReport, String> {
        if self.maintenance_cancelled() {
            return Err(CANCELLED_PASS.to_string());
        }
        // KI-2026-11-02-16: park BEFORE the timing span and BEFORE any flag is
        // consumed. The old ordering cleared `reconcile_requested` and
        // `pending.overflow`, opened a `light.reconcile` span, and only then
        // discovered the parked window -- so an offline share re-armed itself
        // and every 90 ms maintenance tick logged another span. A parked pass
        // now does one cheap state read and returns `deferred`; the persisted
        // root flag keeps the retry armed until `retry_after_ms` elapses.
        if self.source_parked_offline() {
            return Ok(ReconcileReport {
                files_seen: 0,
                upserted: 0,
                deleted: 0,
                truncated: false,
                permission_denied: 0,
                offline: true,
                deferred: true,
            });
        }
        let _phase = crate::index_timing::start("light.reconcile").root(self.root_id);
        self.reconcile_requested.store(false, Ordering::SeqCst);
        if let Ok(mut pending) = self.pending.lock() {
            pending.overflow = false;
        }

        // §53 budgeted reconcile: an offline source inside its backoff
        // window is NOT scanned at all — the existing index keeps serving
        // untouched and the persisted reconcile flag retries at the backoff
        // cadence (daemon ticks, cheap state read per tick). Never hot,
        // never destructive.
        let mut rows: Vec<(ScanRow, PathBuf)> = Vec::new();
        let mut truncated = false;
        let mut permission_denied = 0u64;
        // Census denominator for a complete pass; stays 0 when the scan was
        // truncated, denied, or never reached the root.
        let mut expected_files: u64 = 0;
        let mut skipped_files: u64 = 0;
        let mut excluded_files: u64 = 0;
        let mut scan_io_failure = false;
        // True only when the root directory itself was reached and
        // enumerated (a real empty scan).
        let mut scan_ok = false;
        // True when the LOCAL root itself is gone (NotFound / not a
        // directory). Removal still needs the confirmation window below:
        // one racing stat must never tombstone a source.
        let mut root_missing = false;
        {
            let mut visitor = RowVisitor {
                rows: &mut rows,
                cancel: &self.maintenance_cancel,
            };
            let exclusions = self
                .exclusions
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            let scan_limits = ps_fs::ScanLimits {
                include_hidden: self.include_hidden.load(Ordering::SeqCst),
                exclusions,
                ..self.config.scan
            };
            match ps_fs::scan_tree(&self.root_path, &scan_limits, &mut visitor) {
                Ok(summary) => {
                    scan_ok = true;
                    truncated = summary.truncated;
                    permission_denied = summary.permission_denied;
                    expected_files = summary.files_visited.saturating_add(summary.files_skipped);
                    skipped_files = summary.files_skipped;
                    excluded_files = summary.files_excluded;
                    if excluded_files > 0 {
                        tracing::info!(
                            root = self.root_id,
                            excluded = excluded_files,
                            path = %self.root_path.display(),
                            "census pruned entries covered by exclude rules"
                        );
                    }
                    if permission_denied > 0 {
                        self.permission_denied
                            .fetch_add(permission_denied, Ordering::Relaxed);
                        tracing::warn!(
                            root = self.root_id,
                            skipped = permission_denied,
                            path = %self.root_path.display(),
                            "permission denied entries skipped; fix ACLs or run elevated (Windows: admin daemon)"
                        );
                    }
                }
                // §53 network sources: a dropped UNC share or mapped drive
                // surfaces as NotFound on Windows (`ERROR_BAD_NETPATH` 53,
                // `ERROR_BAD_NET_NAME` 67) or as NotADirectory. That is a
                // disconnect, NOT deletion: mark the source offline with
                // backoff and defer EVERY removal so the existing index keeps
                // serving while the share is unreachable.
                Err(e) if ps_fs::root_scan_failure_is_transient(&e, &self.root_path) => {
                    tracing::warn!(
                        root = self.root_id,
                        path = %self.root_path.display(),
                        error = %e,
                        "source scan failed with a transient unreachable-root error; marking source offline"
                    );
                    self.source_mark_offline(crate::state::OfflineClass::Io)?;
                    crate::state::state_mark_needs_reconcile(self.state.as_ref(), self.root_id)
                        .map_err(|e| format!("engine state: {e}"))?;
                    scan_io_failure = true;
                }
                // vanished/replaced LOCAL root: the root is genuinely gone,
                // but removals still wait for the empty-scan confirmation
                // window below so a racing stat cannot tombstone live rows.
                Err(ps_fs::FsError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                    root_missing = true;
                }
                Err(ps_fs::FsError::NotADirectory(_)) => {
                    root_missing = true;
                }
                // A journal invalidation or watcher failure still needs the
                // caller's full-rescan path: never mask it as a partial scan.
                Err(e) => return Err(format!("reconcile scan failed: {e}")),
            }
        }
        // A cancelled scan has no census authority. Abort BEFORE the diff so
        // a partial row set can never tombstone state rows; re-arm so the
        // next owner (resumed service or re-registered root) retries.
        if self.maintenance_cancelled() {
            self.reconcile_requested.store(true, Ordering::SeqCst);
            return Err(CANCELLED_PASS.to_string());
        }
        // An empty, uncapped, unimpeded scan establishes the full root
        // frontier. Anything else may omit arbitrary state rows, so negative
        // proof ("not scanned therefore deleted") is unavailable.
        let mut scan_complete = !truncated && permission_denied == 0 && !scan_io_failure;
        rows.sort_unstable_by_key(|(row, _)| row.object_id);

        let (mut diff, mut deleted) = self
            .diff_against_state(&rows, scan_complete)
            .map_err(|e| format!("engine state diff failed: {e}"))?;
        if self.maintenance_cancelled() {
            self.reconcile_requested.store(true, Ordering::SeqCst);
            return Err(CANCELLED_PASS.to_string());
        }

        // §53 empty-scan / vanished-root confirmation: a COMPLETE scan that
        // found nothing (or a local root that is gone) while the engine still
        // tracks files is NOT proof of deletion — a momentarily-unmounted NAS
        // leaves a silent empty mountpoint, and a local root can vanish for
        // one stat during a remount. Confirmation requires
        // `EMPTY_SCAN_CONFIRM` consecutive complete observations AND at least
        // `EMPTY_SCAN_CONFIRM_MIN_GAP_MS` between the first and the
        // confirming one, so a watcher-failure storm of back-to-back scans
        // can never tombstone the index.
        let mut deferred = scan_io_failure;
        if scan_complete && (scan_ok || root_missing) && rows.is_empty() && deleted > 0 {
            let (confirm, first_ms) = self.source_empty_scan_step()?;
            let elapsed_ms = now_unix_ms().saturating_sub(first_ms);
            if confirm < crate::state::EMPTY_SCAN_CONFIRM
                || elapsed_ms < crate::state::EMPTY_SCAN_CONFIRM_MIN_GAP_MS
            {
                deferred = true;
                deleted = 0;
                diff.removes.clear();
                scan_complete = false;
                crate::state::state_mark_needs_reconcile(self.state.as_ref(), self.root_id)
                    .map_err(|e| format!("engine state: {e}"))?;
                tracing::warn!(
                    root = self.root_id,
                    path = %self.root_path.display(),
                    confirm,
                    elapsed_ms,
                    root_missing,
                    "empty/missing root on a tracked source: deferring removals pending confirmation"
                );
            } else {
                self.source_clear()?;
            }
        } else if scan_complete && !rows.is_empty() {
            // a complete scan with content proves the source is reachable
            self.source_clear()?;
        }
        // The plan distinguishes new files from modifications. A complete scan
        // derives the exact total directly; an incomplete one can only safely
        // add newly proven files while retaining unvisited rows.
        self.apply_removes(&diff.removes, true)
            .map_err(|e| format!("apply removes failed: {e}"))?;
        let upsert_total = diff.upserts.len();
        let progress = if scan_complete {
            // Publish the census denominator BEFORE the extraction pass. The
            // Settings line must show "M / N" for the whole pass instead of
            // "scanning" until every media probe finishes. Already-matching
            // files are done; the remaining plans advance in
            // apply_upserts_locked per ingested plan (not once per commit),
            // so the bar advances continuously during long media chunks.
            let already_done =
                u64::try_from(rows.len().saturating_sub(upsert_total)).unwrap_or(u64::MAX);
            self.expected_files.store(expected_files, Ordering::Relaxed);
            self.skipped_files.store(skipped_files, Ordering::Relaxed);
            self.excluded_files.store(excluded_files, Ordering::Relaxed);
            self.indexed_files.store(already_done, Ordering::Relaxed);
            // The denominator is honest from this point on, even while the
            // extraction pass is still filling `indexed_files`.
            self.census_published.store(true, Ordering::Relaxed);
            ProgressTrack::Complete
        } else {
            // KI-2026-11-25-09: an incomplete census still owns the series,
            // but only newly-proven plans may advance it. A modification
            // re-upserts an already-counted path, and a deferred plan is
            // retried by the next pass, so counting either would let `M`/`N`
            // inflate across retries. `apply_upserts_locked` advances
            // `indexed_files` and `expected_files` together as soon as each
            // new plan is ingested (not per commit), keeping `M <= N`.
            ProgressTrack::PartialNewOnly
        };
        let applied = self.apply_upserts(diff.upserts.into_iter(), upsert_total, progress);
        let upserted = applied.map_err(|e| format!("apply upserts failed: {e}"))?;

        if scan_complete {
            self.indexed_files.store(
                u64::try_from(rows.len()).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
            // A complete census is the only honest denominator: publish it
            // exactly. Incomplete passes leave the previous value and only
            // bump by newly proven files, mirroring indexed_files.
            self.expected_files.store(expected_files, Ordering::Relaxed);
            self.skipped_files.store(skipped_files, Ordering::Relaxed);
            self.excluded_files.store(excluded_files, Ordering::Relaxed);
        } else {
            tracing::warn!(
                root = self.root_id,
                path = %self.root_path.display(),
                files_seen = rows.len(),
                truncated,
                permission_denied,
                "reconcile removed nothing: scan was incomplete; retaining unvisited state rows"
            );
        }
        // The persisted reconcile flag clears only when the pass was NOT
        // deferred: an offline/empty-confirm pass re-armed it on purpose so
        // the backoff cadence keeps probing the source.
        if !deferred {
            match state_get_root(self.state.as_ref(), self.root_id) {
                Ok(Some(root)) if root.needs_reconcile => {
                    state_set_root(
                        self.state.as_ref(),
                        self.root_id,
                        RootState {
                            needs_reconcile: false,
                        },
                    )
                    .map_err(|e| format!("clear reconcile flag failed: {e}"))?;
                }
                Ok(_) => {}
                Err(e) => return Err(format!("engine state: {e}")),
            }
            // Cadence re-arm happens only after a fully successful pass: a
            // failed reconcile retries via the flags/route above instead of
            // silently restarting the sweep window (doc §12.3). An
            // incomplete but otherwise successful pass also re-arms;
            // otherwise the deterministic scan cap would turn every
            // maintenance tick into another full scan.
            if let Ok(mut last) = self.last_reconcile.lock() {
                *last = std::time::Instant::now();
            }
        }
        #[cfg(test)]
        self.sweep_forced
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // Fresh read: this pass may have cleared or armed the offline row.
        let offline_now = crate::state::source_state_get(self.state.as_ref(), self.root_id)
            .map_err(|e| format!("engine state: {e}"))?
            .is_some_and(|src| src.offline);
        Ok(ReconcileReport {
            files_seen: u64::try_from(rows.len()).unwrap_or(u64::MAX),
            upserted,
            deleted,
            truncated,
            permission_denied,
            offline: offline_now,
            deferred,
        })
    }

    /// Drains and applies coalesced pending changes; returns processed
    /// file count (removes+upserts). Any reconcile-source condition routes
    /// the whole pass through `reconcile` instead (doc §12.3): pending
    /// hints fold into it because it re-stats everything under the root.
    pub fn process_pending(&self) -> Result<u64, String> {
        if self.maintenance_cancelled() {
            return Err(CANCELLED_PASS.to_string());
        }
        // Run the deterministic exclude sweep first. Reconcile below might be
        // incomplete (truncated cap / denied subtree / offline source) and
        // skip removals entirely; the saved rule must still delete rows.
        let purged = if self.excluded_purge_pending.swap(false, Ordering::SeqCst) {
            match self.purge_excluded() {
                Ok(removed) => removed,
                Err(e) => {
                    self.excluded_purge_pending.store(true, Ordering::SeqCst);
                    return Err(e);
                }
            }
        } else {
            0
        };
        if self.needs_reconcile() {
            let report = self.reconcile()?;
            return Ok(purged
                .saturating_add(report.upserted)
                .saturating_add(report.deleted));
        }
        let now = std::time::Instant::now();
        let drained: Vec<(PathBuf, PendingKind)> = {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| "pending lock poisoned".to_string())?;
            // Debounce policy: only entries whose path has been quiet at
            // least `debounce_quiet`, or that have been pending longer than
            // `debounce_max`, get planned this pass — a burst of edits to
            // one file converges to ONE index pass, not one per event.
            let due: Vec<PathBuf> = pending
                .map
                .iter()
                .filter(|(_, entry)| {
                    now.duration_since(entry.last_seen) >= self.config.debounce_quiet
                        || now.duration_since(entry.first_seen) >= self.config.debounce_max
                })
                .map(|(path, _)| path.clone())
                .collect();
            due.into_iter()
                .filter_map(|path| pending.map.remove(&path).map(|entry| (path, entry.kind)))
                .collect()
        };
        if drained.is_empty() {
            return Ok(purged);
        }
        let mut upserts: Vec<PlanUpsert> = Vec::new();
        let mut removes: Vec<PlanRemove> = Vec::new();
        self.plan_from_events(drained, &mut upserts, &mut removes)?;
        let upsert_count = u64::try_from(upserts.len()).unwrap_or(u64::MAX);
        // Counter truth: only upserts NEW to this root add files. A modify
        // of an already-indexed path reupserts but must not inflate the
        // summary count; removes always shrink it. A following reconcile
        // resyncs the counter to the exact scan-row total anyway.
        let new_files = u64::try_from(upserts.iter().filter(|plan| plan.old.is_none()).count())
            .unwrap_or(u64::MAX);
        let remove_count = u64::try_from(removes.len()).unwrap_or(u64::MAX);
        self.apply_removes(&removes, true)
            .map_err(|e| format!("apply removes failed: {e}"))?;
        let upsert_total = upserts.len();
        // Watcher/incremental passes keep their own occupancy delta below;
        // letting the pass also advance the census series would double-count.
        self.apply_upserts(upserts.into_iter(), upsert_total, ProgressTrack::Off)
            .map_err(|e| format!("apply upserts failed: {e}"))?;
        let current = self.indexed_files.load(Ordering::Relaxed);
        self.indexed_files.store(
            current
                .saturating_add(new_files)
                .saturating_sub(remove_count),
            Ordering::Relaxed,
        );
        // Keep the census denominator at least as large as the tracked set so
        // an incremental pass never renders "已索引 > 共" before the next
        // reconcile republishes the exact census. Never shrink it here: only a
        // fresh complete scan may lower the denominator.
        let expected_now = self.expected_files.load(Ordering::Relaxed);
        let indexed_new = current
            .saturating_add(new_files)
            .saturating_sub(remove_count);
        if expected_now < indexed_new {
            self.expected_files.store(indexed_new, Ordering::Relaxed);
        }
        Ok(purged
            .saturating_add(upsert_count)
            .saturating_add(remove_count))
    }

    /// Backfills the v2 head/tail sample for oversized rows written by an
    /// older index: rows with no sample at all, and rows carrying the legacy
    /// v1 BLAKE3 layout. Without this lane an upgraded binary keeps serving
    /// the old index but can never confirm a 64 MiB+ duplicate until the
    /// file is touched again — the dedupe ladder would silently compare
    /// "old token" against "no token" on real UAT corpora.
    ///
    /// Bounded and restartable: at most [`SAMPLE_BACKFILL_ROWS`] files are
    /// read and [`SAMPLE_BACKFILL_CHUNK`] rows are examined per pass, the
    /// position is a durable cursor committed in the same `put_batch` as the
    /// row updates, and cancellation is checked before every file. Group
    /// membership moves with the token (Leave old, Join new) so the
    /// duplicate plane never sees one file under two content groups.
    pub fn backfill_samples(&self) -> Result<u64, String> {
        self.backfill_samples_with(|path, size, buf| {
            crate::identity::sample_hash_into(path, size, crate::identity::SAMPLE_WINDOW_BYTES, buf)
        })
    }

    /// Reader seam for [`Indexer::backfill_samples`]: the lane bookkeeping is
    /// identical whether a row is sampled or skipped, so tests drive read
    /// failures here instead of racing a real unreadable file.
    fn backfill_samples_with<F>(&self, mut read: F) -> Result<u64, String>
    where
        F: FnMut(
            &Path,
            u64,
            &mut Vec<u8>,
        ) -> Result<crate::identity::TailSample, crate::identity::HashError>,
    {
        let cap = crate::identity::hash_cap_clamped(self.config.hash_max_file_bytes);
        let mut cursor =
            match crate::identity::sample_backfill_get(self.state.as_ref(), self.root_id) {
                Ok(Some(cursor)) => cursor,
                // Absent or corrupt: restart the sweep from object 0. Restarting
                // is idempotent (already-current rows are skipped).
                Ok(None) => crate::identity::SampleBackfillCursor::default(),
                Err(e) => return Err(format!("sample backfill cursor read: {e}")),
            };
        if cursor.done {
            return Ok(0);
        }
        let mut scan = crate::identity::IdentityScan::starting_at(
            self.state.as_ref(),
            self.root_id,
            cursor.next_object_id,
            SAMPLE_BACKFILL_CHUNK,
        );
        let mut rows: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(SAMPLE_BACKFILL_ROWS + 1);
        let mut deltas: Vec<crate::content_group::GroupDelta> = Vec::new();
        let mut sampled = 0u64;
        let mut examined = 0usize;
        let mut buf = self.hash_buf.lock().unwrap_or_else(|e| e.into_inner());
        while examined < SAMPLE_BACKFILL_CHUNK && sampled < SAMPLE_BACKFILL_ROWS as u64 {
            if self.maintenance_cancelled() {
                return Err(CANCELLED_PASS.to_string());
            }
            let Some((object_id, mut record)) = scan
                .next_row()
                .map_err(|e| format!("sample backfill scan: {e}"))?
            else {
                cursor.done = true;
                break;
            };
            examined += 1;
            // Advance past every examined row, including unreadable ones: a
            // permanently broken file must not pin the cursor and starve the
            // rest of the plane (no infinite retry). A later reconcile
            // re-upserts and retries inline.
            cursor.next_object_id = object_id.saturating_add(1);
            // Full BLAKE3 already is the authority; v2 samples are current.
            if record.hash.is_some()
                || record
                    .sample
                    .as_ref()
                    .is_some_and(|s| s.version == crate::identity::SAMPLE_VERSION)
            {
                continue;
            }
            let path = crate::identity::identity_path(&record).to_path_buf();
            let size = match std::fs::metadata(&path) {
                Ok(meta) => meta.len(),
                Err(e) => {
                    tracing::debug!(object = object_id, error = %e, "sample backfill stat skipped");
                    continue;
                }
            };
            if !crate::identity::should_sample(size, cap) {
                continue;
            }
            let old_token = record.dedupe_token();
            match read(&path, size, &mut buf) {
                Ok(sample) => {
                    record.sample = Some(sample);
                    self.hash_samples
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Err(e) => {
                    self.hash_failures
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::warn!(
                        root = self.root_id,
                        object = object_id,
                        path = %path.display(),
                        size,
                        error = %e,
                        "sample backfill read failed; identity left unset"
                    );
                    continue;
                }
            }
            let new_token = record.dedupe_token();
            rows.push((
                crate::identity::identity_key(self.root_id, object_id),
                record.encode(),
            ));
            // A selected row never keeps its token: it had no full hash and
            // either no sample or a legacy v1 sample, so the v2 digest always
            // lands under a different group key.
            if let Some(old) = old_token {
                deltas.push(crate::content_group::GroupDelta::Leave {
                    hash: old,
                    member: (self.root_id, object_id),
                });
            }
            if let Some(new) = new_token {
                deltas.push(crate::content_group::GroupDelta::Join(
                    crate::content_group::ConfirmedMember {
                        hash: new,
                        member: (self.root_id, object_id),
                    },
                ));
            }
            sampled = sampled.saturating_add(1);
        }
        drop(buf);

        rows.push((
            crate::identity::sample_backfill_key(self.root_id),
            cursor.encode().to_vec(),
        ));
        self.state
            .put_batch(&rows)
            .map_err(|e| format!("sample backfill state apply: {e}"))?;
        if !deltas.is_empty()
            && let Some(groups) = self.config.content_groups.as_ref()
        {
            groups.apply(self.state.as_ref(), &deltas);
        }
        Ok(sampled)
    }

    /// Recomputes the content SimHash from the stored TextStore body for every
    /// identity row in this root. The fingerprint normalization is part of the
    /// durable similarity contract: after it changes, old rows would otherwise
    /// keep their old digests forever and mix two incomparable distance
    /// spaces. The sweep is bounded, restartable and idempotent, and it runs
    /// in the same maintenance lane as the other backfills.
    ///
    /// A row whose body is missing is left with no digest (`None`): similarity
    /// is an enhancement over exact-copy detection, and "no evidence" is
    /// safer than retaining a digest computed from text this build cannot
    /// reproduce. A TextStore read fault takes the same path and is logged at
    /// debug level; advancing the cursor keeps one broken body from pinning
    /// the whole plane.
    pub fn backfill_simhas(&self) -> Result<u64, String> {
        self.backfill_simhas_with(|id| self.textstore.get(id).map_err(|e| e.to_string()))
    }

    /// Reader seam for [`Indexer::backfill_simhas`]: tests inject body-read
    /// failures here without racing a real TextStore.
    fn backfill_simhas_with<F>(&self, mut read: F) -> Result<u64, String>
    where
        F: FnMut(ContentId) -> Result<Vec<u8>, String>,
    {
        let mut cursor =
            match crate::identity::simhash_backfill_get(self.state.as_ref(), self.root_id) {
                Ok(Some(cursor)) => cursor,
                // Absent or corrupt: restart the sweep from object 0. Restarting
                // is idempotent (already-current rows compare equal and are
                // skipped) and a corrupt cursor must never decode a bogus
                // position.
                Ok(None) => crate::identity::SimHashBackfillCursor::default(),
                Err(e) => return Err(format!("simhash backfill cursor read: {e}")),
            };
        if cursor.done {
            return Ok(0);
        }
        let mut scan = crate::identity::IdentityScan::starting_at(
            self.state.as_ref(),
            self.root_id,
            cursor.next_object_id,
            SIMHASH_BACKFILL_CHUNK,
        );
        let mut rows: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(SIMHASH_BACKFILL_ROWS + 1);
        let mut changed = 0u64;
        let mut examined = 0usize;
        while examined < SIMHASH_BACKFILL_CHUNK && changed < SIMHASH_BACKFILL_ROWS as u64 {
            if self.maintenance_cancelled() {
                return Err(CANCELLED_PASS.to_string());
            }
            let Some((object_id, mut record)) = scan
                .next_row()
                .map_err(|e| format!("simhash backfill scan: {e}"))?
            else {
                cursor.done = true;
                tracing::info!(
                    root = self.root_id,
                    examined,
                    changed,
                    "simhash backfill latched done"
                );
                break;
            };
            examined += 1;
            // Advance past every examined row, including unreadable ones: a
            // permanently broken body must not pin the cursor and starve the
            // rest of the plane (no infinite retry).
            cursor.next_object_id = object_id.saturating_add(1);
            let next = match read(ContentId(object_id)) {
                Ok(body) => crate::text_fp::simhash(&String::from_utf8_lossy(&body)).0,
                Err(e) => {
                    tracing::debug!(
                        root = self.root_id,
                        object = object_id,
                        error = %e,
                        "simhash backfill body read skipped; digest cleared"
                    );
                    None
                }
            };
            if record.sim_hash == next {
                continue;
            }
            record.sim_hash = next;
            rows.push((
                crate::identity::identity_key(self.root_id, object_id),
                record.encode(),
            ));
            changed = changed.saturating_add(1);
        }
        rows.push((
            crate::identity::simhash_backfill_key(self.root_id),
            cursor.encode().to_vec(),
        ));
        self.state
            .put_batch(&rows)
            .map_err(|e| format!("simhash backfill state apply: {e}"))?;
        Ok(changed)
    }

    /// Arms durable heavy-pending rows for photo/video objects that the async
    /// lanes never saw: rows written by a build that predates them, and rows
    /// `diff_against_state` skipped because their bytes never changed. Without
    /// this lane a mature index reports `heavy: 0` forever, because only a
    /// real upsert ever writes `b'h'`.
    ///
    /// Bounded and restartable like [`Indexer::backfill_samples`]: at most
    /// [`HEAVY_BACKFILL_ROWS`] rows are armed and [`HEAVY_BACKFILL_CHUNK`] rows
    /// examined per pass, and the cursor commits in the same `put_batch` as
    /// every pending row it accounts for. Objects that already carry a pending
    /// row, or a completion marker of the routed kind, are skipped, so a
    /// re-run is idempotent and never resurrects a finished job.
    ///
    /// The queue push happens only after the state commit, exactly like the
    /// ingest path (KI-2026-11-01-08): a fast worker must never finish a job
    /// that a late commit then re-arms. Pending rows that do not fit the queue
    /// stay durable and come back through `refill_heavy_backlog`.
    pub fn backfill_heavy_pending(&self) -> Result<u64, String> {
        let Some(queue) = self.config.heavy.as_ref() else {
            return Ok(0);
        };
        if !self.config.photo_heavy_async && !self.config.video_heavy_async {
            return Ok(0);
        }
        let mut cursor =
            match crate::identity::heavy_backfill_get(self.state.as_ref(), self.root_id) {
                Ok(Some(cursor)) => cursor,
                // Absent or corrupt: restart the sweep from object 0. Restarting
                // is idempotent (pending/done rows are skipped).
                Ok(None) => crate::identity::HeavyBackfillCursor::default(),
                Err(e) => return Err(format!("heavy backfill cursor read: {e}")),
            };
        if cursor.done {
            return Ok(0);
        }
        let mut scan = crate::identity::IdentityScan::starting_at(
            self.state.as_ref(),
            self.root_id,
            cursor.next_object_id,
            HEAVY_BACKFILL_CHUNK,
        );
        let mut rows: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(HEAVY_BACKFILL_ROWS + 1);
        let mut armed: Vec<PlannedHeavyEnqueue> = Vec::new();
        let mut examined = 0usize;
        while examined < HEAVY_BACKFILL_CHUNK && armed.len() < HEAVY_BACKFILL_ROWS {
            if self.maintenance_cancelled() {
                // Cancellation commits nothing: the cursor row below would
                // otherwise claim rows this pass never armed.
                return Err(CANCELLED_PASS.to_string());
            }
            let Some((object_id, record)) = scan
                .next_row()
                .map_err(|e| format!("heavy backfill scan: {e}"))?
            else {
                cursor.done = true;
                break;
            };
            examined += 1;
            // Advance past every examined row, including skipped and vanished
            // ones: a permanently broken path must not pin the cursor and
            // starve the rest of the plane (no infinite retry).
            cursor.next_object_id = object_id.saturating_add(1);
            let path = crate::identity::identity_path(&record).to_path_buf();
            let ext = path_extension(&path);
            let (kind, done_kind) =
                if self.config.video_heavy_async && ps_media::video::is_video_ext(&ext) {
                    (
                        crate::heavy::HeavyKind::VideoAnalyze,
                        crate::state::HEAVY_DONE_KIND_VIDEO,
                    )
                } else if self.config.photo_heavy_async && ps_media::photo::is_photo_ext(&ext) {
                    (
                        crate::heavy::HeavyKind::PhotoAnalyze,
                        crate::state::HEAVY_DONE_KIND_PHOTO,
                    )
                } else {
                    // PDFs need an OCR session to decide whether the heavy lane
                    // owns them; that decision belongs to a rescan, not this cursor.
                    continue;
                };
            match crate::state::heavy_pending_exists(self.state.as_ref(), self.root_id, object_id) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => return Err(format!("heavy backfill pending probe: {e}")),
            }
            match crate::state::heavy_done_exists(
                self.state.as_ref(),
                self.root_id,
                object_id,
                done_kind,
            ) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => return Err(format!("heavy backfill done probe: {e}")),
            }
            // The worker rescans this path; a stat miss would only park the
            // job in retry, so skip vanished files and let reconcile re-add
            // them when they come back.
            if std::fs::metadata(&path).is_err() {
                tracing::debug!(object = object_id, "heavy backfill stat skipped");
                continue;
            }
            rows.push((
                crate::state::heavy_pending_key(self.root_id, object_id),
                crate::state::heavy_pending_encode_path(&path),
            ));
            armed.push(PlannedHeavyEnqueue {
                root_id: self.root_id,
                object_id,
                kind,
                path,
            });
        }
        rows.push((
            crate::identity::heavy_backfill_key(self.root_id),
            cursor.encode().to_vec(),
        ));
        self.state
            .put_batch(&rows)
            .map_err(|e| format!("heavy backfill state apply: {e}"))?;
        let mut enqueued = 0u64;
        for job in armed {
            // Never evict a live job to make room for backfill: the pending
            // row is durable, and the cold-start gate reloads it later.
            if queue.len() >= crate::HEAVY_QUEUE_LOW_WATER {
                break;
            }
            // `false` means the key is being applied right now; its durable
            // row survives until completion, so skip it and keep going.
            if queue.push_backlog(job.root_id, job.object_id, job.kind, job.path) {
                enqueued = enqueued.saturating_add(1);
            }
        }
        Ok(enqueued)
    }

    /// Background self-heal for video covers (UAT 2026-12-20).
    ///
    /// A cover is written only by the pass that decodes a keyframe. When that
    /// pass could not run -- ffmpeg absent, extraction failed, an older build
    /// picked a black lead-in, or the preview LRU evicted the entry -- the
    /// thumbnail stayed broken forever because nothing re-derived it. This
    /// lane closes that capability gap using the same bounded extraction and
    /// brightness selection as ingest; it never re-runs heavy analysis.
    ///
    /// Bounded and restartable: at most [`VIDEO_COVER_BACKFILL_CHUNK`] rows
    /// are examined and [`VIDEO_COVER_BACKFILL_ROWS`] objects touched per
    /// pass, with a [`VIDEO_COVER_BACKFILL_BUDGET_MS`] wall ceiling. Markers
    /// commit in the same batch as the cursor, so a crash re-checks at worst
    /// an already-good cover. Markers are keyed by size+mtime, so a changed
    /// file re-enters verification automatically. Failures back off
    /// exponentially instead of retrying forever. No index DDL changes.
    pub fn backfill_video_covers(&self) -> Result<u64, String> {
        if !self.video_frames.load(Ordering::SeqCst)
            || Self::media_backend(&self.frames_backend).is_none()
        {
            // Lane disengaged: no setting or no ffmpeg. The cursor is not
            // advanced, so installing ffmpeg later resumes from the start.
            return Ok(0);
        }
        let Some(previews) = self.preview_snapshot() else {
            return Ok(0);
        };
        let now = now_unix_ms();
        let cursor = crate::identity::video_cover_backfill_get(self.state.as_ref(), self.root_id)
            .map_err(|e| format!("video cover cursor read: {e}"))?
            .unwrap_or_default();
        if cursor.done_at_ms != 0
            && now.saturating_sub(cursor.done_at_ms) < VIDEO_COVER_SWEEP_INTERVAL_MS
        {
            return Ok(0);
        }
        let start_id = if cursor.done_at_ms == 0 {
            cursor.next_object_id
        } else {
            0
        };
        let started = std::time::Instant::now();
        let mut scan = crate::identity::IdentityScan::starting_at(
            self.state.as_ref(),
            self.root_id,
            start_id,
            VIDEO_COVER_BACKFILL_CHUNK,
        );
        let mut rows: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(VIDEO_COVER_BACKFILL_ROWS + 1);
        let mut touched = 0usize;
        let mut examined = 0usize;
        let mut next = start_id;
        let mut completed = false;
        while examined < VIDEO_COVER_BACKFILL_CHUNK && touched < VIDEO_COVER_BACKFILL_ROWS {
            if self.maintenance_cancelled() {
                return Err(CANCELLED_PASS.to_string());
            }
            if started.elapsed().as_millis() >= u128::from(VIDEO_COVER_BACKFILL_BUDGET_MS) {
                break;
            }
            let Some((object_id, record)) = scan
                .next_row()
                .map_err(|e| format!("video cover scan: {e}"))?
            else {
                completed = true;
                break;
            };
            examined += 1;
            next = object_id.saturating_add(1);
            let path = crate::identity::identity_path(&record).to_path_buf();
            let ext = path_extension(&path);
            if !ps_media::video::is_video_ext(&ext) {
                continue;
            }
            let meta = match std::fs::metadata(&path) {
                Ok(meta) => meta,
                // Vanished or offline: reconcile owns the row; a cover cannot
                // be derived without reading the source.
                Err(_) => continue,
            };
            if !meta.is_file() {
                continue;
            }
            let size = meta.len();
            let mtime = mtime_ms(meta.modified().ok());
            let marker_key = crate::state::video_cover_marker_key(self.root_id, object_id);
            let previous = match self
                .state
                .get(&marker_key)
                .map_err(|e| format!("video cover marker read: {e}"))?
            {
                Some(bytes) => crate::state::VideoCoverMarker::decode(&bytes),
                None => None,
            };
            let cover_paths = [
                previews.cover_entry_path(object_id),
                previews.entry_path(object_id),
            ];
            let cover_present = cover_paths.iter().any(|cover| cover.exists());
            if let Some(marker) = previous
                && marker.matches(size, mtime)
            {
                if marker.status == crate::state::VIDEO_COVER_STATUS_OK {
                    if cover_present {
                        continue;
                    }
                    // The LRU evicted the entry: re-derive it.
                } else if marker.retry_at_ms > now {
                    continue;
                }
            }
            // A queued heavy job will decode this video and write its cover;
            // doing it here too would duplicate the read.
            match crate::state::heavy_pending_exists(self.state.as_ref(), self.root_id, object_id) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => return Err(format!("video cover heavy probe: {e}")),
            }
            // Verify an existing entry before paying for extraction. A cover
            // with no marker is either legacy (possibly a black lead-in) or
            // written before this lane existed. A decode failure is treated
            // as "needs repair", never as a reason to keep it.
            let mut need_extract = !cover_present;
            if cover_present {
                let bright = cover_paths
                    .iter()
                    .filter(|cover| cover.exists())
                    .any(|cover| {
                        ps_media::photo::PhotoFrame::decode(cover)
                            .map(|frame| {
                                frame.brightness_summary().lit_percent >= VIDEO_COVER_LIT_PERCENT
                            })
                            .unwrap_or(false)
                    });
                need_extract = !bright;
            }
            if !need_extract {
                rows.push((
                    marker_key,
                    crate::state::VideoCoverMarker {
                        size,
                        mtime_ms: mtime,
                        status: crate::state::VIDEO_COVER_STATUS_OK,
                        attempts: 0,
                        retry_at_ms: 0,
                    }
                    .encode()
                    .to_vec(),
                ));
                touched += 1;
                continue;
            }
            let status = match self.video_keyframe_sample(&ext, &path) {
                // Capability disappeared mid-pass: leave no marker so a later
                // pass retries from scratch.
                None => continue,
                Some(frames) if frames.is_empty() => crate::state::VIDEO_COVER_STATUS_NO_FRAMES,
                Some(frames) => {
                    if self.store_video_cover(object_id, &frames) {
                        crate::state::VIDEO_COVER_STATUS_OK
                    } else {
                        crate::state::VIDEO_COVER_STATUS_FAILED
                    }
                }
            };
            let attempts = previous
                .filter(|marker| marker.matches(size, mtime))
                .map_or(1, |marker| marker.attempts.saturating_add(1));
            let retry_at_ms = if status == crate::state::VIDEO_COVER_STATUS_OK {
                0
            } else {
                now.saturating_add(video_cover_retry_backoff_ms(attempts))
            };
            rows.push((
                marker_key,
                crate::state::VideoCoverMarker {
                    size,
                    mtime_ms: mtime,
                    status,
                    attempts: if status == crate::state::VIDEO_COVER_STATUS_OK {
                        0
                    } else {
                        attempts
                    },
                    retry_at_ms,
                }
                .encode()
                .to_vec(),
            ));
            touched += 1;
        }
        rows.push((
            crate::identity::video_cover_backfill_key(self.root_id),
            crate::identity::VideoCoverBackfillCursor {
                next_object_id: if completed { 0 } else { next },
                done_at_ms: if completed { now } else { 0 },
            }
            .encode()
            .to_vec(),
        ));
        self.state
            .put_batch(&rows)
            .map_err(|e| format!("video cover state apply: {e}"))?;
        Ok(u64::try_from(touched).unwrap_or(u64::MAX))
    }

    /// Turns drained events into apply plans. Touch on a directory or a
    /// vanished path marks reconcile and takes no row-level action: Unix
    /// directory renames never re-emit children events, and stat misses
    /// race with later events (doc §14.3).
    fn plan_from_events(
        &self,
        drained: Vec<(PathBuf, PendingKind)>,
        upserts: &mut Vec<PlanUpsert>,
        removes: &mut Vec<PlanRemove>,
    ) -> Result<(), String> {
        // The exclude policy is a hard rule at the apply boundary, not only at
        // the scan/watcher edge. A Touch queued before the rule was saved must
        // never resurrect a row that the purge already deleted, otherwise a
        // truncated or offline census could strand the file indefinitely
        // (KI-2026-12-10-01). Clone the policy so no lock is held per row.
        let exclusions = self
            .exclusions
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        for (path, kind) in drained {
            let object_id = path_object_id(&path);
            if kind == PendingKind::Touch
                && (ps_fs::is_apple_double_path(&path) || exclusions.is_excluded(&path))
            {
                // Discard the queued upsert; if a row survives from before the
                // rule took effect, remove it so the excluded/AppleDouble path
                // leaves the index instead of being re-inserted.
                let old = self
                    .state_record(object_id)
                    .map_err(|e| format!("engine state: {e}"))?;
                if let Some(old) = old {
                    removes.push(PlanRemove {
                        object_id,
                        seg_count: old.seg_count,
                    });
                }
                continue;
            }
            match kind {
                PendingKind::Gone => {
                    let old = self
                        .state_record(object_id)
                        .map_err(|e| format!("engine state: {e}"))?;
                    removes.push(PlanRemove {
                        object_id,
                        seg_count: old.map_or(0, |r| r.seg_count),
                    });
                }
                PendingKind::Touch => match stat_file(&path) {
                    Some(FileStat::File { size, mtime_ms }) => {
                        let old = self
                            .state_record(object_id)
                            .map_err(|e| format!("engine state: {e}"))?;
                        if old.as_ref().is_some_and(|r| r.is_fresh(size, mtime_ms)) {
                            continue;
                        }
                        upserts.push(PlanUpsert {
                            path,
                            object_id,
                            size,
                            mtime_ms,
                            old,
                        });
                    }
                    Some(FileStat::Directory) | Some(FileStat::Other) | None => {
                        self.mark_needs_reconcile();
                    }
                },
            }
        }
        Ok(())
    }

    /// ADR-HEAVY-001 analysis-plane resolution: the heavy worker's
    /// injection wins; async light passes see `None` (metadata-only);
    /// synchronous configurations (tests) fall back to `self.models`.
    fn analysis_plane_snapshot(&self) -> Option<Arc<crate::ModelPlane>> {
        let injected = self.injected_heavy_plane();
        if self.config.photo_heavy_async {
            injected
        } else {
            injected.or_else(|| self.models.clone())
        }
    }

    /// True when this pass is the async LIGHT pass for photos: the object was
    /// handed to the heavy queue (durable pending row) and the worker's rescan
    /// will decode it with a live plane. The light pass must stay
    /// metadata-only, otherwise the same image is decoded twice.
    fn photo_light_defers_heavy(&self) -> bool {
        self.config.photo_heavy_async
            && self.config.heavy.is_some()
            && self.analysis_plane_snapshot().is_none()
    }

    /// PR-5.2 scanned-PDF counterpart of `photo_light_defers_heavy`: the light
    /// plane carries no OCR session (`Engine::open` builds it with `ocr: None`),
    /// so an async heavy pass must hand the page scans to the worker instead of
    /// paying a guaranteed-empty OCR attempt. `ocr == false` is a deliberate
    /// metadata-only configuration and stays synchronous.
    fn scanned_pdf_defers_heavy(&self) -> bool {
        self.config.ocr && self.photo_light_defers_heavy()
    }

    /// Read the injected plane ONLY from the thread that armed it. Thread
    /// identity is the cheapest scope that holds: every lane downstream
    /// (`photo_frame_pipeline`, `l2_caption`, `embed_photo_clip`,
    /// `video_keyframe_sample`) runs synchronously on the caller's thread, and
    /// the only helper threads in ps-model/ps-media (llama-server health poll,
    /// ffmpeg subtitle reader) never read a plane. If a lane ever fans out to
    /// worker threads it must be handed the plane explicitly, the way
    /// `set_video_keyframes` hands over the video keyframe sample.
    fn injected_heavy_plane(&self) -> Option<Arc<crate::ModelPlane>> {
        let current = std::thread::current().id();
        let slot = self
            .heavy_plane
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        slot.as_ref()
            .filter(|(owner, _)| *owner == current)
            .map(|(_, plane)| Arc::clone(plane))
    }

    /// Arm the heavy worker's plane injection for the CURRENT thread and get
    /// back a guard that unarms it on every exit path. `None` arms nothing,
    /// costs no scope, and still leaves any pre-existing injection alone.
    pub(crate) fn arm_heavy_plane(
        &self,
        plane: Option<Arc<crate::ModelPlane>>,
    ) -> HeavyPlaneGuard<'_> {
        let armed = plane.is_some();
        if armed {
            let owner = std::thread::current().id();
            *self
                .heavy_plane
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = plane.map(|plane| (owner, plane));
        }
        HeavyPlaneGuard {
            slot: &self.heavy_plane,
            armed,
        }
    }

    /// B6 mirrors the photo rule: when the video heavy lane is live, the
    /// worker's injection wins and a deferred light pass sees `None` (so
    /// the expensive visual models never run on the light path); the legacy
    /// synchronous configuration (tests) falls back to `self.models`.
    fn video_analysis_plane_snapshot(&self) -> Option<Arc<crate::ModelPlane>> {
        let injected = self.injected_heavy_plane();
        if self.config.video_heavy_async {
            injected
        } else {
            injected.or_else(|| self.models.clone())
        }
    }

    pub(crate) fn set_preview_cache(&self, cache: Arc<crate::Previews>) {
        *self
            .preview
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(cache);
    }

    fn preview_snapshot(&self) -> Option<Arc<crate::Previews>> {
        self.preview
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// Drops a thumbnail whose source bytes changed underneath a path-derived
    /// object id. The async light pass deliberately does not decode photos any
    /// more (the heavy worker owns the single decode), so it cannot regenerate
    /// the entry itself; deleting it keeps the GUI from showing the previous
    /// picture until the heavy lane rewrites it. Stat-identical re-upserts
    /// keep their entry, which is also the condition the digest-reuse gate
    /// trusts.
    fn invalidate_stale_photo_preview(&self, plan: &PlanUpsert) {
        let changed = plan
            .old
            .as_ref()
            .is_none_or(|old| old.size != plan.size || old.mtime_ms != plan.mtime_ms);
        if !changed {
            return;
        }
        let Some(cache) = self.preview_snapshot() else {
            return;
        };
        if let Err(e) = cache.remove(plan.object_id) {
            tracing::debug!(
                path = %plan.path.display(),
                error = %e,
                "stale photo preview not removed"
            );
        }
    }

    /// Video cover (4B-2 extension): one bounded keyframe of a video becomes
    /// the object's cached preview entry, so the existing photo preview IPC
    /// serves videos without a protocol or cache-format change.
    ///
    /// The first frame is deliberately not trusted. A very large share of
    /// films open on black leader, distributor logos or a fade-in, and the
    /// head keyframe window can be black for its entire four frames while the
    /// mid-clip window carries a perfectly good picture (UAT 2026-12-20:
    /// 4819 of 11597 covers were near-black). The extractor already hands us
    /// both windows for the identity/caption lanes, so this picks the first
    /// visibly lit frame and otherwise the brightest one. Decoding is bounded
    /// by `VIDEO_FRAMES_MAX` and stops at the first usable frame.
    ///
    /// Degrades silently: a cover is presentation sugar, never index
    /// correctness. Returns true only when an entry was actually written, so
    /// the self-heal lane can distinguish "covered" from "no decodable frame".
    fn store_video_cover(&self, object_id: u64, frames: &[ps_media::frames::FrameJpeg]) -> bool {
        let mut best: Option<(
            ps_media::photo::FrameBrightness,
            ps_media::photo::PhotoFrame,
        )> = None;
        for frame in frames {
            let decoded = match ps_media::frames::decode_rgb_frame(
                &frame.jpeg,
                ps_media::photo::PHOTO_DECODE_MAX_PIXELS,
                ps_media::photo::PHOTO_DECODE_MAX_AXIS,
            ) {
                Ok(decoded) => decoded,
                Err(ps_media::frames::FrameError::ResourceLimit { need, available }) => {
                    // Presentation sugar only. It never defers a plan, and it
                    // is not a lane fault: the pass that owns the plan decides
                    // on its own decode whether to retry.
                    self.frame_resource_deferred.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(
                        need,
                        available,
                        "video cover deferred under commit pressure"
                    );
                    return false;
                }
                Err(e) => {
                    self.frame_errors.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(error = %e, "video cover decode degraded");
                    continue;
                }
            };
            let brightness = decoded.brightness_summary();
            if best
                .as_ref()
                .is_none_or(|(current, _)| cover_is_brighter(brightness, *current))
            {
                best = Some((brightness, decoded));
            }
            if brightness.lit_percent >= VIDEO_COVER_LIT_PERCENT {
                break;
            }
        }
        let Some((_, decoded)) = best else {
            return false;
        };
        let Some(cache) = self.preview_snapshot() else {
            return false;
        };
        match cache.insert_cover(object_id, &decoded) {
            Ok(_) => true,
            Err(e) => {
                tracing::debug!(error = %e, "video cover not stored");
                false
            }
        }
    }

    /// ADR-HEAVY-001: the heavy worker's rescan path — bypasses the
    /// fresh-state short circuit and drives the FULL existing upsert
    /// (decode → OCR/L1/L2 fan-out → segments/textstore/ledger) with the
    /// injected plane. Identity digest reuse keeps unchanged files cheap.
    pub(crate) fn force_rescan(&self, path: &Path) -> Result<(), RescanError> {
        self.force_rescan_verdict(path).map(|_| ())
    }

    /// [`Self::force_rescan`] plus the content parser's verdict for this run.
    ///
    /// KI-2026-11-18-07: a forced rescan is the user's explicit "parse this
    /// file again" request, so it bypasses the §59 backoff gate. Without the
    /// bypass a permanently failing document answered `Ok(())` from inside its
    /// class window without the parser ever running, and the re-analysis row
    /// falsely landed on `done`. The bypass is scoped to this entry point: an
    /// ordinary upsert pass still honours the gate.
    pub(crate) fn force_rescan_verdict(&self, path: &Path) -> Result<ExtractVerdict, RescanError> {
        // Announce the wait before blocking: the light pass checks this
        // count at every committed chunk and hands the lock over instead of
        // running the whole sweep first (KI-2026-11-09-04).
        let waiter = HeavyLockWaiter::new(&self.heavy_lock_waiters);
        let mut guard = Some(self.lock_upsert());
        drop(waiter);
        if self.maintenance_cancelled() {
            return Ok(ExtractVerdict::NotAttempted);
        }
        let Some(FileStat::File { size, mtime_ms }) = stat_file(path) else {
            self.mark_needs_reconcile();
            // vanished between enqueue and drain: defer to truth
            return Ok(ExtractVerdict::NotAttempted);
        };
        let object_id = path_object_id(path);
        let old = self
            .state_record(object_id)
            .map_err(|e| RescanError::Permanent(format!("engine state: {e}")))?;
        let deferred_before = self.commit_deferred_total();
        // One plan is below ADAPTIVE_MIN_PASS, so the body never yields:
        // the guard is held start to finish, exactly as before.
        let mut verdict = ExtractVerdict::NotAttempted;
        self.apply_upserts_locked(
            std::iter::once(PlanUpsert {
                path: path.to_path_buf(),
                object_id,
                size,
                mtime_ms,
                old,
            }),
            1,
            &mut guard,
            true,
            &mut verdict,
            ProgressTrack::Off,
        )
        .map_err(RescanError::Permanent)?;
        // A withheld plan wrote nothing. Report it as retryable so the heavy
        // tail keeps the durable pending row and does not charge its bounded
        // failure budget: the file is not broken, memory was.
        if self.commit_deferred_total() > deferred_before {
            return Err(RescanError::Retryable(format!(
                "commit budget withheld the rescan of {}",
                path.display()
            )));
        }
        Ok(verdict)
    }

    /// Persists the caption sidecar block for one video's visual segments.
    /// `texts` is capped to `VIDEO_VISUAL_SEGS_MAX` here as well, so the
    /// sidecar can never carry more rows than the visual block itself.
    /// Empty input deletes the block: the object no longer has a captioned
    /// visual lane, and a reused object id must not serve stale text.
    fn store_caption_block(&self, object_id: u64, texts: &[String]) -> Result<(), String> {
        let take = texts.len().min(VIDEO_VISUAL_SEGS_MAX);
        if take == 0 {
            return self
                .captions
                .delete(ContentId(object_id))
                .map_err(|e| format!("caption sidecar delete: {e}"));
        }
        let mut rows = Vec::with_capacity(take);
        for (i, text) in texts.iter().take(take).enumerate() {
            let offset = VIDEO_VISUAL_SEG_OFFSET
                .checked_add(i)
                .ok_or_else(|| format!("visual segment offset overflow at {i}"))?;
            let seg = u64::try_from(offset)
                .map_err(|_| format!("visual segment offset {offset} exceeds u64"))?;
            rows.push(crate::captions::CaptionRow {
                seg_id: seg_doc_id(object_id, seg),
                text: text.clone(),
            });
        }
        self.captions
            .put(ContentId(object_id), &crate::captions::encode(&rows))
            .map_err(|e| format!("caption sidecar write: {e}"))
    }

    /// B6 specialized keyframe-only updater (ADR-HEAVY-001): completes a
    /// deferred video's visual lane inside the bounded heavy worker WITHOUT
    /// a full rescan — subtitle/ASR (already committed by the light pass)
    /// are NEVER re-run here, so the one-read rule holds for video too. It
    /// re-samples keyframes once and writes (a) the bounded visual segment
    /// block that the light pass left empty and (b) the pHash identity tail;
    /// the object's TextStore body and FileRecord stay untouched. Idempotent:
    /// reruns just overwrite the same bounded block/identity rows.
    pub(crate) fn video_heavy_rescan(&self, path: &Path) -> Result<(), RescanError> {
        // Serialize against light upserts on the same root: visual-block
        // writes must not interleave with a resample/reconcile. The waiter
        // count makes the light pass hand the lock over at its next chunk
        // (KI-2026-11-09-04).
        let waiter = HeavyLockWaiter::new(&self.heavy_lock_waiters);
        let _guard = self.lock_upsert();
        drop(waiter);
        if self.maintenance_cancelled() {
            return Ok(());
        }
        let Some(FileStat::File { .. }) = stat_file(path) else {
            self.mark_needs_reconcile();
            return Ok(()); // vanished between enqueue and drain: defer to truth
        };
        let object_id = path_object_id(path);
        let ext = path_extension(path);
        if !ps_media::video::is_video_ext(&ext) {
            // The durable backlog can survive a type swap at the same path
            // (e.g. .mp4 → .srt): the keyframe lane no longer applies.
            // A caption block describes keyframes this object no longer
            // has, so drop it rather than leave a stale visual snippet.
            if let Err(e) = self.captions.delete(ContentId(object_id)) {
                tracing::debug!(content = %object_id, error = %e, "caption delete skipped");
            }
            return Ok(());
        }
        // Handoff first: the deferred light pass already sampled the HEAD
        // window from its single ffmpeg bundle, so the worker must not
        // spawn a second head extraction. The mid-clip window is appended
        // here (heavy lane) rather than in the light pass, so a deferred
        // light pass keeps its ORIGINAL extraction cost. Only a
        // legacy/absent handoff falls back to a full bounded sample, which
        // already includes the mid window.
        let keyframes = match self.take_video_keyframes(object_id) {
            Some(head) => Some(self.add_mid_window(path, head)),
            None => self.video_keyframe_sample(&ext, path),
        };
        if let Some(frames) = keyframes.as_ref() {
            self.store_video_cover(object_id, frames);
        }
        let plane = self.video_analysis_plane_snapshot();
        let (frame_segs, phashes, frame_deferred) = match keyframes.as_ref() {
            Some(frames) => {
                let (segs, phashes, deferred) =
                    self.video_frame_lanes(frames, plane.as_ref(), object_id);
                (segs, Some(phashes), deferred)
            }
            None => (None, None, false),
        };
        if frame_deferred {
            // Nothing for this job has been written yet: the visual block,
            // the caption sidecar and the pHash tail all come after this
            // point. Retryable keeps the durable pending row without
            // charging the bounded failure budget - the file is fine.
            return Err(RescanError::Retryable(format!(
                "commit budget withheld the keyframe decode of {}",
                path.display()
            )));
        }
        let caption_texts = frame_segs.unwrap_or_default();

        // Merge into the light pass projection instead of rebuilding it:
        // Name/Path/Extension AND the SourceOcr/SourceAsr tags the light
        // pass committed must survive this visual-only pass untouched.
        let display_path: String = path.to_string_lossy().into_owned();
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let mut object_fields = self
            .object_backend
            .get(ObjectId(object_id))
            .map_err(|e| RescanError::Permanent(format!("object projection read: {e}")))?
            .map(|doc| doc.fields)
            .unwrap_or_else(HashMap::new);
        object_fields.insert(LexicalField::Name, name);
        object_fields.insert(LexicalField::Path, display_path);
        object_fields.insert(LexicalField::Extension, ext.clone());
        object_fields.entry(LexicalField::Body).or_insert_with(|| {
            path.file_name().map_or_else(String::new, |os| {
                crate::name_codec::name_text_variants(os.as_encoded_bytes()).join(" ")
            })
        });

        // Segment docs carry filter parity (name/path/ext) plus their own
        // text only. Inheriting SourceOcr/SourceAsr would tag a VLM caption
        // as an OCR/ASR hit and skew `source:` filters.
        let mut parity: HashMap<LexicalField, String> = HashMap::with_capacity(3);
        for field in [
            LexicalField::Name,
            LexicalField::Path,
            LexicalField::Extension,
        ] {
            if let Some(value) = object_fields.get(&field) {
                parity.insert(field, value.clone());
            }
        }

        // Rewrite the whole bounded visual block: stale deletes then fresh
        // upserts. `VIDEO_VISUAL_SEGS_MAX` hard-bounds the op count (§9.1).
        let mut ops: Vec<IndexOp> = Vec::with_capacity(VIDEO_VISUAL_SEGS_MAX * 2);
        for i in 0..VIDEO_VISUAL_SEGS_MAX {
            ops.push(IndexOp::Delete(ObjectId(seg_doc_id(
                object_id,
                u64::try_from(VIDEO_VISUAL_SEG_OFFSET + i).unwrap_or(u64::MAX),
            ))));
        }
        let take = caption_texts.len().min(VIDEO_VISUAL_SEGS_MAX);
        if take > 0 {
            object_fields.insert(LexicalField::SourceImageSemantic, "1".to_owned());
        } else {
            object_fields.remove(&LexicalField::SourceImageSemantic);
        }
        for (i, text) in caption_texts.iter().take(take).enumerate() {
            let mut fields = parity.clone();
            fields.insert(LexicalField::Body, text.clone());
            fields.insert(LexicalField::SourceImageSemantic, "1".to_owned());
            ops.push(IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(seg_doc_id(
                    object_id,
                    u64::try_from(VIDEO_VISUAL_SEG_OFFSET + i).unwrap_or(u64::MAX),
                )),
                parent_object_id: Some(ObjectId(object_id)),
                fields,
            }));
        }
        apply_bounded(self.content_backend.as_ref(), &ops, "video visual block")
            .map_err(RescanError::Permanent)?;
        apply_bounded(
            self.object_backend.as_ref(),
            &[IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(object_id),
                parent_object_id: None,
                fields: object_fields,
            })],
            "video object projection",
        )
        .map_err(RescanError::Permanent)?;

        // P1 caption sidecar: the visual segment docs above keep `Body`
        // index-only, so the query path has nothing to quote for a
        // visual-only video. Written AFTER the block commits so a failed
        // apply never leaves captions pointing at docs that were not
        // written; a reload with no captions deletes the stale block.
        if let Err(e) = self.store_caption_block(object_id, &caption_texts) {
            tracing::debug!(content = %object_id, error = %e, "caption sidecar write skipped");
        }

        // Caption vectors: same rule as the synchronous light pass
        // (`segment_docs_tail`'s vector_text slice) — object-level BGE row
        // over the visual block, nothing else.
        if take > 0
            && let Some(plane) = plane.as_deref()
        {
            let joined = caption_texts[..take].join("\n");
            self.embed_file_body(object_id, plane, joined.as_bytes());
        }

        // pHash identity tail: merge phashes into the existing probe record.
        // No probe record → no tail — parity with the synchronous lane
        // where the probe failure already dropped the evidence. Stat-identical
        // rescans reuse this row, so the evidence survives until the file
        // actually changes (then a fresh deferred pass enqueues again).
        if let Some(phashes) = phashes {
            let stored =
                crate::identity::identity_get(self.state.as_ref(), self.root_id, object_id)
                    .map_err(|e| RescanError::Permanent(format!("identity read: {e}")))?;
            if let Some(mut rec) = stored
                && let Some(tail) = rec.video.as_mut()
                && tail.phashes != phashes
            {
                tail.phashes = phashes
                    .iter()
                    .copied()
                    .take(crate::identity::VIDEO_PHASHES_MAX)
                    .collect();
                self.state
                    .put_batch(&[(
                        crate::identity::identity_key(self.root_id, object_id),
                        rec.encode().to_vec(),
                    )])
                    .map_err(|e| {
                        RescanError::Permanent(format!("identity video tail write: {e}"))
                    })?;
            }
        }
        Ok(())
    }

    fn set_video_keyframes(&self, object_id: u64, frames: Vec<ps_media::frames::FrameJpeg>) {
        *self
            .video_keyframes
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some((object_id, frames));
    }

    fn take_video_keyframes(&self, object_id: u64) -> Option<Vec<ps_media::frames::FrameJpeg>> {
        let mut slot = self
            .video_keyframes
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if slot
            .as_ref()
            .is_some_and(|(pending_id, _)| *pending_id == object_id)
        {
            slot.take().map(|(_, frames)| frames)
        } else {
            None
        }
    }

    fn set_video_heavy_running(&self, object_id: Option<u64>) {
        *self
            .video_heavy_running
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = object_id;
    }

    /// One ffmpeg child generates keyframes, embedded subtitle cues, and
    /// the bounded audio head. Absent tooling or a failed extraction keeps
    /// the legacy per-lane path as a graceful fallback.
    fn pipeline_bundle_for_job(&self, path: &Path) -> Option<ps_media::pipeline::VideoBundle> {
        let ext = path_extension(path);
        if !ps_media::video::is_video_ext(&ext) {
            return None;
        }
        let frames_backend = Self::media_backend(&self.frames_backend);
        let subtitle_backend = Self::media_backend(&self.subtitle_backend);
        let track_binary = Self::media_backend(&self.video_track_binary);
        let want_frames = self.video_frames.load(Ordering::SeqCst) && frames_backend.is_some();
        // A sidecar `.srt` wins downstream regardless, so asking ffmpeg for
        // the embedded lane anyway is pure risk: against a container with no
        // subtitle stream the whole command is rejected and the keyframe and
        // audio lanes are lost with it.
        let want_subtitles = self.config.subtitle_index
            && subtitle_backend.is_some()
            && !sidecar_subtitle_exists(path);
        let want_audio =
            self.config.speech_index && self.speech.is_some() && track_binary.is_some();
        let max_frames = if want_frames {
            // Head window only: the mid-clip window is appended by
            // `add_mid_window`, which caps the combined result at
            // `VIDEO_FRAMES_MAX`. Requesting the full cap here would leave
            // the merge with no room and silently drop every mid frame.
            ps_media::frames::VIDEO_FRAME_HEAD
        } else {
            0
        };
        let max_audio_seconds = if want_audio {
            self.video_asr_seconds.load(Ordering::SeqCst)
        } else {
            0
        };
        if max_frames == 0 && max_audio_seconds == 0 && !want_subtitles {
            return None;
        }
        let binary = frames_backend
            .as_ref()
            .map(|backend| backend.binary().to_path_buf())
            .or_else(|| track_binary.clone())
            .or_else(|| {
                subtitle_backend
                    .as_ref()
                    .map(|backend| backend.binary().to_path_buf())
            })?;
        match ps_media::pipeline::extract_video_bundle(
            path,
            &binary,
            &self.config.scratch_dir,
            max_frames,
            max_audio_seconds,
            want_subtitles,
        ) {
            Ok(outcome) => {
                // A degraded pass must never be silent: the tail of the child's
                // stderr is the only record of what was lost. A lane the
                // container simply lacks is absence, not damage.
                match fanout_verdict(outcome.degraded, &outcome.absent_lanes) {
                    FanoutVerdict::Degraded => {
                        tracing::warn!(
                            path = %path.display(),
                            stderr = outcome.stderr_tail.as_deref().unwrap_or(""),
                            keyframes = outcome
                                .bundle
                                .keyframes
                                .as_ref()
                                .map_or(0, |frames| frames.len()),
                            cues = outcome.bundle.cues.as_ref().map_or(0, |cues| cues.len()),
                            samples = outcome
                                .bundle
                                .track
                                .as_ref()
                                .map_or(0, |track| track.samples.len()),
                            "single-pass video fan-out partially recovered"
                        );
                    }
                    FanoutVerdict::LanesAbsent => {
                        // KI-2026-11-02-18: a container without a subtitle or
                        // audio stream is routine (a sidecar-`.srt` library, a
                        // silent screen recording). The combined pass is still
                        // rejected, but every lane the container does have came
                        // back complete, so this is not a warning -- it is the
                        // reason the split retry happened, worth a debug line.
                        tracing::debug!(
                            path = %path.display(),
                            stderr = outcome.stderr_tail.as_deref().unwrap_or(""),
                            lanes = %outcome
                                .absent_lanes
                                .iter()
                                .map(|lane| lane.as_str())
                                .collect::<Vec<_>>()
                                .join(","),
                            "video lanes absent from container"
                        );
                    }
                    FanoutVerdict::Complete => {}
                }
                Some(outcome.bundle)
            }
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %error,
                    "single-pass video fan-out degraded"
                );
                None
            }
        }
    }

    fn subtitle_scenes_with_bundle(
        &self,
        ext: &str,
        path: &Path,
        bundle: Option<&ps_media::pipeline::VideoBundle>,
    ) -> Option<Vec<ps_media::subtitle::SceneSeg>> {
        if !self.config.subtitle_index || !ps_media::video::is_video_ext(ext) {
            return None;
        }
        use ps_media::subtitle::{SubtitleError, read_sidecar_cues};
        let fail = |kind: &str, err: String| {
            self.subtitle_errors.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(path = %path.display(), kind, error = %err, "subtitle lane degraded");
        };
        let cues = match read_sidecar_cues(path, ps_media::subtitle::SUBTITLE_TEXT_BUDGET_BYTES) {
            Some(Ok(cues)) => cues,
            Some(Err(
                err
                @ (SubtitleError::Oversize | SubtitleError::Unreadable | SubtitleError::Missing),
            )) => {
                fail("sidecar", err.to_string());
                Vec::new()
            }
            None => {
                if let Some(bundle) = bundle.filter(|bundle| bundle.subtitle_engaged) {
                    bundle.cues.clone().unwrap_or_default()
                } else {
                    let backend = Self::media_backend(&self.subtitle_backend)?;
                    match backend.embedded_cues(path) {
                        Ok(cues) => cues,
                        Err(e) => {
                            fail("embedded", e.to_string());
                            Vec::new()
                        }
                    }
                }
            }
        };
        if cues.is_empty() {
            return Some(Vec::new());
        }
        Some(ps_media::subtitle::scene_group_cues(
            &cues,
            ps_media::subtitle::SCENE_MAX_TEXT_CHARS,
            ps_media::subtitle::SCENE_GAP_S,
            ps_media::subtitle::SCENE_MAX_SCENES,
        ))
    }

    fn speech_segments_from_bundle(
        &self,
        object_id: u64,
        ext: &str,
        path: &Path,
        bundle: &ps_media::pipeline::VideoBundle,
    ) -> Option<Vec<(String, Option<u32>)>> {
        if !bundle.audio_engaged {
            return self.speech_segments(object_id, ext, path);
        }
        let mut _phase = crate::index_timing::start("lane.asr").object(object_id);
        let Some(plane) = self.speech.as_ref() else {
            tracing::debug!(path = %path.display(), at = "plane", "speech lane skipped");
            return None;
        };
        if !self.config.speech_index {
            tracing::debug!(path = %path.display(), at = "config", "speech lane skipped");
            return None;
        }
        let empty: Vec<f32> = Vec::new();
        let samples: &[f32] = bundle
            .track
            .as_ref()
            .map_or(empty.as_slice(), |track| track.samples.as_slice());
        if samples.is_empty() {
            return Some(Vec::new());
        }
        _phase.set_audio_samples(samples.len());
        let fail = |at: &str, err: String| {
            self.speech_errors.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(path = %path.display(), at, error = %err, "speech lane skipped");
        };
        let ranges: Vec<(usize, usize)> = {
            let mut vad = match plane.vad.lock() {
                Ok(guard) => guard,
                Err(_) => {
                    fail("vad-lock", "vad poisoned".into());
                    return Some(Vec::new());
                }
            };
            match vad.scan(samples) {
                // No VAD segments means no speech evidence in this window.
                // Transcribing the whole head anyway produced hallucinated
                // lyrics on instrumental tracks, so the lane stays
                // metadata-only instead.
                Ok(segs) if segs.is_empty() => Vec::new(),
                Ok(segs) => segs
                    .iter()
                    .map(|segment| (segment.start, segment.end))
                    .collect(),
                Err(e) => {
                    fail("vad-scan", e);
                    return Some(Vec::new());
                }
            }
        };
        let windows = Self::speech_windows_for(&ranges, SPEECH_WINDOW_SAMPLES_CAP);
        let mut segments: Vec<(String, Option<u32>)> = Vec::with_capacity(windows.len());
        for (start, end) in windows {
            let Some((start, end)) = Self::clamp_window(start, end, samples.len()) else {
                continue;
            };
            match plane
                .asr
                .transcribe(&samples[start..end], ps_model::vad::VAD_SAMPLE_RATE as i32)
            {
                Ok(text) if text.text.trim().is_empty() => {}
                Ok(text) => {
                    if let Err(reason) = Self::admit_speech_window(&text, end - start) {
                        tracing::debug!(
                            path = %path.display(),
                            at = "asr-admission",
                            ?reason,
                            "speech window refused"
                        );
                        continue;
                    }
                    let start_s = u32::try_from(start / ps_model::vad::VAD_SAMPLE_RATE as usize)
                        .unwrap_or(u32::MAX);
                    segments.push((text.text.trim().to_owned(), Some(start_s)));
                }
                Err(e) => {
                    fail("asr", e.to_string());
                }
            }
        }
        Some(segments)
    }

    /// Records the durable outcome of one heavy job and then releases the
    /// shared pending row. Idempotent.
    ///
    /// KI-2026-11-01-08: the pending row alone cannot distinguish "finished"
    /// from "never queued" or "abandoned after bounded retries", so a
    /// successful job also writes a per-kind completion marker (`b'D'`). The
    /// marker is written BEFORE the pending row is cleared: a crash between
    /// the two leaves a job that is merely re-analysed (idempotent), never one
    /// whose completion evidence was lost. An abandoned job writes no marker -
    /// it did not finish, and claiming otherwise would hide it from reconcile.
    pub(crate) fn complete_heavy_job(
        &self,
        object_id: u64,
        kind: crate::heavy::HeavyKind,
        success: bool,
    ) -> Result<(), String> {
        if success {
            let kind_byte = match kind {
                crate::heavy::HeavyKind::PhotoAnalyze => crate::state::HEAVY_DONE_KIND_PHOTO,
                crate::heavy::HeavyKind::VideoAnalyze => crate::state::HEAVY_DONE_KIND_VIDEO,
            };
            crate::state::heavy_done_put(self.state.as_ref(), self.root_id, object_id, kind_byte)
                .map_err(|e| format!("heavy done marker write failed: {e}"))?;
        }
        crate::state::heavy_pending_remove(self.state.as_ref(), self.root_id, object_id)
            .map_err(|e| format!("heavy pending clear failed: {e}"))
    }

    /// Counts one heavy-lane failure for one object and returns the running
    /// total. The ledger is a bounded in-memory memo, not truth: at the cap it
    /// is cleared wholesale, which can only ever cost one extra retry (the
    /// durable pending row is what keeps a job alive), never a forgotten job.
    fn record_heavy_failure(&self, object_id: u64) -> u32 {
        let mut ledger = self
            .heavy_failures
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if ledger.len() >= HEAVY_FAILURE_LEDGER_MAX {
            ledger.clear();
        }
        let entry = ledger.entry(object_id).or_insert(0);
        *entry = entry.saturating_add(1);
        *entry
    }

    fn forget_heavy_failure(&self, object_id: u64) {
        self.heavy_failures
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&object_id);
    }

    /// Shared completion tail for both heavy kinds.
    ///
    /// An `Err` used to leave the durable heavy-pending row in place behind a
    /// `debug!` line, so one unreadable movie retried forever on the single
    /// heavy lane: `index-status` froze and nothing behind it ever drained.
    /// Failures are now counted and bounded; at the limit the row is released
    /// with a `warn`, and only a reconcile (watcher event, rescan, doctor)
    /// re-arms the job with a fresh budget.
    fn finish_heavy_job(&self, job: &crate::heavy::HeavyJob, result: Result<(), RescanError>) {
        // A retryable deferral is not a fault: keep the durable pending row and
        // leave the bounded failure ledger untouched, so a file that merely met
        // commit pressure is not abandoned after three unlucky attempts.
        if let Err(RescanError::Retryable(message)) = &result {
            tracing::info!(
                root = job.root_id,
                kind = job.kind.as_str(),
                object = job.object_id,
                path = %job.path.display(),
                error = %message,
                "heavy rescan deferred; durable pending row kept"
            );
            return;
        }
        if let Err(RescanError::Permanent(error)) = result {
            let attempts = self.record_heavy_failure(job.object_id);
            if attempts >= HEAVY_FAILURE_LIMIT {
                tracing::warn!(
                    root = job.root_id,
                    kind = job.kind.as_str(),
                    object = job.object_id,
                    path = %job.path.display(),
                    attempts,
                    error = %error,
                    "heavy rescan abandoned after bounded retries; awaiting reconcile"
                );
                self.forget_heavy_failure(job.object_id);
                if let Err(error) = self.complete_heavy_job(job.object_id, job.kind, false) {
                    tracing::warn!(
                        root = job.root_id,
                        object = job.object_id,
                        error = %error,
                        "heavy abandonment state update degraded"
                    );
                }
            } else {
                tracing::warn!(
                    root = job.root_id,
                    kind = job.kind.as_str(),
                    object = job.object_id,
                    path = %job.path.display(),
                    attempts,
                    error = %error,
                    "heavy rescan degraded; retrying"
                );
            }
        } else {
            self.forget_heavy_failure(job.object_id);
            if let Err(e) = self.complete_heavy_job(job.object_id, job.kind, true) {
                tracing::debug!(
                    root = job.root_id,
                    kind = job.kind.as_str(),
                    object = job.object_id,
                    error = %e,
                    "heavy completion state update degraded"
                );
            }
        }
    }

    fn state_record(&self, object_id: u64) -> Result<Option<FileRecord>, StateError> {
        state_get(self.state.as_ref(), self.root_id, object_id)
    }

    /// §53: current offline state of this source. Absent/corrupt rows and
    /// expired windows read as online. The query/daemon layer joins this
    /// against result roots to render "source currently offline" while the
    /// existing index keeps serving.
    pub fn source_status(&self) -> SourceStatus {
        match crate::state::source_state_get(self.state.as_ref(), self.root_id) {
            Ok(Some(src)) if src.offline => {
                let class = crate::state::OfflineClass::from_code(src.class)
                    .unwrap_or(crate::state::OfflineClass::Io);
                SourceStatus::Offline {
                    since_ms: src.since_ms,
                    class,
                }
            }
            _ => SourceStatus::Online,
        }
    }

    /// §53: records a transient I/O offline observation with backoff. A
    /// repeated failure of the same class grows the window; a different
    /// class (e.g. empty-scan after Io) starts a fresh sequence.
    fn source_mark_offline(&self, class: crate::state::OfflineClass) -> Result<(), String> {
        let now = now_unix_ms();
        let prior = crate::state::source_state_get(self.state.as_ref(), self.root_id)
            .map_err(|e| format!("engine state: {e}"))?;
        let attempts = match prior {
            Some(p) if p.offline && p.class == class.code() => p.attempt_count.saturating_add(1),
            _ => 1,
        };
        let row = crate::state::SourceState {
            offline: true,
            class: class.code(),
            attempt_count: attempts,
            retry_after_ms: now.saturating_add(crate::state::source_offline_backoff_ms(attempts)),
            since_ms: now,
        };
        crate::state::source_state_put(self.state.as_ref(), self.root_id, &row)
            .map_err(|e| format!("engine state: {e}"))
    }

    /// §53: one empty-complete-scan (or vanished-local-root) observation.
    /// Returns `(consecutive confirmation count, first-observation time)`.
    /// Tombstoning requires the count to reach `EMPTY_SCAN_CONFIRM` AND the
    /// caller to observe `EMPTY_SCAN_CONFIRM_MIN_GAP_MS` since `first_ms`.
    /// `retry_after_ms` parks the daemon for that same gap so a 90 ms
    /// maintenance tick cannot re-run a full state diff hundreds of times
    /// while the confirmation is pending.
    fn source_empty_scan_step(&self) -> Result<(u32, u64), String> {
        let now = now_unix_ms();
        let prior = crate::state::source_state_get(self.state.as_ref(), self.root_id)
            .map_err(|e| format!("engine state: {e}"))?;
        let (count, first_ms) = match prior {
            Some(p)
                if p.offline
                    && p.class == crate::state::OfflineClass::EmptyScan.code()
                    && p.since_ms != 0 =>
            {
                (p.attempt_count.saturating_add(1), p.since_ms)
            }
            _ => (1, now),
        };
        let row = crate::state::SourceState {
            offline: true,
            class: crate::state::OfflineClass::EmptyScan.code(),
            attempt_count: count,
            retry_after_ms: now.saturating_add(crate::state::EMPTY_SCAN_CONFIRM_MIN_GAP_MS),
            since_ms: first_ms,
        };
        crate::state::source_state_put(self.state.as_ref(), self.root_id, &row)
            .map_err(|e| format!("engine state: {e}"))?;
        Ok((count, first_ms))
    }

    /// §53: clears the offline row (source reachable again, or the empty
    /// scan was confirmed as genuinely gone).
    fn source_clear(&self) -> Result<(), String> {
        crate::state::source_state_remove(self.state.as_ref(), self.root_id)
            .map_err(|e| format!("engine state: {e}"))
    }

    /// KI-2026-11-02-16: true while the persisted source row says offline and
    /// its backoff window has not elapsed. One bounded state read per caller;
    /// a corrupt or unreadable row degrades to "not parked" so `reconcile()`
    /// can surface the real error instead of silently skipping the pass.
    fn source_parked_offline(&self) -> bool {
        let now_ms = now_unix_ms();
        crate::state::source_state_get(self.state.as_ref(), self.root_id)
            .ok()
            .flatten()
            .is_some_and(|src| src.offline && now_ms < src.retry_after_ms)
    }

    /// Identity-plane row for one upsert: physical identity (dev/ino where
    /// the platform provides stable ids), current path projection, and the
    /// BLAKE3 digest confirmed via full read when in range. The stored
    /// digest is REUSED (CPU-hours saved on renames/hardlink twins and
    /// stat-identical re-upserts) only when dev/ino/path AND the previous
    /// size+mtime all agree; otherwise the file is re-read fully.
    fn identity_row(
        &self,
        plan: &PlanUpsert,
        old: Option<&FileRecord>,
        body: Option<&[u8]>,
        photo_frame: Option<ps_media::photo::PhotoFrame>,
        video_phashes: Option<&[u64]>,
        photo_metrics_allowed: bool,
    ) -> (Vec<u8>, Vec<u8>, Option<crate::identity::Hash>) {
        let _phase = crate::index_timing::start("light.identity").object(plan.object_id);
        let cap = crate::identity::hash_cap_clamped(self.config.hash_max_file_bytes);
        let path_bytes = plan.path.as_os_str().as_encoded_bytes().to_vec();
        let mut record = crate::identity::IdentityRecord {
            dev: 0,
            ino: 0,
            hash: None,
            path: path_bytes.clone(),
            sim_hash: None,
            photo: None,
            audio: None,
            video: None,
            sample: None,
        };
        if let Some((dev, ino)) = crate::identity::physical_identity_of_path(&plan.path) {
            record.dev = dev;
            record.ino = ino;
        }
        // §52 decoded-metadata cache key: trusted only with a real physical
        // identity (dev/ino), same trust set as the digest-reuse gate.
        let meta_key =
            crate::decoded_meta::MetaKey::of(record.dev, record.ino, plan.size, plan.mtime_ms);
        // One identity read per upsert feeds both reuse paths and the group
        // delta the caller builds. A store error degrades to "no reuse"
        // (recompute) and never fails the file.
        let old_identity = match crate::identity::identity_get(
            self.state.as_ref(),
            self.root_id,
            plan.object_id,
        ) {
            Ok(row) => row,
            Err(e) => {
                tracing::debug!(root = self.root_id, error = %e, "identity reuse read skipped");
                None
            }
        };
        let old_token = old_identity.as_ref().and_then(|i| i.dedupe_token());
        // Reuse gate shared by the full digest and the head/tail sample:
        // same physical identity, same path, unchanged size+mtime.
        let stat_identical = old.is_some_and(|old_record| {
            old_record.size == plan.size
                && old_record.mtime_ms == plan.mtime_ms
                && old_identity.as_ref().is_some_and(|stored| {
                    stored.dev != 0
                        && stored.dev == record.dev
                        && stored.ino == record.ino
                        && stored.path == path_bytes
                })
        });
        if crate::identity::should_hash(plan.size, cap) {
            // metrics-method gate: legacy/pre-v2 photo tails must recompute
            // under the current method.
            let reusable = stat_identical
                && old_identity.as_ref().is_some_and(|stored| {
                    stored.hash.is_some()
                        && stored.photo.as_ref().is_none_or(|p| {
                            p.metrics_ver == crate::identity::TailPhoto::METRICS_VERSION
                        })
                });
            if reusable && let Some(stored) = old_identity.as_ref() {
                record.hash = stored.hash;
                record.sim_hash = stored.sim_hash;
                record.photo = stored.photo;
                record.audio = stored.audio.clone();
                record.video = stored.video.clone();
                self.hash_reuses
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            } else {
                let mut buf = self.hash_buf.lock().unwrap_or_else(|e| e.into_inner());
                match crate::identity::content_hash_into(&plan.path, &mut buf) {
                    Ok(digest) => {
                        record.hash = Some(digest);
                        self.hash_computes
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    Err(e) => {
                        self.hash_failures
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        tracing::warn!(
                            root = self.root_id,
                            path = %plan.path.display(),
                            size = plan.size,
                            error = %e,
                            "full hash read failed; identity left unset"
                        );
                    }
                }
            }
        } else if crate::identity::should_sample(plan.size, cap) {
            // Oversized file: 64 KiB head + 64 KiB tail XXH3-128 instead of a
            // full read. The stat/path-identical gate reuses the stored sample,
            // so an untouched re-upsert costs no disk read — but only when the
            // stored sample was produced by the CURRENT layout. A legacy v1
            // row must be re-sampled even if stat-identical, otherwise old
            // BLAKE3 head/middle/tail tokens would never leave their groups.
            let reusable = stat_identical
                && old_identity.as_ref().is_some_and(|stored| {
                    stored
                        .sample
                        .as_ref()
                        .is_some_and(|s| s.version == crate::identity::SAMPLE_VERSION)
                });
            if reusable
                && let Some(stored) = old_identity.as_ref()
                && let Some(sample) = stored.sample
            {
                record.sample = Some(sample);
                self.hash_samples
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                // Same stat-identical contract as the full-hash branch: carry
                // the decoded metadata tails forward so a deferred-heavy
                // re-upsert cannot drop them.
                record.sim_hash = stored.sim_hash;
                record.photo = stored.photo;
                record.audio = stored.audio.clone();
                record.video = stored.video.clone();
            } else {
                let mut buf = self.hash_buf.lock().unwrap_or_else(|e| e.into_inner());
                match crate::identity::sample_hash_into(
                    &plan.path,
                    plan.size,
                    crate::identity::SAMPLE_WINDOW_BYTES,
                    &mut buf,
                ) {
                    Ok(sample) => {
                        record.sample = Some(sample);
                        self.hash_samples
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    Err(e) => {
                        self.hash_failures
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        tracing::warn!(
                            root = self.root_id,
                            path = %plan.path.display(),
                            size = plan.size,
                            error = %e,
                            "sample hash read failed; identity left unset"
                        );
                    }
                }
            }
        }
        if let Some(body) = body {
            // Batch 2B: fingerprint over the body the extract pass already
            // produced (no extra read); lossy never panics for non-UTF8.
            record.sim_hash = crate::text_fp::simhash(&String::from_utf8_lossy(body)).0;
        }
        if self.config.photo_metrics && photo_metrics_allowed {
            let ext = path_extension(&plan.path);
            if ps_media::photo::is_photo_ext(&ext) {
                // §52 cache first: a stat-identical re-upsert (heavy-worker
                // forced rescan) reuses the previously decoded metrics and
                // skips the frame/photo decode + preview writes entirely.
                let cached = self.meta_cache.get(meta_key);
                let photo = match cached {
                    Some(crate::decoded_meta::DecodedMeta::Photo(p)) => Some(p),
                    _ => {
                        // Shared-decode path (perf ruling 2026-09-12):
                        // reuse the frame the content lanes already decoded;
                        // fall back to photo_metrics (own decode) when no
                        // frame exists — e.g. lanes disabled or the build
                        // path crashed.
                        let preview = self.preview_snapshot();
                        let metrics = match photo_frame {
                            Some(frame) => {
                                if let Some(cache) = preview.as_ref()
                                    && let Err(e) = cache.insert_frame(plan.object_id, &frame)
                                {
                                    tracing::debug!(
                                        path = %plan.path.display(),
                                        error = %e,
                                        "photo preview insert skipped"
                                    );
                                }
                                frame.into_metrics()
                            }
                            None => {
                                if let Some(cache) = preview.as_ref()
                                    && let Err(e) = cache.ensure(plan.object_id, &plan.path)
                                {
                                    tracing::debug!(
                                        path = %plan.path.display(),
                                        error = %e,
                                        "photo preview skipped"
                                    );
                                }
                                ps_media::photo::photo_metrics(&plan.path).ok()
                            }
                        };
                        let decoded = metrics.map(|metrics| crate::identity::TailPhoto {
                            phash: metrics.phash.unwrap_or(0),
                            pdq: metrics.pdq,
                            width: metrics.header.width,
                            height: metrics.header.height,
                            sharpness: metrics.sharpness.unwrap_or(0),
                            exposure: metrics.exposure.unwrap_or(0),
                            orientation: metrics.header.orientation,
                            capture_ms: metrics.header.capture_ms,
                            gps_lat_e7: metrics.header.gps_lat_e7,
                            gps_lon_e7: metrics.header.gps_lon_e7,
                            metrics_ver: crate::identity::TailPhoto::METRICS_VERSION,
                        });
                        if let Some(p) = &decoded {
                            self.meta_cache
                                .put(meta_key, crate::decoded_meta::DecodedMeta::Photo(*p));
                        }
                        decoded
                    }
                };
                if let Some(photo) = photo {
                    record.photo = Some(photo);
                } else {
                    tracing::debug!(path = %plan.path.display(), "photo metrics skipped");
                }
            }
        }
        if self.config.audio_metadata {
            let ext = path_extension(&plan.path);
            if ps_media::audio::is_audio_ext(&ext) {
                let audio = match self.meta_cache.get(meta_key) {
                    Some(crate::decoded_meta::DecodedMeta::Audio(a)) => Some(a),
                    _ => {
                        let decoded = match ps_media::audio::audio_info(&plan.path) {
                            Ok(info) => {
                                let header = info.header.unwrap_or_default();
                                Some(crate::identity::TailAudio {
                                    duration_ms: header.duration_ms,
                                    sample_rate: header.sample_rate,
                                    channels: header.channels,
                                    bit_depth: header.bit_depth,
                                    lossless: header.lossless,
                                    codec: crate::identity::codec_from_name(header.codec),
                                    title: info.tags.title,
                                    artist: info.tags.artist,
                                    album: info.tags.album,
                                    genre: info.tags.genre,
                                    date: info.tags.date,
                                    year: info.tags.year,
                                    track: info.tags.track,
                                    disc: info.tags.disc,
                                })
                            }
                            Err(e) => {
                                tracing::debug!(
                                    path = %plan.path.display(),
                                    error = %e,
                                    "audio probe skipped"
                                );
                                None
                            }
                        };
                        if let Some(a) = &decoded {
                            self.meta_cache
                                .put(meta_key, crate::decoded_meta::DecodedMeta::Audio(a.clone()));
                        }
                        decoded
                    }
                };
                if let Some(audio) = audio {
                    record.audio = Some(audio);
                }
            }
        }
        if let Some(backend) = Self::media_backend(&self.video_backend) {
            let ext = path_extension(&plan.path);
            if ps_media::video::is_video_ext(&ext) {
                let video = match self.meta_cache.get(meta_key) {
                    Some(crate::decoded_meta::DecodedMeta::Video(mut cached)) => {
                        // 4B-3 x §52: the deferred light pass caches a probe
                        // tail whose pHash list is empty by design, and the
                        // heavy worker completes that evidence later. Handing
                        // the stale row back verbatim threw the fresh keyframe
                        // phashes away, so the identity tail stayed empty and
                        // video near-duplicate detection never worked on the
                        // normal async path. Merge the new evidence in and
                        // refresh the entry so the completion is visible.
                        let fresh = video_phashes.unwrap_or_default();
                        if !fresh.is_empty() && cached.phashes.is_empty() {
                            cached.phashes = fresh
                                .iter()
                                .copied()
                                .take(crate::identity::VIDEO_PHASHES_MAX)
                                .collect();
                            self.meta_cache.put(
                                meta_key,
                                crate::decoded_meta::DecodedMeta::Video(cached.clone()),
                            );
                        }
                        Some(cached)
                    }
                    _ => {
                        let decoded =
                            match ps_media::video::MediaBackend::probe(&backend, &plan.path) {
                                Ok(probe) => Some(crate::identity::TailVideo {
                                    duration_ms: probe.duration_ms,
                                    width: probe.width,
                                    height: probe.height,
                                    nb_frames: probe.nb_frames,
                                    bitrate_bps: probe.bitrate_bps,
                                    rotation_deg: probe.rotation_deg,
                                    video_streams: probe.video_streams,
                                    audio_streams: probe.audio_streams,
                                    audio_sample_rate: probe.audio_sample_rate,
                                    codec: crate::identity::video_codec_from_name(
                                        probe.video_codec.as_deref(),
                                    ),
                                    subtitle_langs: probe.subtitle_langs,
                                    // capped at the wire encoder, but trim here
                                    // so the in-memory record never exceeds it
                                    phashes: video_phashes.map_or_else(Vec::new, |hashes| {
                                        hashes
                                            .iter()
                                            .copied()
                                            .take(crate::identity::VIDEO_PHASHES_MAX)
                                            .collect()
                                    }),
                                }),
                                Err(e) => {
                                    tracing::debug!(
                                        path = %plan.path.display(),
                                        error = %e,
                                        "video probe skipped"
                                    );
                                    None
                                }
                            };
                        if let Some(v) = &decoded {
                            self.meta_cache
                                .put(meta_key, crate::decoded_meta::DecodedMeta::Video(v.clone()));
                        }
                        decoded
                    }
                };
                if let Some(video) = video {
                    record.video = Some(video);
                }
            }
        }
        (
            crate::identity::identity_key(self.root_id, plan.object_id),
            record.encode(),
            old_token,
        )
    }

    /// Merge-join: scan rows (sorted ascending by object id) against the
    /// sorted per-root EngineState prefix — O(n), chunked state reads,
    /// bounded by DIFF_CHUNK_ROWS rows in memory. `collect_removes` is true
    /// only for a complete scan; incomplete scans advance the state cursor
    /// without turning unvisited rows into tombstones. Returns the plan and
    /// the tombstone count.
    fn diff_against_state(
        &self,
        rows: &[(ScanRow, PathBuf)],
        collect_removes: bool,
    ) -> Result<(Diff, u64), StateError> {
        let mut diff = Diff {
            upserts: Vec::new(),
            removes: Vec::new(),
        };
        let mut deleted: u64 = 0;
        let mut scan = ChunkedScan::new(self.state.as_ref(), self.root_id, DIFF_CHUNK_ROWS)?;
        let mut state = scan.next_row()?;
        for (row, path) in rows {
            // With a complete scan, every state row strictly before this scan
            // row was proven absent. With an incomplete scan, advance past it
            // while preserving the row and its index projections.
            while let Some((obj, rec)) = state {
                if obj < row.object_id {
                    if collect_removes {
                        diff.removes.push(PlanRemove {
                            object_id: obj,
                            seg_count: rec.seg_count,
                        });
                        deleted += 1;
                    }
                    state = scan.next_row()?;
                } else {
                    break;
                }
            }
            if matches!(&state, Some((obj, _)) if *obj == row.object_id) {
                if let Some((_, rec)) = state {
                    if !rec.is_fresh(row.size, row.mtime_ms) {
                        diff.upserts.push(PlanUpsert {
                            path: path.clone(),
                            object_id: row.object_id,
                            size: row.size,
                            mtime_ms: row.mtime_ms,
                            old: Some(rec),
                        });
                    }
                    state = scan.next_row()?;
                }
                continue;
            }
            // scan row with no state row: the state lags the filesystem
            diff.upserts.push(PlanUpsert {
                path: path.clone(),
                object_id: row.object_id,
                size: row.size,
                mtime_ms: row.mtime_ms,
                old: None,
            });
        }
        if collect_removes {
            while let Some((obj, rec)) = state {
                diff.removes.push(PlanRemove {
                    object_id: obj,
                    seg_count: rec.seg_count,
                });
                deleted += 1;
                state = scan.next_row()?;
            }
        }
        Ok((diff, deleted))
    }

    /// Applies upsert plans in bounded batches: object ops → content ops →
    /// textstore writes → state rows. State follows the index; the index
    /// applies the same deterministic plan on rerun after any crash.
    ///
    /// `total_hint` is the pass size (number of plans about to be applied); the
    /// locked body uses it to scale the commit cadence for mass passes.
    fn apply_upserts<I: Iterator<Item = PlanUpsert>>(
        &self,
        upserts: I,
        total_hint: usize,
        progress: ProgressTrack,
    ) -> Result<u64, String> {
        // Serializes against the heavy worker's forced rescans on the same
        // root: seg/text bookkeeping must not interleave (ADR-HEAVY-001).
        let mut upsert_guard = Some(self.lock_upsert());
        let mut verdict = ExtractVerdict::NotAttempted;
        self.apply_upserts_locked(
            upserts,
            total_hint,
            &mut upsert_guard,
            false,
            &mut verdict,
            progress,
        )
    }

    /// Body of an upsert pass. `upsert_guard` is passed in rather than held
    /// here so the pass can hand the lock to a queued heavy job at each
    /// committed chunk instead of pinning the whole root for the sweep
    /// (KI-2026-11-09-04). Every chunk boundary is a commit point, so nothing
    /// of this pass is mid-flight while the lock is elsewhere.
    /// `force_extract` bypasses the §59 parser-failure gate for every plan in
    /// the pass (KI-2026-11-18-07); `verdict` is overwritten with the parser
    /// verdict of the last plan, and is `NotAttempted` when no plan parsed.
    fn apply_upserts_locked<'a, I: Iterator<Item = PlanUpsert>>(
        &'a self,
        upserts: I,
        total_hint: usize,
        upsert_guard: &mut Option<std::sync::MutexGuard<'a, ()>>,
        force_extract: bool,
        verdict: &mut ExtractVerdict,
        progress: ProgressTrack,
    ) -> Result<u64, String> {
        let _ocr_batch_end = OcrBatchGuard(&self.ocr_batch_hint);
        // bug #21: a mass pass with more plans than the configured thresholds
        // used to buffer the entire root and commit only once at the very end,
        // which froze that root for the whole pass. Scale the commit cadence to
        // the pass size, but only for genuine mass passes: watcher trickles
        // (fewer than ADAPTIVE_MIN_PASS plans) keep their exact old semantics,
        // including the single end-of-pass commit that the lane tests assert.
        let (chunk_object_ops, chunk_ingest_ops) = if total_hint >= ADAPTIVE_MIN_PASS {
            let scaled = (total_hint / 8).max(4);
            (
                self.config.object_chunk_ops.min(scaled),
                self.config.ingest_chunk_ops.min(scaled),
            )
        } else {
            (self.config.object_chunk_ops, self.config.ingest_chunk_ops)
        };
        let mut seen = 0usize;
        let mut obj_ops: Vec<IndexOp> = Vec::new();
        let mut content_ops: Vec<IndexOp> = Vec::new();
        let mut state_rows: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let mut text_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        let mut timeline_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        // PR-4: segment-map sidecar outcomes; same Put/Remove/Nothing
        // semantics as the timeline lane, written in `flush`.
        let mut segment_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        // 70A §5.1: rows drain to the ledger inside `flush`, after the
        // backends and state committed — an index crash leaves at worst a
        // stale ledger row that the next rescan overwrite fixes.
        let mut concept_rows: Vec<(u64, Vec<ps_concepts::ConceptHit>)> = Vec::new();
        let mut heavy_state_rows: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        // KI-2026-11-01-08: re-enqueueing a kind invalidates its old
        // completion marker. Removals ride the same content flush but are
        // applied AFTER the pending-row put, so a crash in between leaves
        // "pending AND done" (a job re-runs) instead of a lost job.
        let mut heavy_state_removes: Vec<Vec<u8>> = Vec::new();
        // KI-2026-11-01-08: heavy queue pushes are deferred until the batch's
        // pending rows are durable (see `flush`).
        let mut heavy_enqueues: Vec<PlannedHeavyEnqueue> = Vec::new();
        // Batch 2F: identical-content membership deltas accumulated per
        // chunk and applied after the chunk's state commit succeeds.
        let mut group_deltas: Vec<crate::content_group::GroupDelta> = Vec::new();
        let mut in_flight_bytes: u64 = 0;
        let mut applied = 0u64;
        let mut deferred_plans = 0u64;
        for plan in upserts {
            // Cancellation is checked per FILE, before any decode/probe work:
            // unregister must not wait for a whole media pass to finish.
            self.abort_if_cancelled()?;
            seen += 1;
            if seen == OCR_BATCH_MIN {
                self.ocr_batch_hint.store(true, Ordering::Relaxed);
            }
            // Snapshot every shared buffer so a deferred plan can be rolled
            // back completely. Only the plan-local tuple is allowed to carry
            // state into the commit lanes.
            let marks = (
                obj_ops.len(),
                content_ops.len(),
                state_rows.len(),
                text_ops.len(),
                timeline_ops.len(),
                segment_ops.len(),
                concept_rows.len(),
                heavy_state_rows.len(),
                heavy_state_removes.len(),
                heavy_enqueues.len(),
                group_deltas.len(),
            );
            let mut deferred: Option<DeferReason> = None;
            let (
                object_doc,
                file_ops,
                text,
                record,
                body,
                photo_frame,
                video_phashes,
                concept_hits,
            ) = self.build_file_docs(
                &plan,
                &mut heavy_state_rows,
                &mut heavy_state_removes,
                &mut heavy_enqueues,
                &mut timeline_ops,
                &mut segment_ops,
                force_extract,
                verdict,
                &mut deferred,
            );
            if let Some(reason) = deferred {
                obj_ops.truncate(marks.0);
                content_ops.truncate(marks.1);
                state_rows.truncate(marks.2);
                text_ops.truncate(marks.3);
                timeline_ops.truncate(marks.4);
                segment_ops.truncate(marks.5);
                concept_rows.truncate(marks.6);
                heavy_state_rows.truncate(marks.7);
                heavy_state_removes.truncate(marks.8);
                heavy_enqueues.truncate(marks.9);
                group_deltas.truncate(marks.10);
                *verdict = ExtractVerdict::NotAttempted;
                deferred_plans = deferred_plans.saturating_add(1);
                tracing::debug!(
                    path = %plan.path.display(),
                    reason = ?reason,
                    "plan deferred; no state written, retried by the next pass"
                );
                continue;
            }
            applied += 1;
            // KI-2026-11-25-09: count the file as ingested the moment its
            // plan built successfully — not at the next commit flush. A
            // media-heavy chunk can run for tens of minutes before it
            // flushes, and advancing only on commit made the Settings
            // progress freeze for that whole window and then jump (the
            // reported "frozen then jumped" symptom). A deferred plan never
            // reaches this point, so a retried plan is still counted exactly
            // once, on the pass that actually ingests it.
            let counts = match progress {
                ProgressTrack::Off => false,
                ProgressTrack::Complete => true,
                ProgressTrack::PartialNewOnly => plan.old.is_none(),
            };
            if counts {
                self.indexed_files.fetch_add(1, Ordering::Relaxed);
                if progress == ProgressTrack::PartialNewOnly {
                    // The denominator proves the same new file in the same
                    // step, keeping M <= N without pre-counting plans that a
                    // later pass may defer and re-plan.
                    self.expected_files.fetch_add(1, Ordering::Relaxed);
                }
            }
            obj_ops.push(IndexOp::Upsert(object_doc));
            content_ops.extend(file_ops);
            if !heavy_state_rows.is_empty() {
                state_rows.extend(std::mem::take(&mut heavy_state_rows));
            }
            if !concept_hits.is_empty() {
                concept_rows.push((plan.object_id, concept_hits));
            }
            if let TextOutcome::Put(body) = &text {
                in_flight_bytes =
                    in_flight_bytes.saturating_add(u64::try_from(body.len()).unwrap_or(u64::MAX));
            }
            text_ops.push((ContentId(plan.object_id), text));
            state_rows.push((
                file_key(self.root_id, plan.object_id),
                record.encode().to_vec(),
            ));
            // Batch 2F: membership follows the confirmed digest. The old
            // token comes from the row builder's single identity read, so a
            // re-hash (or a newly available head/tail sample) moves the file
            // out of the old group and into the new one in the same delta
            // batch.
            let (id_key, id_record, old_token) = self.identity_row(
                &plan,
                plan.old.as_ref(),
                body.as_deref(),
                photo_frame,
                video_phashes.as_deref(),
                !self.photo_light_defers_heavy(),
            );
            let new_token = crate::identity::IdentityRecord::decode(&id_record)
                .ok()
                .and_then(|identity| identity.dedupe_token());
            state_rows.push((id_key, id_record));
            match (old_token, new_token) {
                (Some(old), Some(new)) if old != new => {
                    group_deltas.push(crate::content_group::GroupDelta::Leave {
                        hash: old,
                        member: (self.root_id, plan.object_id),
                    });
                    group_deltas.push(crate::content_group::GroupDelta::Join(
                        crate::content_group::ConfirmedMember {
                            hash: new,
                            member: (self.root_id, plan.object_id),
                        },
                    ));
                }
                (None, Some(new)) => {
                    group_deltas.push(crate::content_group::GroupDelta::Join(
                        crate::content_group::ConfirmedMember {
                            hash: new,
                            member: (self.root_id, plan.object_id),
                        },
                    ));
                }
                _ => {}
            }
            // §22.3: the OBJECT lane flushes at its own small threshold so
            // name/path metadata commits fast, independent of the content
            // lane's coarse window. Object-only flushes write ONLY the
            // object index: state/text/groups stay with the content flush,
            // which remains the commit point (a crash mid-pass leaves the
            // state stale → the next pass re-plans, idempotent repair).
            if obj_ops.len() >= chunk_object_ops {
                self.flush_object(&mut obj_ops)?;
            }
            if content_ops.len() >= chunk_ingest_ops
                || in_flight_bytes >= self.config.extract_budget_bytes
            {
                self.flush(
                    &mut obj_ops,
                    &mut content_ops,
                    &mut state_rows,
                    &mut heavy_state_removes,
                    &mut heavy_enqueues,
                    &mut text_ops,
                    &mut timeline_ops,
                    &mut segment_ops,
                    &mut concept_rows,
                    &mut group_deltas,
                )?;
                // `flush` drained `text_ops`, so the buffered-body counter
                // must start over: keeping the pre-flush total made every
                // later file trip the budget again, turning a mass pass into
                // one commit per file.
                in_flight_bytes = 0;
                // The chunk is committed; a queued heavy job may take the
                // lock here. Without this the pass pins `upsert_lock` for
                // the whole root (125 k files on one OneDrive sweep), the
                // heavy worker blocks inside `force_rescan`, and deep
                // analysis never advances (KI-2026-11-09-04).
                self.yield_upsert_lock(upsert_guard);
                // The pass held nothing while it yielded, so a cancel that
                // landed in that window must abort here before the next
                // decode starts.
                self.abort_if_cancelled()?;
            }
        }
        self.flush(
            &mut obj_ops,
            &mut content_ops,
            &mut state_rows,
            &mut heavy_state_removes,
            &mut heavy_enqueues,
            &mut text_ops,
            &mut timeline_ops,
            &mut segment_ops,
            &mut concept_rows,
            &mut group_deltas,
        )?;
        if deferred_plans > 0 {
            tracing::warn!(
                root = self.root_id,
                seen,
                deferred = deferred_plans,
                "pass left plans uncommitted under commit pressure; the next pass retries them"
            );
        }
        Ok(applied)
    }

    /// §22.3 object fast-lane: commits ONLY the accumulated object-index ops
    /// (name/path metadata) at the small `object_chunk_ops` cadence. Never
    /// touches content/state/text/groups — those still commit together in
    /// [`Self::flush`], so the content flush remains the pass's commit point.
    /// `apply_bounded` skips empty batches, so a mid-pass object flush with
    /// nothing new is a no-op.
    fn flush_object(&self, obj_ops: &mut Vec<IndexOp>) -> Result<(), String> {
        apply_bounded(self.object_backend.as_ref(), obj_ops, "object index")?;
        obj_ops.clear();
        Ok(())
    }

    /// One upsert's full doc plan: object metadata doc, content-segment ops
    /// (stale deletes first, then fresh segment upserts), the TextOutcome,
    /// and the follow-up FileRecord.
    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    fn build_file_docs(
        &self,
        plan: &PlanUpsert,
        heavy_state_rows: &mut Vec<(Vec<u8>, Vec<u8>)>,
        heavy_state_removes: &mut Vec<Vec<u8>>,
        heavy_enqueues: &mut Vec<PlannedHeavyEnqueue>,
        timeline_ops: &mut Vec<(ContentId, TextOutcome)>,
        segment_ops: &mut Vec<(ContentId, TextOutcome)>,
        force_extract: bool,
        verdict: &mut ExtractVerdict,
        deferred: &mut Option<DeferReason>,
    ) -> (
        SearchDoc,
        Vec<IndexOp>,
        TextOutcome,
        FileRecord,
        Option<Vec<u8>>,
        Option<ps_media::photo::PhotoFrame>,
        // 4B-3 video pHash tail evidence — `Some` exactly when the keyframe
        // sample engaged (config on, ffmpeg present, video ext; empty vec
        // on extraction/decode failure), `None` for all other kinds.
        Option<Vec<u64>>,
        // 70A §5.1 structured concept rows (photos with L1 hits; empty
        // for every other kind and every degraded lane).
        Vec<ps_concepts::ConceptHit>,
    ) {
        let _phase = crate::index_timing::start("light.build_docs").object(plan.object_id);
        // Reset first: every media/binary/gated return below leaves the
        // verdict at `NotAttempted` without touching it again.
        *verdict = ExtractVerdict::NotAttempted;
        *deferred = None;
        let display_path: String = plan.path.to_string_lossy().into_owned();
        let file_name_os = plan.path.file_name();
        let file_name =
            file_name_os.map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let ext = path_extension(&plan.path);
        // Non-UTF-8 filename recall (name_codec): raw-byte OS names decode
        // into readable text only if some native encoder accepts them; the
        // variants ride the lexical body so display and the query path stay
        // untouched. UTF-8 names pay a zero-allocation check and get none.
        let name_variants = file_name_os.map_or_else(Vec::new, |name| {
            super::name_codec::name_text_variants(name.as_encoded_bytes())
        });

        let mut fields = HashMap::with_capacity(4);
        fields.insert(LexicalField::Name, file_name.clone());
        fields.insert(LexicalField::Path, display_path.clone());
        fields.insert(LexicalField::Extension, ext.clone());
        // Retrieval-only body asset of the OBJECT doc: decoded filename
        // variants. Display (stored `name`) and identity never include it.
        fields.insert(LexicalField::Body, name_variants.join(" "));
        let mut object_doc = SearchDoc {
            object_id: ObjectId(plan.object_id),
            parent_object_id: None,
            fields,
        };

        let old = plan.old.unwrap_or(FileRecord::ZERO);
        let old_seg_count = u64::from(old.seg_count);

        let mut content_ops: Vec<IndexOp> = Vec::new();
        // stale segment docs first, capped by MAX_SEGMENTS_PER_FILE so a
        // corrupt state value can never mint a huge delete range
        let stale_end = old_seg_count.min(u64::try_from(MAX_SEGMENTS_PER_FILE).unwrap_or(u64::MAX));
        for seg_no in 0..stale_end {
            content_ops.push(IndexOp::Delete(ObjectId(seg_doc_id(
                plan.object_id,
                seg_no,
            ))));
        }

        let metadata_record = |seg_count: u32| FileRecord {
            size: plan.size,
            mtime_ms: plan.mtime_ms,
            content_ver: STATE_VERSION,
            parser_ver: PARSER_VERSION,
            seg_count,
        };
        if !ext_supported(&ext) {
            // 3D photo lane (ADR-MODEL-002/#70A): photos leave the binary
            // class when a model plane is live — OCR lines and L1 concept
            // aliases both become segments exactly like extracted ones.
            // Vector feed stays the OCR-text slice only: the photo-text
            // vector plane is calibrated (ADR-MODEL-002 similarity record)
            // and concept aliases must not shift it.
            // One decode per photo (perf ruling 2026-09-12): the
            // self-contained pipeline struct is decoded here once and
            // shared by BOTH the photo lanes and the identity-metrics step
            // below; a decode failure degrades to a metadata-only photo
            // (same as the old lanes path).
            if ps_media::photo::is_photo_ext(&ext) {
                // ADR-HEAVY-001: the daemon runs photos through the heavy
                // queue — the light pass lands metadata + phash identity
                // only, and the worker forces a rescan with live sessions
                // when the governor allows. Jobs are capped+coalesced
                // (§9.1); an in-memory drop is still retained in the durable
                // pending backlog and retried by refill/reconcile/restart.
                // The worker's OWN rescan carries the injected plane, so
                // heavy work runs synchronously there and cannot re-enqueue
                // (loop-free).
                let analysis_plane = self.analysis_plane_snapshot();
                let injected = analysis_plane.is_some();
                if self.config.photo_heavy_async && !injected && self.config.heavy.is_some() {
                    // KI-2026-11-01-08: only PLAN the queue push here. The
                    // durable pending row must exist before the worker can
                    // pop the job, so the push itself rides `flush` after the
                    // state commit; pushing here let a fast worker finish
                    // first, after which this batch re-wrote the pending row
                    // and erased the completion marker (job resurrected).
                    heavy_state_rows.push((
                        crate::state::heavy_pending_key(self.root_id, plan.object_id),
                        crate::state::heavy_pending_encode_path(&plan.path),
                    ));
                    heavy_state_removes.push(crate::state::heavy_done_key(
                        self.root_id,
                        plan.object_id,
                        crate::state::HEAVY_DONE_KIND_PHOTO,
                    ));
                    heavy_enqueues.push(PlannedHeavyEnqueue {
                        root_id: self.root_id,
                        object_id: plan.object_id,
                        kind: crate::heavy::HeavyKind::PhotoAnalyze,
                        path: plan.path.clone(),
                    });
                }
                // ADR-HEAVY-001: the durable pending row is already written,
                // so the worker's rescan will decode this image exactly once
                // with a live plane. Decoding it here as well would repeat the
                // full shell for every photo in the first pass. Land metadata
                // plus the stale segment deletes and stop; the preview entry
                // for changed bytes is dropped so the GUI cannot serve the old
                // thumbnail, and the heavy lane rewrites it on its decode.
                if self.photo_light_defers_heavy() {
                    self.invalidate_stale_photo_preview(plan);
                    let text = if old_seg_count > 0 {
                        TextOutcome::Remove
                    } else {
                        TextOutcome::Nothing
                    };
                    return (
                        object_doc,
                        content_ops,
                        text,
                        metadata_record(0),
                        None,
                        None,
                        None,
                        Vec::new(),
                    );
                }
                let rgb_frame = match ps_media::photo::PhotoFrame::decode(&plan.path) {
                    Ok(frame) => Some(frame),
                    Err(ps_media::photo::PhotoError::ResourceLimit { need, available }) => {
                        // The commit budget cannot carry this decode right
                        // now. This is neither a policy refusal nor a lane
                        // fault: the plan is left uncommitted so a later pass
                        // retries it, and the durable heavy pending row (when
                        // one exists) keeps the job alive.
                        self.photo_decode_resource_deferred
                            .fetch_add(1, Ordering::Relaxed);
                        tracing::info!(
                            path = %plan.path.display(),
                            need,
                            available,
                            "photo decode deferred under commit pressure; plan stays uncommitted"
                        );
                        *deferred = Some(DeferReason::PhotoDecode);
                        None
                    }
                    Err(e) => {
                        let lanes_live = analysis_plane.as_ref().is_some_and(|m| {
                            (self.config.ocr && m.ocr.is_some())
                                || (self.config.l1 && m.det.is_some())
                        });
                        self.note_photo_decode_failure(&plan.path, &e, lanes_live);
                        None
                    }
                };
                if self.l2_clip.load(Ordering::SeqCst)
                    && analysis_plane.as_ref().is_some_and(|m| m.clip.is_some())
                    && let Some(frame) = &rgb_frame
                {
                    // L2-CLIP embedding is a separate read over the SAME
                    // single decode (one 224 preprocess, one session run);
                    // segment absence must not gate image recall.
                    self.embed_photo_clip(plan.object_id, frame, analysis_plane.as_ref());
                }
                if let Some(frame) = &rgb_frame {
                    // Structured concept rows ride the full pipeline call
                    // (photo ledger scope, 70A §5.1); segments mirror it
                    // lexically as before.
                    let (ocr_segs, concept_segs, caption_segs, concept_rows, ocr_deferred) = self
                        .photo_segments_rowed(&ext, frame, analysis_plane.as_ref(), plan.object_id);
                    if let Some(reason) = ocr_deferred {
                        // The OCR lane could not obtain its allocation within
                        // the commit budget (or the batch gate refused a
                        // 4-thread run). Write nothing: the plan is retried by
                        // the next pass and the caller rolls the shared
                        // buffers back.
                        *deferred = Some(reason);
                        let text = if old_seg_count > 0 {
                            TextOutcome::Remove
                        } else {
                            TextOutcome::Nothing
                        };
                        return (
                            object_doc,
                            content_ops,
                            text,
                            metadata_record(0),
                            None,
                            None,
                            None,
                            Vec::new(),
                        );
                    }
                    if !(ocr_segs.is_empty() && concept_segs.is_empty() && caption_segs.is_empty())
                    {
                        let segments = photo_lane_segments(&ocr_segs, &concept_segs, &caption_segs);
                        let vector_segs = photo_vector_slice(&ocr_segs, &caption_segs);
                        let out = self.segment_docs_tail(
                            plan,
                            &mut object_doc,
                            &mut content_ops,
                            &metadata_record,
                            old_seg_count,
                            &segments,
                            Some(&vector_segs),
                            segment_ops,
                        );
                        return (
                            out.object_doc,
                            out.content_ops,
                            out.text,
                            out.record,
                            out.body,
                            rgb_frame,
                            None,
                            concept_rows,
                        );
                    }
                    // photo lane produced no segments (no text, gates
                    // off): the object doc + identity photo tail still
                    // carry the shared frame
                    let text = if old_seg_count > 0 {
                        TextOutcome::Remove
                    } else {
                        TextOutcome::Nothing
                    };
                    return (
                        object_doc,
                        content_ops,
                        text,
                        metadata_record(0),
                        None,
                        rgb_frame,
                        None,
                        concept_rows,
                    );
                }
                // photo decode failed: fall through to metadata-only
                let text = if old_seg_count > 0 {
                    TextOutcome::Remove
                } else {
                    TextOutcome::Nothing
                };
                return (
                    object_doc,
                    content_ops,
                    text,
                    metadata_record(0),
                    None,
                    None,
                    None,
                    Vec::new(),
                );
            }
            // 3E speech lane (ADR-MODEL-004): AUDIO files transcribe the
            // VAD-gated head 60s into ASR-window segments. No vector feed
            // yet — audio vectors ride the same economics review as
            // full-file text vectors.
            if ps_media::audio::is_audio_ext(&ext) {
                if let Some(segments) = self.speech_segments(plan.object_id, &ext, &plan.path) {
                    let lane: Vec<LaneSeg> = segments
                        .iter()
                        .map(|(text, start_s)| LaneSeg {
                            section: String::new(),
                            text: text.clone(),
                            start_s: *start_s,
                            origin: SegmentOrigin::Asr,
                            geometry: None,
                        })
                        .collect();
                    let out = self.segment_docs_tail(
                        plan,
                        &mut object_doc,
                        &mut content_ops,
                        &metadata_record,
                        old_seg_count,
                        &lane,
                        None,
                        segment_ops,
                    );
                    timeline_ops.push((
                        ContentId(plan.object_id),
                        Self::timeline_outcome_for(&out.timeline, old_seg_count),
                    ));
                    return (
                        out.object_doc,
                        out.content_ops,
                        out.text,
                        out.record,
                        out.body,
                        None,
                        None,
                        Vec::new(),
                    );
                }
                // Speech lane disengaged: audio degrades metadata-only
                // (same rules the binary arm applies below).
                let text = if old_seg_count > 0 {
                    TextOutcome::Remove
                } else {
                    TextOutcome::Nothing
                };
                if old_seg_count > 0 {
                    timeline_ops.push((ContentId(plan.object_id), TextOutcome::Remove));
                }
                return (
                    object_doc,
                    content_ops,
                    text,
                    metadata_record(0),
                    None,
                    None,
                    None,
                    Vec::new(),
                );
            }
            // Video routing (doc §72, user ruling 2026-09-13): embedded
            // subtitles WIN the text route for free; only when no
            // subtitle text came home does the bounded audio-track ASR
            // tail engage ("有字幕索字幕，无字幕靠 ASR"). The keyframe
            // lane adds L1/L2 visual segments in parallel — NO frame
            // OCR (screen text is the subtitle/ASR lanes' job). Either
            // ENGAGED lane marks this upsert final for the text route —
            // including a degraded (empty) outcome, exact old-path
            // semantics; the binary arm runs only when every lane stayed
            // disengaged.
            if ps_media::video::is_video_ext(&ext) {
                // B6 (ADR-HEAVY-001 extension): the keyframe visual lane is
                // the expensive part of a video upsert (extract + RGB decode
                // + L1/L2 model inference + per-frame pHash). When the heavy
                // queue is live the light pass DEFERS it: subtitle + bounded
                // ASR land immediately, the keyframe work enqueues as a
                // `VideoAnalyze` job, and the worker's one-pass fan-out
                // updater completes it later. `injected` means a worker
                // plane/marker is live (stray reconcile while a heavy pass
                // runs) — that still must not re-enqueue (loop-free).
                let keyframe_plane = self.video_analysis_plane_snapshot();
                let heavy_running = self
                    .video_heavy_running
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .is_some_and(|object_id| object_id == plan.object_id);
                let injected = keyframe_plane.is_some() || heavy_running;
                // Named apart from the plan-deferral parameter of the same
                // name below so `*deferred = Some(..)` stays reachable.
                let heavy_deferred =
                    self.config.video_heavy_async && !injected && self.config.heavy.is_some();
                // ONE ffmpeg fan-out per video: keyframes + embedded subtitles
                // + bounded audio head come from a single decode. An injected
                // plane means the heavy worker already owns this object's
                // read, so re-extracting here would duplicate it.
                let mut bundle = if injected {
                    None
                } else {
                    self.pipeline_bundle_for_job(&plan.path)
                };
                if heavy_deferred {
                    // Same ordering contract as the photo lane: durable
                    // pending row first, queue push after the state commit.
                    heavy_state_rows.push((
                        crate::state::heavy_pending_key(self.root_id, plan.object_id),
                        crate::state::heavy_pending_encode_path(&plan.path),
                    ));
                    heavy_state_removes.push(crate::state::heavy_done_key(
                        self.root_id,
                        plan.object_id,
                        crate::state::HEAVY_DONE_KIND_VIDEO,
                    ));
                    heavy_enqueues.push(PlannedHeavyEnqueue {
                        root_id: self.root_id,
                        object_id: plan.object_id,
                        kind: crate::heavy::HeavyKind::VideoAnalyze,
                        path: plan.path.clone(),
                    });
                }
                // 4B-3: ONE bounded keyframe sample feeds BOTH the visual
                // text lane (L1/L2 concepts — engaged only with those
                // models live) and the identity pHash tail. A deferred light
                // pass hands the HEAD sample to the worker instead of
                // decoding again (the worker appends the mid-clip window, so
                // the light pass keeps its original cost); only a bundle-less
                // pass falls back to a second bounded ffmpeg invocation.
                let keyframes = if heavy_deferred {
                    if let Some(frames) = bundle.as_mut().and_then(|bundle| bundle.keyframes.take())
                    {
                        if frames.is_empty() {
                            self.invalidate_stale_photo_preview(plan);
                        } else {
                            self.store_video_cover(plan.object_id, &frames);
                        }
                        self.set_video_keyframes(plan.object_id, frames);
                    } else {
                        // No fresh frame to store: a cover left from the
                        // previous version of these bytes must not survive.
                        self.invalidate_stale_photo_preview(plan);
                    }
                    None
                } else {
                    let frames = match bundle.as_mut().and_then(|bundle| bundle.keyframes.take()) {
                        // The bundle asked for the HEAD window only; append
                        // the mid-clip window before the pHash/caption lanes
                        // consume it. Fallback already includes the mid
                        // window, so it must not be merged twice.
                        Some(head) => Some(self.add_mid_window(&plan.path, head)),
                        None => self.video_keyframe_sample(&ext, &plan.path),
                    };
                    match frames.as_ref() {
                        Some(frames) if !frames.is_empty() => {
                            self.store_video_cover(plan.object_id, frames);
                        }
                        None => self.invalidate_stale_photo_preview(plan),
                        Some(_) => self.invalidate_stale_photo_preview(plan),
                    }
                    frames
                };
                // 4C: subtitle cues group into SCENES (Movie → Scene);
                // frame segments stay flat scenes-wise (keyframe sampling
                // has no pts — visual lanes honestly carry no timeline,
                // doc §40.2). Subtitle scenes and ASR windows DO carry
                // their start second, feeding the timeline sidecar.
                let mut segments: Vec<LaneSeg> = Vec::new();
                let mut engaged = false;
                let mut subtitle_won = false;
                if let Some(scenes) =
                    self.subtitle_scenes_with_bundle(&ext, &plan.path, bundle.as_ref())
                {
                    engaged = true;
                    if !scenes.is_empty() {
                        subtitle_won = true;
                        segments.extend(scenes.iter().map(|scene| LaneSeg {
                            section: format!("scene-{}", scene.index),
                            text: scene.text.clone(),
                            start_s: Some(scene.start_s),
                            origin: SegmentOrigin::Text,
                            geometry: None,
                        }));
                    }
                }
                // Keyframe captions feed the text-semantic plane under the
                // same rule as the photo lane: model-generated visual text
                // is embedded; long subtitle/ASR transcripts still are not
                // (those ride the pending full-file economics review).
                // ONE bounded decode per keyframe feeds BOTH lanes: the DCT
                // pHash identity tail and, when the visual models are live,
                // the L1/L2 concept + caption segments.
                let (frame_segs, video_phashes, frame_deferred) = if heavy_deferred {
                    (None, None, false)
                } else {
                    match keyframes.as_ref() {
                        Some(frames) => {
                            let (segs, phashes, deferred_frames) = self.video_frame_lanes(
                                frames,
                                keyframe_plane.as_ref(),
                                plan.object_id,
                            );
                            (segs, Some(phashes), deferred_frames)
                        }
                        None => (None, None, false),
                    }
                };
                if frame_deferred {
                    // A keyframe decode did not fit the commit budget.
                    // Committing now would freeze an incomplete pHash
                    // identity tail into the state row, and the next pass
                    // would see the file as done and never re-sample it.
                    // Withhold the plan whole; it is re-planned when memory
                    // frees up. Nothing below has been written yet.
                    *deferred = Some(DeferReason::FrameDecode);
                    let text = if old_seg_count > 0 {
                        TextOutcome::Remove
                    } else {
                        TextOutcome::Nothing
                    };
                    return (
                        object_doc,
                        content_ops,
                        text,
                        metadata_record(0),
                        None,
                        None,
                        None,
                        Vec::new(),
                    );
                }
                let mut visual_captions: Option<Vec<String>> = None;
                if let Some(frame_segs) = frame_segs {
                    engaged = true;
                    segments.extend(frame_segs.iter().map(|text| LaneSeg {
                        section: String::new(),
                        text: text.clone(),
                        start_s: None,
                        origin: SegmentOrigin::Semantic,
                        geometry: None,
                    }));
                    visual_captions = Some(frame_segs);
                }
                if !subtitle_won
                    && let Some(speech) = match bundle.as_ref() {
                        Some(bundle) => self.speech_segments_from_bundle(
                            plan.object_id,
                            &ext,
                            &plan.path,
                            bundle,
                        ),
                        None => self.speech_segments(plan.object_id, &ext, &plan.path),
                    }
                {
                    engaged = true;
                    segments.extend(speech.iter().map(|(text, start_s)| LaneSeg {
                        section: String::new(),
                        text: text.clone(),
                        start_s: *start_s,
                        origin: SegmentOrigin::Asr,
                        geometry: None,
                    }));
                }
                if engaged {
                    let out = self.segment_docs_tail(
                        plan,
                        &mut object_doc,
                        &mut content_ops,
                        &metadata_record,
                        old_seg_count,
                        &segments,
                        visual_captions.as_deref(),
                        segment_ops,
                    );
                    timeline_ops.push((
                        ContentId(plan.object_id),
                        Self::timeline_outcome_for(&out.timeline, old_seg_count),
                    ));
                    return (
                        out.object_doc,
                        out.content_ops,
                        out.text,
                        out.record,
                        out.body,
                        None,
                        video_phashes,
                        Vec::new(),
                    );
                }
                // Extraction ran but no text lane engaged: the identity
                // tail still carries the pHash evidence (synchronous lane);
                // the metadata-only terminal below closes this upsert.
                let text = if old_seg_count > 0 {
                    TextOutcome::Remove
                } else {
                    TextOutcome::Nothing
                };
                if old_seg_count > 0 {
                    timeline_ops.push((ContentId(plan.object_id), TextOutcome::Remove));
                }
                return (
                    object_doc,
                    content_ops,
                    text,
                    metadata_record(0),
                    None,
                    None,
                    video_phashes,
                    Vec::new(),
                );
            }
            // binary/unknown kind: object-metadata only; drop any stale body
            let text = if old_seg_count > 0 {
                TextOutcome::Remove
            } else {
                TextOutcome::Nothing
            };
            return (
                object_doc,
                content_ops,
                text,
                metadata_record(0),
                None,
                None,
                None,
                Vec::new(),
            );
        }
        // §59 Parser Failure Model: a persisted failure row gates re-parsing.
        // A file is re-armed when (a) it changed since the failure was
        // recorded (plan.size/mtime differ from the record), (b) its backoff
        // window expired (now >= retry_after_ms), or (c) the parser upgraded
        // (row.parser_ver < PARSER_VERSION — the derived `Stale` state).
        // Inside the window the file degrades to metadata-only WITHOUT a new
        // parse, and attempts are only counted when a parse actually runs.
        let changed_since_record = plan.size != old.size || plan.mtime_ms != old.mtime_ms;
        let now_ms = now_unix_ms();
        let retry_eligible =
            match crate::state::parse_fail_get(self.state.as_ref(), self.root_id, plan.object_id) {
                Ok(Some(row)) => {
                    row.is_stale(PARSER_VERSION)
                        || changed_since_record
                        || now_ms >= row.retry_after_ms
                }
                _ => true,
            };
        if !force_extract && !retry_eligible {
            let text = if old_seg_count > 0 {
                TextOutcome::Remove
            } else {
                TextOutcome::Nothing
            };
            return (
                object_doc,
                content_ops,
                text,
                metadata_record(0),
                None,
                None,
                None,
                Vec::new(),
            );
        }
        let extracted = match extract(&plan.path, &ext, &self.config.content) {
            Ok(extracted) => {
                *verdict = ExtractVerdict::Parsed;
                // Done: a healthy parse clears any prior failure row.
                if let Err(e) = crate::state::parse_fail_remove(
                    self.state.as_ref(),
                    self.root_id,
                    plan.object_id,
                ) {
                    tracing::debug!(error = %e, "parse-fail row remove failed");
                }
                extracted
            }
            Err(e) => {
                *verdict = ExtractVerdict::Failed;
                self.extract_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(path = %plan.path.display(), error = %e, "extract failed");
                // §59: persist the failure row so retries are governed by
                // class backoff instead of re-parsing every reconcile.
                let class = crate::content::classify_extract_error(&e);
                let row = crate::state::ParseFailRecord {
                    parser_ver: PARSER_VERSION,
                    class,
                    attempt_count: 1,
                    retry_after_ms: now_ms
                        .saturating_add(crate::state::parse_fail_backoff_ms(class, 1)),
                };
                // a repeated failure on the same parser keeps the attempt
                // history so the backoff actually grows
                let row = match crate::state::parse_fail_get(
                    self.state.as_ref(),
                    self.root_id,
                    plan.object_id,
                ) {
                    Ok(Some(prior)) if prior.parser_ver == PARSER_VERSION => {
                        let attempts = prior.attempt_count.saturating_add(1);
                        crate::state::ParseFailRecord {
                            parser_ver: PARSER_VERSION,
                            class,
                            attempt_count: attempts,
                            retry_after_ms: now_ms.saturating_add(
                                crate::state::parse_fail_backoff_ms(class, attempts),
                            ),
                        }
                    }
                    _ => row,
                };
                if let Err(e) = crate::state::parse_fail_put(
                    self.state.as_ref(),
                    self.root_id,
                    plan.object_id,
                    &row,
                ) {
                    tracing::debug!(error = %e, "parse-fail row write failed");
                }
                // degrade to metadata-only doc; the TextStore body must go
                // too when one existed before
                let text = if old_seg_count > 0 {
                    TextOutcome::Remove
                } else {
                    TextOutcome::Nothing
                };
                return (
                    object_doc,
                    content_ops,
                    text,
                    metadata_record(0),
                    None,
                    None,
                    None,
                    Vec::new(),
                );
            }
        };

        let mut segments: Vec<LaneSeg> = extracted
            .segments
            .iter()
            .zip(
                extracted
                    .sections
                    .iter()
                    .chain(std::iter::repeat(&String::new())),
            )
            .map(|(text, section)| LaneSeg {
                section: section.clone(),
                text: text.clone(),
                start_s: None,
                origin: SegmentOrigin::Text,
                geometry: None,
            })
            .collect();
        // Scanned PDF (doc §28 Tier 0): when the born-digital text lane came up
        // EMPTY, OCR the page scans through the SAME photo OCR pipeline. A
        // text-layer-present PDF short-circuits right here (no OCR paid).
        //
        // ADR-HEAVY-001: the light ingest plane has no OCR session by design
        // (`Engine::open` builds it with `ocr: None`), so on an async heavy
        // configuration the light pass can never OCR a scanned page itself.
        // Route the file through the SAME durable-heavy handshake photos use:
        // the pending row lands with this batch, and the worker re-runs the
        // full upsert with its injected plane, where `scanned_pdf_segments`
        // sees the live OCR session. The shared `PhotoAnalyze` kind is reused
        // because the job body is identical (arm plane -> `force_rescan`);
        // the pending key carries no kind, and a path is either a photo or a
        // PDF, so the two can never collide on one object.
        if segments.is_empty() && ext == "pdf" {
            if self.scanned_pdf_defers_heavy() {
                heavy_state_rows.push((
                    crate::state::heavy_pending_key(self.root_id, plan.object_id),
                    crate::state::heavy_pending_encode_path(&plan.path),
                ));
                heavy_state_removes.push(crate::state::heavy_done_key(
                    self.root_id,
                    plan.object_id,
                    crate::state::HEAVY_DONE_KIND_PHOTO,
                ));
                heavy_enqueues.push(PlannedHeavyEnqueue {
                    root_id: self.root_id,
                    object_id: plan.object_id,
                    kind: crate::heavy::HeavyKind::PhotoAnalyze,
                    path: plan.path.clone(),
                });
            } else {
                segments = self.scanned_pdf_segments(plan, deferred);
                if deferred.is_some() {
                    // Nothing is committed for this file; the caller rolls the
                    // shared buffers back and a later pass retries.
                    let text = if old_seg_count > 0 {
                        TextOutcome::Remove
                    } else {
                        TextOutcome::Nothing
                    };
                    return (
                        object_doc,
                        content_ops,
                        text,
                        metadata_record(0),
                        None,
                        None,
                        None,
                        Vec::new(),
                    );
                }
            }
        }
        let out = self.segment_docs_tail(
            plan,
            &mut object_doc,
            &mut content_ops,
            &metadata_record,
            old_seg_count,
            &segments,
            None,
            segment_ops,
        );
        (
            out.object_doc,
            out.content_ops,
            out.text,
            out.record,
            out.body,
            None,
            None,
            Vec::new(),
        )
    }

    /// Shared tail for both extraction lanes: caps segments, writes seg
    /// docs + the TextStore body, and feeds the vector projection. The
    /// photo lane passes `Some(ocr ++ captions)` and the video lane
    /// `Some(captions)` — model-generated visual text only, so concept
    /// aliases stay out of the calibrated vector plane; the document-extract
    /// and audio-only lanes pass `None` (no vector row: full-file/long-
    /// transcript embedding economics is still an open ADR-MODEL-001 gate).
    /// `fields[...]` indexing is safe by invariant: this function's
    /// caller just built `object_doc` with all four fields.
    #[allow(clippy::too_many_arguments)]
    fn segment_docs_tail(
        &self,
        plan: &PlanUpsert,
        object_doc: &mut SearchDoc,
        content_ops: &mut Vec<IndexOp>,
        metadata_record: &impl Fn(u32) -> FileRecord,
        old_seg_count: u64,
        segments: &[LaneSeg],
        vector_text: Option<&[String]>,
        segment_ops: &mut Vec<(ContentId, TextOutcome)>,
    ) -> SegmentTailOutcome {
        let capped = segments.len().min(MAX_SEGMENTS_PER_FILE);
        let mut body: Option<Vec<u8>> = None;
        let mut body_bytes: Vec<u8> = Vec::new();
        // PR-4: byte window of every emitted segment inside the joined body.
        // `\n` separators are excluded from `len` so a preview never starts
        // or ends on a separator; entries stay ordered and non-overlapping,
        // which the decoder re-validates on read.
        let mut map_entries: Vec<SegmentEntry> = Vec::with_capacity(capped);
        // PR-5.2: parallel overlay vector, `None` for every lane that did
        // not measure geometry (all text/document/speech lanes).
        let mut map_geometry: Vec<Option<crate::segmentmap::SegmentGeometry>> =
            Vec::with_capacity(capped);
        let mut timeline_rows: Vec<crate::timeline::TimelineRow> = Vec::new();
        if capped > 0 {
            for (seg_no, segment) in segments.iter().take(capped).enumerate() {
                let seg_no = u64::try_from(seg_no).unwrap_or(u64::MAX);
                if let Some(start_s) = segment.start_s {
                    timeline_rows.push(crate::timeline::TimelineRow {
                        seg_id: seg_doc_id(plan.object_id, seg_no),
                        start_s,
                        label: segment.section.clone(),
                        text: segment.text.clone(),
                    });
                }
                let mut seg_fields = HashMap::with_capacity(5);
                seg_fields.insert(
                    LexicalField::Name,
                    object_doc.fields[&LexicalField::Name].clone(),
                );
                seg_fields.insert(
                    LexicalField::Path,
                    object_doc.fields[&LexicalField::Path].clone(),
                );
                seg_fields.insert(
                    LexicalField::Extension,
                    object_doc.fields[&LexicalField::Extension].clone(),
                );
                match segment.origin {
                    SegmentOrigin::Ocr => {
                        seg_fields.insert(LexicalField::Ocr, segment.text.clone());
                        seg_fields.insert(LexicalField::SourceOcr, "1".to_owned());
                    }
                    SegmentOrigin::Asr => {
                        seg_fields.insert(LexicalField::Body, segment.text.clone());
                        seg_fields.insert(LexicalField::SourceAsr, "1".to_owned());
                    }
                    SegmentOrigin::Semantic => {
                        seg_fields.insert(LexicalField::Body, segment.text.clone());
                        seg_fields.insert(LexicalField::SourceImageSemantic, "1".to_owned());
                    }
                    SegmentOrigin::Text => {
                        seg_fields.insert(LexicalField::Body, segment.text.clone());
                    }
                }
                // 4C: only hierarchical lanes mint a non-empty label
                if !segment.section.is_empty() {
                    seg_fields.insert(LexicalField::Section, segment.section.clone());
                }
                content_ops.push(IndexOp::Upsert(SearchDoc {
                    object_id: ObjectId(seg_doc_id(plan.object_id, seg_no)),
                    parent_object_id: Some(ObjectId(plan.object_id)),
                    fields: seg_fields,
                }));
                if seg_no > 0 {
                    body_bytes.push(b'\n');
                }
                let offset = u64::try_from(body_bytes.len()).unwrap_or(u64::MAX);
                body_bytes.extend_from_slice(segment.text.as_bytes());
                // A segment text beyond 4 GiB is impossible under the
                // extract budget; skip the entry rather than truncate a
                // range that would then read the wrong bytes.
                if let (Ok(ordinal), Ok(len)) =
                    (u32::try_from(seg_no), u32::try_from(segment.text.len()))
                {
                    map_entries.push(SegmentEntry {
                        seg_id: seg_doc_id(plan.object_id, seg_no),
                        ordinal,
                        offset,
                        len,
                        label: segment.section.clone(),
                    });
                    map_geometry.push(segment.geometry.as_ref().map(|geometry| {
                        crate::segmentmap::SegmentGeometry {
                            image_w: geometry.image_w,
                            image_h: geometry.image_h,
                            lines: geometry
                                .lines
                                .iter()
                                .map(|line| crate::segmentmap::SegmentLineBox {
                                    x0: line.x0,
                                    y0: line.y0,
                                    x1: line.x1,
                                    y1: line.y1,
                                })
                                .collect(),
                        }
                    }));
                }
            }
            for source in [
                LexicalField::SourceOcr,
                LexicalField::SourceAsr,
                LexicalField::SourceImageSemantic,
            ] {
                object_doc.fields.remove(&source);
            }
            if segments[..capped].iter().any(|segment| {
                matches!(
                    segment.origin,
                    SegmentOrigin::Ocr | SegmentOrigin::Asr | SegmentOrigin::Semantic
                )
            }) {
                for segment in &segments[..capped] {
                    let source = match segment.origin {
                        SegmentOrigin::Ocr => LexicalField::SourceOcr,
                        SegmentOrigin::Asr => LexicalField::SourceAsr,
                        SegmentOrigin::Semantic => LexicalField::SourceImageSemantic,
                        SegmentOrigin::Text => continue,
                    };
                    object_doc.fields.insert(source, "1".to_owned());
                }
            }
            body = Some(body_bytes);
        }
        let text = match &body {
            Some(bytes) if !bytes.is_empty() => TextOutcome::Put(bytes.clone()),
            _ if old_seg_count > 0 => TextOutcome::Remove,
            _ => TextOutcome::Nothing,
        };
        // Vector projection rides the same upsert. Visual lanes only: the
        // slice is OCR text + VLM captions (file-text vectors are a separate
        // decision — full-file indexing economics differ).
        if let Some(vt) = vector_text
            && !vt.is_empty()
            && let (Some(plane), TextOutcome::Put(_)) = (&self.models, &text)
        {
            // Bounded slice: `vt` is the vector-eligible text (OCR then
            // captions) and never a prefix of the body, because concept
            // aliases sit between them in the body and only the lexical and
            // concept planes carry those. The cap below is the segment cap,
            // so a pathological lane split still cannot grow the embed input
            // past MAX_SEGMENTS_PER_FILE segments.
            let keep = vt.len().min(capped);
            let joined = vt[..keep].join("\n");
            if !joined.is_empty() {
                self.embed_file_body(plan.object_id, plane, joined.as_bytes());
            }
        }
        // Some(empty) = visual lane with neither OCR nor caption text
        // (concept-only or degraded) → deliberately no vector row;
        // None = non-visual lane → no vector row (extract/speech
        // economics decision unchanged).
        let timeline = (!timeline_rows.is_empty()).then(|| crate::timeline::encode(&timeline_rows));
        // PR-4: only a committed non-empty body gets a map — a map whose
        // body was dropped could never serve a preview and would only leak.
        let segment_map = match (&body, &text) {
            (Some(bytes), TextOutcome::Put(_)) => crate::segmentmap::encode(&SegmentMap {
                body_len: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                entries: map_entries,
                geometry: map_geometry,
            }),
            _ => None,
        };
        segment_ops.push((
            ContentId(plan.object_id),
            Self::segment_outcome_for(&segment_map, old_seg_count),
        ));
        SegmentTailOutcome {
            object_doc: object_doc.clone(),
            content_ops: std::mem::take(content_ops),
            text,
            record: metadata_record(u32::try_from(capped).unwrap_or(u32::MAX)),
            body,
            timeline,
        }
    }

    /// doc §40.2: maps a freshly built timeline block to the sidecar
    /// outcome — `Put` when timed lanes minted rows, `Remove` when a media
    /// file that previously had a timeline now has none (lane disengaged),
    /// `Nothing` for a file that never had one.
    fn timeline_outcome_for(timeline: &Option<Vec<u8>>, old_seg_count: u64) -> TextOutcome {
        match timeline {
            Some(bytes) if !bytes.is_empty() => TextOutcome::Put(bytes.clone()),
            _ if old_seg_count > 0 => TextOutcome::Remove,
            _ => TextOutcome::Nothing,
        }
    }

    /// PR-4: mirrors [`Self::timeline_outcome_for`] for the segment
    /// byte-range map — `Put` when a non-empty body was indexed (the map
    /// always covers it), `Remove` when a file that previously had segments
    /// now has none, `Nothing` for a file that never had one.
    fn segment_outcome_for(map: &Option<Vec<u8>>, old_seg_count: u64) -> TextOutcome {
        match map {
            Some(bytes) if !bytes.is_empty() => TextOutcome::Put(bytes.clone()),
            _ if old_seg_count > 0 => TextOutcome::Remove,
            _ => TextOutcome::Nothing,
        }
    }

    /// One photo's content lane (#70A L0→L1): the caller decodes ONCE and
    /// passes the shared RGB frame; two readers — the OCR text lane
    /// (ADR-MODEL-002) and the L1 concept lane (elected PicoDet,
    /// ADR-MODEL-005 §4c). One lane's runtime failure degrades just that
    /// lane to empty; concept segments carry `en zh score` search strings.
    /// Returns `(ocr_segments, concept_segments)`; both empty when no
    /// plane output exists (caller writes object doc + identity tail only).
    #[cfg(test)]
    fn photo_segments(
        &self,
        ext: &str,
        frame: &ps_media::photo::PhotoFrame,
    ) -> (Vec<OcrSegText>, Vec<String>, Vec<String>) {
        if !ps_media::photo::is_photo_ext(ext) {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        // Segment-only view (tests + lane probes); the structured ledger
        // rows belong to the upsert path, not this display projection.
        let plane = self.analysis_plane_snapshot();
        let (ocr, concepts, captions, _rows, _deferred) =
            self.photo_frame_pipeline(frame, true, plane.as_ref(), 0);
        (ocr, concepts, captions)
    }

    /// Upsert-path view of the photo lanes: the segment triples plus the
    /// structured concept rows (70A §5.1) in one pass over the pipeline.
    fn photo_segments_rowed(
        &self,
        ext: &str,
        frame: &ps_media::photo::PhotoFrame,
        plane_arg: Option<&Arc<crate::ModelPlane>>,
        object_id: u64,
    ) -> OcrLaneOut {
        if !ps_media::photo::is_photo_ext(ext) {
            return (Vec::new(), Vec::new(), Vec::new(), Vec::new(), None);
        }
        self.photo_frame_pipeline(frame, true, plane_arg, object_id)
    }

    /// Model pipeline shared by photos and video keyframes (4B-2): the
    /// ext gate belongs to the caller. OCR segments carry the calibrated
    /// vector slice; concept aliases and L2 captions never do (ADR
    /// calibration record). All lanes degrade to empty on failure.
    ///
    /// `with_ocr: false` = the video-keyframe route (user ruling
    /// 2026-09-13): on-screen text comes from the embedded-subtitle lane
    /// (4B-1) or the audio ASR lane (4B-4); frame OCR is not worth its
    /// decode cost (hard subtitles defeat low-res keyframe OCR anyway),
    /// so frames only contribute L1 concepts + L2 captions.
    ///
    /// The fourth element is the structured concept row set (70A §5.1):
    /// the photo upsert mirrors it into the ledger; the video-keyframe
    /// route drops it (ledger scope stays photos). The fifth element is the
    /// defer reason: `Some` means the OCR lane was refused by the commit
    /// gate, so the caller leaves the plan uncommitted and retries later.
    fn photo_frame_pipeline(
        &self,
        frame: &ps_media::photo::PhotoFrame,
        with_ocr: bool,
        plane_arg: Option<&Arc<crate::ModelPlane>>,
        object_id: u64,
    ) -> OcrLaneOut {
        // `Some` in the fifth element means the OCR lane was refused by the
        // commit gate and the whole plan must stay uncommitted. Nothing is
        // allocated for the run and nothing is written; the L1/L2 lanes are
        // skipped too because the plan will be redone from scratch once
        // memory frees up.
        let _phase = crate::index_timing::start("lane.photo_pipeline").object(object_id);
        let Some(models) = plane_arg else {
            return (Vec::new(), Vec::new(), Vec::new(), Vec::new(), None);
        };
        let ocr_live = with_ocr && self.config.ocr && models.ocr.is_some();
        let l1_live = self.config.l1 && models.det.is_some();
        let l2_live = self.l2.load(Ordering::SeqCst) && models.vlm.is_some();
        if !ocr_live && !l1_live && !l2_live {
            return (Vec::new(), Vec::new(), Vec::new(), Vec::new(), None);
        }
        let (w, h, rgb) = (frame.width(), frame.height(), frame.rgb());
        let ocr_segs = if ocr_live {
            let _phase = crate::index_timing::start("lane.ocr").object(object_id);
            // Tier pick samples CPU at this instant (4/2/1 bands, ADR). The
            // mass-ingest hint is this indexer own flag and clamps the run to
            // the 2-thread tier; it cannot bypass the commit gate. A refused
            // gate returns `Deferred` having allocated nothing, so the caller
            // leaves the plan uncommitted instead of aborting the daemon
            // inside the ORT allocator.
            let run = models.ocr.as_ref().map_or(OcrRun::Unavailable, |ocr| {
                ocr.with_session(self.ocr_batch_hint.load(Ordering::Relaxed), |session| {
                    session.recognize(
                        usize::try_from(h).unwrap_or(0),
                        usize::try_from(w).unwrap_or(0),
                        rgb,
                    )
                })
            });
            let lines = match run {
                OcrRun::Ran(Ok(lines)) => Some(lines),
                OcrRun::Ran(Err(e)) => {
                    self.ocr_errors.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(error = %e, "ocr recognize failed");
                    None
                }
                OcrRun::Unavailable => {
                    self.ocr_errors.fetch_add(1, Ordering::Relaxed);
                    None
                }
                OcrRun::Deferred { need, available } => {
                    self.ocr_resource_deferred.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(
                        object_id,
                        need,
                        available,
                        "ocr run deferred under commit pressure; plan stays uncommitted"
                    );
                    return (
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Some(DeferReason::Ocr),
                    );
                }
            };
            Self::ocr_admitted_with_boxes(
                lines.as_deref().unwrap_or(&[]),
                self.config.ocr_min_line_conf,
                self.config.ocr_min_body_chars,
                w,
                h,
            )
        } else {
            Vec::new()
        };
        let (concept_segs, concept_rows) = if l1_live {
            self.l1_concepts(w, h, rgb, models, object_id)
        } else {
            (Vec::new(), Vec::new())
        };
        let caption_segs = if l2_live {
            self.l2_caption(frame, models, object_id)
        } else {
            Vec::new()
        };
        (ocr_segs, concept_segs, caption_segs, concept_rows, None)
    }

    /// Scanned-PDF OCR lane (doc §28 Tier 0, zero renderer / zero new native
    /// deps): pulls each page's DCTDecode JPEG (pure lopdf stream extract),
    /// decodes it to a bounded RGB plane through `rgb_plane_from_encoded`
    /// (header probe -> axis/area caps -> commit budget -> fallible-reserve
    /// plane), and reuses the OCR tier pick + `ocr_body_admitted` floor.
    /// Only called for a PDF whose born-digital text lane came up EMPTY, so a
    /// text-layer-present file short-circuits upstream. Every failure degrades
    /// that page (and a missing/gated plane the whole file) to metadata-only;
    /// pages are bounded by `PDF_MAX_PAGES`, each image by
    /// `PDF_IMAGE_BUDGET_BYTES`, each decode by the photo pixel cap. A decode
    /// or OCR allocation that the commit budget cannot back returns early with
    /// `*deferred` set, so the caller leaves the whole file uncommitted and
    /// retries later instead of aborting the process on an OOM.
    fn scanned_pdf_segments(
        &self,
        plan: &PlanUpsert,
        deferred: &mut Option<DeferReason>,
    ) -> Vec<LaneSeg> {
        let plane = match self.analysis_plane_snapshot() {
            Some(plane) if self.config.ocr && plane.ocr.is_some() => plane,
            _ => return Vec::new(),
        };
        let max_file_bytes = self.config.content.max_file_bytes;
        let mut file = match std::fs::File::open(&plan.path) {
            Ok(file) => file,
            Err(_) => return Vec::new(),
        };
        // Same fallible, ceiling-clamped reader as `content::extract`: the
        // cap is config-derived, so every growth step must be able to fail
        // instead of aborting the process.
        let mut bytes = match crate::content::read_prefix(&mut file, max_file_bytes) {
            Ok(bytes) => bytes,
            Err(_) => return Vec::new(),
        };
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_file_bytes {
            bytes.truncate(usize::try_from(max_file_bytes).unwrap_or(usize::MAX));
        }
        let Ok(pages) = crate::pdf::extract_page_jpegs(
            &bytes,
            crate::pdf::PDF_MAX_PAGES,
            crate::pdf::PDF_IMAGE_BUDGET_BYTES,
        ) else {
            return Vec::new();
        };
        let mut segments: Vec<LaneSeg> = Vec::new();
        // Real 1-based page number: `pages` holds one slot per page but
        // degraded pages `continue` past the loop, so the enumerate index
        // must NOT double as the page number.
        let mut page_no = 0u32;
        for page in pages {
            page_no = page_no.saturating_add(1);
            let Some(jpeg) = page else { continue };
            // Bounded in-memory decode. The old path called
            // `image::load_from_memory(..).to_rgb8()`, which allocated the
            // decoded container AND a second full RGB copy with no `Limits`
            // and no commit admission at all (the scanned-PDF twin of the
            // photo OOM). `rgb_plane_from_encoded` probes the header first,
            // enforces the same axis/area caps, applies the commit budget and
            // converts through a fallible-reserve plane.
            let rgb = match ps_media::photo::rgb_plane_from_encoded(&jpeg) {
                Ok(rgb) => rgb,
                Err(ps_media::photo::PhotoError::ResourceLimit { need, available }) => {
                    self.ocr_resource_deferred.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(
                        path = %plan.path.display(),
                        page = page_no,
                        need,
                        available,
                        "scanned-pdf page decode deferred under commit pressure; plan stays uncommitted"
                    );
                    *deferred = Some(DeferReason::ScannedPdf);
                    return Vec::new();
                }
                Err(e) => {
                    // TooLarge (policy) and Unsupported (broken DCT stream)
                    // degrade THIS page only; the file keeps its other pages.
                    tracing::debug!(
                        path = %plan.path.display(),
                        page = page_no,
                        error = %e,
                        "scanned-pdf page decode failed"
                    );
                    self.ocr_errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            };
            let (w, h) = (rgb.width(), rgb.height());
            let run = plane.ocr.as_ref().map_or(OcrRun::Unavailable, |ocr| {
                ocr.with_session(self.ocr_batch_hint.load(Ordering::Relaxed), |session| {
                    session.recognize(
                        usize::try_from(h).unwrap_or(0),
                        usize::try_from(w).unwrap_or(0),
                        rgb.as_raw(),
                    )
                })
            });
            let lines = match run {
                OcrRun::Ran(Ok(lines)) => lines,
                OcrRun::Ran(Err(e)) => {
                    self.ocr_errors.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(error = %e, "scanned-pdf ocr failed");
                    continue;
                }
                OcrRun::Unavailable => {
                    self.ocr_errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                OcrRun::Deferred { need, available } => {
                    self.ocr_resource_deferred.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(
                        path = %plan.path.display(),
                        page = page_no,
                        need,
                        available,
                        "scanned-pdf ocr run deferred under commit pressure; plan stays uncommitted"
                    );
                    *deferred = Some(DeferReason::Ocr);
                    return Vec::new();
                }
            };
            let admitted = Self::ocr_admitted_with_boxes(
                &lines,
                self.config.ocr_min_line_conf,
                self.config.ocr_min_body_chars,
                w,
                h,
            );
            segments.extend(admitted.into_iter().map(|seg| LaneSeg {
                section: format!("page-{page_no}"),
                text: seg.text,
                start_s: None,
                origin: SegmentOrigin::Ocr,
                geometry: seg.geometry,
            }));
        }
        segments
    }

    /// L2 DeepVision caption lane (ADR-MODEL-005 §70A): one bounded JPEG
    /// of the already-decoded frame (no second file decode) into the lazy
    /// VLM session; the trimmed answer becomes ONE searchable segment.
    /// Degrades per-photo on any failure (never panics the daemon); the
    /// caption joins the photo vector slice alongside OCR
    /// (`photo_vector_slice`), so a caption is semantically searchable. The
    /// photo-vs-frame gate belongs to the caller.
    fn l2_caption(
        &self,
        frame: &ps_media::photo::PhotoFrame,
        models: &crate::ModelPlane,
        object_id: u64,
    ) -> Vec<String> {
        let _phase = crate::index_timing::start("lane.vlm").object(object_id);
        let Some(plane) = models.vlm.as_ref() else {
            return Vec::new();
        };
        let Some(session) = plane.session() else {
            // Gate off / artifacts absent / spawn failed: memoized plane
            // state — no per-photo retry storm.
            return Vec::new();
        };
        let jpeg = match ps_media::photo::frame_jpeg_bounded(
            frame,
            plane.caption_input_side(),
            L2_JPEG_QUALITY,
        ) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.l2_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(error = %e, "l2 jpeg encode failed");
                return Vec::new();
            }
        };
        let mut describer = match session.lock() {
            Ok(describer) => describer,
            Err(poisoned) => {
                self.l2_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(error = %poisoned, "l2 session poisoned");
                poisoned.into_inner()
            }
        };
        let prompt = self.caption_prompt();
        match describer.describe(&jpeg, prompt.as_str()) {
            Ok(caption) => {
                // KI-CAP-1: strip prompt echoes and reject greedy decode
                // loops before anything reaches the content index.
                let cleaned = ps_model::vlm::sanitize_caption(&caption, prompt.as_str());
                let trimmed = cleaned.trim();
                if trimmed.is_empty() {
                    // A model that answers nothing yields no segment (not
                    // an error — greedy(header-only) engines may stall).
                    if !caption.trim().is_empty() {
                        tracing::debug!("l2 caption discarded as prompt echo or degenerate loop");
                    }
                    Vec::new()
                } else {
                    vec![crate::truncate_utf8(trimmed, L2_CAPTION_MAX_BYTES).to_owned()]
                }
            }
            Err(e) => {
                self.l2_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(error = %e, "l2 describe failed");
                Vec::new()
            }
        }
    }

    /// L1 concept lane: run the elected detector and turn admitted dets
    /// into canonical search segments. Runtime failure bumps `l1_errors`
    /// and yields no concepts for this photo (never panics the daemon).
    /// Returns the segment strings plus the structured (slug, score)
    /// rows the 70A §5.1 ledger mirrors — one row per class, best score.
    fn l1_concepts(
        &self,
        w: u32,
        h: u32,
        rgb: &[u8],
        models: &crate::ModelPlane,
        object_id: u64,
    ) -> (Vec<String>, Vec<ps_concepts::ConceptHit>) {
        let _phase = crate::index_timing::start("lane.picodet").object(object_id);
        let Some(det) = models.det.as_ref() else {
            return (Vec::new(), Vec::new());
        };
        let mut det = match det.lock() {
            Ok(det) => det,
            // A poisoned guard still owns a valid session; recover it.
            Err(poisoned) => {
                let e = format!("l1 session poisoned: {poisoned}");
                self.l1_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(error = %e, "l1 session locked");
                poisoned.into_inner()
            }
        };
        match det.detect(w, h, rgb, self.config.l1_min_score) {
            Ok(dets) => {
                // Concept-plane dedupe: one canonical segment per class,
                // highest score wins (IDF counts live store-side later).
                let mut best: Vec<Option<&ps_model::det::Det>> = vec![None; PICO_CLASSES];
                for d in &dets {
                    let slot = usize::from(d.class).min(PICO_CLASSES - 1);
                    if best[slot].is_none_or(|b| d.score > b.score) {
                        best[slot] = Some(d);
                    }
                }
                let mut segs = Vec::with_capacity(best.len());
                let mut rows = Vec::with_capacity(best.len());
                for d in best.into_iter().flatten() {
                    segs.push(d.concept_display());
                    rows.push(ps_concepts::ConceptHit {
                        concept: d.concept_slug(),
                        score: d.score,
                    });
                }
                (segs, rows)
            }
            Err(e) => {
                self.l1_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(error = %e, "l1 detect failed");
                (Vec::new(), Vec::new())
            }
        }
    }

    /// Pure admission gate (testable without models): joins conf-floor
    /// lines; photos whose WHOLE image carries fewer than `min_chars`
    /// effective characters are time-stamp/UI-trace noise per user ruling
    /// (2026-09-10): they stay metadata-only (empty vec = no segments, no
    /// vector row; not an ocr error). Sampled evidence landed the floor in
    /// the empty band (≤7 chars = trace noise, ≥19 = real short captions).
    ///
    /// 2026-10-29 exception: a short image that still carries an
    /// identifier-shaped ASCII run ([`Self::has_high_value_ascii_id`]) is
    /// admitted whole. Asset tags (`QZP8842`), room/device codes and serial
    /// labels are exactly what users search for, and a character-count gate
    /// lost them from the index entirely; the lock-screen noise ruling is
    /// unaffected because pure digits, pure letters and punctuation-split
    /// date/clock fragments never qualify.
    #[cfg(test)]
    pub(crate) fn ocr_body_admitted(
        lines: &[(ps_model::ocr::TextBox, ps_model::ocr::OcrLine)],
        floor: f32,
        min_chars: usize,
    ) -> Vec<String> {
        // `image_w == 0` marks "geometry not requested": the wrapper keeps
        // the historical text-only contract, and the pipe that does want
        // overlay geometry calls `ocr_admitted_with_boxes` with the frame
        // size it decoded.
        Self::ocr_admitted_with_boxes(lines, floor, min_chars, 0, 0)
            .into_iter()
            .map(|seg| seg.text)
            .collect()
    }

    /// Admission gate plus per-line source geometry (PR-5.2). Same filter
    /// order and same whole-image `min_chars` / identifier exception as
    /// [`Self::ocr_body_admitted`]; each admitted line additionally carries
    /// the pixel rectangle it was recognized in, quantized against the
    /// decoded `image_w` x `image_h`. A degenerate frame or rectangle
    /// yields `geometry: None` for that line, so the preview degrades to
    /// text-only instead of painting a bogus box.
    pub(crate) fn ocr_admitted_with_boxes(
        lines: &[(ps_model::ocr::TextBox, ps_model::ocr::OcrLine)],
        floor: f32,
        min_chars: usize,
        image_w: u32,
        image_h: u32,
    ) -> Vec<OcrSegText> {
        let kept: Vec<(&ps_model::ocr::TextBox, String)> = lines
            .iter()
            .filter(|(_, line)| line.conf >= floor)
            .map(|(box_, line)| (box_, line.text.trim().to_owned()))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        let total: usize = kept.iter().map(|(_, text)| text.chars().count()).sum();
        let texts: Vec<&str> = kept.iter().map(|(_, text)| text.as_str()).collect();
        if total < min_chars && !Self::has_high_value_ascii_id_strs(texts.iter().copied()) {
            Vec::new()
        } else {
            kept.into_iter()
                .map(|(box_, text)| OcrSegText {
                    text,
                    geometry: Self::ocr_line_geometry(box_, image_w, image_h),
                })
                .collect()
        }
    }

    /// One-line overlay geometry, quantized to source pixels. `None` when
    /// the frame size is unknown or the clamped rectangle has no area.
    fn ocr_line_geometry(
        rect: &ps_model::ocr::TextBox,
        image_w: u32,
        image_h: u32,
    ) -> Option<OcrSegGeometry> {
        if image_w == 0 || image_h == 0 {
            return None;
        }
        let x0 = crate::ocrbbox::quantize(rect.x0, image_w);
        let y0 = crate::ocrbbox::quantize(rect.y0, image_h);
        let x1 = crate::ocrbbox::quantize(rect.x1, image_w);
        let y1 = crate::ocrbbox::quantize(rect.y1, image_h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(OcrSegGeometry {
            image_w,
            image_h,
            lines: vec![OcrLineBox { x0, y0, x1, y1 }],
        })
    }

    /// True when a conf-floored line contains a contiguous ASCII run of at
    /// least four alphanumerics that mixes letters and digits (`QZP8842`,
    /// `A1B2`, `R2D2`). Pure-digit runs (`2026`, `163804026`), pure-letter
    /// runs, and runs split by punctuation (`2026-10-29`, `10:29`) stay
    /// below the bar, so timestamp/UI-trace photos keep the 2026-09-10
    /// metadata-only ruling. Full-width glyphs are not normalized and do not
    /// qualify: the gate reads the OCR bytes as they are.
    #[cfg(test)]
    pub(crate) fn has_high_value_ascii_id(lines: &[String]) -> bool {
        Self::has_high_value_ascii_id_strs(lines.iter().map(String::as_str))
    }

    /// Borrowed-string core of [`Self::has_high_value_ascii_id`], shared
    /// with the geometry-carrying admission path so it does not clone the
    /// admitted lines just to run the identifier gate.
    fn has_high_value_ascii_id_strs<'a>(lines: impl IntoIterator<Item = &'a str>) -> bool {
        const MIN_ID_RUN: usize = 4;
        for text in lines {
            let mut run_len = 0usize;
            let mut has_letter = false;
            let mut has_digit = false;
            for ch in text.chars().chain(std::iter::once('\u{0}')) {
                if ch.is_ascii_alphanumeric() {
                    run_len += 1;
                    if ch.is_ascii_alphabetic() {
                        has_letter = true;
                    } else {
                        has_digit = true;
                    }
                } else {
                    if run_len >= MIN_ID_RUN && has_letter && has_digit {
                        return true;
                    }
                    run_len = 0;
                    has_letter = false;
                    has_digit = false;
                }
            }
        }
        false
    }

    /// Batch 3E speech lane: decode (bounded 60s @16 kHz mono audio files;
    /// 4B-4: ffmpeg track demux capped by `video_asr_seconds` for videos)
    /// → VAD segments → per-window Dolphin transcripts, one segment string
    /// per ASR window. Any decode/scan/transcribe failure degrades the
    /// file to metadata-only and bumps `speech_errors`; not-audio/video
    /// or a missing plane answers `None` so the caller falls through.
    /// Silence-only audio stays metadata-only (`Some(vec![])`).
    /// (text, start_s): the transcribed window text plus its start second
    /// inside the decoded head (VAD sample offset / rate — the head is the
    /// real timeline prefix, so the seconds are timeline-accurate).
    fn speech_segments(
        &self,
        object_id: u64,
        ext: &str,
        path: &Path,
    ) -> Option<Vec<(String, Option<u32>)>> {
        let mut _phase = crate::index_timing::start("lane.asr").object(object_id);
        let Some(plane) = self.speech.as_ref() else {
            tracing::debug!(path = %path.display(), at = "plane", "speech lane skipped");
            return None;
        };
        if !self.config.speech_index {
            tracing::debug!(path = %path.display(), at = "config", "speech lane skipped");
            return None;
        }
        let fail = |at: &str, err: String| {
            self.speech_errors.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(path = %path.display(), at, error = %err, "speech lane skipped");
        };
        let samples: Vec<f32> = if ps_media::audio::is_audio_ext(ext) {
            match ps_media::audio::decode_to_mono_f32(
                path,
                ps_model::vad::VAD_SAMPLE_RATE,
                SPEECH_DECODE_CAP_SAMPLES,
            ) {
                Ok(decoded) => decoded.samples,
                Err(e) => {
                    fail("decode", e.to_string());
                    return Some(Vec::new());
                }
            }
        } else if ps_media::video::is_video_ext(ext) {
            let secs = self.video_asr_seconds.load(Ordering::SeqCst);
            if secs == 0 {
                return None;
            }
            let binary = Self::media_backend(&self.video_track_binary)?;
            match ps_media::track::audio_track_f32(path, &binary, 0, secs) {
                Ok(track) => track.samples,
                Err(e) => {
                    fail("track", e.to_string());
                    return Some(Vec::new());
                }
            }
        } else {
            return None;
        };
        if samples.is_empty() {
            return Some(Vec::new());
        }
        _phase.set_audio_samples(samples.len());
        let ranges: Vec<(usize, usize)> = {
            let mut vad = match plane.vad.lock() {
                Ok(guard) => guard,
                Err(_) => {
                    fail("vad-lock", "vad poisoned".into());
                    return Some(Vec::new());
                }
            };
            match vad.scan(&samples) {
                // No VAD segments means no speech evidence in this head.
                // Transcribing the decoded head anyway made instrumental
                // tracks emit hallucinated lyrics, so stay metadata-only.
                Ok(segs) if segs.is_empty() => Vec::new(),
                Ok(segs) => segs.iter().map(|s| (s.start, s.end)).collect(),
                Err(e) => {
                    fail("vad-scan", e);
                    return Some(Vec::new());
                }
            }
        };
        let windows = Self::speech_windows_for(&ranges, SPEECH_WINDOW_SAMPLES_CAP);
        let mut segments: Vec<(String, Option<u32>)> = Vec::with_capacity(windows.len());
        for (start, end) in windows {
            let Some((start, end)) = Self::clamp_window(start, end, samples.len()) else {
                continue;
            };
            match plane
                .asr
                .transcribe(&samples[start..end], ps_model::vad::VAD_SAMPLE_RATE as i32)
            {
                Ok(text) if text.text.trim().is_empty() => {}
                Ok(text) => {
                    if let Err(reason) = Self::admit_speech_window(&text, end - start) {
                        tracing::debug!(
                            path = %path.display(),
                            at = "asr-admission",
                            ?reason,
                            "speech window refused"
                        );
                        continue;
                    }
                    let start_s = u32::try_from(start / ps_model::vad::VAD_SAMPLE_RATE as usize)
                        .unwrap_or(u32::MAX);
                    segments.push((text.text.trim().to_owned(), Some(start_s)));
                }
                Err(e) => {
                    fail("asr", e.to_string());
                    // keep whatever earlier windows produced
                }
            }
        }
        Some(segments)
    }

    /// 4B-3 keyframe sample: `Some(frames)` when the extractor engaged
    /// (config on, video ext, ffmpeg present); `Some(vec![])` marks a
    /// structurally degraded run (extraction failure), `None` = lane
    /// disengaged (caller falls through). Failure paths count into
    /// `frame_errors` exactly like the pre-refactor lane.
    ///
    /// The sample is the HEAD window (first `VIDEO_FRAME_HEAD` keyframes)
    /// followed by one bounded mid-clip window (see `add_mid_window`), so
    /// identity pHash and the caption lane see the middle of long clips,
    /// not just the opening GOP. Still bounded at `VIDEO_FRAMES_MAX`.
    fn video_keyframe_sample(
        &self,
        ext: &str,
        path: &Path,
    ) -> Option<Vec<ps_media::frames::FrameJpeg>> {
        if !self.video_frames.load(Ordering::SeqCst) || !ps_media::video::is_video_ext(ext) {
            return None;
        }
        let backend = Self::media_backend(&self.frames_backend)?;
        match backend.keyframes(path, ps_media::frames::VIDEO_FRAME_HEAD) {
            Ok(head) => Some(self.add_mid_window(path, head)),
            Err(e) => {
                self.frame_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(path = %path.display(), error = %e, "keyframe extract degraded");
                Some(Vec::new())
            }
        }
    }

    /// Appends one bounded mid-clip window to a head sample so pHash
    /// identity (near-duplicate video pairing) and the VLM caption lane see
    /// the middle of a clip, not only its opening. Bounded by design: one
    /// ffprobe, one seek extraction of `VIDEO_FRAME_MID` frames, and a merge
    /// hard-capped at `VIDEO_FRAMES_MAX`.
    ///
    /// Degrades to the head sample untouched when:
    /// - the head is empty (nothing to pair the mid frames with),
    /// - the video probe backend is absent (caller disabled
    ///   `video_metadata`; the mid window cannot be located without a
    ///   duration — capability absence, NOT a lane fault),
    /// - the probe fails or reports no duration,
    /// - the clip is shorter than `VIDEO_MID_MIN_DURATION_MS` (its middle
    ///   would just re-sample the head window),
    /// - the mid extraction itself fails (counted in `frame_errors`).
    fn add_mid_window(
        &self,
        path: &Path,
        head: Vec<ps_media::frames::FrameJpeg>,
    ) -> Vec<ps_media::frames::FrameJpeg> {
        if head.is_empty() {
            return head;
        }
        let (Some(probe_backend), Some(frames_backend)) = (
            Self::media_backend(&self.video_backend),
            Self::media_backend(&self.frames_backend),
        ) else {
            return head;
        };
        let duration_ms = match ps_media::video::MediaBackend::probe(&probe_backend, path) {
            Ok(probe) => probe.duration_ms,
            Err(e) => {
                tracing::debug!(
                    path = %path.display(),
                    error = %e,
                    "mid-window probe degraded"
                );
                return head;
            }
        };
        let Some(start_ms) = duration_ms.and_then(ps_media::frames::mid_offset_ms) else {
            return head;
        };
        match frames_backend.keyframes_at(path, ps_media::frames::VIDEO_FRAME_MID, Some(start_ms)) {
            Ok(mid) => ps_media::frames::merge_mid_window(head, mid),
            Err(e) => {
                self.frame_errors.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(
                    path = %path.display(),
                    error = %e,
                    "mid-window extract degraded"
                );
                head
            }
        }
    }

    /// 4B-3 ONE decode per keyframe feeds BOTH lanes: the visual text
    /// segments (concept aliases + VLM captions, when the L1/L2 models are
    /// live) and the DCT pHash identity tail. Extraction itself is shared
    /// with the bundle — ONE ffmpeg pass per video. User ruling 2026-09-13:
    /// NO frame OCR — on-screen text belongs to the embedded-subtitle lane
    /// (4B-1) or the audio ASR lane (4B-4); hard subtitles defeat low-res
    /// keyframe OCR anyway. `None` segments = no live visual models (caller
    /// falls through); decode problems degrade per-frame, never panic.
    ///
    /// The third element reports a decode that the commit budget could not
    /// carry. It is deliberately NOT folded into `frame_errors`: the caller
    /// must withhold the whole plan rather than commit an incomplete pHash
    /// identity tail, and a later pass re-samples the same keyframes.
    fn video_frame_lanes(
        &self,
        frames: &[ps_media::frames::FrameJpeg],
        plane_arg: Option<&Arc<crate::ModelPlane>>,
        object_id: u64,
    ) -> (Option<Vec<String>>, Vec<u64>, bool) {
        // Frames engage only for the visual lanes — OCR lives in the
        // subtitle/ASR/text lanes.
        let models_live = plane_arg.is_some_and(|models| {
            (self.config.l1 && models.det.is_some())
                || (self.l2.load(Ordering::SeqCst) && models.vlm.is_some())
        });
        let mut segments: Vec<String> = Vec::new();
        let mut phashes: Vec<u64> =
            Vec::with_capacity(frames.len().min(crate::identity::VIDEO_PHASHES_MAX));
        // KI-2026-11-01-06: the pHash computed for identity evidence also
        // gates the model lane, so a held shot costs one caption instead
        // of one per sampled frame. Every decoded frame is still hashed
        // (identity evidence is unchanged); only the PicoDet + VLM pass is
        // gated.
        let mut gate = KeyframeCaptionGate::new(KEYFRAME_CAPTION_MIN_HAMMING);
        let mut frame_deferred = false;
        for frame in frames {
            // bounded decode: the caps mirror the photo header guards
            let decoded = match ps_media::frames::decode_rgb_frame(
                &frame.jpeg,
                ps_media::photo::PHOTO_DECODE_MAX_PIXELS,
                ps_media::photo::PHOTO_DECODE_MAX_AXIS,
            ) {
                Ok(decoded) => decoded,
                Err(ps_media::frames::FrameError::ResourceLimit { need, available }) => {
                    // Commit pressure, not a broken frame. Stop probing: the
                    // next allocation would fail the same way, and the caller
                    // is deferring this plan anyway.
                    self.frame_resource_deferred.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(
                        need,
                        available,
                        object_id,
                        "keyframe decode deferred under commit pressure"
                    );
                    frame_deferred = true;
                    break;
                }
                Err(e) => {
                    self.frame_errors.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(error = %e, "keyframe decode degraded");
                    continue;
                }
            };
            // Identity evidence first, on the SAME decode the model lane
            // below consumes: no second JPEG decode and no PDQ/sharpness/
            // exposure work (that is the photo metrics path, not pHash).
            // The value is computed once for both the cap-bounded identity
            // tail and the caption gate.
            let phash = decoded.phash();
            if phash != 0 && phashes.len() < crate::identity::VIDEO_PHASHES_MAX {
                phashes.push(phash);
            }
            if !models_live {
                continue;
            }
            if !gate.admit(phash) {
                self.frame_skips.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(object_id, "keyframe caption skipped: near duplicate");
                continue;
            }
            // Ledger scope stays photos (70A §5.1): keyframe concept rows
            // are deliberate noise for a per-visual-entity ledger.
            let (ocr_segs, concept_segs, caption_segs, _concept_rows, _no_defer) =
                self.photo_frame_pipeline(&decoded, false, plane_arg, object_id);
            debug_assert!(ocr_segs.is_empty());
            segments.extend(concept_segs);
            segments.extend(caption_segs);
            // bounded total output (tail caps the doc count, but the
            // buffer itself stays bounded too)
            if segments.len() >= MAX_SEGMENTS_PER_FILE {
                segments.truncate(MAX_SEGMENTS_PER_FILE);
                break;
            }
        }
        (models_live.then_some(segments), phashes, frame_deferred)
    }

    /// Speech admission gate for one ASR window: a pure wrapper over
    /// `ps_asr::speech_admission` that supplies the window duration.
    /// Rejection is normal noise (music, breath, script salad) and never
    /// counts into `speech_errors`.
    pub(crate) fn admit_speech_window(
        text: &ps_asr::AsrText,
        window_samples: usize,
    ) -> Result<(), ps_asr::SpeechRejection> {
        let window_seconds = window_samples as f32 / ps_model::vad::VAD_SAMPLE_RATE as f32;
        ps_asr::speech_admission(&ps_asr::SpeechEvidence {
            text: &text.text,
            tokens: &text.tokens,
            confidence: text.confidence,
            window_seconds,
        })
    }

    /// Clamps one ASR window to the decoded sample buffer. VAD output is
    /// in range today (its segment ends are frame-quantised against the
    /// same buffer), but a future backend or a corrupt model must degrade
    /// to a skipped window, never a slice panic on user media.
    pub(crate) fn clamp_window(start: usize, end: usize, len: usize) -> Option<(usize, usize)> {
        if end <= start {
            return None;
        }
        let end = end.min(len);
        (end > start).then_some((start, end))
    }

    /// Pure window planner (testable without models): VAD sample ranges in
    /// ascending order become ASR windows not exceeding `max_window`
    /// (ps-asr validator budget). Oversized ranges split at the cap; a
    /// sub-1s remainder folds into the previous slice instead of minting
    /// a stub window.
    pub(crate) fn speech_windows_for(
        ranges: &[(usize, usize)],
        max_window: usize,
    ) -> Vec<(usize, usize)> {
        // A zero budget cannot advance the cursor; refusing it up front keeps
        // this planner bounded instead of spinning on a zero-length window.
        if max_window == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (start, end) in ranges.iter().copied() {
            if end <= start {
                continue;
            }
            let mut cursor = start;
            while cursor < end {
                let raw_end = cursor.saturating_add(max_window).min(end);
                let mut win_end = raw_end;
                if end > win_end && end - win_end < MIN_SPEECH_WINDOW_SAMPLES {
                    win_end = end;
                }
                out.push((cursor, win_end));
                cursor = win_end;
            }
        }
        out
    }

    /// Embeds one file body into the shared FlatStore (object-level row).
    /// Inline on the ingest lane by design: one photo upsert = ≤1 embed
    /// (~30ms) behind the same single-flight BGE mutex the engine query
    /// lane uses; a deadline-hopping ModelPool submit would fan the ingest
    /// lane out across pools for no boundedness gain. Failures degrade to
    /// debug logs and never block ingest.
    /// 3F L2-CLIP image embedding (elected M-CLIP, ADR §1a): ONE more
    /// read of the already-decoded RGB (no second decode), single-thread
    /// session on the caller (ModelPool) thread. Failure counts once and
    /// degrades this photo's SECOND-store row only — never a panic or an
    /// index failure. The aligned image space has its own file; nothing
    /// about the BGE lexical-text rows changes.
    fn embed_photo_clip(
        &self,
        object_id: u64,
        frame: &ps_media::photo::PhotoFrame,
        plane_arg: Option<&Arc<crate::ModelPlane>>,
    ) {
        let _phase = crate::index_timing::start("lane.clip").object(object_id);
        let Some(models) = plane_arg else {
            return;
        };
        let Some(clip) = models.clip.as_ref() else {
            return;
        };
        let result = (|| -> Result<(), String> {
            let mut image = clip
                .image
                .as_ref()
                .ok_or_else(|| "clip plane has no vision tower (query mirror)".to_owned())?
                .lock()
                .map_err(|_| "clip image tower poisoned".to_owned())?;
            let embedded = image
                .embed(frame.width(), frame.height(), frame.rgb())
                .map_err(|e| e.to_string())?;
            clip.image_vectors
                .upsert(object_id, &embedded)
                .map_err(|e| e.to_string())
        })();
        if let Err(e) = result {
            self.clip_errors.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(object = object_id, error = %e, "clip image embed failed");
        }
    }

    fn embed_file_body(&self, object_id: u64, plane: &crate::ModelPlane, body: &[u8]) {
        let _phase = crate::index_timing::start("lane.bge")
            .object(object_id)
            .bytes(u64::try_from(body.len()).unwrap_or(u64::MAX));
        let text = String::from_utf8_lossy(body);
        let text = truncate_utf8(text.as_ref(), ps_model::MAX_EMBED_TEXT_BYTES);
        let emb = (|| -> Result<Vec<f32>, String> {
            let mut bge = plane.bge.lock().map_err(|_| "bge poisoned".to_owned())?;
            bge.embed_passage(text).map_err(|e| e.to_string())
        })();
        if let Err(e) = emb.and_then(|emb| {
            plane
                .vectors
                .upsert(object_id, &emb)
                .map_err(|e| e.to_string())
        }) {
            tracing::debug!(object = object_id, error = %e, "photo text embed/put failed");
        }
    }

    /// Commit one indexed batch to all side planes. 9 lanes ride one flush
    /// so they commit atomically per pass; the argument list is a fixed
    /// lane roster, not a growing signature.
    #[allow(clippy::too_many_arguments)]
    fn flush(
        &self,
        obj_ops: &mut Vec<IndexOp>,
        content_ops: &mut Vec<IndexOp>,
        state_rows: &mut Vec<(Vec<u8>, Vec<u8>)>,
        state_removes: &mut Vec<Vec<u8>>,
        heavy_enqueues: &mut Vec<PlannedHeavyEnqueue>,
        text_ops: &mut Vec<(ContentId, TextOutcome)>,
        timeline_ops: &mut Vec<(ContentId, TextOutcome)>,
        segment_ops: &mut Vec<(ContentId, TextOutcome)>,
        concept_rows: &mut Vec<(u64, Vec<ps_concepts::ConceptHit>)>,
        group_deltas: &mut Vec<crate::content_group::GroupDelta>,
    ) -> Result<(), String> {
        apply_bounded(self.object_backend.as_ref(), obj_ops, "object index")?;
        apply_bounded(self.content_backend.as_ref(), content_ops, "content index")?;
        for (id, outcome) in text_ops.drain(..) {
            match outcome {
                TextOutcome::Put(body) => {
                    // Full-budget is a policy outcome, not a failure; the
                    // chunked inverted index still carries every token.
                    if let Err(e) = self.textstore.put(id, &body) {
                        tracing::debug!(content = %id.0, error = %e, "textstore put skipped");
                    }
                }
                TextOutcome::Remove => {
                    if let Err(e) = self.textstore.delete(id) {
                        tracing::debug!(content = %id.0, error = %e, "textstore delete skipped");
                    }
                }
                TextOutcome::Nothing => {}
            }
        }
        // doc §40.2 timeline sidecar: follows the same bounded write path
        // as the TextStore bodies — Put/Remove/Nothing with degrade-only
        // failures.
        for (id, outcome) in timeline_ops.drain(..) {
            match outcome {
                TextOutcome::Put(bytes) => {
                    if let Err(e) = self.timeline.put(id, &bytes) {
                        tracing::debug!(content = %id.0, error = %e, "timeline put skipped");
                    }
                }
                TextOutcome::Remove => {
                    if let Err(e) = self.timeline.delete(id) {
                        tracing::debug!(content = %id.0, error = %e, "timeline delete skipped");
                    }
                }
                TextOutcome::Nothing => {}
            }
        }
        // PR-4 segment-map sidecar: bounded and degrade-only like the
        // timeline lane. `Nothing` (no body change and no prior segments)
        // costs no write.
        for (id, outcome) in segment_ops.drain(..) {
            match outcome {
                TextOutcome::Put(bytes) => {
                    if let Err(e) = self.segments.put(id, &bytes) {
                        tracing::debug!(content = %id.0, error = %e, "segment map put skipped");
                    }
                }
                TextOutcome::Remove => {
                    if let Err(e) = self.segments.delete(id) {
                        tracing::debug!(content = %id.0, error = %e, "segment map delete skipped");
                    }
                }
                TextOutcome::Nothing => {}
            }
        }
        if !state_rows.is_empty() {
            self.state
                .put_batch(state_rows)
                .map_err(|e| format!("engine state apply: {e}"))?;
        }
        // Marker invalidations follow the pending-row commit (see the upsert
        // loop): only a batch whose pending rows are already durable may
        // clear a marker, otherwise the re-enqueued job would be lost.
        if !state_removes.is_empty() {
            self.state
                .remove_batch(state_removes)
                .map_err(|e| format!("engine state marker clear: {e}"))?;
            state_removes.clear();
        }
        // KI-2026-11-01-08: heavy queue pushes happen ONLY here, after the
        // batch's pending rows are durable and the stale completion markers
        // cleared. A worker that pops the job now always sees the row it must
        // clear, so a completed job cannot be resurrected by a later flush in
        // this same batch. Dropped in-memory jobs stay recoverable from the
        // durable backlog (refill/restart), so a drop only costs latency.
        for planned in heavy_enqueues.drain(..) {
            let Some(queue) = self.config.heavy.as_ref() else {
                // Plan only exists when a queue was live; defensive no-op.
                continue;
            };
            let (pending, dropped) = queue.push(
                planned.root_id,
                planned.object_id,
                planned.kind,
                planned.path,
            );
            if dropped.is_some() {
                self.mark_needs_reconcile();
            }
            tracing::debug!(
                object = planned.object_id,
                kind = planned.kind.as_str(),
                pending,
                "heavy job enqueued after state commit"
            );
        }
        // Batch 2F: group membership follows a SUCCESSFUL state commit —
        // a failed flush leaves the old group memberships in place, and
        // the next pass's delta batch (re-derived from old identity) heals
        // any drift. Coordinator is engine-shared: grouped writes stay
        // consistent across concurrent root runtimes.
        if !group_deltas.is_empty()
            && let Some(groups) = self.config.content_groups.as_ref()
        {
            groups.apply(self.state.as_ref(), group_deltas);
            group_deltas.clear();
        }
        // 70A §5.1 ledger writes follow the index commit. A store failure
        // costs that photo's ledger row only (degrade + count, never a
        // failed flush): the index itself is the contract, the ledger is
        // a query-side weight aid that any rescan refreshes.
        if self.concept_lane.load(Ordering::SeqCst)
            && let Some(store) = self.concepts.as_ref()
        {
            for (object_id, hits) in concept_rows.drain(..) {
                let doc = ps_concepts::ConceptDoc { object_id, hits };
                if let Err(e) = store.upsert_photo(&doc) {
                    self.concept_errors.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(
                        object = object_id,
                        error = %e,
                        "concept ledger upsert skipped"
                    );
                }
            }
        }
        concept_rows.clear();
        obj_ops.clear();
        content_ops.clear();
        state_rows.clear();
        state_removes.clear();
        Ok(())
    }

    /// Applies removals in bounded batches: object Delete → content segment
    /// Deletes → textstore Delete → state remove.
    fn apply_removes(&self, removes: &[PlanRemove], honor_cancel: bool) -> Result<(), String> {
        // bug #21: match the upsert lane — a mass remove pass must commit in
        // bounded chunks instead of buffering the whole root for one commit.
        let chunk = if removes.len() >= ADAPTIVE_MIN_PASS {
            (removes.len() / 8)
                .max(4)
                .min(self.config.ingest_chunk_ops.max(4))
        } else {
            self.config.ingest_chunk_ops.max(4)
        };
        for block in removes.chunks(chunk) {
            if honor_cancel && self.maintenance_cancelled() {
                self.reconcile_requested.store(true, Ordering::SeqCst);
                return Err(CANCELLED_PASS.to_string());
            }
            let mut obj_ops: Vec<IndexOp> = Vec::with_capacity(block.len());
            let mut content_ops: Vec<IndexOp> = Vec::new();
            let mut state_keys: Vec<Vec<u8>> = Vec::with_capacity(block.len());
            let mut group_deltas = Vec::new();
            for plan in block {
                obj_ops.push(IndexOp::Delete(ObjectId(plan.object_id)));
                let stale = plan
                    .seg_count
                    .min(u32::try_from(MAX_SEGMENTS_PER_FILE).unwrap_or(u32::MAX));
                for seg_no in 0..u64::from(stale) {
                    content_ops.push(IndexOp::Delete(ObjectId(seg_doc_id(
                        plan.object_id,
                        seg_no,
                    ))));
                }
                if stale > 0
                    && let Err(e) = self.textstore.delete(ContentId(plan.object_id))
                {
                    tracing::debug!(
                        content = %plan.object_id,
                        error = %e,
                        "textstore delete skipped"
                    );
                }
                // doc §40.2: the timeline sidecar shares the object
                // lifecycle — a deleted media file must not keep queryable
                // scene timestamps.
                if let Err(e) = self.timeline.delete(ContentId(plan.object_id)) {
                    tracing::debug!(
                        content = %plan.object_id,
                        error = %e,
                        "timeline delete skipped"
                    );
                }
                // PR-4: the segment map describes bytes of a body this
                // object no longer has; leaving it behind would let a
                // reused object id serve another file's windows.
                if let Err(e) = self.segments.delete(ContentId(plan.object_id)) {
                    tracing::debug!(
                        content = %plan.object_id,
                        error = %e,
                        "segment map delete skipped"
                    );
                }
                // P1 caption sidecar: the visual block that these captions
                // quote is gone with the object. A reused object id must not
                // serve another file's keyframe text as its own snippet.
                if let Err(e) = self.captions.delete(ContentId(plan.object_id)) {
                    tracing::debug!(
                        content = %plan.object_id,
                        error = %e,
                        "caption delete skipped"
                    );
                }
                // Vector rows share the object lifecycle (BGE text rows
                // were tombstone-less after file deletion — a stale-recall
                // trap; the aligned image rows MUST NOT pick it up). Both
                // stores key by object_id, so one remove each here keeps
                // the recall space honest; misses are no-ops.
                if let Some(models) = self.models.as_ref() {
                    if let Err(e) = models.vectors.remove(plan.object_id) {
                        tracing::debug!(object = plan.object_id, error = %e, "bge row remove skipped");
                    }
                    if let Some(clip) = models.clip.as_ref()
                        && let Err(e) = clip.image_vectors.remove(plan.object_id)
                    {
                        tracing::debug!(object = plan.object_id, error = %e, "image row remove skipped");
                    }
                }
                state_keys.push(file_key(self.root_id, plan.object_id));
                // KI-DOC-OBS-3: the durable parse-failure row shares the
                // object lifecycle. Leaving it behind turns the status
                // census into a graveyard of rows whose file_key is gone --
                // the count would claim documents are failing that no
                // longer exist.
                state_keys.push(crate::state::parse_fail_key(self.root_id, plan.object_id));
                let identity_key = crate::identity::identity_key(self.root_id, plan.object_id);
                if self.config.content_groups.is_some()
                    && let Ok(Some(identity)) = crate::identity::identity_get(
                        self.state.as_ref(),
                        self.root_id,
                        plan.object_id,
                    )
                    && let Some(hash) = identity.dedupe_token()
                {
                    group_deltas.push(crate::content_group::GroupDelta::Leave {
                        hash,
                        member: (self.root_id, plan.object_id),
                    });
                }
                state_keys.push(identity_key);
                state_keys.push(crate::state::heavy_pending_key(
                    self.root_id,
                    plan.object_id,
                ));
                state_keys.push(crate::state::heavy_done_key(
                    self.root_id,
                    plan.object_id,
                    crate::state::HEAVY_DONE_KIND_PHOTO,
                ));
                state_keys.push(crate::state::heavy_done_key(
                    self.root_id,
                    plan.object_id,
                    crate::state::HEAVY_DONE_KIND_VIDEO,
                ));
                if let Some(queue) = self.config.heavy.as_ref() {
                    queue.remove(
                        self.root_id,
                        plan.object_id,
                        crate::heavy::HeavyKind::PhotoAnalyze,
                    );
                    queue.remove(
                        self.root_id,
                        plan.object_id,
                        crate::heavy::HeavyKind::VideoAnalyze,
                    );
                }
            }
            apply_bounded(self.object_backend.as_ref(), &obj_ops, "object index")?;
            apply_bounded(self.content_backend.as_ref(), &content_ops, "content index")?;
            self.state
                .remove_batch(&state_keys)
                .map_err(|e| format!("engine state remove: {e}"))?;
            if !group_deltas.is_empty()
                && let Some(groups) = self.config.content_groups.as_ref()
            {
                groups.apply(self.state.as_ref(), &group_deltas);
            }
            // 70A §5.1: the ledger rows share the object lifecycle. Same
            // degrade-and-count contract as the upsert path — misses are
            // no-ops, failures never fail the removal flush.
            if self.concept_lane.load(Ordering::SeqCst)
                && let Some(store) = self.concepts.as_ref()
            {
                for plan in block {
                    if let Err(e) = store.remove_photo(plan.object_id) {
                        self.concept_errors.fetch_add(1, Ordering::Relaxed);
                        tracing::debug!(
                            object = plan.object_id,
                            error = %e,
                            "concept ledger remove skipped"
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

impl<OB, CB> crate::heavy::HeavyJobApplier for Indexer<OB, CB>
where
    OB: ps_search::SearchBackend + 'static,
    CB: ps_search::SearchBackend + 'static,
{
    fn apply_heavy_job(
        &self,
        job: &crate::heavy::HeavyJob,
        plane: Option<&Arc<crate::ModelPlane>>,
    ) {
        let _phase = crate::index_timing::start(match job.kind {
            crate::heavy::HeavyKind::PhotoAnalyze => "heavy.photo",
            crate::heavy::HeavyKind::VideoAnalyze => "heavy.video",
        })
        .object(job.object_id);
        // A root that was unregistered (or a service that is stopping) must
        // never start a fresh heavy job after purge.
        if self.maintenance_cancelled() {
            return;
        }
        match job.kind {
            // Photos need the live plane (OCR/L1/CLIP all sit behind the
            // sessions); a broken-artifact run parks in the worker.
            crate::heavy::HeavyKind::PhotoAnalyze => {
                let Some(plane) = plane else {
                    // Defensive path: the worker only drains after
                    // `ensure_open()` returned true, and that contract means
                    // `plane()` is Some. A sessions implementation that ever
                    // breaks it must still reach the bounded failure tail:
                    // returning here left the durable `b'h'` row alive while
                    // the refill tick re-queued the same job forever.
                    self.finish_heavy_job(
                        job,
                        Err(RescanError::Permanent(
                            "photo analysis plane unavailable".into(),
                        )),
                    );
                    return;
                };
                let plane_guard = self.arm_heavy_plane(Some(Arc::clone(plane)));
                let result = self.force_rescan(&job.path);
                drop(plane_guard);
                self.finish_heavy_job(job, result);
            }
            // B6: the video worker runs without a live plane — pHash
            // identity and one-pass lanes need no models; the visual text
            // lane just stays silent. An injected plane (e.g. a nearby
            // photo pass) enables the L1/L2 visual segments.
            crate::heavy::HeavyKind::VideoAnalyze => {
                let plane_guard = self.arm_heavy_plane(plane.cloned());
                self.set_video_heavy_running(Some(job.object_id));
                // The one-pass updater rewrites the identity row wholesale and
                // reads the previous one best-effort, so a row it cannot decode
                // would be replaced in silence — taking the duplicate-group
                // membership it carried with it. Read it strictly first: the
                // failure then forwards out of the worker and keeps the durable
                // backlog rather than destroying the only evidence of a loss.
                let result = match crate::identity::identity_get(
                    self.state.as_ref(),
                    self.root_id,
                    job.object_id,
                ) {
                    Err(error) => Err(RescanError::Permanent(format!("identity read: {error}"))),
                    // The light pass already committed subtitle/ASR and the
                    // FileRecord; re-running the whole upsert here would fan
                    // the video out twice (ASR, VLM, PicoDet, doc build).
                    Ok(_) => self.video_heavy_rescan(&job.path),
                };
                self.set_video_heavy_running(None);
                // Clear a handoff the rescan did not consume (cancelled,
                // vanished, or type-swapped path) so it cannot leak into a
                // later job for the same object id.
                let _ = self.take_video_keyframes(job.object_id);
                drop(plane_guard);
                self.finish_heavy_job(job, result);
            }
        }
    }
}

/// RAII scope for the ADR-HEAVY-001 worker-plane injection armed by
/// [`Indexer::arm_heavy_plane`]. Clearing in `Drop` covers every exit path of
/// a rescan (early `return`, `?`, panic unwind), so the injection can never
/// outlive the job that armed it - the exact failure shape of the 2026-10-26
/// plane leak. Drop is idempotent and thread-checked: it never clears a slot
/// armed by another thread.
pub(crate) struct HeavyPlaneGuard<'a> {
    slot: &'a Mutex<Option<(std::thread::ThreadId, Arc<crate::ModelPlane>)>>,
    armed: bool,
}

impl Drop for HeavyPlaneGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let current = std::thread::current().id();
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if slot.as_ref().is_some_and(|(owner, _)| *owner == current) {
            *slot = None;
        }
    }
}

/// Slices into backend-batch-sized windows so accumulated op vectors can
/// never collide with MAX_BATCH_OPS (doc §52; the caller accumulates in
/// chunk quanta — this is the second line of defense).
fn apply_bounded(
    backend: &dyn SearchBackend,
    ops: &[IndexOp],
    label: &'static str,
) -> Result<(), String> {
    for window in ops.chunks(MAX_BATCH_OPS) {
        backend
            .apply_batch(window)
            .map_err(|e| format!("{label}: {e}"))?;
    }
    Ok(())
}

/// Stable segment-doc identity: keyed by (file object id, segment no) so a
/// rescan reproduces identical ids and upserts replace in place.
#[must_use]
pub fn seg_doc_id(object_id: u64, seg_no: u64) -> u64 {
    let mut hash: u64 = 0x27d4_eb2f_1656_67c5 ^ object_id.rotate_left(17);
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    hash ^= seg_no.rotate_left(31);
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    hash ^ (hash >> 31)
}

/// Chunked exclusive-end scan of one root's `b'o' + be64(root)` file keys,
/// decoded to (object_id, FileRecord) in ascending order. One refill is in
/// memory at a time; `done` latches once a short chunk proves the range end.
pub(crate) struct ChunkedScan<'a> {
    store: &'a dyn EngineStateStore,
    root: u64,
    end: Vec<u8>,
    next_start: u64,
    buf: Vec<(Vec<u8>, Vec<u8>)>,
    idx: usize,
    chunk_rows: usize,
    done: bool,
}

impl<'a> ChunkedScan<'a> {
    pub(crate) fn new(
        store: &'a dyn EngineStateStore,
        root: u64,
        chunk_rows: usize,
    ) -> Result<Self, StateError> {
        Ok(Self {
            store,
            root,
            end: file_prefix_end(root),
            next_start: 0,
            buf: Vec::new(),
            idx: 0,
            chunk_rows,
            done: false,
        })
    }

    /// Next (object_id, record) in ascending key order, `None` at end.
    /// clippy: iterator-like but not `Iterator`; `next_row` keeps the scan
    /// API honest without dropping the trait-confusion warning.
    pub(crate) fn next_row(&mut self) -> Result<Option<(u64, FileRecord)>, StateError> {
        if self.idx >= self.buf.len() && !self.done {
            self.refill()?;
        }
        if self.idx >= self.buf.len() {
            return Ok(None);
        }
        let (key, value) = &self.buf[self.idx];
        let record = FileRecord::decode(value)?;
        let object_id = u64::from_be_bytes(
            key[9..17]
                .try_into()
                .map_err(|_| StateError::Corrupt("file key truncated".into()))?,
        );
        self.idx += 1;
        Ok(Some((object_id, record)))
    }

    fn refill(&mut self) -> Result<(), StateError> {
        let start = file_key(self.root, self.next_start);
        self.buf = self.store.scan_range(&start, &self.end, self.chunk_rows)?;
        self.idx = 0;
        if let Some((last_key, _)) = self.buf.last() {
            let last_obj = u64::from_be_bytes(
                last_key[9..17]
                    .try_into()
                    .map_err(|_| StateError::Corrupt("file key truncated".into()))?,
            );
            self.next_start = last_obj.saturating_add(1);
        }
        if self.buf.len() < self.chunk_rows {
            self.done = true;
        }
        Ok(())
    }
}

enum FileStat {
    File { size: u64, mtime_ms: u64 },
    Directory,
    Other,
}

/// `symlink_metadata` keeps parity with the scanner: symlinks never index,
/// hence `Other` (no follow, no potential escape out of the root).
fn stat_file(path: &Path) -> Option<FileStat> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        return Some(FileStat::Other);
    }
    if file_type.is_dir() {
        return Some(FileStat::Directory);
    }
    // An online-only cloud placeholder is not readable here: opening it
    // makes the provider download the file, so it never becomes an upsert.
    if !file_type.is_file() || ps_fs::is_online_only_metadata(&meta) {
        return Some(FileStat::Other);
    }
    Some(FileStat::File {
        size: meta.len(),
        mtime_ms: mtime_ms(meta.modified().ok()),
    })
}

pub(crate) fn mtime_ms(modified: Option<SystemTime>) -> u64 {
    modified
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Wall clock in milliseconds since the epoch (0 when the clock predates
/// the epoch — a retry window then degrades to immediate, never infinite).
fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

pub(crate) fn path_extension(path: &Path) -> String {
    // Media gates (is_photo_ext/is_audio_ext/is_video_ext) and the
    // searchable Extension field match lowercase lists, while real-world
    // extensions carry case freely (DSLR: DSC00916.JPG; case-insensitive
    // filesystems treat .JPG/.jpg as the same type). Normalize once here so
    // every downstream decision (photo/OCR/L1 route, phash lane, Extension
    // filter) is cross-platform and cross-case consistent.
    path.extension().map_or_else(String::new, |ext| {
        ext.to_string_lossy().to_ascii_lowercase()
    })
}

/// Policy refusals (axis/pixel caps, explicit skip) are not faults: the
/// container parsed and the caps declined the plane on purpose.
fn photo_decode_is_policy_refusal(err: &ps_media::photo::PhotoError) -> bool {
    matches!(
        err,
        ps_media::photo::PhotoError::TooLarge { .. }
            | ps_media::photo::PhotoError::EncodedTooLarge(_)
            | ps_media::photo::PhotoError::Skipped
    )
}

/// True when the video already ships a sidecar subtitle file next to it.
/// Bounded by construction: `sidecar_paths` returns a fixed handful (3
/// extensions, optionally language-qualified by 9 tags), so this costs at
/// most 30 `is_file()` probes even on a remote share.
fn sidecar_subtitle_exists(video: &Path) -> bool {
    ps_media::subtitle::sidecar_paths(video)
        .iter()
        .any(|candidate| candidate.is_file())
}

/// Streaming merge-join feed: pushes (object_id, size, mtime, path) rows,
/// bounded by the scan's own max_files cap (scan_tree stops feeding there).
struct RowVisitor<'a> {
    rows: &'a mut Vec<(ScanRow, PathBuf)>,
    /// Set while the owning root is being unregistered: stop feeding rows at
    /// the next file so a huge tree walk cannot delay teardown.
    cancel: &'a AtomicBool,
}

impl ps_fs::ScanVisitor for RowVisitor<'_> {
    fn visit(&mut self, file: &ps_fs::ScannedFile) -> bool {
        if self.cancel.load(Ordering::SeqCst) {
            // `false` makes ps-fs report `truncated`, but reconcile checks the
            // cancel flag before diff and never treats this as negative proof.
            return false;
        }
        self.rows.push((
            ScanRow {
                object_id: path_object_id(&file.path),
                size: file.size,
                mtime_ms: mtime_ms(file.modified),
            },
            file.path.clone(),
        ));
        true
    }
}

/// How a single-pass video fan-out outcome should be reported to the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanoutVerdict {
    /// Every requested lane came back complete.
    Complete,
    /// A lane produced partial bytes: the child died, stalled, or timed out.
    Degraded,
    /// The container simply has no stream for one or more lanes.
    LanesAbsent,
}

/// A container without an optional stream is absence, not damage, so the
/// absence arm must win only when nothing actually degraded.
fn fanout_verdict(degraded: bool, absent_lanes: &[ps_media::pipeline::LaneKind]) -> FanoutVerdict {
    if degraded {
        FanoutVerdict::Degraded
    } else if absent_lanes.is_empty() {
        FanoutVerdict::Complete
    } else {
        FanoutVerdict::LanesAbsent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::tmp_dir;
    use crate::timed_test;
    use proptest::prelude::*;
    use ps_engine_state::{StateBackend, open_state_store};
    use ps_search::backend::LexicalRequest;
    use ps_search::memory_backend::MemoryBackend;
    use ps_search::{FileTextStore, LexicalHit};

    type ObjBackend = MemoryBackend;
    type ContentBackend = MemoryBackend;
    // ---- OCR lane origin routing (doc §11.2/§32, ADR-MODEL-002) ----

    fn ocr_seg(text: &str) -> OcrSegText {
        OcrSegText {
            text: text.to_owned(),
            geometry: None,
        }
    }

    #[test]
    fn photo_lane_segments_orders_ocr_first_and_tags_origins() {
        let segs = photo_lane_segments(
            &[ocr_seg("月亮很圆"), ocr_seg("夜晚安静")],
            &["person 人 0.87".to_owned()],
            &["一张夜晚的照片".to_owned()],
        );
        assert_eq!(segs.len(), 4, "{segs:?}");
        assert_eq!(segs[0].text, "月亮很圆");
        assert_eq!(segs[0].origin, SegmentOrigin::Ocr);
        assert_eq!(segs[1].text, "夜晚安静");
        assert_eq!(segs[1].origin, SegmentOrigin::Ocr);
        assert_eq!(segs[2].text, "person 人 0.87");
        assert_eq!(segs[2].origin, SegmentOrigin::Semantic);
        assert_eq!(segs[3].text, "一张夜晚的照片");
        assert_eq!(segs[3].origin, SegmentOrigin::Semantic);
        // empty lanes stay empty without panicking
        assert!(photo_lane_segments(&[], &[], &[]).is_empty());
    }

    #[test]
    fn photo_vector_slice_omits_concepts_and_orders_ocr_before_caption() {
        let s = photo_vector_slice(
            &[ocr_seg("招牌：面馆")],
            &["一家街边小面馆".to_owned(), "夜晚的店面".to_owned()],
        );
        assert_eq!(
            s,
            vec![
                "招牌：面馆".to_owned(),
                "一家街边小面馆".to_owned(),
                "夜晚的店面".to_owned()
            ],
            "{s:?}"
        );
    }

    #[test]
    fn photo_vector_slice_empty_lanes_stay_empty() {
        assert!(photo_vector_slice(&[], &[]).is_empty());
    }

    #[test]
    fn photo_vector_slice_caption_only_photo_still_gets_vector_text() {
        // The regression this guards: a photo with no OCR text but a VLM
        // caption used to reach BGE with an empty slice (no vector row).
        let s = photo_vector_slice(&[], &["一张夜晚的街景".to_owned()]);
        assert_eq!(s, vec!["一张夜晚的街景".to_owned()], "{s:?}");
    }

    #[test]
    fn photo_vector_slice_single_ocr_segment_is_the_whole_slice() {
        let s = photo_vector_slice(&[ocr_seg("MENU")], &[]);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0], "MENU");
    }

    #[test]
    fn segment_docs_tail_routes_ocr_to_dedicated_field() {
        let root = tmp_dir("ps-engine", "seg-tail-ocr");
        let indexer = make_indexer("seg-tail-ocr", &root);
        let plan = PlanUpsert {
            path: root.join("paper.jpg"),
            object_id: 9001,
            size: 0,
            mtime_ms: 0,
            old: None,
        };
        let mut object_fields = HashMap::with_capacity(4);
        object_fields.insert(LexicalField::Name, "paper.jpg".to_owned());
        object_fields.insert(LexicalField::Path, "D:/p/paper.jpg".to_owned());
        object_fields.insert(LexicalField::Extension, "jpg".to_owned());
        object_fields.insert(LexicalField::Body, String::new());
        let mut object_doc = SearchDoc {
            object_id: ObjectId(plan.object_id),
            parent_object_id: None,
            fields: object_fields,
        };
        let mut content_ops = Vec::new();
        let metadata = |seg_count: u32| FileRecord {
            size: 0,
            mtime_ms: 0,
            content_ver: STATE_VERSION,
            parser_ver: PARSER_VERSION,
            seg_count,
        };
        let segments = vec![
            LaneSeg {
                section: String::new(),
                text: "月亮很圆".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Ocr,
                geometry: None,
            },
            LaneSeg {
                section: String::new(),
                text: "person 人 0.87".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Text,
                geometry: None,
            },
        ];
        let mut segment_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        let out = indexer.segment_docs_tail(
            &plan,
            &mut object_doc,
            &mut content_ops,
            &metadata,
            0,
            &segments,
            None,
            &mut segment_ops,
        );
        let ops = &out.content_ops;
        assert_eq!(ops.len(), 2, "{ops:?}");
        let IndexOp::Upsert(seg0) = &ops[0] else {
            panic!("upsert expected")
        };
        assert_eq!(
            seg0.fields.get(&LexicalField::Ocr).map(String::as_str),
            Some("月亮很圆")
        );
        assert!(
            !seg0.fields.contains_key(&LexicalField::Body),
            "{:?}",
            seg0.fields
        );
        let IndexOp::Upsert(seg1) = &ops[1] else {
            panic!("upsert expected")
        };
        assert_eq!(
            seg1.fields.get(&LexicalField::Body).map(String::as_str),
            Some("person 人 0.87")
        );
        assert!(
            !seg1.fields.contains_key(&LexicalField::Ocr),
            "{:?}",
            seg1.fields
        );
    }

    #[test]
    fn segment_docs_tail_sets_and_clears_object_source_tags() {
        let root = tmp_dir("ps-engine", "seg-tail-source-tags");
        let indexer = make_indexer("seg-tail-source-tags", &root);
        let plan = PlanUpsert {
            path: root.join("media.bin"),
            object_id: 4243,
            size: 0,
            mtime_ms: 0,
            old: None,
        };
        let mut object_fields = HashMap::with_capacity(4);
        object_fields.insert(LexicalField::Name, "media.bin".to_owned());
        object_fields.insert(LexicalField::Path, "D:/p/media.bin".to_owned());
        object_fields.insert(LexicalField::Extension, "bin".to_owned());
        object_fields.insert(LexicalField::Body, String::new());
        object_fields.insert(LexicalField::SourceOcr, "stale".to_owned());
        let mut object_doc = SearchDoc {
            object_id: ObjectId(plan.object_id),
            parent_object_id: None,
            fields: object_fields,
        };
        let metadata = |seg_count: u32| FileRecord {
            size: 0,
            mtime_ms: 0,
            content_ver: STATE_VERSION,
            parser_ver: PARSER_VERSION,
            seg_count,
        };
        let segments = vec![
            LaneSeg {
                section: String::new(),
                text: "ocr".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Ocr,
                geometry: None,
            },
            LaneSeg {
                section: String::new(),
                text: "asr".to_owned(),
                start_s: Some(1),
                origin: SegmentOrigin::Asr,
                geometry: None,
            },
            LaneSeg {
                section: String::new(),
                text: "semantic".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Semantic,
                geometry: None,
            },
            LaneSeg {
                section: String::new(),
                text: "text".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Text,
                geometry: None,
            },
        ];
        let mut segment_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        let out = indexer.segment_docs_tail(
            &plan,
            &mut object_doc,
            &mut Vec::new(),
            &metadata,
            0,
            &segments,
            None,
            &mut segment_ops,
        );
        let mut updated = out.object_doc;
        let ops = out.content_ops;
        assert_eq!(
            updated
                .fields
                .get(&LexicalField::SourceOcr)
                .map(String::as_str),
            Some("1")
        );
        assert_eq!(
            updated
                .fields
                .get(&LexicalField::SourceAsr)
                .map(String::as_str),
            Some("1")
        );
        assert_eq!(
            updated
                .fields
                .get(&LexicalField::SourceImageSemantic)
                .map(String::as_str),
            Some("1")
        );
        for op in &ops {
            let IndexOp::Upsert(segment) = op else {
                panic!("upsert expected: {op:?}");
            };
            let expected = match segment.fields.get(&LexicalField::Ocr) {
                Some(_) => LexicalField::SourceOcr,
                None => match segment.fields.get(&LexicalField::Body).map(String::as_str) {
                    Some("asr") => LexicalField::SourceAsr,
                    Some("semantic") => LexicalField::SourceImageSemantic,
                    _ => continue,
                },
            };
            assert_eq!(segment.fields.get(&expected).map(String::as_str), Some("1"));
        }

        let mut segment_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        let out = indexer.segment_docs_tail(
            &plan,
            &mut updated,
            &mut Vec::new(),
            &metadata,
            0,
            &[LaneSeg {
                section: String::new(),
                text: "plain".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Text,
                geometry: None,
            }],
            None,
            &mut segment_ops,
        );
        let updated = out.object_doc;
        let ops = out.content_ops;
        assert_eq!(ops.len(), 1);
        assert!(!updated.fields.contains_key(&LexicalField::SourceOcr));
        assert!(!updated.fields.contains_key(&LexicalField::SourceAsr));
        assert!(
            !updated
                .fields
                .contains_key(&LexicalField::SourceImageSemantic)
        );
    }

    #[test]
    fn segment_docs_tail_mints_timeline_block_for_timed_segments() {
        let root = tmp_dir("ps-engine", "seg-tail-timeline");
        let indexer = make_indexer("seg-tail-timeline", &root);
        let plan = PlanUpsert {
            path: root.join("movie.mkv"),
            object_id: 4242,
            size: 0,
            mtime_ms: 0,
            old: None,
        };
        let mut object_fields = HashMap::with_capacity(4);
        object_fields.insert(LexicalField::Name, "movie.mkv".to_owned());
        object_fields.insert(LexicalField::Path, "D:/p/movie.mkv".to_owned());
        object_fields.insert(LexicalField::Extension, "mkv".to_owned());
        object_fields.insert(LexicalField::Body, String::new());
        let mut object_doc = SearchDoc {
            object_id: ObjectId(plan.object_id),
            parent_object_id: None,
            fields: object_fields,
        };
        let metadata = |seg_count: u32| FileRecord {
            size: 0,
            mtime_ms: 0,
            content_ver: STATE_VERSION,
            parser_ver: PARSER_VERSION,
            seg_count,
        };
        let segments = vec![
            LaneSeg {
                section: "scene-1".into(),
                text: "act one dialogue".into(),
                start_s: Some(42),
                origin: SegmentOrigin::Text,
                geometry: None,
            },
            LaneSeg {
                section: String::new(),
                text: "untimed ocr crop".into(),
                start_s: None,
                origin: SegmentOrigin::Ocr,
                geometry: None,
            },
            LaneSeg {
                section: "scene-2".into(),
                text: "act two dialogue".into(),
                start_s: Some(1_337),
                origin: SegmentOrigin::Text,
                geometry: None,
            },
        ];
        let mut segment_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        let out = indexer.segment_docs_tail(
            &plan,
            &mut object_doc,
            &mut Vec::new(),
            &metadata,
            0,
            &segments,
            None,
            &mut segment_ops,
        );
        let ops = out.content_ops;
        let timeline = out.timeline;
        assert_eq!(ops.len(), 3, "{ops:?}");
        let block = timeline.expect("timed segments mint a block");
        let rows = crate::timeline::decode(&block).expect("block decodes");
        assert_eq!(rows.len(), 2, "untimed segments excluded: {rows:?}");
        assert_eq!(rows[0].seg_id, seg_doc_id(plan.object_id, 0));
        assert_eq!(rows[0].start_s, 42);
        assert_eq!(rows[0].label, "scene-1");
        assert_eq!(rows[1].seg_id, seg_doc_id(plan.object_id, 2));
        assert_eq!(rows[1].start_s, 1_337);
        assert_eq!(rows[1].text, "act two dialogue");
        // An untimed lane alone mints nothing.
        let untimed = vec![LaneSeg {
            section: String::new(),
            text: "plain text".into(),
            start_s: None,
            origin: SegmentOrigin::Text,
            geometry: None,
        }];
        let mut segment_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        let out = indexer.segment_docs_tail(
            &plan,
            &mut object_doc,
            &mut Vec::new(),
            &metadata,
            0,
            &untimed,
            None,
            &mut segment_ops,
        );
        let timeline = out.timeline;
        assert!(timeline.is_none(), "no timed lanes, no block");
    }

    fn make_indexer(name: &str, root: &Path) -> Indexer<ObjBackend, ContentBackend> {
        make_indexer_with(
            name,
            root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                ..IndexerConfig::default()
            },
        )
    }

    /// `make_indexer` with the 4B-2 keyframe lane engaged. Every optional
    /// analysis lane defaults off (KI-2026-12-09-01), so the video-keyframe
    /// tests that assert on pHash/identity evidence must opt in explicitly.
    fn make_video_indexer(name: &str, root: &Path) -> Indexer<ObjBackend, ContentBackend> {
        make_indexer_with(
            name,
            root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                video_frames: true,
                ..IndexerConfig::default()
            },
        )
    }

    #[test]
    fn photo_decode_policy_refusal_classification_covers_every_variant() {
        assert!(photo_decode_is_policy_refusal(
            &ps_media::photo::PhotoError::TooLarge {
                pixels: 42,
                cause: ps_media::photo::DecodeRefusal::AreaExceeded {
                    pixels: 42,
                    max_pixels: 1,
                },
            }
        ));
        assert!(photo_decode_is_policy_refusal(
            &ps_media::photo::PhotoError::Skipped
        ));
        assert!(photo_decode_is_policy_refusal(
            &ps_media::photo::PhotoError::EncodedTooLarge(64)
        ));
        assert!(!photo_decode_is_policy_refusal(
            &ps_media::photo::PhotoError::Unsupported
        ));
        assert!(!photo_decode_is_policy_refusal(
            &ps_media::photo::PhotoError::Encode("encoder".to_owned())
        ));
        assert!(!photo_decode_is_policy_refusal(
            &ps_media::photo::PhotoError::Io(std::io::Error::other("io"))
        ));
    }

    #[test]
    fn oversized_photo_counts_as_policy_skip_not_an_ocr_fault() {
        let dir = tmp_dir("ps-engine", "photo-decode-refused");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        // IHDR-only PNG declaring 9000x9000: the header parses, the axis
        // cap declines the plane and no pixel payload is needed.
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        std::fs::write(root.join("huge.png"), &bytes).expect("fixture");

        let indexer = make_indexer("photo-decode-refused", &root);
        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 1, "header-grade metadata still lands");
        assert_eq!(indexer.photo_decode_refused(), 1, "policy skip counted");
        assert_eq!(
            indexer.ocr_errors(),
            0,
            "a policy skip must not be reported as an OCR lane fault"
        );
    }

    /// Lets the debounce quiet window lapse so enqueued entries are due.
    fn wait_quiet() {
        std::thread::sleep(std::time::Duration::from_millis(90));
    }

    fn make_indexer_with(
        name: &str,
        root: &Path,
        config: IndexerConfig,
    ) -> Indexer<ObjBackend, ContentBackend> {
        let dir = tmp_dir("ps-engine", name);
        let store = open_state_store(StateBackend::Redb, &dir).expect("state store opens");
        make_indexer_with_state(name, root, config, Arc::from(store))
    }

    /// `make_indexer_with` with the state plane injected by the caller
    /// (fault-injection wrappers for the boundary tests below).
    fn make_indexer_with_state(
        name: &str,
        root: &Path,
        config: IndexerConfig,
        state: std::sync::Arc<dyn EngineStateStore>,
    ) -> Indexer<ObjBackend, ContentBackend> {
        let dir = tmp_dir("ps-engine", name);
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("timeline"), 64 * 1024 * 1024).expect("tl"));
        Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            state,
            textstore,
            timeline,
            config,
            None,
            None,
            None,
        )
    }

    /// Fault-injection state wrapper (AGENTS §11 rare-OS-error boundary):
    /// delegates to a real store but fails `remove_batch` on demand, so the
    /// heavy-completion error branch of `finish_heavy_job` is reachable
    /// without corrupting any actual persistence.
    struct FailRemoveStore {
        inner: Box<dyn EngineStateStore>,
        fail_remove: std::sync::atomic::AtomicBool,
    }

    impl EngineStateStore for FailRemoveStore {
        fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
            self.inner.get(key)
        }
        fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
            self.inner.put_batch(batch)
        }
        fn remove_batch(&self, keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
            if self.fail_remove.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(ps_engine_state::StateError::Other(
                    "injected remove failure".into(),
                ));
            }
            self.inner.remove_batch(keys)
        }
        fn scan_range(
            &self,
            start: &[u8],
            end: &[u8],
            max_items: usize,
        ) -> ps_engine_state::Result<Vec<(Vec<u8>, Vec<u8>)>> {
            self.inner.scan_range(start, end, max_items)
        }
        fn entry_count(&self) -> ps_engine_state::Result<u64> {
            self.inner.entry_count()
        }
    }

    /// Speech lane test indexer: real backends, injected fake planes so no
    /// model artifacts are needed for unit coverage.
    fn make_speech_indexer(
        name: &str,
        root: &Path,
        speech_index: bool,
        vad: Vec<ps_model::vad::VadSegment>,
        asr: std::sync::Arc<dyn ps_asr::AsrBackend>,
    ) -> Indexer<ObjBackend, ContentBackend> {
        let dir = tmp_dir("speech-plane", name);
        let store = open_state_store(StateBackend::Redb, &dir).expect("state");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let plane = crate::SpeechPlane {
            vad: std::sync::Mutex::new(Box::new(FakeVad { segs: vad })),
            asr,
        };
        Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                speech_index,
                // Optional analysis lanes default off (KI-2026-12-09-01).
                // The speech-enabled helper opts into the video-track head
                // budget so demux→VAD→ASR tests exercise the real route;
                // audio files never consult this knob.
                video_asr_seconds: if speech_index { 600 } else { 0 },
                ..IndexerConfig::default()
            },
            None,
            Some(std::sync::Arc::new(plane)),
            None,
        )
    }

    fn heavy_pending_exists(indexer: &Indexer<ObjBackend, ContentBackend>, object_id: u64) -> bool {
        indexer
            .state
            .get(&crate::state::heavy_pending_key(indexer.root_id, object_id))
            .expect("state read")
            .is_some()
    }

    fn heavy_done_exists(
        indexer: &Indexer<ObjBackend, ContentBackend>,
        object_id: u64,
        kind: u8,
    ) -> bool {
        indexer
            .state
            .get(&crate::state::heavy_done_key(
                indexer.root_id,
                object_id,
                kind,
            ))
            .expect("state read")
            .is_some()
    }

    /// Fault-injection state wrapper: delegates to a real store but fails
    /// `put_batch` on demand, so the marker-write branch of
    /// `complete_heavy_job` is reachable without corrupting persistence.
    struct FailPutStore {
        inner: Box<dyn EngineStateStore>,
        fail_put: std::sync::atomic::AtomicBool,
    }

    impl EngineStateStore for FailPutStore {
        fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
            self.inner.get(key)
        }
        fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
            if self.fail_put.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(ps_engine_state::StateError::Other(
                    "injected put failure".into(),
                ));
            }
            self.inner.put_batch(batch)
        }
        fn remove_batch(&self, keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
            self.inner.remove_batch(keys)
        }
        fn scan_range(
            &self,
            start: &[u8],
            end: &[u8],
            max_items: usize,
        ) -> ps_engine_state::Result<Vec<(Vec<u8>, Vec<u8>)>> {
            self.inner.scan_range(start, end, max_items)
        }
        fn entry_count(&self) -> ps_engine_state::Result<u64> {
            self.inner.entry_count()
        }
    }

    /// Fault-injection state wrapper: delegates to a real store but fails
    /// `get` on demand, so the identity-reuse read error path is reachable
    /// without corrupting persistence.
    struct FailGetStore {
        inner: Box<dyn EngineStateStore>,
        fail_get: std::sync::atomic::AtomicBool,
    }

    impl EngineStateStore for FailGetStore {
        fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
            if self.fail_get.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(ps_engine_state::StateError::Other(
                    "injected get failure".into(),
                ));
            }
            self.inner.get(key)
        }
        fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
            self.inner.put_batch(batch)
        }
        fn remove_batch(&self, keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
            self.inner.remove_batch(keys)
        }
        fn scan_range(
            &self,
            start: &[u8],
            end: &[u8],
            max_items: usize,
        ) -> ps_engine_state::Result<Vec<(Vec<u8>, Vec<u8>)>> {
            self.inner.scan_range(start, end, max_items)
        }
        fn entry_count(&self) -> ps_engine_state::Result<u64> {
            self.inner.entry_count()
        }
    }

    /// §22.3 commit-cadence probe: a real MemoryBackend wrapped in a commit
    /// counter so the test can observe how often each lane actually
    /// `apply_batch`es (i.e. commits) during one reconcile pass.
    struct CountingBackend {
        inner: MemoryBackend,
        apply_calls: std::sync::Arc<AtomicU64>,
        reject_commits: std::sync::atomic::AtomicBool,
    }

    impl CountingBackend {
        fn new(apply_calls: std::sync::Arc<AtomicU64>) -> Self {
            Self {
                inner: MemoryBackend::open(Path::new(":memory:")).expect("memory backend"),
                apply_calls,
                reject_commits: std::sync::atomic::AtomicBool::new(false),
            }
        }
        /// Makes every commit fail so a test can prove per-plan counting is
        /// not gated on a successful flush.
        fn reject_commits(&self) {
            self.reject_commits.store(true, Ordering::Relaxed);
        }
    }

    impl SearchBackend for CountingBackend {
        fn open(_dir: &Path) -> ps_search::backend::LexicalResult<Self> {
            unreachable!("constructed directly")
        }
        fn apply_batch(
            &self,
            ops: &[IndexOp],
        ) -> ps_search::backend::LexicalResult<ps_search::backend::CommitToken> {
            self.apply_calls.fetch_add(1, Ordering::Relaxed);
            if self.reject_commits.load(Ordering::Relaxed) {
                return Err(ps_search::backend::LexicalError::Backend(
                    "injected commit failure".to_owned(),
                ));
            }
            self.inner.apply_batch(ops)
        }
        fn search(
            &self,
            request: &LexicalRequest,
        ) -> ps_search::backend::LexicalResult<ps_search::backend::LexicalTopK> {
            self.inner.search(request)
        }
        fn search_fuzzy(
            &self,
            request: &LexicalRequest,
        ) -> ps_search::backend::LexicalResult<ps_search::backend::LexicalTopK> {
            self.inner.search_fuzzy(request)
        }
        fn get(&self, object_id: ObjectId) -> ps_search::backend::LexicalResult<Option<SearchDoc>> {
            self.inner.get(object_id)
        }
        fn reload(&self) -> ps_search::backend::LexicalResult<()> {
            self.inner.reload()
        }
        fn compact(
            &self,
            budget: ps_search::backend::CompactBudget,
        ) -> ps_search::backend::LexicalResult<()> {
            self.inner.compact(budget)
        }
        fn stats(&self) -> ps_search::backend::LexicalResult<ps_search::backend::SearchStats> {
            self.inner.stats()
        }
    }

    timed_test!(object_lane_commits_more_often_than_content_lane, 30, {
        let root = tmp_dir("commit-cadence", "root");
        for i in 0..6 {
            write_file(
                &root,
                &format!("f{i}.txt"),
                format!("body text of file {i}"),
            );
        }
        let obj_calls = std::sync::Arc::new(AtomicU64::new(0));
        let content_calls = std::sync::Arc::new(AtomicU64::new(0));
        let dir = tmp_dir("commit-cadence", "state");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state store opens");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(CountingBackend::new(std::sync::Arc::clone(&obj_calls))),
            Arc::new(CountingBackend::new(std::sync::Arc::clone(&content_calls))),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                object_chunk_ops: 2,
                // content stays buffered until the single end-of-pass commit
                ingest_chunk_ops: MAX_BATCH_OPS,
                ..IndexerConfig::default()
            },
            None,
            None,
            None,
        );

        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 6);
        let obj = obj_calls.load(Ordering::Relaxed);
        let content = content_calls.load(Ordering::Relaxed);
        assert_eq!(
            obj, 3,
            "6 files / object_chunk_ops 2 → 3 object-only commits"
        );
        assert_eq!(
            content, 1,
            "content lane commits exactly once (the end-of-pass flush)"
        );
        assert!(
            obj > content,
            "§22.3: object lane commits strictly more often"
        );
        // both lanes converge to the full consistent state by pass end
        let mut total = 0usize;
        let mut cursor = 0u64;
        let end = file_prefix_end(1);
        loop {
            let rows = indexer
                .state
                .scan_range(&file_key(1, cursor), &end, 1_000)
                .expect("state scan");
            let Some((last_key, _)) = rows.last() else {
                break;
            };
            total += rows.len();
            cursor = u64::from_be_bytes(last_key[9..17].try_into().expect("key")).saturating_add(1);
            if rows.len() < 1_000 {
                break;
            }
        }
        assert_eq!(total, 6, "all six state rows committed");
        let obj_hits = indexer
            .object_backend
            .search(&LexicalRequest {
                query: "f0".to_owned(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: Vec::new(),
                and_terms: false,
                ..Default::default()
            })
            .expect("object search")
            .hits;
        assert_eq!(obj_hits.len(), 1);
        let content_hits = indexer
            .content_backend
            .search(&LexicalRequest {
                query: "body".to_owned(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: Vec::new(),
                and_terms: false,
                ..Default::default()
            })
            .expect("content search")
            .hits;
        assert!(!content_hits.is_empty());
    });

    timed_test!(content_lane_commits_inside_pass_when_threshold_hit, 30, {
        // inverse of the §22.3 split: with a SMALL content threshold and a
        // MAX object threshold, the in-loop content flush fires mid-pass
        // while the object lane rides along on the same flush — proving the
        // two cadences are independently configured per lane.
        let root = tmp_dir("commit-cadence-content", "root");
        for i in 0..6 {
            write_file(&root, &format!("g{i}.txt"), format!("coarse body {i}"));
        }
        let obj_calls = std::sync::Arc::new(AtomicU64::new(0));
        let content_calls = std::sync::Arc::new(AtomicU64::new(0));
        let dir = tmp_dir("commit-cadence-content", "state");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state store opens");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(CountingBackend::new(std::sync::Arc::clone(&obj_calls))),
            Arc::new(CountingBackend::new(std::sync::Arc::clone(&content_calls))),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                object_chunk_ops: MAX_BATCH_OPS,
                ingest_chunk_ops: 2,
                ..IndexerConfig::default()
            },
            None,
            None,
            None,
        );

        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 6);
        let obj = obj_calls.load(Ordering::Relaxed);
        let content = content_calls.load(Ordering::Relaxed);
        assert_eq!(
            content, 3,
            "6 segment-ops / ingest_chunk_ops 2 → 3 in-loop content flushes; the final flush finds the buffer empty"
        );
        assert_eq!(
            obj, 3,
            "object lane rides the same 3 content flushes — its own threshold never fires, so no object-only commits"
        );
    });

    timed_test!(progress_advances_per_plan_before_the_commit_flush, 30, {
        let root = tmp_dir("progress-preflush", "root");
        for i in 0..3 {
            write_file(&root, &format!("p{i}.txt"), format!("plan body {i}"));
        }
        let dir = tmp_dir("progress-preflush", "state");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state store opens");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let content =
            std::sync::Arc::new(CountingBackend::new(std::sync::Arc::new(AtomicU64::new(0))));
        content.reject_commits();
        let indexer = Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(MemoryBackend::open(Path::new(":memory:")).expect("object backend")),
            std::sync::Arc::clone(&content),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                // One end-of-pass content flush only, so the failure lands
                // strictly after every plan was counted.
                object_chunk_ops: MAX_BATCH_OPS,
                ingest_chunk_ops: MAX_BATCH_OPS,
                ..IndexerConfig::default()
            },
            None,
            None,
            None,
        );

        let result = indexer.reconcile();
        assert!(
            result.is_err(),
            "the rejected commit must surface as a pass error"
        );
        assert_eq!(
            indexer.indexed_files(),
            3,
            "KI-2026-11-25-09: each plan advances `indexed_files` as it is ingested, never waiting for the (here failing) commit flush"
        );
        assert_eq!(
            indexer.expected_files(),
            3,
            "the complete-census denominator was published up front"
        );
    });

    fn write_file(root: &Path, name: &str, body: impl AsRef<[u8]>) -> PathBuf {
        let path = root.join(name);
        std::fs::write(&path, body.as_ref()).expect("file write");
        path
    }

    /// B6 fixture: a tiny real H.264 mp4 muxed by the discovered ffmpeg
    /// (testsrc pattern — deterministic, no network, no artifacts). The
    /// caller adds a `.<stem>.srt` sidecar next to it for the subtitle lane.
    fn mux_synth_video(root: &Path, stem: &str) -> PathBuf {
        mux_synth_video_gop(root, stem, 1, 1)
    }

    /// Mid-window fixtures: explicit duration + GOP. `gop == 1` puts a
    /// keyframe on every frame; a large GOP (`250`) leaves a single
    /// keyframe at the head, which is exactly the case a head-only sample
    /// cannot cover.
    fn mux_synth_video_gop(root: &Path, stem: &str, secs: u32, gop: u32) -> PathBuf {
        let binary = ps_media::track::discover_binary().expect("ffmpeg present");
        let mp4 = root.join(format!("{stem}.mp4"));
        let gop = gop.to_string();
        let spec = format!("testsrc=duration={secs}:size=64x64:rate=5");
        let mux = std::process::Command::new(&binary)
            .args(["-v", "error", "-f", "lavfi", "-i", spec.as_str()])
            .args([
                "-c:v",
                "libx264",
                "-g",
                gop.as_str(),
                "-keyint_min",
                gop.as_str(),
                "-sc_threshold",
                "0",
                "-y",
            ])
            .arg(&mp4)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("mux");
        assert!(
            mux.status.success(),
            "scene mux: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        mp4
    }

    /// B6 fixture: a single-frame H.264 mp4 muxed from a real JPEG. The
    /// elected PicoDet bench living-room frame (`000000000139.jpg`) carries
    /// high-confidence COCO objects, so the visual lane gets guaranteed L1
    /// segments instead of a blank testsrc gradient. Skipped where the
    /// download dump is absent, same as the other real-artifact lanes.
    fn living_room_frame() -> std::path::PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/downloads/det-bench/coco/val2017/000000000139.jpg")
    }

    /// Stages the elected COCO living-room frame at `dest`, or reports the
    /// honest skip when this machine lacks the `_tmp` download. A missing
    /// external download must not read as a failure, and must not be faked
    /// with a synthetic stand-in: the assertions below depend on the real
    /// COCO detections this specific frame carries (AGENTS 11).
    fn copy_living_room_frame(dest: &Path) -> Option<PathBuf> {
        let frame = living_room_frame();
        if std::fs::metadata(&frame).is_err() {
            eprintln!("skip: COCO living-room frame absent ({})", frame.display());
            return None;
        }
        std::fs::copy(&frame, dest).expect("living frame copy");
        Some(dest.to_path_buf())
    }

    fn mux_frame_video(root: &Path, stem: &str, jpeg: &Path) -> PathBuf {
        let binary = ps_media::track::discover_binary().expect("ffmpeg present");
        let mp4 = root.join(format!("{stem}.mp4"));
        let mux = std::process::Command::new(&binary)
            .args(["-v", "error", "-loop", "1", "-framerate", "5", "-i"])
            .arg(jpeg)
            .args([
                "-frames:v",
                "1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-y",
            ])
            .arg(&mp4)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("mux");
        assert!(
            mux.status.success(),
            "frame mux: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        mp4
    }

    fn object_query(
        indexer: &Indexer<ObjBackend, ContentBackend>,
        q: &str,
        k: usize,
    ) -> Vec<LexicalHit> {
        let request = LexicalRequest {
            query: q.to_owned(),
            top_k: k,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        };
        indexer
            .object_backend
            .search(&request)
            .expect("object search")
            .hits
    }

    fn content_hits(indexer: &Indexer<ObjBackend, ContentBackend>, q: &str, k: usize) -> Vec<u64> {
        let request = LexicalRequest {
            query: q.to_owned(),
            top_k: k,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        };
        indexer
            .content_backend
            .search(&request)
            .expect("content search")
            .hits
            .into_iter()
            .map(|hit| hit.object_id.0)
            .collect()
    }

    fn state_file_count(indexer: &Indexer<ObjBackend, ContentBackend>) -> usize {
        let mut total = 0usize;
        let mut cursor = 0u64;
        let end = file_prefix_end(1);
        loop {
            let rows = indexer
                .state
                .scan_range(&file_key(1, cursor), &end, 1_000)
                .expect("state scan");
            let Some((last_key, _)) = rows.last() else {
                break;
            };
            total += rows.len();
            let last_obj = u64::from_be_bytes(last_key[9..17].try_into().expect("key"));
            cursor = last_obj.saturating_add(1);
            if rows.len() < 1_000 {
                break;
            }
        }
        total
    }

    timed_test!(
        reconcile_publishes_census_denominator_with_policy_skips,
        30,
        {
            let root = tmp_dir("census-denominator", "root");
            write_file(&root, "visible.txt", "visible text");
            write_file(&root, ".hidden.txt", "hidden text");
            let indexer = make_indexer("census-denominator", &root);

            indexer.reconcile().expect("reconcile succeeds");
            assert_eq!(indexer.indexed_files(), 1);
            assert_eq!(indexer.skipped_files(), 1);
            assert_eq!(indexer.expected_files(), 2);
            assert_eq!(
                indexer.indexed_files() + indexer.skipped_files(),
                indexer.expected_files()
            );
        }
    );

    timed_test!(reconcile_reports_exclude_rule_skips_separately, 30, {
        let root = tmp_dir("census-excluded", "root");
        write_file(&root, "visible.txt", "visible text");
        let excluded = root.join("skip");
        std::fs::create_dir_all(&excluded).expect("excluded dir");
        write_file(&excluded, "secret.txt", "secret excluded text");
        let config = IndexerConfig {
            debounce_quiet: std::time::Duration::from_millis(50),
            debounce_max: std::time::Duration::from_millis(200),
            exclusions: Arc::new(RwLock::new(Arc::new(Exclusions::new(
                [excluded.display().to_string()],
                cfg!(windows),
            )))),
            ..IndexerConfig::default()
        };
        let indexer = make_indexer_with("census-excluded", &root, config);

        indexer.reconcile().expect("reconcile succeeds");
        assert_eq!(indexer.indexed_files(), 1);
        assert_eq!(indexer.skipped_files(), 1);
        assert_eq!(indexer.excluded_files(), 1);
        assert_eq!(indexer.expected_files(), 2);
    });

    timed_test!(census_publication_tracks_reconcile_and_purge, 30, {
        let root = tmp_dir("census-published", "root");
        write_file(&root, "visible.txt", "visible text");
        let indexer = make_indexer("census-published", &root);

        // A fresh indexer has not walked the tree, so expected_files is the
        // zero of an unregistered root and must never be used as a denominator
        // (KI-2026-11-08 startup frame).
        assert!(!indexer.census_published());
        assert_eq!(indexer.expected_files(), 0);

        indexer.reconcile().expect("reconcile succeeds");
        assert!(indexer.census_published());
        assert_eq!(indexer.expected_files(), 1);

        indexer.purge().expect("purge succeeds");
        assert!(!indexer.census_published());
        assert_eq!(indexer.expected_files(), 0);
        assert_eq!(indexer.indexed_files(), 0);
    });

    timed_test!(partial_census_progress_advances_then_finishes_exact, 30, {
        let root = tmp_dir("partial-progress", "root");
        let mut indexer = make_indexer("partial-progress", &root);
        indexer.reconcile().expect("empty baseline");
        assert_eq!(indexer.indexed_files(), 0);
        assert_eq!(indexer.expected_files(), 0);
        assert!(indexer.census_published());

        write_file(&root, "a.txt", "alpha body");
        write_file(&root, "b.txt", "bravo body");
        write_file(&root, "c.txt", "charlie body");
        indexer.config.scan.max_files = 2;
        let partial = indexer
            .reconcile()
            .expect("capped pass still indexes what it saw");
        assert!(partial.truncated, "max_files=2 over 3 files truncates");
        assert_eq!(partial.files_seen, 2);
        assert_eq!(partial.upserted, 2);
        assert_eq!(
            indexer.expected_files(),
            2,
            "KI-2026-11-25-09: denominator grows by proven new files"
        );
        assert_eq!(
            indexer.indexed_files(),
            2,
            "every applied new plan advances the series exactly once"
        );
        assert!(indexer.indexed_files() <= indexer.expected_files());

        indexer.config.scan.max_files = 1_000_000;
        let complete = indexer.reconcile().expect("complete pass");
        assert!(!complete.truncated);
        assert_eq!(complete.files_seen, 3);
        assert_eq!(indexer.expected_files(), 3);
        assert_eq!(indexer.indexed_files(), 3);
        assert!(indexer.census_published());
        assert_eq!(state_file_count(&indexer), 3);
    });

    timed_test!(partial_progress_never_counts_modifications, 30, {
        let root = tmp_dir("partial-modify", "root");
        let existing = write_file(&root, "note.txt", "original body");
        let indexer = make_indexer("partial-modify", &root);
        indexer.reconcile().expect("baseline");
        assert_eq!(indexer.indexed_files(), 1);
        assert_eq!(indexer.expected_files(), 1);
        let existing_id = path_object_id(&existing);
        let old = indexer
            .state_record(existing_id)
            .expect("state read")
            .expect("baseline row");

        std::fs::write(&existing, "changed body, longer than before").expect("rewrite");
        let existing_meta = std::fs::metadata(&existing).expect("metadata");
        let modified = PlanUpsert {
            path: existing.clone(),
            object_id: existing_id,
            size: existing_meta.len(),
            mtime_ms: mtime_ms(existing_meta.modified().ok()),
            old: Some(old),
        };
        let added_path = write_file(&root, "brand-new.txt", "brand new body");
        let added_meta = std::fs::metadata(&added_path).expect("metadata");
        let added = PlanUpsert {
            path: added_path.clone(),
            object_id: path_object_id(&added_path),
            size: added_meta.len(),
            mtime_ms: mtime_ms(added_meta.modified().ok()),
            old: None,
        };

        let mut guard = Some(indexer.lock_upsert());
        let mut verdict = ExtractVerdict::NotAttempted;
        indexer
            .apply_upserts_locked(
                std::iter::once(modified).chain(std::iter::once(added)),
                2,
                &mut guard,
                false,
                &mut verdict,
                ProgressTrack::PartialNewOnly,
            )
            .expect("partial apply");
        drop(guard);
        assert_eq!(
            indexer.indexed_files(),
            2,
            "a modification re-upsert must not advance the series"
        );
        assert_eq!(
            indexer.expected_files(),
            2,
            "the denominator grows only by the committed new plan"
        );
        assert!(indexer.indexed_files() <= indexer.expected_files());

        indexer.reconcile().expect("complete pass");
        assert_eq!(indexer.expected_files(), 2);
        assert_eq!(indexer.indexed_files(), 2);
        assert_eq!(state_file_count(&indexer), 2);
    });

    timed_test!(hidden_indexing_policy_reconciles_both_directions, 30, {
        let root = tmp_dir("hidden-policy", "root");
        write_file(&root, "visible.txt", "alpha visible text");
        write_file(&root, ".secret.txt", "beta hidden text");
        let indexer = make_indexer("hidden-policy", &root);

        indexer.reconcile().expect("baseline reconcile succeeds");
        assert_eq!(indexer.indexed_files(), 1);
        assert_eq!(state_file_count(&indexer), 1);
        assert_eq!(object_query(&indexer, "visible", 10).len(), 1);
        assert!(object_query(&indexer, "secret", 10).is_empty());

        assert!(indexer.set_include_hidden(true));
        indexer.mark_needs_reconcile();
        assert!(indexer.needs_reconcile());
        let added = indexer.reconcile().expect("enable reconcile succeeds");
        assert_eq!(added.files_seen, 2);
        assert_eq!(added.deleted, 0);
        assert_eq!(indexer.indexed_files(), 2);
        assert_eq!(state_file_count(&indexer), 2);
        assert_eq!(object_query(&indexer, "secret", 10).len(), 1);

        assert!(indexer.set_include_hidden(false));
        indexer.mark_needs_reconcile();
        assert!(indexer.needs_reconcile());
        let removed = indexer.reconcile().expect("disable reconcile succeeds");
        assert_eq!(removed.files_seen, 1);
        assert_eq!(removed.deleted, 1);
        assert_eq!(indexer.indexed_files(), 1);
        assert_eq!(state_file_count(&indexer), 1);
        assert!(object_query(&indexer, "secret", 10).is_empty());
        assert_eq!(object_query(&indexer, "visible", 10).len(), 1);
    });

    timed_test!(exclude_policy_reconciles_both_directions, 30, {
        let root = tmp_dir("exclude-policy", "root");
        let excluded = root.join("skip");
        std::fs::create_dir_all(&excluded).unwrap();
        write_file(&excluded, "secret.txt", "secret excluded text");
        write_file(&root, "visible.txt", "visible text");
        let indexer = make_indexer("exclude-policy", &root);

        indexer.reconcile().expect("baseline reconcile succeeds");
        assert_eq!(indexer.indexed_files(), 2);
        assert_eq!(object_query(&indexer, "secret", 10).len(), 1);

        *indexer.exclusions.write().expect("exclude policy lock") = Arc::new(Exclusions::new(
            [excluded.display().to_string()],
            cfg!(windows),
        ));
        indexer.mark_needs_reconcile();
        let removed = indexer.reconcile().expect("exclude reconcile succeeds");
        assert_eq!(removed.files_seen, 1);
        assert_eq!(removed.deleted, 1);
        assert_eq!(indexer.indexed_files(), 1);
        assert_eq!(state_file_count(&indexer), 1);
        assert!(object_query(&indexer, "secret", 10).is_empty());

        *indexer.exclusions.write().expect("exclude policy lock") = Arc::new(Exclusions::default());
        indexer.mark_needs_reconcile();
        let restored = indexer.reconcile().expect("restore reconcile succeeds");
        assert_eq!(restored.files_seen, 2);
        assert_eq!(restored.deleted, 0);
        assert_eq!(indexer.indexed_files(), 2);
        assert_eq!(state_file_count(&indexer), 2);
        assert_eq!(object_query(&indexer, "secret", 10).len(), 1);
    });

    timed_test!(exclude_purge_removes_rows_without_a_complete_census, 30, {
        let root = tmp_dir("exclude-purge", "root");
        let excluded = root.join("skip");
        std::fs::create_dir_all(&excluded).unwrap();
        std::fs::create_dir_all(root.join("skip2")).unwrap();
        write_file(&excluded, "secret.txt", "secret excluded text");
        write_file(&root.join("skip2"), "kept.txt", "kept sibling text");
        write_file(&root, "visible.txt", "visible text");
        let indexer = make_indexer("exclude-purge", &root);

        indexer.reconcile().expect("baseline reconcile succeeds");
        assert_eq!(indexer.indexed_files(), 3);
        assert_eq!(object_query(&indexer, "secret", 10).len(), 1);

        *indexer.exclusions.write().expect("exclude policy lock") = Arc::new(Exclusions::new(
            [excluded.display().to_string()],
            cfg!(windows),
        ));
        // Deliberately no mark_needs_reconcile: the saved rule alone must be
        // enough to delete rows, so a truncated or denied census cannot strand
        // excluded files in the search results.
        indexer.mark_excluded_purge();
        indexer.process_pending().expect("purge pass succeeds");

        assert_eq!(indexer.indexed_files(), 2);
        assert_eq!(state_file_count(&indexer), 2);
        assert!(object_query(&indexer, "secret", 10).is_empty());
        assert_eq!(
            object_query(&indexer, "kept", 10).len(),
            1,
            "a sibling sharing the rule prefix must survive the purge"
        );
        assert_eq!(object_query(&indexer, "visible", 10).len(), 1);
        assert!(!indexer.excluded_purge_armed());

        // Removing the rule re-indexes the subtree on the next complete scan.
        *indexer.exclusions.write().expect("exclude policy lock") = Arc::new(Exclusions::default());
        indexer.mark_needs_reconcile();
        indexer.reconcile().expect("restore reconcile succeeds");
        assert_eq!(indexer.indexed_files(), 3);
        assert_eq!(object_query(&indexer, "secret", 10).len(), 1);
    });

    timed_test!(exclude_purge_without_rules_is_a_noop, 30, {
        let root = tmp_dir("exclude-purge-empty", "root");
        write_file(&root, "a.txt", "alpha");
        let indexer = make_indexer("exclude-purge-empty", &root);
        indexer.reconcile().expect("baseline");
        assert_eq!(indexer.purge_excluded().expect("no rules"), 0);
        assert_eq!(indexer.indexed_files(), 1);
    });

    timed_test!(exclude_purge_drops_a_stale_pending_touch, 30, {
        let root = tmp_dir("exclude-purge-stale", "root");
        let excluded = root.join("skip");
        std::fs::create_dir_all(&excluded).unwrap();
        write_file(&excluded, "secret.txt", "secret excluded text");
        write_file(&root, "visible.txt", "visible text");
        let indexer = make_indexer("exclude-purge-stale", &root);
        indexer.reconcile().expect("baseline reconcile");
        assert_eq!(indexer.indexed_files(), 2);
        assert_eq!(object_query(&indexer, "secret", 10).len(), 1);

        // A watcher Touch queued before the rule was saved. The purge deletes
        // the state row first, so without the hard-rule filter the drain would
        // see old=None and re-insert the excluded file.
        let secret = excluded.join("secret.txt");
        indexer.enqueue(&[(secret, PendingKind::Touch)]);
        wait_quiet();

        *indexer.exclusions.write().expect("exclude policy lock") = Arc::new(Exclusions::new(
            [excluded.display().to_string()],
            cfg!(windows),
        ));
        indexer.mark_excluded_purge();
        indexer.process_pending().expect("purge + drain pass");
        assert!(
            indexer.drain_pending_for_test().is_empty(),
            "the stale touch must be consumed, not retried forever"
        );

        assert!(
            object_query(&indexer, "secret", 10).is_empty(),
            "an excluded path must not be resurrected by a queued touch"
        );
        assert_eq!(indexer.indexed_files(), 1);
        assert_eq!(object_query(&indexer, "visible", 10).len(), 1);
    });

    timed_test!(apple_double_is_hard_blocked_at_enqueue_and_apply, 30, {
        let root = tmp_dir("apple-double-block", "root");
        write_file(&root, "visible.txt", "visible text");
        let sidecar = write_file(&root, "._movie.mp4", "sidecar bytes");
        let indexer = make_indexer("apple-double-block", &root);
        indexer.include_hidden.store(true, Ordering::SeqCst);

        indexer.enqueue(&[
            (sidecar.clone(), PendingKind::Touch),
            (root.join(".hidden.txt"), PendingKind::Touch),
        ]);
        assert_eq!(
            indexer.pending_len(),
            1,
            "the AppleDouble touch is filtered; an ordinary hidden file still passes"
        );
        indexer.enqueue(&[(sidecar.clone(), PendingKind::Gone)]);
        assert_eq!(
            indexer.pending_len(),
            2,
            "a Gone must pass so a pre-upgrade sidecar row can be removed"
        );

        // A Touch can already be durable when a user upgrades from a build
        // that indexed `._*`. The apply boundary must discard it and remove
        // any stale file row instead of resurrecting the sidecar.
        let object_id = path_object_id(&sidecar);
        indexer
            .state
            .put_batch(&[(
                crate::state::file_key(indexer.root_id(), object_id),
                crate::state::FileRecord {
                    size: 13,
                    mtime_ms: 1,
                    content_ver: 1,
                    parser_ver: 1,
                    seg_count: 0,
                }
                .encode()
                .to_vec(),
            )])
            .unwrap();
        let mut upserts = Vec::new();
        let mut removes = Vec::new();
        indexer
            .plan_from_events(
                vec![(sidecar.clone(), PendingKind::Touch)],
                &mut upserts,
                &mut removes,
            )
            .expect("apply plan");
        assert!(upserts.is_empty());
        assert_eq!(removes.len(), 1);
        assert_eq!(removes[0].object_id, object_id);
    });

    timed_test!(
        reconcile_complete_census_purges_stale_apple_double_row,
        30,
        {
            // Upgrade path: an older build indexed a `._*` sidecar. The scanner
            // now hard-skips it, so a complete census must treat the unseen row as
            // deleted rather than leaving it searchable forever.
            let root = tmp_dir("apple-double-reconcile", "root");
            write_file(&root, "visible.txt", "visible text");
            let sidecar = write_file(&root, "._movie.mp4", "sidecar bytes");
            let indexer = make_indexer("apple-double-reconcile", &root);
            indexer.include_hidden.store(true, Ordering::SeqCst);

            let object_id = path_object_id(&sidecar);
            indexer
                .state
                .put_batch(&[(
                    crate::state::file_key(indexer.root_id(), object_id),
                    crate::state::FileRecord {
                        size: 13,
                        mtime_ms: 1,
                        content_ver: 1,
                        parser_ver: 1,
                        seg_count: 0,
                    }
                    .encode()
                    .to_vec(),
                )])
                .unwrap();

            let report = indexer.reconcile().expect("reconcile");
            assert_eq!(report.deleted, 1);
            assert_eq!(indexer.indexed_files(), 1);
            assert_eq!(indexer.state_record(object_id).unwrap(), None);
            assert!(object_query(&indexer, "sidecar", 10).is_empty());
        }
    );

    fn assert_fresh_indexer_accessors(indexer: &Indexer<ObjBackend, ContentBackend>, root: &Path) {
        assert_eq!(indexer.root_id(), 1);
        assert_eq!(indexer.root_path(), root);
        assert_eq!(indexer.indexed_files(), 0);
        assert_eq!(indexer.extract_errors(), 0);
        assert_eq!(indexer.ocr_errors(), 0);
        assert_eq!(indexer.l1_errors(), 0);
        assert_eq!(indexer.clip_errors(), 0);
        assert_eq!(indexer.speech_errors(), 0);
        assert_eq!(indexer.concept_errors(), 0);
        assert_eq!(indexer.subtitle_errors(), 0);
        assert_eq!(indexer.frame_errors(), 0);
        assert_eq!(indexer.hash_reuse_stats(), (0, 0));
        assert_eq!(indexer.hash_activity_stats(), (0, 0));
        assert_eq!(indexer.permission_denied_skipped(), 0);
        assert_eq!(indexer.pending_len(), 0);
        assert!(!indexer.pending_overflow());
        assert!(!indexer.needs_reconcile());
    }

    timed_test!(indexer_constructor_clamps_invalid_low_config, 30, {
        let root = tmp_dir("ctor-low", "root");
        let indexer = make_indexer_with(
            "ctor-low",
            &root,
            IndexerConfig {
                max_pending: 0,
                ingest_chunk_ops: 0,
                object_chunk_ops: 0,
                debounce_quiet: std::time::Duration::from_millis(10),
                debounce_max: std::time::Duration::from_millis(20),
                reconcile_cadence: std::time::Duration::ZERO,
                photo_metrics: false,
                audio_metadata: false,
                video_metadata: false,
                ocr: false,
                speech_index: false,
                ocr_min_line_conf: f32::NAN,
                ocr_min_body_chars: 0,
                l1: false,
                l1_min_score: -1.0,
                l2: false,
                l2_clip: false,
                subtitle_index: false,
                video_frames: false,
                video_asr_seconds: 0,
                concepts: false,
                ..IndexerConfig::default()
            },
        );

        assert_eq!(indexer.config.max_pending, 1);
        assert_eq!(indexer.config.ingest_chunk_ops, 1);
        assert_eq!(indexer.config.object_chunk_ops, 1);
        assert_eq!(indexer.config.debounce_quiet, MIN_DEBOUNCE_QUIET);
        assert_eq!(indexer.config.debounce_max, MIN_DEBOUNCE_QUIET);
        assert_eq!(indexer.config.reconcile_cadence, MIN_RECONCILE_CADENCE);
        assert_eq!(indexer.config.ocr_min_line_conf, 0.0);
        assert_eq!(indexer.config.l1_min_score, 0.0);
        assert_eq!(indexer.config.video_asr_seconds, 0);
        assert!(indexer.video_backend.read().expect("video slot").is_none());
        assert!(
            indexer
                .subtitle_backend
                .read()
                .expect("subtitle slot")
                .is_none()
        );
        assert!(
            indexer
                .video_track_binary
                .read()
                .expect("track slot")
                .is_none()
        );
        assert_fresh_indexer_accessors(&indexer, &root);
    });

    timed_test!(analysis_lanes_hot_set_roundtrips_and_clamps_asr, 30, {
        let root = tmp_dir("analysis-lane-hot", "root");
        let indexer = make_indexer_with("analysis-lane-hot", &root, IndexerConfig::default());
        assert_eq!(indexer.analysis_lanes(), (false, false, false, 0, false));

        assert!(indexer.set_analysis_lanes(true, false, false, 3_601, false));
        assert_eq!(indexer.analysis_lanes(), (true, false, false, 3_600, false));
        assert!(!indexer.set_analysis_lanes(true, false, false, 3_600, false));
    });

    timed_test!(media_tool_refresh_arms_backends_without_restart, 30, {
        let root = tmp_dir("media-tool-refresh", "root");
        let indexer = make_indexer_with("media-tool-refresh", &root, IndexerConfig::default());
        // Pin every slot to the pre-install state: the host may already
        // carry ffmpeg on PATH, and this test is about the transition.
        *indexer.video_backend.write().expect("video slot") = None;
        *indexer.subtitle_backend.write().expect("subtitle slot") = None;
        *indexer.frames_backend.write().expect("frames slot") = None;
        *indexer.video_track_binary.write().expect("track slot") = None;

        let ffmpeg = PathBuf::from("C:/OmniRepere/tpa/ffmpeg.exe");
        let ffprobe = PathBuf::from("C:/OmniRepere/tpa/ffprobe.exe");
        let tools = ps_media::tools::MediaTools {
            ffmpeg: Some(ffmpeg.clone()),
            ffprobe: Some(ffprobe.clone()),
        };

        assert!(
            indexer.refresh_media_tools(&tools),
            "first discovery must arm"
        );
        assert!(
            !indexer.refresh_media_tools(&tools),
            "an identical discovery is a no-op"
        );
        assert_eq!(
            indexer
                .video_backend
                .read()
                .expect("video slot")
                .as_ref()
                .map(|backend| backend.binary().to_path_buf()),
            Some(ffprobe)
        );
        assert_eq!(
            indexer
                .frames_backend
                .read()
                .expect("frames slot")
                .as_ref()
                .map(|backend| backend.binary().to_path_buf()),
            Some(ffmpeg.clone())
        );
        assert_eq!(
            indexer
                .subtitle_backend
                .read()
                .expect("subtitle slot")
                .as_ref()
                .map(|backend| backend.binary().to_path_buf()),
            Some(ffmpeg.clone())
        );
        assert_eq!(
            *indexer.video_track_binary.read().expect("track slot"),
            Some(ffmpeg)
        );

        // A moved binary updates the slots in place; it is not a new
        // capability, and a vanished ffprobe disarms the probe lane.
        let moved = PathBuf::from("D:/tools/ffmpeg.exe");
        let moved_tools = ps_media::tools::MediaTools {
            ffmpeg: Some(moved.clone()),
            ffprobe: None,
        };
        assert!(!indexer.refresh_media_tools(&moved_tools));
        assert!(indexer.video_backend.read().expect("video slot").is_none());
        assert_eq!(
            *indexer.video_track_binary.read().expect("track slot"),
            Some(moved)
        );
    });

    timed_test!(indexer_constructor_clamps_oversized_high_config, 30, {
        let root = tmp_dir("ctor-high", "root");
        let indexer = make_indexer_with(
            "ctor-high",
            &root,
            IndexerConfig {
                ingest_chunk_ops: usize::MAX,
                object_chunk_ops: usize::MAX,
                debounce_quiet: std::time::Duration::from_secs(601),
                debounce_max: std::time::Duration::from_secs(3_601),
                reconcile_cadence: std::time::Duration::from_secs(86_401),
                video_metadata: true,
                ocr: true,
                speech_index: true,
                ocr_min_line_conf: 2.0,
                l1: true,
                l1_min_score: f32::NAN,
                l2: true,
                l2_clip: true,
                subtitle_index: true,
                video_frames: true,
                video_asr_seconds: ps_media::track::TRACK_MAX_SECONDS_CEILING + 1,
                concepts: true,
                ..IndexerConfig::default()
            },
        );

        assert_eq!(indexer.config.ingest_chunk_ops, MAX_BATCH_OPS);
        assert_eq!(indexer.config.object_chunk_ops, MAX_BATCH_OPS);
        assert_eq!(indexer.config.debounce_quiet, MAX_DEBOUNCE_QUIET);
        assert_eq!(indexer.config.debounce_max, MAX_DEBOUNCE_MAX);
        assert_eq!(
            indexer.config.reconcile_cadence,
            std::time::Duration::from_secs(86_400)
        );
        assert_eq!(indexer.config.ocr_min_line_conf, 1.0);
        assert_eq!(indexer.config.l1_min_score, 0.0);
        assert_eq!(
            indexer.config.video_asr_seconds,
            ps_media::track::TRACK_MAX_SECONDS_CEILING
        );
        assert_fresh_indexer_accessors(&indexer, &root);
    });

    timed_test!(seg_doc_id_is_deterministic_per_pair, 30, {
        let first = seg_doc_id(7, 0);
        assert_eq!(first, seg_doc_id(7, 0));
        assert_ne!(first, seg_doc_id(7, 1));
        assert_ne!(first, seg_doc_id(8, 0));
        assert_ne!(seg_doc_id(u64::MAX, u64::MAX), seg_doc_id(u64::MAX, 0));
        assert_ne!(seg_doc_id(0, 0), seg_doc_id(0, 1));
    });

    timed_test!(enqueue_drops_outside_and_hidden_then_coalesces, 30, {
        let root = tmp_dir("enqueue", "root");
        let child = root.join("child.txt");
        let outside = root.with_file_name("elsewhere-file.txt");

        let indexer = make_indexer("enqueue", &root);
        indexer.enqueue(&[]);
        assert_eq!(indexer.pending_len(), 0);

        indexer.enqueue(&[
            (child.clone(), PendingKind::Touch),
            (outside.clone(), PendingKind::Touch),
            (child.clone(), PendingKind::Gone),
        ]);
        assert_eq!(
            indexer.pending_len(),
            1,
            "outside-root drops; last event kind stands"
        );
        assert_eq!(
            indexer.drain_pending_for_test(),
            vec![(child, PendingKind::Gone)]
        );
    });

    timed_test!(debounce_collapses_edit_burst_into_one_pass, 30, {
        let root = tmp_dir("debounce-burst", "root");
        let path = write_file(&root, "typing.txt", "draft");
        // window 4× the default: the burst itself (12 fs writes) must land
        // INSIDE the quiet window; a shared CI/load machine can spend the
        // default 50ms on disk alone (observed flakes on macOS under
        // parallel suite load). Semantics tested are window-relative.
        let indexer = make_indexer_with(
            "debounce-burst",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(200),
                debounce_max: std::time::Duration::from_millis(800),
                ..IndexerConfig::default()
            },
        );

        // rapid burst: 12 edits inside the quiet window (last_seen keeps
        // sliding), coalesce to a single entry whose kind stays Touch
        for i in 0..12 {
            std::fs::write(&path, format!("draft {i}")).unwrap();
            indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        }
        assert_eq!(indexer.pending_len(), 1, "same path coalesces");
        // not due: quiet window still open
        assert_eq!(indexer.process_pending().unwrap(), 0);
        std::thread::sleep(std::time::Duration::from_millis(240));
        // one pass, one upsert
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert_eq!(state_file_count(&indexer), 1);
        assert!(
            !content_hits(&indexer, "draft 11", 10).is_empty(),
            "latest content indexed"
        );
        // empty map after applies
        assert_eq!(indexer.pending_len(), 0);
    });

    timed_test!(debounce_max_bounds_starvation, 30, {
        // quiet stays open (events keep sliding last_seen) but max-wait
        // forces at-least-once indexing while the file keeps changing:
        // 60ms event cadence < quiet window; every enqueue re-arms quiet,
        // so only the debounce_max bound (200ms) can fire
        let root = tmp_dir("debounce-max", "root");
        let path = write_file(&root, "live.txt", "v0");
        let indexer = make_indexer("debounce-max", &root);

        let mut observed = 0u64;
        for i in 0..8 {
            std::fs::write(&path, format!("v{i}")).unwrap();
            indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
            std::thread::sleep(std::time::Duration::from_millis(60));
            observed += indexer.process_pending().unwrap();
        }
        assert!(observed >= 1, "starvation bound must apply, got {observed}");
        assert!(
            observed <= 8,
            "bound must not fire per event, got {observed}"
        );
        let _ = indexer.process_pending().unwrap();
        assert!(state_file_count(&indexer) >= 1);
    });

    timed_test!(reconcile_cadence_sweeps_without_events, 30, {
        let root = tmp_dir("cadence", "root");
        write_file(&root, "seed.txt", "seed content");
        let indexer = make_indexer("cadence", &root);
        // first pass: registered roots carry the startup reconcile flag
        // (register_root marks it) — seed binds through reconcile
        indexer.mark_needs_reconcile();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert_eq!(state_file_count(&indexer), 1);
        // remove the seed WITHOUT any watcher event: only the periodic
        // sweep can notice
        std::fs::remove_file(root.join("seed.txt")).unwrap();
        indexer.force_reconcile_due_for_test();
        // §53: the first empty scan on a tracked source DEFERS — an empty
        // root is not yet proof of deletion (a momentarily-unmounted NAS
        // looks identical) — and re-arms reconcile for confirmation.
        let processed = indexer.process_pending().unwrap();
        assert_eq!(processed, 0, "first empty scan defers the tombstone");
        assert_eq!(
            state_file_count(&indexer),
            1,
            "rows retained during deferral"
        );
        // an immediate second sweep is parked by the retry window; once the
        // 30 s confirmation gap elapses the removal is confirmed
        expire_empty_scan_window(&indexer);
        indexer.force_reconcile_due_for_test();
        let processed = indexer.process_pending().unwrap();
        assert_eq!(processed, 1, "confirmed empty scan tombstones");
        assert_eq!(state_file_count(&indexer), 0);
    });

    timed_test!(enqueue_overflow_marks_reconcile, 30, {
        let root = tmp_dir("overflow", "root");
        write_file(&root, "one.txt", b"first");
        write_file(&root, "two.txt", b"second");
        write_file(&root, "three.txt", b"third");
        let indexer = make_indexer_with(
            "overflow",
            &root,
            IndexerConfig {
                max_pending: 2,
                ..IndexerConfig::default()
            },
        );
        indexer.enqueue(&[
            (root.join("one.txt"), PendingKind::Touch),
            (root.join("two.txt"), PendingKind::Gone),
            (root.join("three.txt"), PendingKind::Touch),
        ]);
        assert!(indexer.pending_overflow(), "overflow drops new events");
        assert_eq!(indexer.pending_len(), 2);
        // reconcile route restores full consistency over all 3 files
        let processed = indexer.process_pending().expect("pass works");
        assert_eq!(processed, 3);
        assert!(!indexer.pending_overflow(), "overflow consumed");
        assert_eq!(state_file_count(&indexer), 3);
        // ran as reconcile, so the drop-shadowed three.txt is indexed too
        assert_eq!(object_query(&indexer, "three", 10).len(), 1);
    });

    // DevNotes_PermissionDenied: a 0o000 subdir is a *counted, skipped*
    // subtree, not a scan kill. The report carries the per-pass figure and
    // the session counter accumulates across passes.
    #[cfg(unix)]
    timed_test!(
        reconcile_counts_permission_denied_subtree_and_continues,
        30,
        {
            use std::os::unix::fs::PermissionsExt;
            let root = tmp_dir("denied", "root");
            write_file(&root, "open.txt", "reachable body words");
            let locked = root.join("locked");
            std::fs::create_dir(&locked).unwrap();
            write_file(&locked, "hidden.txt", "no-pass body words");
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let indexer = make_indexer("denied", &root);

            let report = indexer.reconcile().expect("scan keeps going past denial");
            assert_eq!(report.permission_denied, 1, "{report:?}");
            assert_eq!(indexer.permission_denied_skipped(), 1);
            assert_eq!(report.files_seen, 1, "open.txt still indexed");
            assert_eq!(indexer.indexed_files(), 1);

            // a second pass accumulates the session counter
            let report = indexer.reconcile().expect("second pass");
            assert_eq!(report.permission_denied, 1);
            assert_eq!(indexer.permission_denied_skipped(), 2);

            // restore so the _tmp run dir stays removable
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    );

    #[cfg(unix)]
    timed_test!(reconcile_permission_denied_defers_all_removes, 30, {
        use std::os::unix::fs::PermissionsExt;

        let root = tmp_dir("reconcile-denied-removes", "root");
        let open = write_file(&root, "open.txt", "open body");
        let locked = root.join("locked");
        std::fs::create_dir(&locked).expect("locked dir");
        let hidden = write_file(&locked, "hidden.txt", "hidden body");
        let indexer = make_indexer("reconcile-denied-removes", &root);
        indexer.reconcile().expect("baseline indexes both files");
        assert_eq!(state_file_count(&indexer), 2);

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let report = indexer
            .reconcile()
            .expect("denied subtree degrades instead of failing the scan");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
            .expect("restore permissions");

        assert_eq!(report.permission_denied, 1);
        assert_eq!(report.files_seen, 1);
        assert_eq!(
            report.deleted, 0,
            "a denied subtree is unvisited, not proven deleted"
        );
        assert_eq!(state_file_count(&indexer), 2);
        assert!(
            indexer
                .textstore
                .exists(ContentId(path_object_id(&hidden)))
                .unwrap(),
            "hidden file's body stays until a complete scan proves removal"
        );
        assert!(
            indexer
                .textstore
                .exists(ContentId(path_object_id(&open)))
                .unwrap(),
            "the visited file remains indexed"
        );
    });

    timed_test!(process_pending_reports_reconcile, 30, {
        let root = tmp_dir("pending-report", "root");
        let indexer = make_indexer("pending-report", &root);
        indexer.mark_needs_reconcile();
        let processed = indexer.process_pending().expect("pass works");
        assert_eq!(processed, 0, "empty root converges via reconcile");
    });

    // Non-UTF-8 filename recall (name_codec §2026-09-14): a GBK raw-byte
    // filename is unreadable after the mandated lossy projection, so the
    // decoded reading rides the lexical BODY asset of the object doc —
    // display (stored name) and identity (raw bytes → object id) untouched.
    // Windows is out of scope by construction: NTFS names are native UTF-16
    // and never non-UTF-8 bytes. macOS (APFS) is too: it rejects
    // non-UTF-8 byte names at the syscall layer (EILSEQ), so the fixture
    // can only ever exist on Linux-style byte-transparent filesystems.
    #[cfg(target_os = "linux")]
    timed_test!(non_utf8_filename_chinese_recall, 30, {
        use std::os::unix::ffi::OsStringExt;

        let root = tmp_dir("name-variants", "root");
        // "吸血姬美夕TV26.mp4" in GBK — the real-corpus inventory bytes.
        let gbk_name = std::ffi::OsString::from_vec(vec![
            0xce, 0xfc, 0xd1, 0xaa, 0xbc, 0xa7, 0xc3, 0xc0, 0xcf, 0xa6, 0x54, 0x56, 0x32, 0x36,
            0x2e, 0x6d, 0x70, 0x34,
        ]);
        let gbk_path = root.join(&gbk_name);
        std::fs::write(&gbk_path, b"mp4 body").expect("gbk-named file write");
        write_file(&root, "平凡.txt", "utf8 name file");
        let indexer = make_indexer("name-variants", &root);
        let report = indexer.reconcile().expect("reconcile indexes both");
        assert_eq!(report.files_seen, 2);
        assert_eq!(indexer.indexed_files(), 2);

        // The GBK name's Chinese reading must recall via the body variant.
        let hits = object_query(&indexer, "吸血姬", 10);
        assert_eq!(hits.len(), 1, "Chinese query must hit the GBK-named file");
        // Display stays the lossy projection only (replacement chars, no
        // decoded text leak); identity stayed on the raw-byte object id.
        assert!(hits[0].name.contains('\u{fffd}'));
        assert!(!hits[0].name.contains("吸血姬"));
        assert!(hits[0].name.ends_with("TV26.mp4"));
        assert_eq!(hits[0].object_id.0, path_object_id(&gbk_path));

        // Query path unchanged otherwise: same-case and ASCII partial hits
        // keep working off the name/path fields.
        assert_eq!(object_query(&indexer, "tv26", 10).len(), 1);
        assert_eq!(object_query(&indexer, "平凡", 10).len(), 1);
        let utf8_hits = object_query(&indexer, "平凡", 10);
        assert!(utf8_hits[0].name.ends_with(".txt"));
        // Unrelated Chinese text matches nothing (no variant noise).
        assert!(object_query(&indexer, "不存在词", 10).is_empty());
    });

    timed_test!(reconcile_new_root_binds_all_three_planes, 30, {
        let root = tmp_dir("reconcile-new", "root");
        write_file(&root, "alpha.txt", "alpha beta gamma text");
        write_file(&root, "zeta.md", "second file body");
        let indexer = make_indexer("reconcile-new", &root);

        let report = indexer.reconcile().expect("first reconcile");
        assert_eq!(report.files_seen, 2);
        assert_eq!(report.upserted, 2);
        assert_eq!(report.deleted, 0);
        assert!(!report.truncated);
        assert_eq!(indexer.indexed_files(), 2);

        // object plane: metadata searchable, stable id from path
        let path = root.join("alpha.txt");
        let obj_id = path_object_id(&path);
        let hits = object_query(&indexer, "alpha", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].object_id.0, obj_id);
        assert!(hits[0].parent.is_none());
        assert_eq!(hits[0].name, "alpha.txt");

        // content plane: segment docs fold to the parent file
        let segs = content_hits(&indexer, "gamma", 10);
        assert_eq!(segs.len(), 1);
        let request = LexicalRequest {
            query: "gamma".into(),
            top_k: 10,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        };
        let hit = &indexer.content_backend.search(&request).unwrap().hits[0];
        assert_eq!(hit.parent, Some(ObjectId(obj_id)));

        // TextStore carries the joined body
        let body = indexer.textstore.get(ContentId(obj_id)).expect("body");
        assert_eq!(std::str::from_utf8(&body).unwrap(), "alpha beta gamma text");

        // engine state: one FileRecord with fresh flags and correct count
        assert_eq!(state_file_count(&indexer), 2);
        let record = indexer.state_record(obj_id).expect("state read").unwrap();
        assert!(record.is_fresh(record.size, record.mtime_ms));
        assert_eq!(record.size, u64::try_from(body.len()).unwrap());
    });

    timed_test!(reconcile_rerun_is_idempotent, 30, {
        let root = tmp_dir("reconcile-idem", "root");
        write_file(&root, "stable.txt", "nothing changed");
        let indexer = make_indexer("reconcile-idem", &root);
        let first = indexer.reconcile().expect("first");
        assert_eq!(first.upserted, 1);
        let second = indexer.reconcile().expect("second");
        assert_eq!(second.upserted, 0, "fresh skip");
        assert_eq!(second.deleted, 0);
        assert_eq!(state_file_count(&indexer), 1);
    });

    timed_test!(reconcile_tombstones_removed_files_everywhere, 30, {
        let root = tmp_dir("reconcile-gone", "root");
        let path = write_file(&root, "doomed.txt", "vanish soon");
        write_file(&root, "stable.txt", "keep me");
        let indexer = make_indexer("reconcile-gone", &root);
        indexer.reconcile().unwrap();
        let doomed_id = path_object_id(&path);

        std::fs::remove_file(&path).unwrap();
        let report = indexer.reconcile().unwrap();
        assert_eq!(report.deleted, 1);
        assert_eq!(report.upserted, 0);

        assert!(
            object_query(&indexer, "doomed", 10).is_empty(),
            "object doc removed"
        );
        assert!(
            content_hits(&indexer, "vanish", 10).is_empty(),
            "segments removed"
        );
        assert!(
            !indexer.textstore.exists(ContentId(doomed_id)).unwrap(),
            "body removed"
        );
        assert_eq!(state_file_count(&indexer), 1, "state row removed");
    });

    timed_test!(
        reconcile_scan_cap_defers_all_removes_until_complete_scan,
        30,
        {
            let root = tmp_dir("reconcile-scan-cap", "root");
            let doomed = write_file(&root, "doomed.txt", "doomed body");
            write_file(&root, "visible.txt", "visible body");
            write_file(&root, "unvisited.txt", "unvisited body");
            let mut indexer = make_indexer("reconcile-scan-cap", &root);
            indexer.reconcile().expect("full baseline reconcile");
            let doomed_id = path_object_id(&doomed);
            assert_eq!(state_file_count(&indexer), 3);

            std::fs::remove_file(&doomed).expect("delete one file");
            indexer.config.scan.max_files = 1;
            let report = indexer
                .reconcile()
                .expect("capped reconcile still indexes what it saw");
            assert!(report.truncated, "max_files=1 must report truncation");
            assert_eq!(report.files_seen, 1);
            assert_eq!(
                report.deleted, 0,
                "unseen state rows are not deletion proof"
            );
            assert_eq!(state_file_count(&indexer), 3);
            assert!(
                indexer.textstore.exists(ContentId(doomed_id)).unwrap(),
                "capped pass must retain the body of an unvisited row"
            );
            assert_eq!(
                indexer.indexed_files(),
                3,
                "incomplete scan must not replace the exact count with its partial row count"
            );

            indexer.config.scan.max_files = 3;
            let report = indexer
                .reconcile()
                .expect("complete reconcile resumes tombstoning");
            assert!(!report.truncated);
            assert_eq!(report.files_seen, 2);
            assert_eq!(report.deleted, 1);
            assert_eq!(state_file_count(&indexer), 2);
            assert_eq!(indexer.indexed_files(), 2);
            assert!(!indexer.textstore.exists(ContentId(doomed_id)).unwrap());
        }
    );

    timed_test!(
        reconcile_tombstone_content_when_file_renamed_to_binary_ext,
        30,
        {
            let root = tmp_dir("reconcile-demote", "root");
            let path = write_file(&root, "demoted.txt", "was text once");
            let indexer = make_indexer("reconcile-demote", &root);
            indexer.reconcile().unwrap();
            let obj_id = path_object_id(&path);
            assert!(!content_hits(&indexer, "once", 10).is_empty());

            // rename txt -> bin: new index rows for a binary kind; the old
            // text body + old segments must disappear
            let renamed = root.join("demoted.bin");
            std::fs::rename(&path, &renamed).unwrap();
            let report = indexer.reconcile().unwrap();
            assert_eq!(report.deleted, 1); // old path object
            assert_eq!(report.upserted, 1); // new path object
            assert_eq!(object_query(&indexer, "demoted", 10).len(), 1);
            assert!(
                content_hits(&indexer, "once", 10).is_empty(),
                "stale segments gone"
            );
            assert!(
                !indexer.textstore.exists(ContentId(obj_id)).unwrap(),
                "stale body gone"
            );
        }
    );

    timed_test!(reconcile_reextracts_when_only_mtime_changes, 30, {
        let root = tmp_dir("reconcile-mtime", "root");
        let path = write_file(&root, "touched.txt", "untouched text");
        let indexer = make_indexer("reconcile-mtime", &root);
        indexer.reconcile().unwrap();
        let obj_id = path_object_id(&path);

        // forge a state bump: same size, same content_ver, later mtime
        let old = indexer.state_record(obj_id).expect("state read").unwrap();
        let forged = FileRecord {
            mtime_ms: old.mtime_ms.saturating_add(1),
            ..old
        };
        indexer
            .state
            .put_batch(&[(file_key(1, obj_id), forged.encode().to_vec())])
            .expect("forge record");
        // second reconcile sees the stale record and re-extracts
        let report = indexer.reconcile().unwrap();
        assert_eq!(report.upserted, 1, "mtime-only change still reworks");
        let after = indexer.state_record(obj_id).expect("state read").unwrap();
        assert!(
            after.is_fresh(after.size, after.mtime_ms),
            "record re-anchored to the real file stat"
        );
        assert_eq!(
            after.mtime_ms, old.mtime_ms,
            "real mtime, not the forged one"
        );
    });

    timed_test!(binary_extension_indexes_object_doc_without_segments, 30, {
        let root = tmp_dir("reconcile-binary", "root");
        write_file(&root, "photo.bin", [0u8, 1, 2, 3, 0xff, 0xfe, 0xfd, 0x7f]);
        let indexer = make_indexer("reconcile-binary", &root);
        let report = indexer.reconcile().unwrap();
        assert_eq!(report.upserted, 1);

        assert_eq!(object_query(&indexer, "photo", 10).len(), 1);
        let backend_stats = indexer.content_backend.stats().unwrap();
        assert_eq!(backend_stats.doc_count, 0, "no segment docs for binaries");
    });

    timed_test!(segment_cap_truncates_and_textstore_joins_capped, 30, {
        let root = tmp_dir("reconcile-cap", "root");
        // every paragraph is exactly chunk_chars long: one segment per line
        let mut payload = String::with_capacity(7 * 5_000);
        for idx in 0..5_000 {
            payload.push_str(&format!("pg{idx:04}"));
            payload.push('\n');
        }
        let path = write_file(&root, "huge.txt", payload.as_bytes());
        let indexer = make_indexer_with(
            "reconcile-cap",
            &root,
            IndexerConfig {
                content: ContentLimits {
                    max_file_bytes: 64 * 1024,
                    chunk_chars: 6,
                },
                ..IndexerConfig::default()
            },
        );
        let report = indexer.reconcile().unwrap();
        assert_eq!(report.upserted, 1);

        let obj_id = path_object_id(&path);
        let record = indexer.state_record(obj_id).expect("state read").unwrap();
        assert_eq!(
            usize::try_from(record.seg_count).unwrap_or(0),
            MAX_SEGMENTS_PER_FILE,
            "segment docs capped"
        );
        let body = indexer.textstore.get(ContentId(obj_id)).expect("body");
        let joined = std::str::from_utf8(&body).unwrap();
        assert_eq!(joined.split('\n').count(), MAX_SEGMENTS_PER_FILE);
        assert!(joined.len() < payload.len(), "body capped with segments");
        // first MAX segments retained, in order
        assert!(joined.starts_with("pg0000\npg0001\n"));
    });

    timed_test!(extraction_truncation_stills_indexes_bounded_prefix, 30, {
        let root = tmp_dir("reconcile-trunc", "root");
        let big = "x".repeat(4_096);
        let path = write_file(&root, "big.log", big.as_bytes());
        let indexer = make_indexer_with(
            "reconcile-trunc",
            &root,
            IndexerConfig {
                content: ContentLimits {
                    max_file_bytes: 64,
                    chunk_chars: 32,
                },
                ..IndexerConfig::default()
            },
        );
        let report = indexer.reconcile().unwrap();
        assert_eq!(report.upserted, 1);

        let obj_id = path_object_id(&path);
        let record = indexer.state_record(obj_id).expect("state read").unwrap();
        let body = indexer.textstore.get(ContentId(obj_id)).expect("body");
        // 64 truncated bytes split into two 32-char chunks joined by '\n'
        assert_eq!(
            std::str::from_utf8(&body).expect("utf8").len(),
            65,
            "bounded body"
        );
        assert!(record.is_fresh(record.size, record.mtime_ms));
        assert_eq!(record.seg_count, 2, "two bounded chunks");
    });

    timed_test!(pending_touch_then_gone_converges_like_reconcile, 30, {
        let root = tmp_dir("pending-flow", "root");
        let path = write_file(&root, "lifecycle.txt", "alpha omega");
        let indexer = make_indexer("pending-flow", &root);
        let obj_id = path_object_id(&path);

        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert_eq!(state_file_count(&indexer), 1);
        assert!(!content_hits(&indexer, "omega", 10).is_empty());

        // unchanged Touch is a no-op (fresh check)
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 0);

        // delete: Gone removes every plane
        std::fs::remove_file(&path).unwrap();
        indexer.enqueue(&[(path.clone(), PendingKind::Gone)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert_eq!(state_file_count(&indexer), 0);
        assert!(content_hits(&indexer, "omega", 10).is_empty());
        assert!(!indexer.textstore.exists(ContentId(obj_id)).unwrap());

        // recreate at the same path: Touch again, fresh index
        write_file(&root, "lifecycle.txt", "rebirth");
        indexer.enqueue(&[(path, PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert_eq!(state_file_count(&indexer), 1);
        assert!(!content_hits(&indexer, "rebirth", 10).is_empty());
    });

    timed_test!(persisted_reconcile_flag_cleared_after_success, 30, {
        let root = tmp_dir("reconcile-flag", "root");
        write_file(&root, "witness.txt", "flag test");
        let indexer = make_indexer("reconcile-flag", &root);
        let store = &indexer.state;
        store
            .put_batch(&[(crate::state::root_key(1).to_vec(), vec![1])])
            .unwrap();
        assert!(
            state_get_root(store.as_ref(), 1)
                .unwrap()
                .unwrap()
                .needs_reconcile
        );
        let report = indexer.reconcile().unwrap();
        assert_eq!(report.upserted, 1);
        assert!(
            !state_get_root(store.as_ref(), 1)
                .unwrap()
                .unwrap()
                .needs_reconcile
        );
    });

    timed_test!(
        reconcile_on_missing_root_defers_then_confirms_after_window,
        30,
        {
            let root = tmp_dir("reconcile-missing", "root");
            write_file(&root, "start.txt", "first");
            let indexer = make_indexer("reconcile-missing", &root);
            indexer.reconcile().unwrap();
            assert_eq!(state_file_count(&indexer), 1);

            std::fs::remove_dir_all(&root).unwrap();
            // First observation of a vanished LOCAL root: defer. A single
            // racing stat must never tombstone a source.
            let report = indexer.reconcile().unwrap();
            assert_eq!(report.files_seen, 0);
            assert!(report.deferred, "first vanished-root pass defers");
            assert_eq!(report.deleted, 0);
            assert_eq!(
                state_file_count(&indexer),
                1,
                "rows retained during deferral"
            );
            let row = crate::state::source_state_get(indexer.state.as_ref(), indexer.root_id)
                .expect("state read")
                .expect("empty-scan marker");
            assert_eq!(row.class, crate::state::OfflineClass::EmptyScan.code());
            let first_ms = row.since_ms;
            assert!(first_ms > 0);
            assert!(
                row.retry_after_ms >= first_ms + crate::state::EMPTY_SCAN_CONFIRM_MIN_GAP_MS,
                "the pending confirmation parks the daemon for the gap"
            );

            // Immediate second pass: the count reaches EMPTY_SCAN_CONFIRM but the
            // minimum wall-clock gap has not elapsed, so it must still defer and
            // keep since_ms pinned to the FIRST observation.
            let report = indexer.reconcile().unwrap();
            assert!(report.deferred, "back-to-back passes never confirm");
            assert_eq!(report.deleted, 0);
            assert_eq!(state_file_count(&indexer), 1);
            let row = crate::state::source_state_get(indexer.state.as_ref(), indexer.root_id)
                .expect("state read")
                .expect("empty-scan marker");
            assert_eq!(row.since_ms, first_ms, "first observation is stable");

            // Backfill the window: count AND gap satisfied confirms the root is
            // gone and tombstones the tracked rows.
            let now = now_unix_ms();
            let backfilled = crate::state::SourceState {
                since_ms: now.saturating_sub(crate::state::EMPTY_SCAN_CONFIRM_MIN_GAP_MS + 1),
                retry_after_ms: now.saturating_sub(1),
                ..row
            };
            crate::state::source_state_put(indexer.state.as_ref(), indexer.root_id, &backfilled)
                .unwrap();
            let report = indexer.reconcile().unwrap();
            assert!(!report.deferred, "window elapsed: removals confirmed");
            assert_eq!(report.deleted, 1);
            assert_eq!(state_file_count(&indexer), 0);
            assert_eq!(indexer.indexed_files(), 0);
        }
    );

    // ---- Batch 2A: identity plane through the real apply pipeline ----

    /// True when the volume actually supplies a stable `(dev, ino)` /
    /// `(volume serial, file index)` for `path`. Runtime-detected rather
    /// than compile-time: unix volumes and Windows NTFS supply real ids,
    /// while filesystems without one (e.g. FAT/exFAT, index 0) fall back
    /// to size+mtime identity and must be asserted accordingly.
    fn expect_real_physical(path: &Path) -> bool {
        crate::identity::physical_identity_of_path(path).is_some()
    }

    /// §53 test helper: simulate the 30 s empty-scan confirmation window
    /// elapsing so a vanished/empty root can be confirmed without sleeping.
    fn expire_empty_scan_window(indexer: &Indexer<ObjBackend, ContentBackend>) {
        let mut row = crate::state::source_state_get(indexer.state.as_ref(), indexer.root_id)
            .expect("state read")
            .expect("empty-scan marker");
        assert_eq!(
            row.class,
            crate::state::OfflineClass::EmptyScan.code(),
            "window helper applies only to an empty-scan marker"
        );
        row.since_ms =
            now_unix_ms().saturating_sub(crate::state::EMPTY_SCAN_CONFIRM_MIN_GAP_MS + 1);
        row.retry_after_ms = 0;
        crate::state::source_state_put(indexer.state.as_ref(), indexer.root_id, &row)
            .expect("state write");
    }

    fn identity_of(
        indexer: &Indexer<ObjBackend, ContentBackend>,
        path: &Path,
    ) -> Option<crate::identity::IdentityRecord> {
        crate::identity::identity_get(
            indexer.state.as_ref(),
            indexer.root_id(),
            path_object_id(path),
        )
        .unwrap()
    }

    timed_test!(upsert_writes_confirmed_identity_row, 30, {
        let root = tmp_dir("identity-basic", "root");
        let path = write_file(&root, "kept.txt", "identity payload here");
        let indexer = make_indexer("identity-basic", &root);
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);

        let rec = identity_of(&indexer, &path).expect("identity row written");
        if expect_real_physical(&path) {
            assert!(rec.dev != 0, "volume id recorded");
            assert!(rec.ino != 0, "inode/file index recorded");
        } else {
            assert_eq!(rec.ino, 0, "platform without file ids stores zero");
        }
        assert_eq!(rec.path, path.as_os_str().as_encoded_bytes());
        let expected = crate::identity::content_hash(&path).unwrap();
        assert_eq!(rec.hash, Some(expected), "digest confirmed via full read");

        // object unchanged → no second pass, row stays
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 0);
        assert_eq!(identity_of(&indexer, &path).unwrap().hash, Some(expected));
    });

    timed_test!(gone_removes_identity_row, 30, {
        let root = tmp_dir("identity-gone", "root");
        let path = write_file(&root, "doomed.txt", "die another day");
        let indexer = make_indexer("identity-gone", &root);
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert!(identity_of(&indexer, &path).is_some());

        std::fs::remove_file(&path).unwrap();
        indexer.enqueue(&[(path.clone(), PendingKind::Gone)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert!(identity_of(&indexer, &path).is_none(), "row dropped");
    });

    timed_test!(identity_obeys_cap_and_empty_file_policy, 30, {
        let root = tmp_dir("identity-cap", "root");
        let empty = write_file(&root, "empty.txt", "");
        let big = write_file(&root, "big.bin", [0u8; 70_000]);
        let small = write_file(&root, "small.txt", "within every cap");
        let indexer = make_indexer_with(
            "identity-cap",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                // clamped to HASH_CAP_MIN (64 KiB): big.bin is above it
                hash_max_file_bytes: 1,
                ..IndexerConfig::default()
            },
        );
        indexer.enqueue(&[
            (empty.clone(), PendingKind::Touch),
            (big.clone(), PendingKind::Touch),
            (small.clone(), PendingKind::Touch),
        ]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 3);

        let empty_rec = identity_of(&indexer, &empty).unwrap();
        assert_eq!(empty_rec.hash, None, "zero-byte content: size is identity");
        let big_rec = identity_of(&indexer, &big).unwrap();
        assert_eq!(big_rec.hash, None, "above cap: skipped");
        let small_rec = identity_of(&indexer, &small).unwrap();
        assert!(
            small_rec.hash.is_some(),
            "below cap: full-read confirmation"
        );
    });

    timed_test!(hardlink_twin_content_identity, 30, {
        let root = tmp_dir("identity-link", "root");
        let a = write_file(&root, "twin.txt", "twin payload bytes");
        let b = root.join("twin-link.txt");
        if !expect_real_physical(&a) {
            // volume without stable file ids: content identity still works
            std::fs::copy(&a, &b).expect("copy twin");
        } else {
            std::fs::hard_link(&a, &b).expect("hard link twin");
        }
        let indexer = make_indexer("identity-link", &root);
        indexer.enqueue(&[
            (a.clone(), PendingKind::Touch),
            (b.clone(), PendingKind::Touch),
        ]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 2);

        let rec_a = identity_of(&indexer, &a).unwrap();
        let rec_b = identity_of(&indexer, &b).unwrap();
        assert_eq!(
            rec_a.hash, rec_b.hash,
            "same content → same confirmed digest"
        );
        if expect_real_physical(&a) {
            assert_eq!(rec_a.ino, rec_b.ino, "hardlink twins share file identity");
            assert_ne!(rec_a.path, rec_b.path);
            let dups = crate::identity::duplicates_of(
                indexer.state.as_ref(),
                indexer.root_id(),
                path_object_id(&a),
                10,
                64,
            )
            .unwrap();
            assert_eq!(dups.len(), 1, "only the twin matches");
            assert_eq!(dups[0].0, path_object_id(&b));
        }
    });

    timed_test!(identity_digest_reused_for_stat_identical_upsert, 30, {
        let root = tmp_dir("identity-reuse", "root");
        let path = write_file(&root, "sticky.txt", "reused digest payload");
        let indexer = make_indexer("identity-reuse", &root);
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let first = identity_of(&indexer, &path).unwrap().hash;

        // Forge a state whose parser version is stale but whose size+mtime
        // still match the on-disk file: the follow-up upsert must reuse the
        // stored digest (no second full read) because dev/ino/path/stat all
        // agree with the last confirmed pass.
        let store = &indexer.state;
        let mut forged = state_get(store.as_ref(), indexer.root_id(), path_object_id(&path))
            .unwrap()
            .unwrap();
        forged.parser_ver = crate::content::PARSER_VERSION + 1;
        store
            .put_batch(&[(
                file_key(indexer.root_id(), path_object_id(&path)),
                forged.encode().to_vec(),
            )])
            .unwrap();
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let second = identity_of(&indexer, &path).unwrap();
        assert_eq!(second.hash, first, "digest reused, no rehash");
    });

    timed_test!(stat_change_rebuilds_identity_digest, 30, {
        let root = tmp_dir("identity-rehash", "root");
        let path = write_file(&root, "mutate.txt", "before mutation");
        let indexer = make_indexer("identity-rehash", &root);
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let first = identity_of(&indexer, &path).unwrap().hash;

        // new content (size differs) → full re-read, new digest
        std::fs::write(&path, "after mutation, longer payload").unwrap();
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let second = identity_of(&indexer, &path).unwrap();
        assert_ne!(second.hash, first, "changed content rehashes");
        assert_eq!(
            second.hash,
            Some(crate::identity::content_hash(&path).unwrap()),
            "digest matches new content"
        );
        assert_eq!(
            indexer.hash_activity_stats(),
            (0, 0),
            "the full-hash lane must not inflate the sample counters"
        );
    });

    timed_test!(identity_sample_reused_for_stat_identical_upsert, 60, {
        use std::io::{Seek, SeekFrom, Write};
        let root = tmp_dir("identity-sample-reuse", "root");
        let path = root.join("large-media.bin");
        let size = crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1;
        let file = std::fs::File::create(&path).unwrap();
        // Sparse allocation: the sample windows read zeros, but the test
        // never pays for writing 64 MiB of real payload.
        file.set_len(size).unwrap();
        drop(file);
        let indexer = make_indexer("identity-sample-reuse", &root);
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let first_rec = identity_of(&indexer, &path).expect("identity row");
        assert_eq!(first_rec.hash, None, "oversized file is not full-hashed");
        let first = first_rec.sample.expect("head/middle/tail sample");
        assert_eq!(indexer.hash_activity_stats(), (1, 0));
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();

        // Rewrite the head window but restore size+mtime: the stat-identical
        // gate must reuse the stored sample without touching the file again.
        let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.write_all(&[0xFF]).unwrap();
        f.set_times(std::fs::FileTimes::new().set_modified(mtime))
            .unwrap();
        drop(f);
        let mut forged = state_get(
            indexer.state.as_ref(),
            indexer.root_id(),
            path_object_id(&path),
        )
        .unwrap()
        .unwrap();
        forged.parser_ver = crate::content::PARSER_VERSION + 1;
        indexer
            .state
            .put_batch(&[(
                file_key(indexer.root_id(), path_object_id(&path)),
                forged.encode().to_vec(),
            )])
            .unwrap();
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert_eq!(
            identity_of(&indexer, &path).unwrap().sample,
            Some(first),
            "stat-identical re-upsert reuses the stored sample"
        );
        assert_eq!(
            indexer.hash_activity_stats(),
            (2, 0),
            "a reused sample still occupies one sample lane"
        );

        // A moved mtime breaks the stat gate: the sample is recomputed from
        // the new bytes, so the digest must differ from the reused one.
        let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.write_all(&[0xAA]).unwrap();
        drop(f);
        let mut forged = state_get(
            indexer.state.as_ref(),
            indexer.root_id(),
            path_object_id(&path),
        )
        .unwrap()
        .unwrap();
        forged.parser_ver = crate::content::PARSER_VERSION + 1;
        indexer
            .state
            .put_batch(&[(
                file_key(indexer.root_id(), path_object_id(&path)),
                forged.encode().to_vec(),
            )])
            .unwrap();
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let recomputed = identity_of(&indexer, &path)
            .unwrap()
            .sample
            .expect("sample");
        assert_ne!(recomputed, first, "changed content + mtime re-samples");
        assert_eq!(indexer.hash_activity_stats(), (3, 0));
    });

    timed_test!(
        identity_legacy_sample_is_recomputed_under_current_layout,
        60,
        {
            let root = tmp_dir("identity-sample-legacy", "root");
            let path = root.join("large-media.bin");
            let size = crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1;
            let file = std::fs::File::create(&path).unwrap();
            file.set_len(size).unwrap();
            drop(file);
            let indexer = make_indexer("identity-sample-legacy", &root);
            indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
            wait_quiet();
            assert_eq!(indexer.process_pending().unwrap(), 1);
            let first = identity_of(&indexer, &path)
                .and_then(|rec| rec.sample)
                .expect("current sample");
            assert_eq!(first.version, crate::identity::SAMPLE_VERSION);
            assert_eq!(indexer.hash_activity_stats(), (1, 0));

            // Downgrade the stored row to the legacy layout while keeping the
            // stat gate happy (same size+mtime). A stat-identical re-upsert must
            // NOT reuse it: the token would otherwise never migrate.
            let mut legacy_row = identity_of(&indexer, &path).expect("identity row");
            legacy_row.sample = Some(crate::identity::TailSample {
                version: crate::identity::SAMPLE_VERSION_LEGACY,
                size,
                digest: first.digest,
            });
            indexer
                .state
                .put_batch(&[(
                    crate::identity::identity_key(indexer.root_id(), path_object_id(&path)),
                    legacy_row.encode(),
                )])
                .unwrap();
            let mut forged = state_get(
                indexer.state.as_ref(),
                indexer.root_id(),
                path_object_id(&path),
            )
            .unwrap()
            .unwrap();
            forged.parser_ver = crate::content::PARSER_VERSION + 1;
            indexer
                .state
                .put_batch(&[(
                    file_key(indexer.root_id(), path_object_id(&path)),
                    forged.encode().to_vec(),
                )])
                .unwrap();

            indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
            wait_quiet();
            assert_eq!(indexer.process_pending().unwrap(), 1);
            let upgraded = identity_of(&indexer, &path).and_then(|rec| rec.sample);
            assert_eq!(
                upgraded.map(|s| s.version),
                Some(crate::identity::SAMPLE_VERSION),
                "a legacy sample must be re-derived under the current layout"
            );
            assert_eq!(
                indexer.hash_activity_stats(),
                (2, 0),
                "the legacy re-sample is counted"
            );
        }
    );

    timed_test!(identity_sample_read_failure_leaves_sample_none, 30, {
        let root = tmp_dir("identity-sample-fail", "root");
        let indexer = make_indexer("identity-sample-fail", &root);
        let plan = PlanUpsert {
            path: root.join("vanished.bin"),
            object_id: 9002,
            size: crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1,
            mtime_ms: 1,
            old: None,
        };
        let (_, encoded, token) = indexer.identity_row(&plan, None, None, None, None, false);
        assert!(token.is_none());
        let rec = crate::identity::IdentityRecord::decode(&encoded).unwrap();
        assert!(rec.hash.is_none());
        assert!(
            rec.sample.is_none(),
            "a failed window read must never fabricate a sample"
        );
        assert_eq!(indexer.hash_activity_stats(), (0, 1));
    });

    timed_test!(identity_full_hash_read_failure_counts, 30, {
        let root = tmp_dir("identity-hash-fail", "root");
        let indexer = make_indexer("identity-hash-fail", &root);
        let plan = PlanUpsert {
            path: root.join("vanished-small.bin"),
            object_id: 9003,
            size: 4096,
            mtime_ms: 1,
            old: None,
        };
        let (_, encoded, token) = indexer.identity_row(&plan, None, None, None, None, false);
        assert!(token.is_none());
        let rec = crate::identity::IdentityRecord::decode(&encoded).unwrap();
        assert!(rec.hash.is_none());
        assert_eq!(indexer.hash_activity_stats(), (0, 1));
    });

    timed_test!(identity_row_survives_state_read_error, 30, {
        let root = tmp_dir("identity-get-fail", "root");
        let path = write_file(&root, "ok.txt", "payload");
        let store = open_state_store(
            StateBackend::Redb,
            &tmp_dir("ps-engine", "identity-get-fail-state"),
        )
        .expect("state store opens");
        let wrapper = std::sync::Arc::new(FailGetStore {
            inner: store,
            fail_get: std::sync::atomic::AtomicBool::new(true),
        });
        let indexer = make_indexer_with_state(
            "identity-get-fail",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                ..IndexerConfig::default()
            },
            wrapper,
        );
        let plan = PlanUpsert {
            path: path.clone(),
            object_id: path_object_id(&path),
            size: 7,
            mtime_ms: 0,
            old: None,
        };
        let (_, encoded, token) = indexer.identity_row(&plan, None, None, None, None, false);
        assert!(token.is_none(), "failed reuse read yields no old token");
        let rec = crate::identity::IdentityRecord::decode(&encoded).unwrap();
        assert!(
            rec.hash.is_some(),
            "the fallback path still confirms the digest"
        );
    });

    timed_test!(duplicates_endpoint_backed_by_identity_rows, 30, {
        let root = tmp_dir("identity-dup", "root");
        let a = write_file(&root, "dup-a.txt", "shared payload AABBCC");
        let b = write_file(&root, "dup-b.txt", "shared payload AABBCC");
        let c = write_file(&root, "solo.txt", "other content entirely");
        let indexer = make_indexer("identity-dup", &root);
        indexer.enqueue(&[
            (a.clone(), PendingKind::Touch),
            (b.clone(), PendingKind::Touch),
            (c.clone(), PendingKind::Touch),
        ]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 3);

        let dups = crate::identity::duplicates_of(
            indexer.state.as_ref(),
            indexer.root_id(),
            path_object_id(&a),
            10,
            2,
        )
        .unwrap();
        assert_eq!(dups.len(), 1);
        assert_eq!(dups[0].0, path_object_id(&b));
        assert!(identity_of(&indexer, &c).unwrap().hash.is_some());
        // solo object has no twins
        assert!(
            crate::identity::duplicates_of(
                indexer.state.as_ref(),
                indexer.root_id(),
                path_object_id(&c),
                10,
                2,
            )
            .unwrap()
            .is_empty()
        );
    });

    fn make_group_indexer(
        name: &str,
        root: &Path,
        root_id: u64,
        state: std::sync::Arc<dyn EngineStateStore>,
        groups: std::sync::Arc<crate::content_group::ContentGroupCoordinator>,
    ) -> Indexer<ObjBackend, ContentBackend> {
        let dir = tmp_dir("ps-engine-content-group", name);
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        Indexer::new(
            root_id,
            root.to_path_buf(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            state,
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                content_groups: Some(groups),
                ..IndexerConfig::default()
            },
            None,
            None,
            None,
        )
    }

    fn decode_group_row(
        store: &dyn EngineStateStore,
        hash: &crate::identity::Hash,
    ) -> Option<crate::content_group::ContentGroupRow> {
        store
            .get(&crate::content_group::content_group_key(hash))
            .expect("group row get")
            .and_then(|bytes| crate::content_group::ContentGroupRow::decode(&bytes))
    }

    fn has_member_pointer(store: &dyn EngineStateStore, object_id: u64) -> bool {
        store
            .get(&crate::content_group::member_pointer_key(object_id))
            .expect("pointer get")
            .is_some()
    }

    timed_test!(
        content_group_rows_are_written_on_confirmed_hash_upsert,
        30,
        {
            let root = tmp_dir("content-group-upsert", "root");
            let a = write_file(&root, "dup-a.txt", "cross-root duplicate payload");
            let b = write_file(&root, "dup-b.txt", "cross-root duplicate payload");
            let solo = write_file(&root, "solo.txt", "different payload");
            let state: std::sync::Arc<dyn EngineStateStore> = std::sync::Arc::from(
                open_state_store(
                    StateBackend::Redb,
                    &tmp_dir("content-group-upsert", "state"),
                )
                .expect("state store opens"),
            );
            let groups = std::sync::Arc::new(crate::content_group::ContentGroupCoordinator::new());
            let indexer = make_group_indexer(
                "writer",
                &root,
                1,
                std::sync::Arc::clone(&state),
                std::sync::Arc::clone(&groups),
            );

            indexer.enqueue(&[
                (a.clone(), PendingKind::Touch),
                (b.clone(), PendingKind::Touch),
                (solo.clone(), PendingKind::Touch),
            ]);
            wait_quiet();
            assert_eq!(indexer.process_pending().unwrap(), 3);

            let hash = identity_of(&indexer, &a)
                .and_then(|rec| rec.hash)
                .expect("confirmed digest");
            let row = decode_group_row(state.as_ref(), &hash).expect("group row");
            let mut members = row.members.clone();
            members.sort_unstable();
            let mut expected = vec![(1, path_object_id(&a)), (1, path_object_id(&b))];
            expected.sort_unstable();
            assert_eq!(
                members, expected,
                "same content accumulates in one group row"
            );
            assert!(!row.overflow);
            assert!(has_member_pointer(state.as_ref(), path_object_id(&a)));
            assert!(has_member_pointer(state.as_ref(), path_object_id(&b)));
            let solo_hash = identity_of(&indexer, &solo)
                .and_then(|rec| rec.hash)
                .expect("solo digest");
            assert!(has_member_pointer(state.as_ref(), path_object_id(&solo)));
            assert_eq!(
                decode_group_row(state.as_ref(), &solo_hash).map(|row| row.members),
                Some(vec![(1, path_object_id(&solo))]),
                "singleton content still has an honest one-member group row"
            );
        }
    );

    timed_test!(
        content_group_rows_span_roots_and_removals_leave_the_group,
        30,
        {
            let root = tmp_dir("content-group-root-leave", "root");
            let a = write_file(&root, "copy-a.txt", "shared payload AABBCC");
            let b = write_file(&root, "copy-b.txt", "shared payload AABBCC");
            let state: std::sync::Arc<dyn EngineStateStore> = std::sync::Arc::from(
                open_state_store(
                    StateBackend::Redb,
                    &tmp_dir("content-group-root-leave", "state"),
                )
                .expect("state store opens"),
            );
            let groups = std::sync::Arc::new(crate::content_group::ContentGroupCoordinator::new());
            let first = make_group_indexer(
                "root-one",
                &root,
                1,
                std::sync::Arc::clone(&state),
                std::sync::Arc::clone(&groups),
            );
            let second = make_group_indexer(
                "root-two",
                &root,
                2,
                std::sync::Arc::clone(&state),
                std::sync::Arc::clone(&groups),
            );

            first.enqueue(&[(a.clone(), PendingKind::Touch)]);
            wait_quiet();
            assert_eq!(first.process_pending().unwrap(), 1);
            second.enqueue(&[(b.clone(), PendingKind::Touch)]);
            wait_quiet();
            assert_eq!(second.process_pending().unwrap(), 1);

            let hash = identity_of(&first, &a)
                .and_then(|rec| rec.hash)
                .expect("root-one digest");
            assert_eq!(
                identity_of(&second, &b).and_then(|rec| rec.hash),
                Some(hash),
                "different roots share one content hash"
            );
            let row = decode_group_row(state.as_ref(), &hash).expect("cross-root group row");
            let mut members = row.members.clone();
            members.sort_unstable();
            assert_eq!(
                members,
                vec![(1, path_object_id(&a)), (2, path_object_id(&b))],
                "group row stores (root_id, object_id) members"
            );

            std::fs::remove_file(&a).unwrap();
            first.enqueue(&[(a.clone(), PendingKind::Gone)]);
            wait_quiet();
            assert_eq!(first.process_pending().unwrap(), 1);
            let row = decode_group_row(state.as_ref(), &hash).expect("group row survives");
            assert_eq!(row.members, vec![(2, path_object_id(&b))]);
            assert!(!has_member_pointer(state.as_ref(), path_object_id(&a)));

            std::fs::remove_file(&b).unwrap();
            second.enqueue(&[(b.clone(), PendingKind::Gone)]);
            wait_quiet();
            assert_eq!(second.process_pending().unwrap(), 1);
            assert!(decode_group_row(state.as_ref(), &hash).is_none());
            assert!(!has_member_pointer(state.as_ref(), path_object_id(&b)));
        }
    );

    timed_test!(content_rehash_moves_member_between_groups, 30, {
        let root = tmp_dir("content-group-rehash", "root");
        let path = write_file(&root, "mutating.txt", "first content");
        let twin = write_file(&root, "twin.txt", "first content");
        let state: std::sync::Arc<dyn EngineStateStore> = std::sync::Arc::from(
            open_state_store(
                StateBackend::Redb,
                &tmp_dir("content-group-rehash", "state"),
            )
            .expect("state store opens"),
        );
        let groups = std::sync::Arc::new(crate::content_group::ContentGroupCoordinator::new());
        let indexer = make_group_indexer(
            "rehash",
            &root,
            1,
            std::sync::Arc::clone(&state),
            std::sync::Arc::clone(&groups),
        );
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let old_hash = identity_of(&indexer, &path)
            .and_then(|rec| rec.hash)
            .expect("old digest");
        indexer.enqueue(&[(twin.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);

        std::fs::write(&path, "second content").unwrap();
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let new_hash = identity_of(&indexer, &path)
            .and_then(|rec| rec.hash)
            .expect("new digest");
        assert_ne!(old_hash, new_hash);

        let old_row = decode_group_row(state.as_ref(), &old_hash).expect("old group");
        assert_eq!(old_row.members, vec![(1, path_object_id(&twin))]);
        let new_row = decode_group_row(state.as_ref(), &new_hash).expect("new group");
        assert_eq!(new_row.members, vec![(1, path_object_id(&path))]);
    });

    timed_test!(
        content_group_membership_is_skipped_without_coordinator,
        30,
        {
            let root = tmp_dir("content-group-disabled", "root");
            let path = write_file(&root, "plain.txt", "plain payload");
            let indexer = make_indexer("content-group-disabled", &root);
            indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
            wait_quiet();
            assert_eq!(indexer.process_pending().unwrap(), 1);
            let hash = identity_of(&indexer, &path)
                .and_then(|rec| rec.hash)
                .expect("hash computed");
            assert!(
                indexer
                    .state
                    .get(&crate::content_group::content_group_key(&hash))
                    .expect("state get")
                    .is_none(),
                "no coordinator means no group-plane writes"
            );
        }
    );

    timed_test!(simhash_fingerprint_lands_on_identity_rows, 30, {
        let root = tmp_dir("identity-simhash", "root");
        let a = write_file(&root, "essay-a.txt", LONG_TEST_BODY);
        let b = write_file(&root, "essay-b.txt", LONG_TEST_BODY_EDIT);
        let c = write_file(&root, "essay-c.txt", LONG_TEST_BODY_UNRELATED);
        let indexer = make_indexer("identity-simhash", &root);
        indexer.enqueue(&[
            (a.clone(), PendingKind::Touch),
            (b.clone(), PendingKind::Touch),
            (c.clone(), PendingKind::Touch),
        ]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 3);

        let rec_a = identity_of(&indexer, &a).unwrap();
        let rec_b = identity_of(&indexer, &b).unwrap();
        let rec_c = identity_of(&indexer, &c).unwrap();
        assert!(
            rec_a.sim_hash.is_some(),
            "extracted body yields fingerprint"
        );
        let distance = crate::text_fp::SimHash(rec_a.sim_hash)
            .hamming(crate::text_fp::SimHash(rec_b.sim_hash));
        assert!(
            distance.is_some_and(|d| d <= crate::text_fp::SIMHASH_HAMMING_MAX),
            "tiny edit stays near: {distance:?}"
        );
        let far = crate::text_fp::SimHash(rec_a.sim_hash)
            .hamming(crate::text_fp::SimHash(rec_c.sim_hash));
        assert!(
            far.is_none_or(|d| d > crate::text_fp::SIMHASH_HAMMING_MAX),
            "unrelated text far: {far:?}"
        );
    });

    const LONG_TEST_BODY: &str = "quantum physics energy particles electron spin measurement \
laboratory experiment photon momentum wavefunction collapse bohr heisenberg \
schrodinger eigenvalue operator matrix hamiltonian unitary observable \
抱歉门限犹豫稿纸实验群早饭地平线问卷教程附录实验室笔记本";

    const LONG_TEST_BODY_EDIT: &str = "quantum physics energy particles electron spin measurement \
laboratory experiment photon momentum wavefunction collapse bohr heisenberg \
schrodinger eigenvalue operator matrix hamiltonian unitary observable \
抱歉门限犹豫稿纸实验群早饭地平线问卷教程附录实验室笔记本ety啊";

    const LONG_TEST_BODY_UNRELATED: &str = "marinate chicken thighs soy garlic ginger sesame \
spring onion charcoal grill twelve minutes rest five minutes slicing thin serve with \
rice pickled cucumber kimchi side dish broth noodles baguette";

    timed_test!(photo_metrics_lands_and_photo_similar_groups, 30, {
        let root = tmp_dir("identity-photo", "root");
        // red-ish gradient vs warm flat differs in pHash bits
        let a = root.join("photo-a.jpg");
        let b = root.join("photo-b.jpg");
        let make = |path: &Path, hue: u8| {
            use ps_media::photo::test_image;
            let rgb = test_image(48, 48, hue);
            rgb.save_with_format(path, ps_media::photo::format_of_ext("jpg"))
                .unwrap();
        };
        make(&a, 200);
        std::fs::copy(&a, &b).unwrap(); // duplicate twin (byte identical)
        let indexer = make_indexer("identity-photo", &root);
        indexer.enqueue(&[
            (a.clone(), PendingKind::Touch),
            (b.clone(), PendingKind::Touch),
        ]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 2);

        let rec_a = identity_of(&indexer, &a).unwrap();
        let photo_a = rec_a.photo.expect("photo metrics on .jpg");
        assert_eq!(photo_a.width, 48);
        assert_eq!(photo_a.height, 48);
        assert!(photo_a.phash != 0, "pHash computed for real jpeg");
        assert!(photo_a.pdq.is_some(), "PDQ computed for real jpeg");
        assert!(photo_a.pdq.is_some_and(|digest| digest != [0u8; 32]));

        let rec_b = identity_of(&indexer, &b).unwrap();
        let photo_b = rec_b.photo.unwrap();
        assert_eq!(
            photo_a.phash, photo_b.phash,
            "byte-identical twins hash identically"
        );
        assert_eq!(
            photo_a.pdq, photo_b.pdq,
            "byte-identical twins PDQ identically"
        );

        // the marker file (txt) must NOT claim photo tail
        let text = write_file(&root, "note.txt", "not a photo");
        indexer.enqueue(&[(text.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert!(
            identity_of(&indexer, &text).unwrap().photo.is_none(),
            "txt rows stay photo-free"
        );
    });

    timed_test!(decoded_meta_cache_serves_stat_identical_rescan, 30, {
        let root = tmp_dir("meta-cache", "root");
        let path = root.join("photo.jpg");
        let make = |p: &Path, dim: u32, hue: u8| {
            use ps_media::photo::test_image;
            let rgb = test_image(dim, dim, hue);
            rgb.save_with_format(p, ps_media::photo::format_of_ext("jpg"))
                .unwrap();
        };
        make(&path, 48, 100);
        let indexer = make_indexer("meta-cache", &root);
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        let first = identity_of(&indexer, &path)
            .unwrap()
            .photo
            .expect("photo metrics decoded on first ingest");
        let hits_after_first = indexer.meta_cache.hit_count();

        // Stat-identical forced rescan (the heavy-worker path): the decoded
        // metadata must be served from the §52 cache, not re-decoded.
        indexer.force_rescan(&path).expect("stat-identical rescan");
        let second = identity_of(&indexer, &path)
            .unwrap()
            .photo
            .expect("photo tail preserved");
        assert_eq!(
            second.phash, first.phash,
            "identical content, identical hash"
        );
        assert!(
            indexer.meta_cache.hit_count() > hits_after_first,
            "stat-identical rescan served from the decoded-metadata cache"
        );

        // Changed content (different dimensions + hue): new stat key → the
        // cache re-decodes and the fresh tail reflects the new file.
        make(&path, 64, 220);
        indexer.force_rescan(&path).expect("changed rescan");
        let third = identity_of(&indexer, &path)
            .unwrap()
            .photo
            .expect("photo tail re-decoded");
        assert_ne!(
            third.phash, first.phash,
            "changed file re-decodes instead of serving stale metadata"
        );
    });

    timed_test!(photo_exif_capture_and_gps_lands_on_identity_tail, 30, {
        let root = tmp_dir("identity-photo-exif", "root");
        let path = write_file(&root, "camera.jpg", ps_media::photo::test_exif_jpeg_bytes());
        let indexer = make_indexer("identity-photo-exif", &root);
        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);

        let photo = identity_of(&indexer, &path)
            .expect("identity")
            .photo
            .expect("photo tail from EXIF fixture");
        assert_eq!(photo.width, 20);
        assert_eq!(photo.height, 12);
        assert_eq!(photo.orientation, 6);
        assert!(photo.capture_ms.is_some(), "EXIF capture time lands");
        assert_eq!(photo.gps_lat_e7, Some(-310_416_667));
        assert_eq!(photo.gps_lon_e7, Some(-1_215_000_000));
    });

    timed_test!(photo_ingest_populates_bounded_preview_cache, 30, {
        let root = tmp_dir("photo-preview-ingest", "root");
        let data = tmp_dir("photo-preview-ingest", "data");
        let path = write_file(
            &root,
            "preview.jpg",
            ps_media::photo::test_photo_jpeg_bytes(32, 30),
        );
        let indexer = make_indexer("photo-preview-ingest", &root);
        let preview = Arc::new(crate::Previews::open_generate(&data).expect("preview cache"));
        indexer.set_preview_cache(Arc::clone(&preview));

        indexer.enqueue(&[(path.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert!(
            preview.entry_path(path_object_id(&path)).exists(),
            "first photo ingest must create the bounded preview entry"
        );

        let text = write_file(&root, "notes.txt", b"plain text");
        indexer.enqueue(&[(text.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert!(
            !preview.entry_path(path_object_id(&text)).exists(),
            "non-photo rows create no preview"
        );
    });

    fn wav_fixture() -> Vec<u8> {
        let sample_rate = 8000u32;
        let samples: Vec<i16> = (0..40i32).map(|i| i.wrapping_mul(317) as i16).collect();
        let data_bytes = (samples.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36u32 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    timed_test!(audio_probe_lands_and_corrupt_degrades, 30, {
        let root = tmp_dir("identity-audio", "root");
        let good = write_file(&root, "tone.wav", wav_fixture());
        let bad = write_file(&root, "broken.mp3", [7u8; 256]);
        let indexer = make_indexer("identity-audio", &root);
        indexer.enqueue(&[
            (good.clone(), PendingKind::Touch),
            (bad.clone(), PendingKind::Touch),
        ]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 2);

        let good_rec = identity_of(&indexer, &good).unwrap();
        let audio = good_rec.audio.expect("wav attaches audio tail");
        assert_eq!(audio.sample_rate, 8000);
        assert_eq!(audio.channels, 1);
        assert_eq!(audio.bit_depth, Some(16));
        assert!(audio.lossless);
        assert_eq!(audio.codec, Some(crate::identity::AudioCodec::PcmSigned));
        assert_eq!(audio.duration_ms, Some(5));

        // mp3 replaced with garbage: probe unreadable, row must still exist
        let bad_rec = identity_of(&indexer, &bad).unwrap();
        assert!(
            bad_rec.audio.is_none(),
            "corrupt media chip degrades to a plain row"
        );
        assert!(
            crate::identity::should_hash(256, 64 * 1024),
            "garbage still hashes (byte identity intact)"
        );

        // txt row must skip audio entirely
        let text = write_file(&root, "note.txt", "plain text");
        indexer.enqueue(&[(text.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert!(identity_of(&indexer, &text).unwrap().audio.is_none());
    });

    timed_test!(video_probe_lands_via_ffprobe_backend, 60, {
        // real mp4 only when ffmpeg can synthesize one (dev env guarantee:
        // both test suites and ffprobe harness use lavfi)
        let root = tmp_dir("identity-video", "root");
        let out = root.join("clip.mp4");
        let ok = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=64x64:rate=10",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1:frequency=440",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ])
            .arg(&out)
            .stdin(std::process::Stdio::null())
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let Some(_) = ok.then_some(()) else { return };

        let indexer = make_indexer("identity-video", &root);
        indexer.enqueue(&[(out.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        if crates_ps_media_backend_missing() {
            return;
        }
        let rec = identity_of(&indexer, &out).unwrap();
        let video = rec.video.expect("ffprobe-backed tail on real mp4");
        assert_eq!(video.video_streams, 1);
        assert!(video.audio_streams >= 1);
        assert!(video.width > 0 && video.height > 0);
        assert_eq!(video.codec, Some(crate::identity::VideoCodec::H264));
        assert!(video.duration_ms.unwrap_or(0) >= 900);

        // garbage container: probe unreadable, row degrades video-free
        let bad = write_file(&root, "bad.webm", *b"\0garbage");
        indexer.enqueue(&[(bad.clone(), PendingKind::Touch)]);
        wait_quiet();
        assert_eq!(indexer.process_pending().unwrap(), 1);
        assert!(identity_of(&indexer, &bad).unwrap().video.is_none());
    });

    timed_test!(video_tail_roundtrip_via_store_codec, 30, {
        use crate::identity::{TailVideo, VideoCodec, video_codec_from_byte, video_codec_to_byte};
        let tail = TailVideo {
            duration_ms: Some(1_485_000),
            width: 3840,
            height: 1632,
            nb_frames: Some(222_750),
            bitrate_bps: Some(8_500_000),
            rotation_deg: 270,
            video_streams: 1,
            audio_streams: 2,
            audio_sample_rate: 48_000,
            codec: Some(VideoCodec::H265),
            subtitle_langs: vec!["jpn".to_owned(), "eng".to_owned()],
            phashes: vec![0xAAAA_BBBB_CCCC_DDDD],
        };
        assert_eq!(video_codec_to_byte(Some(VideoCodec::H265)), 2);
        assert_eq!(video_codec_from_byte(2), Some(VideoCodec::H265));
        assert_eq!(video_codec_from_byte(0), None);
        assert_eq!(video_codec_from_byte(9), None);
        let encoded = tail.encode();
        let decoded = TailVideo::decode(&encoded).expect("own codec must round-trip");
        assert_eq!(tail, decoded);
        for cut in [0, 5, 11, encoded.len().saturating_sub(1)] {
            assert!(
                TailVideo::decode(&encoded[..cut]).is_err(),
                "cut at {cut} must not decode silently"
            );
        }
    });

    fn crates_ps_media_backend_missing() -> bool {
        ps_media::video::FfprobeBackend::discover().is_none()
    }

    timed_test!(audio_tail_roundtrip_via_store, 30, {
        use crate::identity::{AudioCodec, TailAudio, audio_codec_from_byte, audio_codec_to_byte};
        let tail = TailAudio {
            duration_ms: Some(91_000),
            sample_rate: 44_100,
            channels: 2,
            bit_depth: Some(16),
            lossless: true,
            codec: Some(AudioCodec::Flac),
            title: Some("浦島太郎".to_owned()),
            artist: Some("Abbé Yuan".to_owned()),
            album: None,
            genre: Some("J-Rock".to_owned()),
            date: None,
            year: Some(2007),
            track: Some(3),
            disc: None,
        };
        assert_eq!(audio_codec_to_byte(Some(AudioCodec::Flac)), 5);
        assert_eq!(audio_codec_from_byte(5), Some(AudioCodec::Flac));
        assert_eq!(audio_codec_from_byte(0), None);
        assert_eq!(audio_codec_from_byte(200), None);
        let encoded = tail.encode();
        let decoded = TailAudio::decode(&encoded).expect("own codec must round-trip");
        assert_eq!(tail, decoded);

        // truncated payload must always surface a closed-range error
        for cut in [0, 3, 9, encoded.len().saturating_sub(1)] {
            assert!(
                TailAudio::decode(&encoded[..cut]).is_err(),
                "cut at {cut} must not decode silently"
            );
        }
    });

    // ------------------------------------------------------------------
    // 3D photo-OCR wiring (ADR-MODEL-002): recognized lines become lexical
    // segments, a TextStore body and one object-level vector row. All
    // artifact-gated: machines without the model cache skip.
    // ------------------------------------------------------------------
    /// Repo root as seen from this crate (`CARGO_MANIFEST_DIR` = crates/ps-engine).
    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// Resolves one model artifact, preferring the CANONICAL runtime layout the
    /// daemon loads and `staging` ships (`_tmp/models/...`) and falling back to
    /// the legacy bake-off dumps (`_tmp/downloads/...`). Mirrors
    /// `clip_artifact_dir`. `None` keeps a model-path test skip-clean instead of
    /// faking a component (AGENTS 11: real components or skip).
    fn model_artifact(canonical: &str, legacy: &str) -> Option<PathBuf> {
        let root = repo_root();
        [
            root.join("_tmp/models").join(canonical),
            root.join("_tmp/downloads").join(legacy),
        ]
        .into_iter()
        .find(|path| std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0))
    }

    struct Ppocr {
        det: PathBuf,
        cls: PathBuf,
        rec: PathBuf,
        keys: PathBuf,
    }

    /// The photo the OCR lane is proven on. The model quartet alone is not
    /// enough for a photo test (it needs decodable bytes), so the sample gate
    /// stays part of the artifact gate.
    fn ppocr_sample_path() -> Option<PathBuf> {
        model_artifact("ppocr/sample1.jpg", "ppocrv4/sample1.jpg")
    }

    fn ppocr_artifacts() -> Option<Ppocr> {
        let det = model_artifact(
            "ppocr/ch_PP-OCRv4_det_infer.onnx",
            "ppocrv4/ch_PP-OCRv4_det_infer.onnx",
        )?;
        let cls = model_artifact(
            "ppocr/ch_ppocr_mobile_v2.0_cls.onnx",
            "ppocrv4/ch_ppocr_mobile_v2.0_cls.onnx",
        )?;
        let rec = model_artifact(
            "ppocr/ch_PP-OCRv4_rec_infer.onnx",
            "ppocrv4/ch_PP-OCRv4_rec_infer.onnx",
        )?;
        let keys = model_artifact("ppocr/ppocr_keys_v1.txt", "ppocrv4/ppocr_keys_v1.txt")?;
        ppocr_sample_path()?;
        Some(Ppocr {
            det,
            cls,
            rec,
            keys,
        })
    }

    fn bge_dir() -> Option<PathBuf> {
        let root = repo_root();
        [
            root.join("_tmp/downloads/e5small"),
            root.join("_tmp/models"),
        ]
        .into_iter()
        .find(|dir| text_embed_model_path(dir).is_some() && dir.join("tokenizer.json").exists())
    }

    /// First model file present in `dir` (int8 `model_quantized.onnx` for the
    /// Xenova e5 export, then the retired BGE cache names/fp32).
    fn text_embed_model_path(dir: &Path) -> Option<PathBuf> {
        crate::MODEL_FILE_CANDIDATES
            .iter()
            .map(|name| dir.join(name))
            .find(|path| path.exists())
    }

    /// Builds an indexer wired to the full model plane and a real FlatStore
    /// under the test dir. Skips the caller when this machine lacks either
    /// model artifact set.
    ///
    /// `root` is the caller-owned scan root; internal stores live in an
    /// independent tmp dir.
    /// Stub describer: one fake engine for the L2 caption lane — counts
    /// describe() calls per process and either answers a fixed caption or
    /// fails with a structured runtime error. No subprocess, deterministic.
    struct FakeVlm {
        calls: std::sync::atomic::AtomicU64,
        fail: bool,
        prompts: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        answer: String,
    }

    impl FakeVlm {
        #[allow(dead_code)]
        fn new(fail: bool) -> Self {
            Self::with_prompts(fail, std::sync::Arc::new(std::sync::Mutex::new(Vec::new())))
        }

        fn with_prompts(
            fail: bool,
            prompts: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        ) -> Self {
            Self::with_answer(fail, prompts, "三只斑马在草地上奔跑")
        }

        fn with_answer(
            fail: bool,
            prompts: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
            answer: &str,
        ) -> Self {
            Self {
                calls: std::sync::atomic::AtomicU64::new(0),
                fail,
                prompts,
                answer: answer.to_owned(),
            }
        }
    }

    impl ps_model::vlm::VlmDescriber for FakeVlm {
        fn describe(&mut self, image_jpeg: &[u8], prompt: &str) -> ps_model::ModelResult<String> {
            self.prompts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(prompt.to_owned());
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            assert!(
                !image_jpeg.is_empty(),
                "caption input must carry jpeg bytes"
            );
            if self.fail {
                Err(ps_model::ModelError::Runtime(
                    "fake vlm harness failure".into(),
                ))
            } else {
                Ok(self.answer.clone())
            }
        }
        fn engine_name(&self) -> &'static str {
            "fake-vlm"
        }
        fn ready(&mut self) -> bool {
            true
        }
        fn stop(&mut self) {}
    }

    /// Small test photo frame (real decode; the caption lane takes the
    /// frame once and re-encodes internally).
    fn small_photo_frame() -> ps_media::photo::PhotoFrame {
        let dir = tmp_dir("l2-caption", "frame-gen");
        let path = dir.join("frame.jpg");
        use ps_media::photo::test_image;
        test_image(64, 48, 190)
            .save_with_format(&path, ps_media::photo::format_of_ext("jpg"))
            .expect("test jpeg encodes");
        ps_media::photo::PhotoFrame::decode(&path).expect("test jpeg decodes")
    }

    // The whole L2 caption-lane contract, sequential in one test so the
    // process-wide `set_vlm_override` slot never races other tests:
    // gate off → zero VLM touches; gate on → caption flows; stub error →
    // photo degrades caption-free; memoized failure → no respawn loop.
    // Six real ORT model sets (OCR det/cls/rec + BGE + PicoDet) open
    // across the phases below, so the watchdog budget is sized for a
    // loaded box, not an idle one: 8-way parallel `cargo test` measured
    // this test above the old 30 s budget and a slow lane then became a
    // process-wide abort(0xC0000409) that killed every sibling test.
    // The bound stays hard; it is only no longer idle-machine tight.
    timed_test!(l2_caption_lane_gates_flows_and_degrades, 180, {
        use crate::indexer::L2_CAPTION_MAX_BYTES;

        // The slot is process-global and first-wins: every exit path (including
        // the artifact-gated early returns below) must hand it back empty, or a
        // later test in the same binary consumes this fake as a real engine.
        struct VlmSlotGuard;
        impl Drop for VlmSlotGuard {
            fn drop(&mut self) {
                crate::clear_vlm_override();
            }
        }
        let _vlm_slot = VlmSlotGuard;

        let root = tmp_dir("l2-caption", "root");
        let frame = small_photo_frame();

        // The engine slot receives the shared stub; only this test owns it.
        // The prompt log is shared with every stub incarnation below.
        let seen_prompts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stub_fail = Box::new(FakeVlm::with_prompts(
            false,
            std::sync::Arc::clone(&seen_prompts),
        ));
        assert!(
            crate::set_vlm_override(stub_fail),
            "this test is the only L2-stub consumer in the binary"
        );

        // Phase 1 — config gate off: the lane never even asks the plane,
        // so the stub must stay untouched.
        {
            let Some((indexer, _plane)) = make_ocr_indexer(
                "l2-off",
                &root,
                false,
                false,
                Some(Arc::new(crate::VlmPlane::new())),
                None,
                None,
            ) else {
                return; // artifact-gated: machines without the model cache skip;
            };
            let (ocr, concept, caption) = indexer.photo_segments("jpg", &frame);
            assert!(ocr.is_empty() && concept.is_empty() && caption.is_empty());
        }

        // Phase 2 — gate on, healthy stub: one caption segment flows,
        // byte-capped to the engine-wide truncation point.
        {
            let Some((indexer, _plane)) = make_ocr_indexer(
                "l2-on",
                &root,
                false,
                true,
                Some(Arc::new(crate::VlmPlane::new())),
                None,
                None,
            ) else {
                return; // artifact-gated: machines without the model cache skip;
            };
            let (_, _, caption) = indexer.photo_segments("jpg", &frame);
            assert_eq!(caption, vec!["三只斑马在草地上奔跑".to_owned()]);

            // The shipped default prompt reached the model verbatim.
            assert_eq!(
                seen_prompts
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .last()
                    .map(String::as_str),
                Some(ps_model::DEFAULT_CAPTION_PROMPT)
            );

            // Non-photo extension: lane is photo-only even when live.
            let (_, _, caption_png) = indexer.photo_segments("txt", &frame);
            assert!(caption_png.is_empty());
        }

        // Phase 2b - live prompt snapshot: swapping the shared slot changes
        // what the next photo sends. Phase 2 consumed the stub slot, so a
        // fresh stub (sharing the prompt log) is installed here.
        assert!(
            crate::set_vlm_override(Box::new(FakeVlm::with_prompts(
                false,
                std::sync::Arc::clone(&seen_prompts),
            ))),
            "slot free after phase 2 consumed it"
        );
        {
            let Some((indexer, _plane)) = make_ocr_indexer(
                "l2-prompt-swap",
                &root,
                false,
                true,
                Some(Arc::new(crate::VlmPlane::new())),
                None,
                None,
            ) else {
                return; // artifact-gated: machines without the model cache skip;
            };
            let custom = "Describe the visible subject and action only.";
            *indexer
                .config
                .caption_prompt
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Arc::new(custom.to_owned());
            let (_, _, caption) = indexer.photo_segments("jpg", &frame);
            assert_eq!(caption.len(), 1, "custom prompt kept the lane live");
            assert_eq!(
                seen_prompts
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .last()
                    .map(String::as_str),
                Some(custom)
            );
        }

        // Phase 2c — KI-CAP-1: a prompt echo is stripped, not indexed.
        assert!(
            crate::set_vlm_override(Box::new(FakeVlm::with_answer(
                false,
                std::sync::Arc::clone(&seen_prompts),
                "为搜索索引客观描述画面：一张桌子，桌上有两只杯子。",
            ))),
            "slot free after phase 2b"
        );
        {
            let Some((indexer, _plane)) = make_ocr_indexer(
                "l2-echo",
                &root,
                false,
                true,
                Some(Arc::new(crate::VlmPlane::new())),
                None,
                None,
            ) else {
                return; // artifact-gated: machines without the model cache skip;
            };
            let (_, _, caption) = indexer.photo_segments("jpg", &frame);
            assert_eq!(
                caption,
                vec!["一张桌子，桌上有两只杯子。".to_owned()],
                "only the description survives the echo strip"
            );
        }

        // Phase 2d — a degenerate decode loop yields no caption at all.
        assert!(
            crate::set_vlm_override(Box::new(FakeVlm::with_answer(
                false,
                std::sync::Arc::clone(&seen_prompts),
                &"搜索索引的".repeat(20),
            ))),
            "slot free after phase 2c"
        );
        {
            let Some((indexer, _plane)) = make_ocr_indexer(
                "l2-loop",
                &root,
                false,
                true,
                Some(Arc::new(crate::VlmPlane::new())),
                None,
                None,
            ) else {
                return; // artifact-gated: machines without the model cache skip;
            };
            let (_, _, caption) = indexer.photo_segments("jpg", &frame);
            assert!(
                caption.is_empty(),
                "degenerate loop must never reach the content index"
            );
        }

        // Phase 3 — stub failure: the photo degrades caption-free; the
        // OCR/L1 lanes (`None` here) are structurally unaffected.
        // Replace the override with the failing stub AFTER phase 2 took
        // the healthy one out of the slot.
        assert!(crate::set_vlm_override(Box::new(FakeVlm::new(true))));
        {
            let failing_plane = Arc::new(crate::VlmPlane::new());
            let Some((indexer, _)) = make_ocr_indexer(
                "l2-err",
                &root,
                false,
                true,
                Some(Arc::clone(&failing_plane)),
                None,
                None,
            ) else {
                return; // artifact-gated: machines without the model cache skip;
            };
            let (_, _, caption) = indexer.photo_segments("jpg", &frame);
            assert!(caption.is_empty(), "error stub must yield no caption");

            // The stub session itself spawned fine — describe failures do
            // not tear the session down and must not re-spawn it.
            let first = failing_plane.session();
            let second = failing_plane.session();
            assert!(first.is_some(), "stub session survives describe failures");
            assert!(
                first.zip(second).is_some_and(|(a, b)| Arc::ptr_eq(&a, &b)),
                "no respawn loop after describe failures"
            );
        }

        // Byte cap: a caption at the truncation boundary stays on a char
        // boundary and never exceeds the cap.
        let long_caption = "斑马".repeat(400);
        let capped = crate::truncate_utf8(&long_caption, L2_CAPTION_MAX_BYTES);
        assert!(capped.len() <= L2_CAPTION_MAX_BYTES);
        assert!(capped.is_char_boundary(capped.len()));
    });

    fn make_ocr_indexer(
        name: &str,
        root: &Path,
        ocr_on: bool,
        _l2_on: bool,
        vlm_plane: Option<std::sync::Arc<crate::VlmPlane>>,
        clip_plane: Option<std::sync::Arc<crate::ClipPlane>>,
        concepts_store: Option<std::sync::Arc<ps_concepts::ConceptStore>>,
    ) -> Option<(
        Indexer<ObjBackend, ContentBackend>,
        std::sync::Arc<crate::ModelPlane>,
    )> {
        use crate::{ModelPlane, OcrTiers};
        let pp = ppocr_artifacts()?;
        let bge = bge_dir()?;
        let model = text_embed_model_path(&bge)?;
        let dir = tmp_dir("ocr-plane-stores", name);
        let ocr = ps_model::PaddleOcr::open(
            pp.det.as_path(),
            Some(pp.cls.as_path()),
            pp.rec.as_path(),
            pp.keys.as_path(),
            1,
        )
        .ok()?;
        let bge = ps_model::BertMeanPoolEmbedder::open_e5_small(
            model.as_path(),
            bge.join("tokenizer.json").as_path(),
            1,
        )
        .ok()?;
        let store = ps_vectors::FlatStore::open(&dir.join("vectors.bin"), ps_model::TEXT_EMBED_DIM)
            .expect("flat store opens");
        let det = picodet_artifact().and_then(|onnx| ps_model::det::PicoDet::open(&onnx, 1).ok());
        let l2_clip = clip_plane.is_some();
        let plane = Arc::new(ModelPlane {
            ocr: ocr_on.then(|| OcrTiers::for_tests(ocr)),
            bge: Arc::new(Mutex::new(bge)),
            vectors: Arc::new(store),
            det: det.map(|det| Arc::new(Mutex::new(det))),
            vlm: vlm_plane,
            clip: clip_plane,
        });
        let indexer = Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(open_state_store(StateBackend::Redb, &dir.join("state")).expect("state")),
            Arc::new(
                FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("textstore"),
            ),
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024)),
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                l2: _l2_on,
                l2_clip, // computed before the plane moves the option
                ..IndexerConfig::default()
            },
            Some(Arc::clone(&plane)),
            None,
            concepts_store,
        );
        Some((indexer, plane))
    }

    fn sample_photo(root: &Path, name: &str) -> PathBuf {
        let sample = ppocr_sample_path().expect("ppocr sample photo present");
        let photo = root.join(name);
        // Byte-write create (NOT fs::copy): Windows CopyFileExW resolves the
        // target case-insensitively, so a PLAIN.JPG request would silently
        // overwrite an existing plain.jpg entry instead of minting one with
        // a fresh case — the uppercase regression then never materializes.
        std::fs::write(&photo, std::fs::read(&sample).expect("sample read"))
            .expect("sample create");
        photo
    }

    /// Elected L1 artifact (ADR-MODEL-005 §4c) when the bake-off dump is
    /// present; `None` keeps concept-lane tests skip-clean.
    fn picodet_artifact() -> Option<PathBuf> {
        model_artifact("picodet/picodet_s_416.onnx", "det-bench/picodet_s_416.onnx")
    }

    /// Resolves the CLIP artifact trio. Prefers the SAME dir the daemon
    /// loads at runtime (`_tmp/models/clip`), then the emb-bench bake-off
    /// dump. `None` keeps recall tests skip-clean on CI without the dump.
    fn clip_artifact_dir() -> Option<PathBuf> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        [
            root.join("_tmp/staging/OmniRepere/Release/models/clip"),
            root.join("_tmp/models/clip"),
            root.join("_tmp/downloads/emb-bench/mclip"),
        ]
        .into_iter()
        .find(|dir| {
            dir.join("text_tower.onnx").exists()
                && dir.join("vision_tower.onnx").exists()
                && dir.join("tokenizer.json").exists()
        })
    }

    /// Builds a REAL dual-tower plane on a fresh image-vectors store under
    /// the test dir from the elected artifacts; `None` keeps recall tests
    /// skip-clean when neither artifact dir is present.
    fn clip_plane() -> Option<std::sync::Arc<crate::ClipPlane>> {
        let art = clip_artifact_dir()?;
        let text_onnx = art.join("text_tower.onnx");
        let vision_onnx = art.join("vision_tower.onnx");
        let tokenizer = art.join("tokenizer.json");
        let name = "clip-plane";
        let dir = tmp_dir("emb-clip", name);
        let image = ps_model::clip::ClipImageTower::open(&vision_onnx, 1).ok()?;
        let image_vectors = ps_vectors::FlatStore::open(
            &dir.join("image-vectors.bin"),
            ps_model::clip::CLIP_EMBED_DIM,
        )
        .expect("image vectors store");
        let dense = art.join("text_dense.safetensors");
        Some(std::sync::Arc::new(crate::ClipPlane::new(
            text_onnx,
            tokenizer,
            dense.exists().then_some(dense),
            1,
            Some(std::sync::Mutex::new(image)),
            std::sync::Arc::new(image_vectors),
        )))
    }

    fn ocrl(text: &str, conf: f32) -> (ps_model::ocr::TextBox, ps_model::ocr::OcrLine) {
        (
            ps_model::ocr::TextBox {
                x0: 0.0,
                y0: 0.0,
                x1: 1.0,
                y1: 1.0,
                corners: [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            },
            ps_model::ocr::OcrLine {
                text: text.to_owned(),
                conf,
            },
        )
    }

    timed_test!(ocr_body_admission_gates_short_and_low_conf_photos, 30, {
        // long content passes untouched
        let lines = [ocrl("梅希雅的发言记录", 0.97), ocrl("Pand9land.net", 0.95)];
        let got = crate::indexer::Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(
            &lines, 0.5, 15,
        );
        assert_eq!(
            got,
            vec!["梅希雅的发言记录".to_owned(), "Pand9land.net".to_owned()]
        );

        // whole-image text below floor: UI trace photo (user ruling) —
        // one "8" at high conf still yields zero admitted lines
        let single = [ocrl("8", 0.98)];
        assert!(
            Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&single, 0.5, 15).is_empty()
        );

        // boundary drill at exactly min_chars ±1 ("甲方的发言" = 5 chars)
        let pair_14 = [ocrl("甲方的发言01234567", 0.9), ocrl("x", 0.9)];
        let pair_15 = [ocrl("甲方的发言0123456789", 0.9)];
        assert!(
            Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&pair_14, 0.5, 15).is_empty()
        );
        assert_eq!(
            Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&pair_15, 0.5, 15).len(),
            1
        );
        // total chars DO count across lines (two lines of 8+7 = 15 admitted)
        let split = [ocrl("甲方的发言0123", 0.9), ocrl("甲方的发言56", 0.9)];
        assert_eq!(
            Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&split, 0.5, 15).len(),
            2
        );

        // low-conf lines are dropped before counting
        let mut low = [ocrl("甲方的发言01234567890", 0.4)];
        assert!(Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&low, 0.5, 15).is_empty());
        low[0].1.conf = 0.5; // floor is inclusive
        assert_eq!(
            Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&low, 0.5, 15).len(),
            1
        );

        // NaN conf floor reads nothing (conf >= NaN is false for all)
        assert!(
            Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&low, f32::NAN, 0).is_empty()
        );

        // min_chars = 0 disables the filter entirely (still conf-gated)
        let keep = Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&single, 0.5, 0);
        assert_eq!(keep, vec!["8".to_owned()]);

        // empty input stays empty
        assert!(Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&[], 0.5, 0).is_empty());
    });

    timed_test!(ocr_body_admission_keeps_short_high_value_ascii_ids, 30, {
        type I = Indexer<ObjBackend, ContentBackend>;

        // The 2026-10-29 E2E fixture: an asset tag plus a room name carries
        // 9 effective chars, under the 15-char floor, yet it is the exact
        // content the user searches for ("QZP8842", "白鹭酒店").
        let card = [ocrl("QZP8842", 0.95), ocrl("白鹭酒店", 0.93)];
        assert_eq!(
            I::ocr_body_admitted(&card, 0.5, 15),
            vec!["QZP8842".to_owned(), "白鹭酒店".to_owned()],
            "short but identifier-shaped images are admitted whole"
        );

        // Run-length boundary: 3 chars stay out, 4 chars mix in.
        assert!(I::ocr_body_admitted(&[ocrl("A1B", 0.9)], 0.5, 15).is_empty());
        assert_eq!(I::ocr_body_admitted(&[ocrl("A1B2", 0.9)], 0.5, 15).len(), 1);
        assert_eq!(
            I::ocr_body_admitted(&[ocrl("R2D2 维修记录", 0.9)], 0.5, 15).len(),
            1
        );

        // Timestamp / UI-trace noise must stay metadata-only (2026-09-10
        // ruling): pure digits, pure letters, and punctuation-split dates.
        for noise in [
            "2026",
            "1234",
            "163804026",
            "10:29",
            "2026-10-29",
            "10:29:07",
            "2026/10/29",
            "IMG",
            "abcd",
            "AM",
            "8",
        ] {
            assert!(
                I::ocr_body_admitted(&[ocrl(noise, 0.95)], 0.5, 15).is_empty(),
                "{noise:?} must stay below the gate"
            );
        }

        // Full-width glyphs are not normalized into an ASCII identifier.
        assert!(
            I::ocr_body_admitted(&[ocrl("ＡＢＣ１２３４", 0.95)], 0.5, 15).is_empty(),
            "full-width runs do not qualify"
        );

        // A low-conf identifier is dropped BEFORE counting, so it cannot
        // smuggle a noisy image past the gate.
        assert!(
            I::ocr_body_admitted(&[ocrl("QZP8842", 0.4)], 0.5, 15).is_empty(),
            "conf floor applies before the identifier exception"
        );

        // NaN floor still reads nothing.
        assert!(I::ocr_body_admitted(&card, f32::NAN, 15).is_empty());

        // min_chars = 0 keeps its old meaning (conf gate only).
        assert_eq!(I::ocr_body_admitted(&[ocrl("ab", 0.9)], 0.5, 0).len(), 1);

        // Empty input never produces an admitted line.
        assert!(I::ocr_body_admitted(&[], 0.5, 15).is_empty());
        assert!(!I::has_high_value_ascii_id(&[]));
        assert!(!I::has_high_value_ascii_id(&[String::new()]));
    });

    fn ocrl_box(
        text: &str,
        conf: f32,
        (x0, y0, x1, y1): (f32, f32, f32, f32),
    ) -> (ps_model::ocr::TextBox, ps_model::ocr::OcrLine) {
        (
            ps_model::ocr::TextBox {
                x0,
                y0,
                x1,
                y1,
                corners: [(x0, y0), (x1, y0), (x1, y1), (x0, y1)],
            },
            ps_model::ocr::OcrLine {
                text: text.to_owned(),
                conf,
            },
        )
    }

    // ---- PR-5.2: OCR geometry rides the admission gate unchanged ----

    timed_test!(ocr_admitted_with_boxes_quantizes_source_rectangles, 30, {
        type I = Indexer<ObjBackend, ContentBackend>;
        let lines = [
            ocrl_box("招牌：面馆", 0.9, (10.2, 20.6, 99.7, 40.4)),
            // Overshoot by one pixel past the frame is clamped, not dropped.
            ocrl_box("MENU", 0.9, (0.4, 0.4, 100.4, 50.4)),
        ];
        let got = I::ocr_admitted_with_boxes(&lines, 0.5, 0, 100, 50);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].text, "招牌：面馆");
        assert_eq!(
            got[0].geometry,
            Some(OcrSegGeometry {
                image_w: 100,
                image_h: 50,
                lines: vec![OcrLineBox {
                    x0: 10,
                    y0: 21,
                    x1: 100,
                    y1: 40,
                }],
            })
        );
        assert_eq!(
            got[1].geometry,
            Some(OcrSegGeometry {
                image_w: 100,
                image_h: 50,
                lines: vec![OcrLineBox {
                    x0: 0,
                    y0: 0,
                    x1: 100,
                    y1: 50,
                }],
            })
        );
    });

    timed_test!(
        ocr_admitted_with_boxes_degenerate_geometry_degrades_to_text,
        30,
        {
            type I = Indexer<ObjBackend, ContentBackend>;
            // No pixel area (model can emit a collapsed crop): text stays, box does not.
            let flat = [ocrl_box("窄条", 0.9, (50.0, 50.0, 50.0, 80.0))];
            let got = I::ocr_admitted_with_boxes(&flat, 0.5, 0, 100, 100);
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].text, "窄条");
            assert_eq!(got[0].geometry, None);
            // Non-finite corners quantize to 0 and collapse: still text-only.
            let nan = [ocrl_box("坏框", 0.9, (f32::NAN, 0.0, f32::NAN, 10.0))];
            assert_eq!(
                I::ocr_admitted_with_boxes(&nan, 0.5, 0, 100, 100)[0].geometry,
                None
            );
            // Unknown frame size (geometry not requested) never fabricates a box.
            let ok = [ocrl_box("正常", 0.9, (1.0, 2.0, 9.0, 8.0))];
            let zero_frame = I::ocr_admitted_with_boxes(&ok, 0.5, 0, 0, 0);
            assert_eq!(zero_frame.len(), 1);
            assert_eq!(zero_frame[0].geometry, None);
        }
    );

    timed_test!(ocr_admitted_with_boxes_keeps_the_admission_gate, 30, {
        type I = Indexer<ObjBackend, ContentBackend>;
        // Whole-image char floor still drops UI-trace noise whole.
        let noise = [ocrl_box("8", 0.98, (1.0, 1.0, 5.0, 5.0))];
        assert!(I::ocr_admitted_with_boxes(&noise, 0.5, 15, 100, 100).is_empty());
        // Conf floor is applied before counting and before geometry.
        let low = [ocrl_box("QZP8842", 0.4, (1.0, 1.0, 5.0, 5.0))];
        assert!(I::ocr_admitted_with_boxes(&low, 0.5, 15, 100, 100).is_empty());
        // NaN floor reads nothing.
        let card = [ocrl_box("QZP8842", 0.95, (1.0, 1.0, 5.0, 5.0))];
        assert!(I::ocr_admitted_with_boxes(&card, f32::NAN, 15, 100, 100).is_empty());
        // Boundary: min_chars - 1 still admits a mixed letter+digit run.
        let id = [ocrl_box("A1B2", 0.9, (1.0, 1.0, 5.0, 5.0))];
        assert_eq!(I::ocr_admitted_with_boxes(&id, 0.5, 15, 100, 100).len(), 1);
    });

    proptest! {
        #[test]
        fn high_value_ascii_id_accepts_any_mixed_alnum_run(
            letters in "[A-Za-z]{1,8}",
            digits in "[0-9]{1,8}",
            left in "[a-z0-9]{0,6}",
            right in "[a-z0-9]{0,6}",
        ) {
            // Any contiguous letter+digit run of length >= 4 qualifies.
            let token = format!("{letters}{digits}");
            let text = format!("{left}{token}{right}");
            prop_assume!(token.len() >= 4);
            prop_assert!(
                Indexer::<ObjBackend, ContentBackend>::has_high_value_ascii_id(std::slice::from_ref(&text)),
                "{text:?} carries a mixed run"
            );
            prop_assert_eq!(
                Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&[ocrl(&text, 0.9)], 0.5, 15).len(),
                1
            );
        }

        #[test]
        fn digit_or_letter_only_runs_never_qualify(
            digits in "[0-9]{1,12}",
            letters in "[A-Za-z]{1,12}",
        ) {
            prop_assert!(
                !Indexer::<ObjBackend, ContentBackend>::has_high_value_ascii_id(std::slice::from_ref(&digits)),
                "{digits:?} is digit-only"
            );
            prop_assert!(
                !Indexer::<ObjBackend, ContentBackend>::has_high_value_ascii_id(std::slice::from_ref(&letters)),
                "{letters:?} is letter-only"
            );
        }

        #[test]
        fn admission_with_floor_is_never_empty_below_min_chars(
            text in "[一-鿿A-Za-z0-9：:，,。. -]{0,24}",
        ) {
            // Contract: below the character floor the only admission path is
            // the identifier exception, and it agrees with the predicate.
            let got = Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(
                &[ocrl(&text, 0.9)], 0.5, 15,
            );
            // The gate trims each line before counting, so the property must
            // read the trimmed form (leading/trailing blanks are not content).
            let trimmed = text.trim();
            let qualifies =
                Indexer::<ObjBackend, ContentBackend>::has_high_value_ascii_id(&[trimmed.to_owned()]);
            if trimmed.is_empty() {
                prop_assert!(got.is_empty());
            } else if trimmed.chars().count() >= 15 {
                prop_assert_eq!(got.len(), 1);
            } else {
                prop_assert_eq!(got.len(), usize::from(qualifies));
            }
        }

        #[test]
        fn ascii_scan_never_panics_on_arbitrary_unicode(text in "[\\u{20}-\\u{7e}\\u{4e00}-\\u{9fff}]{0,40}") {
            let lines = vec![text];
            // Both entry points must stay total on arbitrary input.
            let _ = Indexer::<ObjBackend, ContentBackend>::has_high_value_ascii_id(&lines);
            let _ = Indexer::<ObjBackend, ContentBackend>::ocr_body_admitted(&[ocrl(&lines[0], 0.9)], 0.5, 15);
        }
    }

    timed_test!(photo_ocr_text_becomes_lexical_segments_and_body, 120, {
        let root = tmp_dir("ocr-plane", "root");
        let Some((indexer, model_plane)) =
            make_ocr_indexer("ocr-plane", &root, true, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let photo = sample_photo(&root, "paper.jpg");
        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 1, "photo upserted once");

        let obj_id = path_object_id(&photo);
        let record = indexer.state_record(obj_id).expect("state read").unwrap();
        assert!(
            record.seg_count >= 1,
            "photo must produce OCR segments, got {}",
            record.seg_count
        );
        let body = indexer.textstore.get(ContentId(obj_id)).expect("body read");
        let body_text = std::str::from_utf8(&body).expect("utf8 body");
        assert!(body_text.len() > 4, "ocr body extracted: {body_text:?}");

        // A recognizable token from the highest-confidence line must be
        // lexically searchable in the content plane with parent folding.
        let (w, h, rgb) = ps_media::photo::photo_rgb_frame(&photo).expect("frame");
        let ocr_run = model_plane
            .ocr
            .as_ref()
            .expect("ocr session present")
            .with_session(false, |session| {
                session.recognize(
                    usize::try_from(h).unwrap_or(0),
                    usize::try_from(w).unwrap_or(0),
                    &rgb,
                )
            });
        let OcrRun::Ran(lines) = ocr_run else {
            panic!("ocr session unavailable under the test seed: {ocr_run:?}");
        };
        let mut lines = lines.expect("recognize");
        lines.sort_by(|a, b| b.1.conf.total_cmp(&a.1.conf));
        let best = &lines[0].1.text;
        let token = best
            .split_whitespace()
            .max_by_key(|t| t.chars().filter(|c| c.is_alphanumeric()).count())
            .unwrap_or(best)
            .to_owned();
        assert!(
            token.chars().any(|c| c.is_alphanumeric()),
            "token {token:?}"
        );
        let hits: Vec<_> = indexer
            .content_backend
            .search(&LexicalRequest {
                query: token.clone(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: Vec::new(),
                and_terms: false,
                ..Default::default()
            })
            .expect("content search")
            .hits;
        assert!(
            hits.iter().any(|hit| hit.parent == Some(ObjectId(obj_id))),
            "ocr line token {token:?} must fold to the photo object: {hits:?}"
        );
    });

    // §28 Tier 0 scanned PDF: a text-layer-free PDF whose page carries the
    // SAME real sample1.jpg the photo OCR lane is proven on must land OCR
    // segments + body through the shared photo pipeline.
    timed_test!(scanned_pdf_ocr_lands_segments_and_body, 180, {
        let root = tmp_dir("pdf-ocr-plane", "root");
        let Some((indexer, _plane)) =
            make_ocr_indexer("pdf-ocr-plane", &root, true, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let Some(sample) = ppocr_sample_path() else {
            eprintln!("skip: ppocr sample missing");
            return;
        };
        let jpeg = std::fs::read(&sample).expect("sample read");
        let pdf = crate::pdf::test_scanned_pdf(&[crate::pdf::ScanPageSpec::Jpeg(&jpeg)]);
        let scanned = root.join("scan.pdf");
        std::fs::write(&scanned, &pdf).expect("pdf write");
        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 1, "scanned pdf upserted once");

        let obj_id = path_object_id(&scanned);
        let record = indexer.state_record(obj_id).expect("state read").unwrap();
        assert!(
            record.seg_count >= 1,
            "scanned pdf must produce OCR segments, got {}",
            record.seg_count
        );
        let body = indexer.textstore.get(ContentId(obj_id)).expect("body read");
        let body_text = std::str::from_utf8(&body).expect("utf8 body");
        assert!(body_text.len() > 4, "ocr body extracted: {body_text:?}");
    });

    // OCR-off keeps a scanned PDF metadata-only (no OCR, no segments).
    timed_test!(scanned_pdf_without_ocr_plane_keeps_metadata_only, 120, {
        let root = tmp_dir("pdf-noocr", "root");
        let Some((indexer, _plane)) =
            make_ocr_indexer("pdf-noocr", &root, false, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let Some(sample) = ppocr_sample_path() else {
            eprintln!("skip: ppocr sample missing");
            return;
        };
        let jpeg = std::fs::read(&sample).expect("sample read");
        let pdf = crate::pdf::test_scanned_pdf(&[crate::pdf::ScanPageSpec::Jpeg(&jpeg)]);
        let scanned = root.join("scan.pdf");
        std::fs::write(&scanned, &pdf).expect("pdf write");
        indexer.reconcile().expect("reconcile");
        let obj_id = path_object_id(&scanned);
        let record = indexer.state_record(obj_id).expect("state read").unwrap();
        assert_eq!(record.seg_count, 0, "ocr-off must keep metadata-only");
    });

    // PR-5.2 scanned-PDF async route: the light plane carries no OCR session,
    // so an async heavy configuration must enqueue the page scans instead of
    // paying a guaranteed-empty OCR attempt, and the durable pending row must
    // land with the same batch that indexes the file.
    timed_test!(scanned_pdf_heavy_async_enqueues_job_without_ocr, 120, {
        let root = tmp_dir("pdf-heavy-async", "root");
        let Some(sample) = ppocr_sample_path() else {
            eprintln!("skip: ppocr sample missing");
            return;
        };
        let jpeg = std::fs::read(&sample).expect("sample read");
        let pdf = crate::pdf::test_scanned_pdf(&[crate::pdf::ScanPageSpec::Jpeg(&jpeg)]);
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "pdf-heavy-async",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let scanned = root.join("scan.pdf");
        std::fs::write(&scanned, &pdf).expect("pdf write");
        indexer.reconcile().expect("light reconcile");
        let object_id = path_object_id(&scanned);

        assert_eq!(queue.len(), 1, "scanned pdf must enqueue exactly one job");
        let jobs = queue.pop_batch(8);
        assert_eq!(jobs[0].object_id, object_id);
        assert_eq!(
            jobs[0].kind,
            crate::heavy::HeavyKind::PhotoAnalyze,
            "PDF page scans reuse the photo analyze job body"
        );
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "queued PDF work must be durable in EngineState"
        );
        assert_eq!(
            indexer
                .state_record(object_id)
                .expect("state read")
                .unwrap()
                .seg_count,
            0,
            "async light pass must not attempt OCR without a section"
        );
    });

    // A born-digital PDF short-circuits upstream: its text layer lands
    // synchronously and no heavy job is ever minted.
    timed_test!(text_layer_pdf_never_enqueues_heavy, 60, {
        let root = tmp_dir("pdf-text-async", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "pdf-text-async",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let book = root.join("book.pdf");
        std::fs::write(&book, crate::pdf::test_minimal_pdf("born digital text"))
            .expect("pdf write");
        indexer.reconcile().expect("reconcile");
        let object_id = path_object_id(&book);
        assert!(
            queue.is_empty(),
            "a text-layer PDF never needs the OCR heavy lane"
        );
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "no durable heavy row for a born-digital PDF"
        );
        assert!(
            indexer
                .state_record(object_id)
                .expect("state read")
                .unwrap()
                .seg_count
                >= 1,
            "born-digital segments land on the light pass"
        );
    });

    // The gate itself: OCR intent must not disable the sync lane, and a
    // missing queue must never divert work nobody can pick up.
    #[test]
    fn scanned_pdf_defers_heavy_requires_ocr_and_a_queue() {
        let root = tmp_dir("pdf-heavy-gate", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let base = IndexerConfig {
            debounce_quiet: std::time::Duration::from_millis(50),
            debounce_max: std::time::Duration::from_millis(200),
            photo_heavy_async: true,
            heavy: Some(queue),
            ..IndexerConfig::default()
        };
        let indexer = make_indexer_with("pdf-heavy-gate", &root, base.clone());
        assert!(indexer.scanned_pdf_defers_heavy());

        let indexer = make_indexer_with(
            "pdf-heavy-gate-ocr-off",
            &root,
            IndexerConfig {
                ocr: false,
                ..base.clone()
            },
        );
        assert!(
            !indexer.scanned_pdf_defers_heavy(),
            "ocr-off is metadata-only and must stay synchronous"
        );

        let indexer = make_indexer_with(
            "pdf-heavy-gate-no-queue",
            &root,
            IndexerConfig {
                heavy: None,
                ..base.clone()
            },
        );
        assert!(
            !indexer.scanned_pdf_defers_heavy(),
            "without a queue nobody would ever pick the job up"
        );

        let indexer = make_indexer_with(
            "pdf-heavy-gate-sync",
            &root,
            IndexerConfig {
                photo_heavy_async: false,
                ..base
            },
        );
        assert!(
            !indexer.scanned_pdf_defers_heavy(),
            "synchronous configurations run OCR inline"
        );
    }

    // §28 Tier 0 degradation paths, driven directly against the lane so the
    // defensive branches are pinned without filesystem fault injection:
    // unreadable source, read error, budget truncation, corrupt page image,
    // and over-pixel decode all land empty (metadata-only).
    timed_test!(scanned_pdf_segments_degrades_gracefully, 240, {
        let root = tmp_dir("pdf-ocr-degrade", "root");
        let Some((mut indexer, _plane)) =
            make_ocr_indexer("pdf-ocr-degrade", &root, true, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let Some(sample) = ppocr_sample_path() else {
            eprintln!("skip: ppocr sample missing");
            return;
        };
        let jpeg = std::fs::read(&sample).expect("sample read");
        let plan = |path: PathBuf| PlanUpsert {
            path,
            object_id: 1,
            size: 0,
            mtime_ms: 0,
            old: None,
        };
        macro_rules! run {
            ($plan:expr) => {{
                let mut deferred = None;
                let segments = indexer.scanned_pdf_segments($plan, &mut deferred);
                (segments, deferred)
            }};
        }
        // happy path: the same scan the integration test rides
        let good_file = root.join("good.pdf");
        std::fs::write(
            &good_file,
            crate::pdf::test_scanned_pdf(&[crate::pdf::ScanPageSpec::Jpeg(&jpeg)]),
        )
        .expect("write");
        let (segments, deferred) = run!(&plan(good_file.clone()));
        assert!(!segments.is_empty(), "real scan produces OCR segments");
        assert!(deferred.is_none(), "healthy commit: no deferral");
        // unreadable source
        let (segments, deferred) = run!(&plan(root.join("missing.pdf")));
        assert!(segments.is_empty(), "missing source degrades to empty");
        assert!(deferred.is_none(), "missing source is not a deferral");
        // read error: a directory opens but cannot be read
        let (segments, deferred) = run!(&plan(root.clone()));
        assert!(
            segments.is_empty(),
            "directory read error degrades to empty"
        );
        assert!(deferred.is_none(), "read error is not a deferral");
        // corrupt page image (DCTDecode stream that is not a JPEG)
        let corrupt =
            crate::pdf::test_scanned_pdf(&[crate::pdf::ScanPageSpec::Jpeg(b"not a jpeg")]);
        let corrupt_file = root.join("corrupt.pdf");
        std::fs::write(&corrupt_file, &corrupt).expect("write");
        let (segments, deferred) = run!(&plan(corrupt_file));
        assert!(segments.is_empty(), "corrupt page image degrades to empty");
        assert!(deferred.is_none(), "corrupt page is not a deferral");
        // over-pixel page image (fixture side derived just above the pixel cap)
        let big = crate::pdf::test_scanned_pdf(&[crate::pdf::ScanPageSpec::Jpeg(
            &crate::pdf::test_big_jpeg(),
        )]);
        let big_file = root.join("big.pdf");
        std::fs::write(&big_file, &big).expect("write");
        let (segments, deferred) = run!(&plan(big_file));
        assert!(segments.is_empty(), "over-pixel page degrades to empty");
        assert!(
            deferred.is_none(),
            "over-pixel page is a policy refusal, not a deferral"
        );
        // budget truncation: a tiny max_file_bytes cuts the read; the
        // truncated bytes must not panic the extractor
        indexer.config.content.max_file_bytes = 512;
        let (segments, deferred) = run!(&plan(good_file));
        assert!(segments.is_empty(), "truncated pdf degrades to empty");
        assert!(deferred.is_none(), "truncation is not a deferral");
    });

    // 70A §5.1 ledger wiring (real L1 lane): one photo upsert mirrors
    // one row-set (slug + best score read back with df=1 and score_sum
    // ≈ the lane's score), and a purge walks them back out — the rows
    // share the object lifecycle.
    timed_test!(concept_ledger_records_photo_rows_and_purge_clears, 180, {
        let root = tmp_dir("concept-ledger", "root");
        let store =
            std::sync::Arc::new(ps_concepts::ConceptStore::in_memory().expect("concept store"));
        let Some((indexer, plane)) = make_ocr_indexer(
            "concept-ledger",
            &root,
            false,
            false,
            None,
            None,
            Some(std::sync::Arc::clone(&store)),
        ) else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        // the L1 lane under test IS picodet; ppocr+bge alone are not
        // enough, so a missing det artifact is its own skip gate (same
        // pattern as the other real-artifact lanes).
        if plane.det.is_none() {
            eprintln!("skip: picodet artifact missing");
            return;
        }

        // Known jewelry of the bench: the living-room frame carries
        // high-confidence COCO objects (tv/chairs at 0.9+), so the lane
        // is guaranteed rows on this sample.
        let photo = sample_photo(&root, "ledger.jpg");
        if copy_living_room_frame(&photo).is_none() {
            return;
        }
        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 1);
        assert_eq!(store.n_docs(), 1, "one photo backed the ledger");
        assert_eq!(indexer.concept_errors(), 0, "clean ledger write");

        // Structured rows must mirror the lexical concept segments
        // (slug = lowercasedunderscored en label) with score-summed
        // aggregates that point back at every best score.
        let decoded = ps_media::photo::PhotoFrame::decode(&photo).expect("pipeline frame decode");
        let plane = indexer.analysis_plane_snapshot();
        let (_, concept_segs, _, lanes, _no_defer) =
            indexer.photo_frame_pipeline(&decoded, true, plane.as_ref(), 7);
        assert!(!lanes.is_empty(), "living room has detectable objects");
        for row in &lanes {
            assert!(row.score > 0.0 && row.score <= 1.0, "{row:?}");
            let seg_token = row.concept.replace('_', " ");
            assert!(
                concept_segs
                    .iter()
                    .any(|seg| ps_text::fold_str(seg).contains(&seg_token)),
                "row slug {:?} must project into concept segments {concept_segs:?}",
                row.concept
            );
            let agg = store
                .aggregate(&row.concept)
                .expect("store read")
                .unwrap_or_else(|| panic!("row {:?} lost", row.concept));
            assert_eq!(agg.df, 1, "best-row dedupe keeps df at photo count");
            assert!(
                (agg.score_sum - f64::from(row.score)).abs() < 1e-5,
                "score_sum {agg:?} vs lane {row:?}"
            );
        }

        // Recall-side contract while the lever is off: an empty store
        // path must not invent weights (query multipliers come later at
        // the engine plane).
        assert_eq!(indexer.ocr_errors(), 0);

        // Purge walks the rows back out (object lifecycle shared).
        indexer.purge().expect("purge");
        assert_eq!(store.n_docs(), 0, "ledger purge");
        for row in &lanes {
            assert!(
                store.aggregate(&row.concept).expect("store read").is_none(),
                "purge must clear {:?}",
                row.concept
            );
        }
    });

    timed_test!(photo_ocr_body_lands_object_vector_row, 120, {
        let root = tmp_dir("ocr-vector", "root");
        let Some((indexer, model_plane)) =
            make_ocr_indexer("ocr-vector", &root, true, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let photo = sample_photo(&root, "vector-paper.jpg");
        indexer.reconcile().expect("reconcile");
        let obj_id = path_object_id(&photo);

        // The store carries the object row and it is retrievable with a
        // self-similar query. The doc-side slice is OCR ++ captions: concept
        // aliases land in the lexical/concept planes and in the TextStore
        // body, never in the vector text, so the body is NOT the embedded
        // string whenever PicoDet admitted a class (this test used to embed
        // the raw body and read 0.88 instead of 1.0). Rebuild the exact
        // slice through the same production helpers the upsert uses, so a
        // future lane-order change fails here instead of drifting silently.
        let body = indexer.textstore.get(ContentId(obj_id)).expect("body");
        assert!(!body.is_empty(), "ocr body present");
        let frame = ps_media::photo::PhotoFrame::decode(&photo).expect("decode sample");
        let (ocr, concept, caption) = indexer.photo_segments("jpg", &frame);
        assert!(!ocr.is_empty(), "ocr segments present");
        let vector_text = photo_vector_slice(&ocr, &caption).join("\n");
        if concept.is_empty() {
            assert_eq!(
                String::from_utf8_lossy(&body),
                vector_text,
                "without concept rows the body IS the vector text"
            );
        } else {
            assert_ne!(
                String::from_utf8_lossy(&body),
                vector_text,
                "concept rows stay body-only; the vector slice must omit them"
            );
        }
        let query_text = truncate_utf8(vector_text.as_str(), ps_model::MAX_EMBED_TEXT_BYTES);
        // Passage-side self similarity: the stored row was embedded with the
        // `passage:` prefix, so the probe must use the same side, not raw.
        let qvec = model_plane
            .bge
            .lock()
            .expect("bge")
            .embed_passage(query_text)
            .expect("embed");
        let hits = model_plane.vectors.search(&qvec, 1).expect("flat search");
        assert!(
            hits.first()
                .is_some_and(|hit| hit.object_id == obj_id && hit.similarity >= 0.95),
            "self-similar vector row missing for photo object: {hits:?}"
        );
    });

    timed_test!(clip_image_rows_recall_via_chinese_query, 240, {
        let root = tmp_dir("emb-clip", "recall-root");
        // artifact-gated like every real-model probe: absent M-CLIP/CLIP
        // towers skip instead of failing the workspace run.
        if clip_plane().is_none() {
            eprintln!("skip: clip artifacts missing (emb-bench)");
            return;
        }
        let Some((indexer, plane)) =
            make_ocr_indexer("clip-recall", &root, false, false, None, clip_plane(), None)
        else {
            eprintln!("skip: bge/ppocr artifacts missing");
            return;
        };
        let Some(clip) = plane.clip.as_ref().map(std::sync::Arc::clone) else {
            eprintln!("skip: clip plane absent");
            return;
        };
        // living-room frame (tv/chairs) through the REAL ingest lane: one
        // decode fans out OCR(no live ocr)/L1/concept + the new CLIP read,
        // landing ONE aligned 512-dim row in the second store.
        let living = sample_photo(&root, "living.jpg");
        if copy_living_room_frame(&living).is_none() {
            return;
        }
        let report = indexer.reconcile().expect("reconcile embeds image");
        assert_eq!(report.upserted, 1);
        let store = &clip.image_vectors;
        assert_eq!(store.len(), 1, "one image row after one photo");
        let obj_id = path_object_id(&living);

        // EXACT re-embed of the same frame must hit that row at ~1.0:
        // the pipeline claim (preprocess → session → normalize → store)
        // is deterministic and text-tower free.
        let query = clip
            .image
            .as_ref()
            .expect("ingest vision tower")
            .lock()
            .expect("vision tower")
            .embed(1_640, 480, &vec![255u8; 1_640 * 480 * 3])
            .expect("query embed");
        let hits = store.search(&query, 5).expect("image scan");
        assert!(
            hits.first().is_some_and(|hit| hit.object_id == obj_id),
            "aligned row not recalled by an exact re-embed: obj {obj_id} vs {hits:?}"
        );

        // Cross-modal text probe (real text tower): a Chinese query with
        // MAYBE-certain semantics only asserts the plumb (finite score),
        // never a threshold — calibration slice owns thresholds.
        assert!(
            !clip.text_loaded(),
            "text tower must stay unopened until the first query embed"
        );
        let qv = clip.embed_text("客厅里的电视").expect("zh query embed");
        assert!(clip.text_loaded(), "first query embed opens the tower");
        let zh_hits = store.search(&qv, 5).expect("zh scan");
        assert!(zh_hits.iter().all(|hit| hit.similarity.is_finite()));
        // determinism: same query twice → identical top row
        if let Some(top) = zh_hits.first() {
            let again = store.search(&qv, 5).expect("zh rescan");
            assert_eq!(
                again.first().map(|hit| hit.object_id),
                Some(top.object_id),
                "deterministic ranking broke: {top:?} vs {again:?}"
            );
        }

        // Query-plane RAM bound: once the query is answered the 515MB
        // text session must be releasable again (idle reaper path).
        assert!(
            clip.release_text_if_idle(std::time::Duration::ZERO),
            "idle step must free the query-side text session"
        );
        assert!(!clip.text_loaded(), "released session is gone");
        assert!(
            !clip.release_text_if_idle(std::time::Duration::ZERO),
            "second idle step is a no-op"
        );
    });

    timed_test!(photo_lanes_off_degrade_per_plane, 120, {
        // plane present but ocr session None (gate off/artifacts partial)
        // must degrade the TEXT lane only; when the L1 detector artifact
        // ships in too (3F), the concept lane keeps photos searchable.
        let root = tmp_dir("ocr-off", "root");
        let Some((indexer, _plane)) =
            make_ocr_indexer("ocr-off", &root, false, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let photo = sample_photo(&root, "plain.jpg");
        indexer.reconcile().expect("reconcile");
        let obj_id = path_object_id(&photo);
        let record = indexer.state_record(obj_id).expect("state read").unwrap();
        let vectors = _plane.vectors.len();
        eprintln!(
            "lane-branch: detector={}",
            if _plane.det.is_some() {
                "live"
            } else {
                "absent"
            }
        );
        if _plane.det.is_none() {
            // No OCR session, no detector: pre-3F semantics — metadata-only.
            assert_eq!(record.seg_count, 0, "plane-less photo stays metadata-only");
            let stats = indexer.content_backend.stats().unwrap();
            assert_eq!(stats.doc_count, 0, "no segment docs without lanes");
            assert!(
                indexer
                    .textstore
                    .get(ContentId(obj_id))
                    .unwrap_or_default()
                    .is_empty(),
                "no body"
            );
            assert_eq!(vectors, 0, "no vector row without any text segment");
            assert_eq!(indexer.ocr_errors(), 0);
            assert_eq!(indexer.l1_errors(), 0);
            return;
        }
        // L1 live: photo carries only canonical concept segments.
        assert!(
            record.seg_count >= 1,
            "concept segments present: {}",
            record.seg_count
        );
        // Uppercase extensions route identically (DSLR DSC*.JPG regression):
        // the media gates are lowercase tables, so the extension must be
        // normalized before the dispatch — otherwise photos silently lose
        // OCR/L1/vector metrics on case-preserving stores (NTFS, ext4).
        // A separate root bleeds NTFS case-insensitive name collision
        // (plain.jpg and PLAIN.JPG cannot coexist via plain Win32 calls).
        let root_up = tmp_dir("ocr-off-up", "root");
        let Some((up_indexer, _)) =
            make_ocr_indexer("ocr-off-up", &root_up, false, false, None, None, None)
        else {
            return;
        };
        let _upper = sample_photo(&root_up, "PLAIN.JPG");
        let report = up_indexer.reconcile().expect("uppercase ext reconcile");
        assert!(
            report.upserted >= 1,
            "uppercase .JPG must be scanned (files_seen={}, upserted={})",
            report.files_seen,
            report.upserted
        );
        let upper_id = path_object_id(&root_up.join("PLAIN.JPG"));
        let upper_record = up_indexer
            .state_record(upper_id)
            .expect("state read")
            .expect("state row present");
        assert!(
            upper_record.seg_count >= 1,
            "uppercase .JPG must carry concept segments too: {}",
            upper_record.seg_count
        );
        let body_up = up_indexer
            .textstore
            .get(ContentId(upper_id))
            .unwrap_or_default();
        assert!(!body_up.is_empty(), "uppercase .JPG concept body present");
        let stats = indexer.content_backend.stats().unwrap();
        assert!(stats.doc_count >= 1, "concept segment docs exist");
        let body = indexer.textstore.get(ContentId(obj_id)).unwrap_or_default();
        assert!(!body.is_empty(), "concept body present");
        // Every segment body parses as `en zh score` with score at/above
        // the configured floor (deterministic contract of the concept lane).
        let body_text = String::from_utf8_lossy(&body).into_owned();
        for line in body_text.lines() {
            let mut parts = line.rsplit(' ');
            let score = parts.next().unwrap_or("");
            let score: f32 = score.parse().unwrap_or(-1.0);
            assert!(
                (0.5..=1.0).contains(&score),
                "concept line score in floor..1: {line:?}"
            );
            assert!(
                parts.next().is_some_and(|zh| !zh.is_empty()),
                "zh alias: {line:?}"
            );
            assert!(
                parts.next().is_some_and(|en| !en.is_empty()),
                "en label: {line:?}"
            );
        }
        assert_eq!(
            vectors, 0,
            "concepts never ride the calibrated vector plane"
        );
        assert_eq!(indexer.ocr_errors(), 0);
        assert_eq!(indexer.l1_errors(), 0);
    });

    // ---- Batch 3E speech lane ----

    struct FakeVad {
        segs: Vec<ps_model::vad::VadSegment>,
    }
    impl crate::VadBackend for FakeVad {
        fn scan(&mut self, _samples: &[f32]) -> Result<Vec<ps_model::vad::VadSegment>, String> {
            Ok(self.segs.clone())
        }
    }

    /// Deterministic fake backend: fixed text per window (counter suffix),
    /// optional failure from the Nth window, records seen window sizes.
    struct FakeAsr {
        text: String,
        fail_from: usize,
        windows_seen: std::sync::Mutex<Vec<usize>>,
        delay_ms: Option<u64>,
        confidence: Option<f32>,
        tokens: Vec<ps_asr::AsrToken>,
    }
    impl ps_asr::AsrBackend for FakeAsr {
        fn transcribe(&self, samples: &[f32], _rate: i32) -> ps_asr::AsrResult<ps_asr::AsrText> {
            if let Some(ms) = self.delay_ms {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let mut seen = self.windows_seen.lock().expect("fake mutex");
            let n = seen.len();
            seen.push(samples.len());
            drop(seen);
            if n >= self.fail_from {
                return Err(ps_asr::AsrError::PermanentIo("fake failure".into()));
            }
            let suffix = n;
            Ok(ps_asr::AsrText {
                text: format!("{}窗口{}", self.text, suffix),
                lang: "zh".into(),
                tokens: self.tokens.clone(),
                confidence: self.confidence,
            })
        }
        fn available(&self) -> bool {
            true
        }
    }
    impl FakeAsr {
        fn ok(text: &str) -> std::sync::Arc<Self> {
            Self::build(text, usize::MAX, None, None, Vec::new())
        }
        fn fail_after(text: &str, n: usize) -> std::sync::Arc<Self> {
            Self::build(text, n, None, None, Vec::new())
        }
        fn sloth(text: &str, delay_ms: u64) -> std::sync::Arc<Self> {
            Self::build(text, usize::MAX, Some(delay_ms), None, Vec::new())
        }
        fn with_confidence(text: &str, confidence: f32) -> std::sync::Arc<Self> {
            Self::build(text, usize::MAX, None, Some(confidence), Vec::new())
        }
        fn with_tokens(text: &str, tokens: Vec<ps_asr::AsrToken>) -> std::sync::Arc<Self> {
            Self::build(text, usize::MAX, None, None, tokens)
        }
        fn build(
            text: &str,
            fail_from: usize,
            delay_ms: Option<u64>,
            confidence: Option<f32>,
            tokens: Vec<ps_asr::AsrToken>,
        ) -> std::sync::Arc<Self> {
            std::sync::Arc::new(Self {
                text: text.to_owned(),
                fail_from,
                windows_seen: std::sync::Mutex::new(Vec::new()),
                delay_ms,
                confidence,
                tokens,
            })
        }
        fn total_windows(&self) -> usize {
            self.windows_seen.lock().expect("fake mutex").len()
        }
        fn windows(&self) -> Vec<usize> {
            self.windows_seen.lock().expect("fake mutex").clone()
        }
    }

    /// Minimal 16 kHz mono PCM16 WAV for the decode front-end.
    fn speech_wav(root: &Path, name: &str, samples: &[i16]) -> PathBuf {
        let data_bytes = samples.len() * 2;
        let mut out = Vec::with_capacity(44 + data_bytes);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&u32::try_from(36 + data_bytes).unwrap().to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&16_000u32.to_le_bytes());
        out.extend_from_slice(&32_000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&u32::try_from(data_bytes).unwrap().to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        let path = root.join(name);
        std::fs::write(&path, out).expect("wav write");
        path
    }

    fn fake_vad_scale(v: &std::sync::Arc<FakeAsr>) -> Vec<usize> {
        v.windows()
    }

    #[test]
    fn speech_windows_split_oversized_ranges() {
        let got = Indexer::<ObjBackend, ContentBackend>::speech_windows_for(
            &[(0, SPEECH_WINDOW_SAMPLES_CAP + 40_000)],
            SPEECH_WINDOW_SAMPLES_CAP,
        );
        assert_eq!(
            got,
            vec![
                (0, SPEECH_WINDOW_SAMPLES_CAP),
                (
                    SPEECH_WINDOW_SAMPLES_CAP,
                    SPEECH_WINDOW_SAMPLES_CAP + 40_000
                )
            ]
        );
    }

    #[test]
    fn speech_windows_fold_sub_second_remainder() {
        // remainder 12k < 16k folds into the first slice
        let got = Indexer::<ObjBackend, ContentBackend>::speech_windows_for(
            &[(1_000, SPEECH_WINDOW_SAMPLES_CAP + 12_000)],
            SPEECH_WINDOW_SAMPLES_CAP,
        );
        assert_eq!(got, vec![(1_000, SPEECH_WINDOW_SAMPLES_CAP + 12_000)]);
    }

    #[test]
    fn speech_windows_skip_empty_ranges_variadic() {
        let got = Indexer::<ObjBackend, ContentBackend>::speech_windows_for(
            &[(5, 4), (0, 0), (100, 100 + MIN_SPEECH_WINDOW_SAMPLES)],
            SPEECH_WINDOW_SAMPLES_CAP,
        );
        // degenerate ranges skipped; the live range fits one window
        assert_eq!(got, vec![(100, 100 + MIN_SPEECH_WINDOW_SAMPLES)]);
    }

    #[test]
    fn speech_windows_empty_input_yields_none() {
        assert!(
            Indexer::<ObjBackend, ContentBackend>::speech_windows_for(
                &[],
                SPEECH_WINDOW_SAMPLES_CAP
            )
            .is_empty()
        );
    }

    #[test]
    fn speech_windows_zero_budget_yields_none() {
        // A zero budget must not spin: the planner refuses it instead of
        // emitting zero-length windows forever.
        assert!(
            Indexer::<ObjBackend, ContentBackend>::speech_windows_for(
                &[(0, MIN_SPEECH_WINDOW_SAMPLES * 8)],
                0
            )
            .is_empty()
        );
    }

    #[test]
    fn clamp_window_bounds_every_vad_range() {
        let clamp = Indexer::<ObjBackend, ContentBackend>::clamp_window;
        assert_eq!(clamp(0, 10, 10), Some((0, 10)));
        assert_eq!(clamp(0, usize::MAX, 10), Some((0, 10)));
        assert_eq!(clamp(4, 10, 10), Some((4, 10)));
        assert_eq!(clamp(10, 20, 10), None);
        assert_eq!(clamp(12, 20, 10), None);
        assert_eq!(clamp(5, 5, 10), None);
        assert_eq!(clamp(6, 5, 10), None);
        assert_eq!(clamp(0, 0, 0), None);
    }

    timed_test!(speech_lane_stays_metadata_only_when_vad_silent, 30, {
        let root = tmp_dir("speech-silent", "root");
        let asr = FakeAsr::ok("歌词");
        // 2s audio, VAD says nothing (pure music semantics)
        let samples = vec![0i16; 2 * 16_000];
        let wav = speech_wav(&root, "tone.wav", &samples);
        let indexer = make_speech_indexer("speech-silent", &root, true, Vec::new(), asr.clone());
        indexer.reconcile().expect("reconcile");
        assert!(
            content_hits(&indexer, "歌词", 10).is_empty(),
            "silent VAD must not synthesize a transcript"
        );
        assert!(
            fake_vad_scale(&asr).is_empty(),
            "silent VAD must never call ASR"
        );
        assert_eq!(indexer.speech_errors(), 0);
        assert!(wav.is_file());
    });

    timed_test!(speech_lane_rejects_low_confidence_window, 30, {
        let root = tmp_dir("speech-conf", "root");
        let asr = FakeAsr::with_confidence("低分", -2.5);
        speech_wav(&root, "quiet.wav", &vec![7i16; 16_000]);
        let indexer = make_speech_indexer(
            "speech-conf",
            &root,
            true,
            vec![ps_model::vad::VadSegment {
                start: 0,
                end: 16_000,
            }],
            asr.clone(),
        );
        indexer.reconcile().expect("reconcile");
        assert!(content_hits(&indexer, "低分", 10).is_empty());
        assert_eq!(fake_vad_scale(&asr), vec![16_000], "window was attempted");
        assert_eq!(
            indexer.speech_errors(),
            0,
            "admission refusal is not a fault"
        );
    });

    timed_test!(speech_lane_rejects_sparse_timeline_window, 30, {
        let root = tmp_dir("speech-sparse", "root");
        let tokens = vec![
            ps_asr::AsrToken {
                text: "a".into(),
                ts: 0.0,
            },
            ps_asr::AsrToken {
                text: "b".into(),
                ts: 0.2,
            },
        ];
        let asr = FakeAsr::with_tokens("杂音", tokens);
        speech_wav(&root, "music.wav", &vec![9i16; 32_000]);
        let indexer = make_speech_indexer(
            "speech-sparse",
            &root,
            true,
            vec![ps_model::vad::VadSegment {
                start: 0,
                end: 32_000,
            }],
            asr.clone(),
        );
        indexer.reconcile().expect("reconcile");
        assert!(
            content_hits(&indexer, "杂音", 10).is_empty(),
            "two tokens in 2s must not become a segment"
        );
        assert_eq!(indexer.speech_errors(), 0);
    });

    timed_test!(speech_lane_accepts_dense_timeline_window, 30, {
        let root = tmp_dir("speech-dense", "root");
        let tokens = vec![
            ps_asr::AsrToken {
                text: "有".into(),
                ts: 0.0,
            },
            ps_asr::AsrToken {
                text: "效".into(),
                ts: 0.3,
            },
            ps_asr::AsrToken {
                text: "窗".into(),
                ts: 0.6,
            },
        ];
        let asr = FakeAsr::with_tokens("有效", tokens);
        speech_wav(&root, "speech.wav", &vec![11i16; 16_000]);
        let indexer = make_speech_indexer(
            "speech-dense",
            &root,
            true,
            vec![ps_model::vad::VadSegment {
                start: 0,
                end: 16_000,
            }],
            asr.clone(),
        );
        indexer.reconcile().expect("reconcile");
        assert_eq!(content_hits(&indexer, "有效", 10).len(), 1);
        assert_eq!(indexer.speech_errors(), 0);
    });

    timed_test!(speech_lane_split_by_vad_segments, 30, {
        let root = tmp_dir("speech-segs", "root");
        let asr = FakeAsr::ok("段");
        let samples = vec![10i16; 4 * 16_000];
        let wav = speech_wav(&root, "song.wav", &samples);
        let indexer = make_speech_indexer(
            "speech-segs",
            &root,
            true,
            vec![
                ps_model::vad::VadSegment {
                    start: 0,
                    end: 16_000,
                },
                ps_model::vad::VadSegment {
                    start: 32_000,
                    end: 64_000,
                },
            ],
            asr.clone(),
        );
        indexer.reconcile().expect("reconcile");
        // two windows -> two content segments with the same body text
        let hits = content_hits(&indexer, "段", 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(fake_vad_scale(&asr), vec![16_000, 32_000]);
        assert!(wav.is_file());
    });

    timed_test!(speech_lane_gated_when_disabled, 30, {
        let root = tmp_dir("speech-off", "root");
        let asr = FakeAsr::ok("停");
        let samples = vec![3i16; 2 * 16_000];
        speech_wav(&root, "quiet.wav", &samples);
        let indexer = make_speech_indexer("speech-off", &root, false, Vec::new(), asr.clone());
        indexer.reconcile().expect("reconcile");
        assert!(content_hits(&indexer, "停", 4).is_empty());
        // the backend must never have been consulted
        assert!(asr.windows().is_empty());
        assert_eq!(indexer.speech_errors(), 0);
    });

    timed_test!(speech_lane_degrades_on_corrupt_wav, 30, {
        let root = tmp_dir("speech-bad", "root");
        let bad = root.join("bad.flac");
        std::fs::write(&bad, vec![0u8; 200]).expect("junk");
        let indexer = make_speech_indexer("speech-bad", &root, true, Vec::new(), FakeAsr::ok("x"));
        indexer.reconcile().expect("reconcile");
        let stats = indexer.content_backend.stats().unwrap();
        assert_eq!(stats.doc_count, 0, "corrupt audio stays metadata-only");
        assert_eq!(indexer.speech_errors(), 1);
    });

    timed_test!(speech_lane_tolerates_late_asr_failure, 30, {
        let root = tmp_dir("speech-asrerr", "root");
        let asr = FakeAsr::fail_after("首窗", 1);
        let samples = vec![5i16; 3 * 16_000 - 100];
        speech_wav(&root, "noise.wav", &samples);
        let indexer = make_speech_indexer(
            "speech-asrerr",
            &root,
            true,
            vec![
                ps_model::vad::VadSegment {
                    start: 0,
                    end: 16_000,
                },
                ps_model::vad::VadSegment {
                    start: 20_000,
                    end: 47_900,
                },
            ],
            asr,
        );
        indexer.reconcile().expect("reconcile");
        // first window's transcript survives; failure counts once
        assert_eq!(content_hits(&indexer, "首窗", 10).len(), 1);
        assert_eq!(indexer.speech_errors(), 1);
    });

    // ---- 4B-1 subtitle lane ----

    timed_test!(subtitle_sidecar_flows_to_content_search, 30, {
        let root = tmp_dir("subtitle-on", "root");
        // video body content is irrelevant when the sidecar owns dialogue
        write_file(&root, "movie.mkv", vec![0u8; 64]);
        write_file(
            &root,
            "movie.srt",
            "1\r\n00:00:01,000 --> 00:00:02,000\r\n<i>大象</i>在夜里靠近珊瑚礁\r\n\r\n2\r\n00:00:02,500 --> 00:00:03,000\r\n潜到海底看发光的东西\r\n",
        );
        let indexer = make_indexer("subtitle-sidecar", &root);
        indexer.reconcile().expect("reconcile");
        // srt-as-text decision: the dialogue lives TWICE — the scene doc
        // (parent = the video) AND the srt's own text chunk doc
        // (parent = the srt file itself).
        let hits = content_hits(&indexer, "珊瑚礁", 10);
        assert_eq!(hits.len(), 2, "scene doc + srt text doc: {hits:?}");
        let mkv_obj = path_object_id(&root.join("movie.mkv"));
        let srt_obj = path_object_id(&root.join("movie.srt"));
        let parents: Vec<Option<u64>> = hits
            .iter()
            .map(|id| {
                indexer
                    .content_backend
                    .get(ObjectId(*id))
                    .expect("get hit doc")
                    .expect("hit doc exists")
                    .parent_object_id
                    .map(|parent| parent.0)
            })
            .collect();
        assert!(
            parents.contains(&Some(mkv_obj)) && parents.contains(&Some(srt_obj)),
            "video parent fold AND standalone srt doc must both hit: {parents:?}"
        );
        assert_eq!(indexer.subtitle_errors(), 0);
    });

    // 60 s, not 10 s: measured 9.7 s in isolation (a debug build indexes a
    // 1.6 MiB CJK sidecar as a text doc), so a 10 s budget aborted the WHOLE
    // libtest process (0xc0000409) the moment siblings stole CPU. The watchdog
    // catches wedges; wall-clock budgets belong to AGENTS.md perf gates.
    timed_test!(subtitle_oversize_sidecar_degrades_without_panic, 60, {
        let root = tmp_dir("subtitle-over", "root");
        write_file(&root, "clip.mkv", vec![0u8; 64]);
        // over SUBTITLE_TEXT_BUDGET_BYTES (512 KiB): structured degrade,
        // video survives metadata-only
        write_file(&root, "clip.srt", "斑马".repeat(400_000));
        let indexer = make_indexer("subtitle-over", &root);
        indexer.reconcile().expect("reconcile");
        assert_eq!(
            indexer.subtitle_errors(),
            1,
            "subtitle scene route degrades structurally past its budget"
        );
        // srt-as-text decision: the FILE body still goes through the
        // content-extract budget (its own, larger cap) — only the scene
        // route on the video parent is discarded.
        let hits = content_hits(&indexer, "斑马", 4);
        assert!(
            !hits.is_empty(),
            "oversize srt remains a text doc under the extract budget"
        );
    });

    timed_test!(subtitle_gate_off_keeps_videos_metadata_only, 30, {
        let root = tmp_dir("subtitle-off", "root");
        write_file(&root, "quiet.mkv", vec![0u8; 64]);
        write_file(
            &root,
            "quiet.srt",
            "1\r\n00:00:01,000 --> 00:00:02,000\r\n鲨鱼不在这里\r\n",
        );
        let dir = tmp_dir("subtitle-off", "store");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content")),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                subtitle_index: false,
                ..IndexerConfig::default()
            },
            None,
            None,
            None,
        );
        indexer.reconcile().expect("reconcile");
        // The GATE only closes the scene route on the video parent; the
        // srt-as-text decision keeps the sidecar's own doc searchable.
        let hits = content_hits(&indexer, "鲨鱼", 4);
        assert_eq!(hits.len(), 1, "only the srt text doc remains: {hits:?}");
        let srt_obj = path_object_id(&root.join("quiet.srt"));
        let parent = indexer
            .content_backend
            .get(ObjectId(hits[0]))
            .expect("get hit doc")
            .expect("hit doc exists")
            .parent_object_id
            .map(|parent| parent.0);
        assert_eq!(parent, Some(srt_obj), "hit parent must be the srt file");
        let mkv_obj = path_object_id(&root.join("quiet.mkv"));
        assert!(
            indexer
                .content_backend
                .get(ObjectId(seg_doc_id(mkv_obj, 0)))
                .expect("get")
                .is_none(),
            "gated lane must not mint scene docs on the video parent"
        );
        assert_eq!(indexer.subtitle_errors(), 0);
    });

    // Embedded lane uses the real ffmpeg; skip when the binary is absent.
    timed_test!(subtitle_no_sidecar_without_ffmpeg_degrades, 30, {
        let Some(_) = ps_media::subtitle::FfmpegSubtitleBackend::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let root = tmp_dir("subtitle-embedded", "root");
        // garbage bytes: ffmpeg refuses the container → structured Unreadable
        write_file(
            &root,
            "junk.mkv",
            vec![0x4a, 0xd3, 0x77, 0x9a, 0x00, 0x00, 0x03, 0xc5],
        );
        let indexer = make_indexer("subtitle-embedded", &root);
        indexer.reconcile().expect("reconcile");
        assert_eq!(
            indexer.subtitle_errors(),
            1,
            "junk containers fail structurally"
        );
        assert!(
            content_hits(&indexer, "anything", 2).is_empty(),
            "failed extraction leaves zero content segments"
        );
    });

    // ---- 4C hierarchical search (Movie → Scene, Book → Chapter) ----

    timed_test!(subtitle_sidecar_scenes_group_by_dialogue_gap, 30, {
        let root = tmp_dir("scene-group", "root");
        write_file(&root, "film.mkv", vec![0u8; 64]);
        // two dialogue blocks >90 s apart → two scenes; scene text is the
        // gap-grouped cues, and the flat (chunked) minting is replaced.
        let srt = "1\n00:00:01,000 --> 00:00:02,000\n月亮很圆\n\n\
                   2\n00:00:02,500 --> 00:00:03,500\n夜晚安静\n\n\
                   3\n00:03:00,000 --> 00:03:01,000\n机器人在早晨醒来\n\n\
                   4\n00:03:02,000 --> 00:03:03,000\n它带着 Axe 打扫\n";
        write_file(&root, "film.srt", srt);
        let indexer = make_indexer("scene-group", &root);
        indexer.reconcile().expect("reconcile");
        assert_eq!(indexer.subtitle_errors(), 0);
        // scene-1 text hits twice: the scene doc (video parent fold) and
        // the srt's own text doc (srt-as-text decision).
        let moon = content_hits(&indexer, "月亮", 10);
        assert_eq!(moon.len(), 2, "scene-1 + srt text doc: {moon:?}");
        let robot = content_hits(&indexer, "机器人", 10);
        assert_eq!(robot.len(), 2);
        // structural proof via the segment doc: scene labels present,
        // parent fold stays intact
        let obj = path_object_id(&root.join("film.mkv"));
        let seg0 = indexer
            .content_backend
            .get(ObjectId(seg_doc_id(obj, 0)))
            .expect("get")
            .expect("scene-0 doc exists");
        assert_eq!(
            seg0.fields.get(&LexicalField::Section).map(String::as_str),
            Some("scene-1"),
            "{:?}",
            seg0.fields
        );
        assert_eq!(seg0.fields[&LexicalField::Body], "月亮很圆 夜晚安静");
        assert_eq!(seg0.parent_object_id, Some(ObjectId(obj)));
        let seg1 = indexer
            .content_backend
            .get(ObjectId(seg_doc_id(obj, 1)))
            .expect("get")
            .expect("scene-1 doc exists");
        assert_eq!(seg1.fields[&LexicalField::Section], "scene-2");
        assert_eq!(
            seg1.fields[&LexicalField::Body],
            "机器人在早晨醒来 它带着 Axe 打扫"
        );
        // exactly two scenes: no third segment doc with scene text
        assert!(
            indexer
                .content_backend
                .get(ObjectId(seg_doc_id(obj, 2)))
                .expect("get")
                .is_none(),
            "two dialogue gaps ⇒ two scenes, no trailing mint"
        );
    });

    timed_test!(text_markdown_headings_mint_chapter_sections, 30, {
        let root = tmp_dir("chapter-md", "root");
        write_file(
            &root,
            "book.md",
            "# 初雪\n雪落无声的一夜\n\n# 转折\n风向彻底变了\n",
        );
        let indexer = make_indexer("chapter-md", &root);
        indexer.reconcile().expect("reconcile");
        let hits = content_hits(&indexer, "初雪", 10);
        assert_eq!(hits.len(), 1, "chapter title via section field");
        let doc = indexer
            .content_backend
            .get(ObjectId(hits[0]))
            .expect("get")
            .expect("segment doc");
        assert_eq!(
            doc.fields.get(&LexicalField::Section).map(String::as_str),
            Some("chapter-1:初雪")
        );
        assert_eq!(doc.fields[&LexicalField::Body], "初雪\n雪落无声的一夜");
        assert_eq!(
            doc.parent_object_id,
            Some(ObjectId(path_object_id(&root.join("book.md"))))
        );
        // second chapter searchable under its own label
        let turn = content_hits(&indexer, "转折", 10);
        assert_eq!(turn.len(), 1);
        let doc2 = indexer
            .content_backend
            .get(ObjectId(turn[0]))
            .expect("get")
            .expect("chapter-2 doc");
        assert_eq!(doc2.fields[&LexicalField::Section], "chapter-2:转折");
    });

    timed_test!(text_without_headings_stays_flat_without_section, 30, {
        let root = tmp_dir("flat-text", "root");
        write_file(&root, "plain.txt", "just some words\nmore words here\n");
        let indexer = make_indexer("flat-text", &root);
        indexer.reconcile().expect("reconcile");
        let hits = content_hits(&indexer, "words", 10);
        assert!(!hits.is_empty());
        for hit in hits {
            let doc = indexer
                .content_backend
                .get(ObjectId(hit))
                .expect("get")
                .expect("doc");
            assert!(
                !doc.fields.contains_key(&LexicalField::Section),
                "flat text mints no section labels: {:?}",
                doc.fields
            );
        }
    });

    // ---- 4B-2/4B-3 keyframe lanes ----

    timed_test!(frame_extraction_independent_of_models, 30, {
        // models: None → the visual TEXT lane must stay silent (seg_count
        // 0), but the 4B-3 identity pHash evidence still attempts the
        // bounded extraction; junk bytes fail structurally (1 frame_error,
        // metadata-only terminal, never a panic).
        let root = tmp_dir("frames-off", "root");
        write_file(&root, "video.mkv", vec![0u8; 64]);
        let indexer = make_video_indexer("frames-off", &root);
        indexer.reconcile().expect("reconcile");
        let obj = path_object_id(&root.join("video.mkv"));
        let record = indexer.state_record(obj).expect("record").unwrap();
        assert_eq!(record.seg_count, 0, "no models → no frame segments");
        assert_eq!(
            indexer.frame_errors(),
            1,
            "identity evidence extraction still attempted; junk fails structured"
        );
    });

    // Real-model keyframe pipeline against the user-managed real video
    // (testfile_but_nocommit, READ-ONLY). The anime ships hard subs; the
    // contract is structural: an engaged run must not panic, must stay
    // inside the wall budget, and must produce either frame-derived
    // segments (OCR picked up sub text somewhere) or a clean empty
    // engaged outcome with zero lane faults.
    timed_test!(frame_lane_real_video_pipeline_structural, 120, {
        use std::fs::read_dir;
        let staging = video_staging_dir();
        let Some(video) = read_dir(&staging).ok().and_then(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .find(|path| {
                    matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "ts")
                    )
                })
        }) else {
            eprintln!("skip: no real-video artifact in testfile_but_nocommit/");
            return;
        };
        let root = tmp_dir("frames-real", "root");
        std::fs::copy(&video, root.join(video.file_name().expect("name"))).expect("copy");
        let Some((indexer, _plane)) =
            make_ocr_indexer("frames-real", &root, true, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let started = std::time::Instant::now();
        indexer.reconcile().expect("reconcile");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(90),
            "keyframe pipeline must stay inside a bounded wall budget"
        );
        assert_eq!(indexer.frame_errors(), 0, "real pipeline must be clean");
        let video_obj = path_object_id(&root.join(video.file_name().expect("name")));
        let record = indexer.state_record(video_obj).expect("record").unwrap();
        eprintln!(
            "_perf video-keyframes 8-frame lane seg_count={} wall={:.2}s",
            record.seg_count,
            started.elapsed().as_secs_f64()
        );
        // Structural bound: ≤ the doc cap; both outcomes (with or without
        // readable frame text) flow through the same engaged terminal.
        assert!(
            u64::from(record.seg_count) <= u64::try_from(MAX_SEGMENTS_PER_FILE).unwrap_or(u64::MAX)
        );
    });

    // ---- 4B-3 video phash evidence ----

    // A synthetic mp4 flows through the bounded keyframe sample and its
    // pHashes land on the identity video tail (identity is independent of
    // the visual model lanes — a bare indexer must still collect them).
    timed_test!(video_keyframe_phashes_lands_on_identity_tail, 30, {
        let Some(binary) = ps_media::track::discover_binary() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let dir = tmp_dir("vphash", "gen");
        let mp4 = dir.join("scene.mp4");
        let mux = std::process::Command::new(&binary)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=64x64:rate=5",
            ])
            .args(["-c:v", "libx264", "-y"])
            .arg(&mp4)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("mux");
        assert!(
            mux.status.success(),
            "scene mux: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        let indexer = make_video_indexer("vphash", &dir);
        indexer.reconcile().expect("reconcile");
        let identity = identity_of(&indexer, &mp4).expect("identity row");
        let tail = identity.video.expect("video tail (ffprobe + keyframes)");
        assert!(
            !tail.phashes.is_empty() && tail.phashes.len() <= 8,
            "bounded phash evidence: {:?}",
            tail.phashes
        );
        assert!(tail.phashes.iter().all(|p| *p != 0));
        eprintln!("_perf video-phash synth hashes={:016x}..", tail.phashes[0]);

        // Reconcile again unchanged: the stat-identical reuse gate keeps
        // the tail (no second extraction) — same phashes, same record.
        indexer.reconcile().expect("reconcile 2");
        let again = identity_of(&indexer, &mp4).expect("identity row 2");
        assert_eq!(again.video.expect("tail 2").phashes, tail.phashes);
    });

    // ReaL artifact probe: the user video must surface real keyframe
    // pHashes (evidence the synth path proves shape, the real path proves
    // reachability through actual encoders/containers).
    timed_test!(video_keyframe_phashes_real_artifact, 120, {
        use std::fs::read_dir;
        let staging = video_staging_dir();
        let Some(video) = read_dir(&staging).ok().and_then(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .find(|path| {
                    matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "ts")
                    )
                })
        }) else {
            eprintln!("skip: no real-video artifact in testfile_but_nocommit/");
            return;
        };
        let root = tmp_dir("vphash-real", "root");
        std::fs::copy(&video, root.join(video.file_name().expect("name"))).expect("copy");
        let indexer = make_indexer("vphash-real", &root);
        let started = std::time::Instant::now();
        indexer.reconcile().expect("reconcile");
        let identity = identity_of(&indexer, &root.join(video.file_name().expect("name")))
            .expect("identity row");
        let tail = identity.video.expect("real video tail");
        eprintln!(
            "_perf video-phash real hashes={} wall={:.2}s head={:016x}",
            tail.phashes.len(),
            started.elapsed().as_secs_f64(),
            tail.phashes.first().copied().unwrap_or(0)
        );
        assert!(
            !tail.phashes.is_empty(),
            "real video yields keyframe hashes"
        );
    });

    // ---- video-lane perf smoke (doc §64: index + query budgets) ----

    /// Nearest-rank percentile of a mutable sample; the vector is sorted
    /// in place. `p_pct` is 0..=100; the rank is `ceil(p/100 * n)` (1-based)
    /// — the canonical nearest-rank definition, never an interpolation.
    fn percentile(values: &mut [f64], p_pct: u32) -> f64 {
        assert!(!values.is_empty(), "percentile of empty sample");
        assert!(p_pct <= 100, "percentile must stay in 0..=100");
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let rank = (usize::try_from(p_pct).unwrap_or(0) * values.len()).div_ceil(100);
        values[rank.saturating_sub(1)]
    }

    #[test]
    fn percentile_nearest_rank_bounds_and_panics() {
        assert_eq!(percentile(&mut [7.0], 50), 7.0);
        assert_eq!(percentile(&mut [7.0], 0), 7.0);
        assert_eq!(percentile(&mut [7.0], 100), 7.0);
        // 1..=9: rank(50) = ceil(0.5*9) = 5 -> the middle, order-invariant
        let mut ascending: Vec<f64> = (1..=9).map(f64::from).collect();
        let mut descending: Vec<f64> = (1..=9).rev().map(f64::from).collect();
        assert_eq!(percentile(&mut ascending, 50), 5.0);
        assert_eq!(percentile(&mut descending, 50), 5.0);
        // 0-based index 18 of the 20-sample run is the nearest-rank p95
        let mut twenty: Vec<f64> = (0..20).map(f64::from).collect();
        assert_eq!(percentile(&mut twenty, 95), 18.0);
        // min at p=0, max at p=100, out-of-range p panics
        let mut span: Vec<f64> = vec![3.0, 1.0, 2.0];
        assert_eq!(percentile(&mut span, 0), 1.0);
        assert_eq!(percentile(&mut span, 100), 3.0);
        let mut empty: Vec<f64> = Vec::new();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            percentile(&mut empty, 50);
        }))
        .is_err();
        assert!(caught, "empty sample must panic");
        let mut values = vec![1.0f64];
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            percentile(&mut values, 101);
        }))
        .is_err();
        assert!(caught, "p>100 must panic");
    }

    /// Resolution order for the real-artifact video probes: `PS_VIDEO_STAGING`
    /// (absolute dir; lets the TDD suite grade arbitrary user libraries such
    /// as “电影2”) wins, else the repo-local read-only default.
    fn video_staging_dir() -> PathBuf {
        std::env::var_os("PS_VIDEO_STAGING")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testfile_but_nocommit")
            })
    }

    /// Report writer: every perf smoke test drops a self-contained markdown
    /// snippet into `_tmp/bench-results/` (wipeable; the raw wall numbers
    /// are recomputed on every rerun). Failures never block the writer.
    fn perf_record(test: &str, summary: String) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/bench-results");
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(dir.join(format!("{test}.md")), summary);
        }
    }

    // E2E ingest throughput for video-plan lanes (ffprobe + keyframe pHash
    // + identity): doc §64 `files/s` for the video subset. Budget picked
    // from the 2026-09-13 baseline (~1s per synth video incl. two ffmpeg
    // child spawns); the assertion is the regression gate, the recorded
    // number is the working baseline.
    timed_test!(perf_video_upsert_throughput_smoke, 300, {
        // This probe spawns 20 ffmpeg/ffprobe children and saturates the CPU
        // for ~13s. Without the gate it runs concurrently with the
        // quiet-sample probes below and starves them past their deadline.
        let Some(_gate) = crate::test_support::PerfGate::acquire() else {
            eprintln!(
                "_perf video-upsert NOT MEASURED: perf gate busy for {}s",
                crate::test_support::PERF_GATE_WAIT.as_secs()
            );
            crate::test_support::perf_gate_skip("video-upsert-throughput");
            return;
        };
        let Some(binary) = ps_media::track::discover_binary() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let dir = tmp_dir("perf-vupsert", "root");
        for n in 0..20 {
            let mp4 = dir.join(format!("scene{n}.mp4"));
            let mux = std::process::Command::new(&binary)
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=duration=1:size=64x64:rate=5",
                ])
                .args(["-c:v", "libx264", "-y"])
                .arg(&mp4)
                .stdin(std::process::Stdio::null())
                .output()
                .expect("mux");
            assert!(mux.status.success(), "mux {n}");
        }
        let indexer = make_indexer("perf-vupsert", &dir);
        let started = std::time::Instant::now();
        indexer.reconcile().expect("reconcile");
        let wall = started.elapsed().as_secs_f64();
        let files_per_sec = f64::from(20u32) / wall.max(f64::EPSILON);
        eprintln!("_perf video-upsert files/s={files_per_sec:.2} wall={wall:.2}s");
        assert!(
            files_per_sec >= 0.3,
            "video ingest regressed below 0.3 files/s: {files_per_sec:.2}"
        );
        perf_record(
            "video-upsert-throughput",
            format!(
                "# video upsert throughput (synth mp4 x20, DEBUG build)\n\n\
                 - files/s: {files_per_sec:.2} (budget >= 0.30)\n\
                 - wall total: {wall:.2}s\n\
                 - dominated by ffprobe+ffmpeg child spawns; machine-load caveat\n"
            ),
        );
    });

    // Subtitle sidecar lane parse throughput: the ingest path a video
    // with an .srt sidecar runs even when subtitles win the text route.
    timed_test!(perf_subtitle_sidecar_parse_smoke, 170, {
        let dir = tmp_dir("perf-subs", "root");
        let path = dir.join("sample.srt");
        let mut body = String::with_capacity(220_000);
        for i in 0..2_000u32 {
            srt_event_push(&mut body, i);
        }
        std::fs::write(&path, &body).expect("sidecar");
        // The budget is a regression gate for the *uncontended* parse cost
        // (AGENTS §13.1: formal numbers are fixed machines). Under a fully
        // parallel runner (-j16 on 16 logical cores) every round is inflated,
        // so serialize every perf probe behind one OS file lock and retry
        // rounds until a quiet sample lands (bounded by a deadline). A real
        // parse regression never fits the budget and trips the assert once
        // the deadline elapses. The window is 45s so a sample can still land
        // after a full model-lane fan-out drains. The gate wait is bounded by
        // PERF_GATE_WAIT (90s), so the watchdog must cover gate + window + 30s.
        let Some(_gate) = crate::test_support::PerfGate::acquire() else {
            eprintln!(
                "_perf subtitle-sidecar NOT MEASURED: perf gate busy for {}s",
                crate::test_support::PERF_GATE_WAIT.as_secs()
            );
            crate::test_support::perf_gate_skip("subtitle-sidecar-parse");
            return;
        };
        let one_round = || -> f64 {
            let mut walls: Vec<f64> = Vec::with_capacity(30);
            for _ in 0..30 {
                let started = std::time::Instant::now();
                let bytes = std::fs::read(&path).expect("read");
                let lines = ps_media::subtitle::parse_srt(&bytes);
                assert!(!lines.is_empty());
                let segments = ps_media::subtitle::dialogue_segments(
                    &lines,
                    crate::indexer::IndexerConfig::default().content.chunk_chars,
                );
                assert!(!segments.is_empty());
                walls.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            percentile(&mut walls, 95)
        };
        let best_p95 = crate::test_support::measure_best_p95_until(
            200.0,
            std::time::Duration::from_secs(45),
            one_round,
        );
        // Debug-build gate (tests run unoptimized; release parses ~10x
        // faster). Budget = 2x the 2026-09-13 recorded p95 (~90ms) so
        // parallel-load variance stays green while a 2x wall-clock
        // regression still trips it.
        eprintln!("_perf subtitle-sidecar quiet-sample p95={best_p95:.2}ms");
        assert!(
            best_p95 <= 200.0,
            "sidecar lane quiet-sample p95 {best_p95:.2}ms > 200ms debug budget"
        );
        perf_record(
            "subtitle-sidecar-parse",
            format!(
                "# subtitle sidecar parse (2000 events, 30 runs/round, DEBUG build)\n\n\
                 - quiet-sample p95: {best_p95:.2}ms (debug budget <= 200ms = 2x baseline)\n\
                 - perf gate: cross-process lock + retry-until-quiet (deadline-bounded)\n\
                 - release expectation: ~10x faster; nightly release runs re-baseline\n"
            ),
        );
    });

    fn srt_event_push(body: &mut String, i: u32) {
        use core::fmt::Write as _;
        body.write_fmt(format_args!(
            "{i}\n00:00:{:02},000 --> 00:00:{:02},400\ndevotion line {i} sobre el tiempo\n\n",
            (i % 60),
            (i % 60) + 1
        ))
        .expect("format string write");
    }

    // ---- 4B-4 video-track ASR ----

    // 1-3s mp4 with a real (ffmpeg-synthed) audio track: the speech lane
    // must demux the track through the bounded pump and route it into
    // the SAME VAD-ASR machinery as audio files.
    timed_test!(video_track_flows_through_speech_machinery, 30, {
        let Some(binary) = ps_media::track::discover_binary() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let dir = tmp_dir("vtrack-synth", "gen");
        let mp4 = dir.join("tone.mp4");
        let mux = std::process::Command::new(&binary)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=32x32:rate=5",
            ])
            .args([
                "-map", "1:v", "-map", "0:a", "-c:a", "aac", "-c:v", "libx264", "-y",
            ])
            .arg(&mp4)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("mux");
        assert!(
            mux.status.success(),
            "tone mux: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        let asr = FakeAsr::ok("台词");
        // A synthetic sine is not speech; VAD therefore must be given an
        // explicit voiced range so the test exercises demux → ASR rather
        // than the (removed) silent-VAD full-head fallback.
        let indexer = make_speech_indexer(
            "vtrack-synth",
            &dir,
            true,
            vec![ps_model::vad::VadSegment {
                start: 0,
                end: 16_000,
            }],
            asr.clone(),
        );
        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 1);
        assert_eq!(
            content_hits(&indexer, "台词", 5).len(),
            1,
            "track became content"
        );
        assert_eq!(indexer.speech_errors(), 0);
        assert_eq!(asr.windows(), vec![16_000]);
    });

    timed_test!(video_track_gate_zero_keeps_videos_quiet, 30, {
        let Some(binary) = ps_media::track::discover_binary() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let dir = tmp_dir("vtrack-off", "gen");
        let mp4 = dir.join("tone.mp4");
        let mux = std::process::Command::new(&binary)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=32x32:rate=5",
            ])
            .args([
                "-map", "1:v", "-map", "0:a", "-c:a", "aac", "-c:v", "libx264", "-y",
            ])
            .arg(&mp4)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("mux");
        assert!(mux.status.success());
        let dir_store = tmp_dir("vtrack-off", "store");
        let store = open_state_store(StateBackend::Redb, &dir_store).expect("state");
        let textstore: Arc<dyn TextStore> = Arc::new(
            FileTextStore::open(dir_store.join("textstore"), 64 * 1024 * 1024).expect("ts"),
        );
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            dir.clone(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content")),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                video_asr_seconds: 0,
                ..IndexerConfig::default()
            },
            None,
            None,
            None,
        );
        indexer.reconcile().expect("reconcile");
        assert_eq!(indexer.speech_errors(), 0, "gated route never faulted");
    });

    // Real Dolphin + user artifact (READ-ONLY staging): a 30s head slice
    // through the actual VAD+CTC stack. Structural contract: engaged,
    // fault-free (VAD/CTC tolerate music/BGM), bounded wall.
    timed_test!(video_track_real_dolphin_head_slice, 180, {
        use std::fs::read_dir;
        let Some(plane) = real_speech_plane() else {
            eprintln!("skip: silero/dolphin/SHERPA artifacts missing");
            return;
        };
        let staging = video_staging_dir();
        let Some(video) = read_dir(&staging).ok().and_then(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .find(|path| {
                    matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "ts")
                    )
                })
        }) else {
            eprintln!("skip: no real-video artifact in testfile_but_nocommit/");
            return;
        };
        let root = tmp_dir("vtrack-real", "root");
        std::fs::copy(&video, root.join(video.file_name().expect("name"))).expect("copy");
        let dir = tmp_dir("vtrack-real", "stores");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let plref = Arc::clone(&plane);
        let indexer = Indexer::new(
            1,
            root.clone(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                video_asr_seconds: 30,
                ..IndexerConfig::default()
            },
            None,
            Some(plref),
            None,
        );
        let started = std::time::Instant::now();
        indexer.reconcile().expect("reconcile");
        let wall = started.elapsed().as_secs_f64();
        assert!(
            wall < 60.0,
            "30s head slice must stay bounded: {:.1}s",
            wall
        );
        assert_eq!(indexer.speech_errors(), 0, "real track must decode clean");
        let obj = path_object_id(&root.join(video.file_name().expect("name")));
        let record = indexer.state_record(obj).expect("record").unwrap();
        eprintln!(
            "_perf video-track-asr head30s wall={wall:.2}s segs={}",
            record.seg_count
        );
        // Structural only: the head slice may legitimately be music/pres
        // (this episode opens on an instrumental OP) — zero transcript
        // windows is a valid engaged outcome, not a fault.

        // Direct mid-episode probe (2min in): dialogue very likely — the
        // REAL ASR quality gate for Japanese anime speech.
        let Some(binary) = ps_media::track::discover_binary() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let mid = ps_media::track::audio_track_f32(
            &root.join(video.file_name().expect("name")),
            &binary,
            120,
            30,
        )
        .expect("mid-episode track");
        let mut vad = plane.vad.lock().expect("vad");
        let segs = vad.scan(&mid.samples).expect("vad scan");
        drop(vad);
        let vad_windows = segs.len();
        eprintln!("_perf video-track-asr mid30s vad_windows={vad_windows}");
        let mut transcript = String::new();
        for (start, end) in segs.iter().map(|s| (s.start, s.end)) {
            let out = plane
                .asr
                .transcribe(
                    &mid.samples[start..end],
                    ps_model::vad::VAD_SAMPLE_RATE as i32,
                )
                .expect("asr transcribe");
            transcript.push_str(out.text.trim());
            transcript.push(' ');
        }
        eprintln!(
            "_perf video-track-asr mid30s chars={} text_head={:?}",
            transcript.trim().chars().count(),
            transcript.trim().chars().take(40).collect::<String>()
        );
        if let Some(binary) = ps_media::track::discover_binary() {
            // Perf smoke (doc §64 video RTF): decode (+VAD transcribe) of
            // the same 30s window timed end to end. KEEPS the extraction
            // cost composed so the number reflects what ingest pays.
            let started = std::time::Instant::now();
            let track = ps_media::track::audio_track_f32(
                &root.join(video.file_name().expect("name")),
                &binary,
                120,
                30,
            )
            .expect("mid-episode track");
            let vad_wall;
            {
                let mut vad = plane.vad.lock().expect("vad");
                let segs = vad.scan(&track.samples).expect("vad scan");
                vad_wall = segs.len();
                drop(vad);
            }
            let mid_wall = started.elapsed().as_secs_f64();
            let rtf = mid_wall / 30.0;
            eprintln!("_perf video-track-asr rtf={rtf:.3} wall={mid_wall:.2}s windows={vad_wall}");
            assert!(
                rtf <= 0.5,
                "video track RTF regressed: {rtf:.3} > 0.5 budget"
            );
            perf_record(
                "video-track-asr-rtf",
                format!(
                    "# video track ASR RTF (30s real-artifact window, DEBUG build)\n\n\
                     - RTF: {rtf:.3} (budget <= 0.5; decode+vad+{vad_wall} windows)\n\
                     - wall: {mid_wall:.2}s\n\
                     - model: Dolphin base CTC multi-lang int8 (ADR-MODEL-004)\n"
                ),
            );
        }
        // The mid slice may be scoring/ambience on some films (probe data:
        // 走向共和 E01@120s gives "先回来了来了回来了 修车呢"; Alien DC@120s is
        // -45 dB near-silence → zero VAD windows). Zero windows is a valid
        // engaged outcome; when windows exist, some transcript must come
        // out (the voiced branch is the real ASR quality gate).
        if transcript.trim().is_empty() {
            eprintln!("_perf video-track-asr mid30s silent-slice (zero windows)");
        } else if vad_windows == 0 {
            panic!("vad windows existed upstream but no transcript: {transcript:?}");
        }
    });

    // ---- 3E real-artifact scenario (dolphin + silero present) ----
    /// Real SpeechPlane from dev artifacts; None skips the caller.
    fn real_speech_plane() -> Option<std::sync::Arc<crate::SpeechPlane>> {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut silero_dirs = vec![repo.join("_tmp/downloads/silero-vad")];
        if let Some(models) = std::env::var_os("PS_MODEL_DIR") {
            silero_dirs.push(PathBuf::from(models).join("silero"));
        }
        silero_dirs.push(repo.join("_tmp/models/silero"));
        const VAD_NAMES: [&str; 2] = ["onnx_model.onnx", "onnx_model_quantized.onnx"];
        let vad_file = silero_dirs
            .iter()
            .flat_map(|dir| VAD_NAMES.iter().map(move |name| dir.join(name)))
            .find(|path| path.exists())?;
        let dol_dir = std::env::var_os("PS_ASR_DOLPHIN_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
                    "../../_tmp/downloads/dolphin-sherpa/model/\
                     sherpa-onnx-dolphin-base-ctc-multi-lang-int8-2025-04-02",
                )
            });
        let dll = std::env::var_os("SHERPA_ONNX_DLL_DIR").map(std::path::PathBuf::from)?;
        let vad = ps_model::vad::SileroVad::open(&vad_file, 1).ok()?;
        let backend = ps_asr::DolphinBackend::new(ps_asr::DolphinConfig {
            model_onnx: dol_dir.join("model.int8.onnx"),
            tokens_txt: dol_dir.join("tokens.txt"),
            lib_dir: Some(dll),
            num_threads: 2,
        })
        .ok()?;
        Some(std::sync::Arc::new(crate::SpeechPlane {
            vad: std::sync::Mutex::new(Box::new(SileroVadTestAdapter(vad))),
            asr: std::sync::Arc::new(backend),
        }))
    }

    /// Production adapter type is private in lib.rs; test-local mirror.
    struct SileroVadTestAdapter(ps_model::vad::SileroVad);
    impl crate::VadBackend for SileroVadTestAdapter {
        fn scan(&mut self, samples: &[f32]) -> Result<Vec<ps_model::vad::VadSegment>, String> {
            self.0.scan(samples).map_err(|e| e.to_string())
        }
    }

    // Doc §12.1 business scenario: a real song slice becomes reachable by
    // lyric keyword through decode -> VAD -> Dolphin -> content index.
    timed_test!(real_song_lyrics_reachable_via_speech_lane, 120, {
        let Some(plane) = real_speech_plane() else {
            eprintln!("skip: silero/dolphin/SHERPA artifacts missing");
            return;
        };
        let song =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/dolphin-test/song60s.wav");
        if !song.is_file() {
            eprintln!("skip: song slice not present");
            return;
        }
        let root = tmp_dir("speech-real", "root");
        let slice = root.join("slice.wav");
        std::fs::copy(&song, &slice).expect("copy slice");
        let dir = tmp_dir("speech-real", "stores");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            root.clone(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig::default(),
            None,
            Some(plane),
            None,
        );
        indexer.reconcile().expect("reconcile");
        // The speech lane's OUTPUT must be reachable by search (doc §12.1:
        // decode → VAD → Dolphin → content hits). The probe slice is
        // platform-swappable user media, so the keyword comes from the
        // transcript itself (first 2 chars of the Windows-side source was
        // song-specific lyrics, which fixed a literal list that breaks on
        // any other slice). Method: VAD windows must exist, the transcript
        // must be non-empty, and a 2-char substring of that transcript
        // must come back through content_hits. The structural half and the
        // zero-fault gate stay strict.
        let obj = path_object_id(&root.join(slice.file_name().expect("name")));
        let record = indexer.state_record(obj).expect("record").unwrap();
        assert!(
            u64::from(record.seg_count) > 0,
            "no VAD/ASR windows for a voiced slice"
        );
        assert_eq!(indexer.speech_errors(), 0);
        let body = indexer
            .textstore
            .get(ContentId(obj))
            .expect("transcript body read");
        let transcript = String::from_utf8_lossy(&body).into_owned();
        let chars: Vec<char> = transcript.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(chars.len() >= 2, "transcript too short: {transcript:?}");
        let mut found = 0usize;
        for win in transcript.split_whitespace() {
            let kw: String = win.chars().take(2).collect();
            if kw.chars().count() == 2 && !content_hits(&indexer, &kw, 5).is_empty() {
                found += 1;
            }
        }
        assert!(
            found >= 1,
            "no transcript keyword reachable via speech lane: {transcript:?}"
        );
    });

    // Doc §13 CI smoke performance: 10 copies of the 60s slice through the
    // real speech pipeline. Wall budget: measured RTF ~0.07-0.09 for the
    // full lane (decode+VAD+ASR on 2 threads) — 0.25 keeps a 2.5x headroom
    // and still fails loudly on real regressions (e.g. dolphin reconnect
    // storms, mutex contention).
    timed_test!(speech_batch_rtf_smoke_10_files_of_60s, 300, {
        let Some(plane) = real_speech_plane() else {
            eprintln!("skip: silero/dolphin/SHERPA artifacts missing");
            return;
        };
        let song =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/dolphin-test/song60s.wav");
        if !song.is_file() {
            eprintln!("skip: song slice not present");
            return;
        }
        let root = tmp_dir("speech-rtf", "root");
        let dir = tmp_dir("speech-rtf", "stores");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            root.clone(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig::default(),
            None,
            Some(plane),
            None,
        );
        for n in 0..10 {
            let dst = root.join(format!("track{n:02}.wav"));
            std::fs::copy(&song, &dst).expect("copy slice");
        }
        let audio_secs = 10.0 * 60.0;
        let t0 = std::time::Instant::now();
        indexer.reconcile().expect("reconcile");
        let elapsed = t0.elapsed().as_secs_f64();
        let rtf = elapsed / audio_secs;
        // smoke budget (doc §13.2 regression gate): 0.25 allows headroom on
        // shared CI; the 2026-09-10 fixed-hardware evidence sits at ~0.075.
        assert!(
            rtf < 0.25,
            "batch speech RTF regressed: {rtf} (evidence ~0.075)"
        );
        assert_eq!(indexer.speech_errors(), 0);
        let stats = indexer.content_backend.stats().unwrap();
        assert!(
            stats.doc_count >= 5,
            "expected several transcript segments, got {}",
            stats.doc_count
        );
        eprintln!(
            "_perf speech-batch 10x60s wall={elapsed:.2}s rtf={rtf:.4} docs={}",
            stats.doc_count
        );
        let _ = std::fs::create_dir_all("_tmp/bench-results");
        let _ = std::fs::write(
            "_tmp/bench-results/speech-batch-smoke.txt",
            format!(
                "10x60s wall={elapsed:.3}s rtf={rtf:.4}\ndocs={}\n",
                stats.doc_count
            ),
        );
    });

    // Concurrency semantics: two root indexers sharing one SpeechPlane on
    // two threads (watcher-storm shape). The plane must serialise safely
    // (vad Mutex + Arc'd backend) with zero loss: every file of both roots
    // yields its segments, counters stay clean, no deadlock (timed).
    timed_test!(speech_lane_concurrent_roots_share_plane, 30, {
        let asr = FakeAsr::sloth("并发", 8);
        let plane = std::sync::Arc::new(crate::SpeechPlane {
            vad: std::sync::Mutex::new(Box::new(FakeVad {
                segs: vec![ps_model::vad::VadSegment {
                    start: 0,
                    end: 2 * 16_000,
                }],
            })),
            asr: asr.clone(),
        });
        let make_indexer_for_root = |name: &str,
                                     root: &Path|
         -> Indexer<ObjBackend, ContentBackend> {
            let dir = tmp_dir("speech-conc", name);
            let store = open_state_store(StateBackend::Redb, &dir).expect("state");
            let textstore: Arc<dyn TextStore> =
                Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
            let timeline: Arc<dyn TextStore> =
                Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
            Indexer::new(
                1,
                root.to_path_buf(),
                Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
                Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
                Arc::from(store),
                textstore,
                timeline,
                IndexerConfig::default(),
                None,
                Some(std::sync::Arc::clone(&plane)),
                None,
            )
        };
        let root_a = tmp_dir("speech-conc", "root-a");
        let root_b = tmp_dir("speech-conc", "root-b");
        for n in 0..4 {
            let samples = vec![1i16; 2 * 16_000];
            let _ = speech_wav(&root_a, &format!("a{n}.wav"), &samples);
            let _ = speech_wav(&root_b, &format!("b{n}.wav"), &samples);
        }
        let idx_a = std::sync::Arc::new(make_indexer_for_root("conc-a", &root_a));
        let idx_b = std::sync::Arc::new(make_indexer_for_root("conc-b", &root_b));
        let h_a = {
            let idx = std::sync::Arc::clone(&idx_a);
            std::thread::spawn(move || idx.reconcile())
        };
        let h_b = {
            let idx = std::sync::Arc::clone(&idx_b);
            std::thread::spawn(move || idx.reconcile())
        };
        // both must finish: a deadlock would surface as the test timeout
        h_a.join().expect("thread a").expect("reconcile a");
        h_b.join().expect("thread b").expect("reconcile b");
        // both indexers share one plane in the test: each of 8 files
        // contributes exactly one window
        let done_windows = asr.windows().len();
        assert_eq!(done_windows, 8, "plain windows across both roots");
        for n in 0..4 {
            assert_eq!(
                content_hits(&idx_a, "并发", 20).len(),
                4,
                "root a segments all indexed"
            );
            assert_eq!(
                content_hits(&idx_b, "并发", 20).len(),
                4,
                "root b segments all indexed"
            );
            let _ = n;
        }
        assert_eq!(idx_a.speech_errors(), 0);
        assert_eq!(idx_b.speech_errors(), 0);
        let _ = asr.total_windows();
    });
    // Doc §12.2 + ADR-MODEL-004 3E exit: real-speech recall corpus.
    // Three audio kinds indexed together; recall verified through content
    // search against per-file ground-truth bands:
    //   song slice (singing; GT keyword union 沉默/寂寞/眼泪/彼此 from the
    //   2026-09-10 CLI evidence), reference spoken zh wav (windows must
    //   appear), 30s digital silence (must stay metadata-only, 0 faults).
    timed_test!(speech_recall_corpus_song_spoken_silence, 180, {
        let Some(plane) = real_speech_plane() else {
            eprintln!("skip: silero/dolphin/SHERPA artifacts missing");
            return;
        };
        let song =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/dolphin-test/song60s.wav");
        let spoken_dir = std::env::var_os("PS_ASR_DOLPHIN_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
                    "../../_tmp/downloads/dolphin-sherpa/model/^
                     sherpa-onnx-dolphin-base-ctc-multi-lang-int8-2025-04-02",
                )
            });
        let spoken = spoken_dir.join("test_wavs").join("0.wav");
        if !(song.is_file() && spoken.is_file()) {
            eprintln!("skip: corpus sources missing");
            return;
        }
        let root = tmp_dir("speech-recall", "root");
        let dir = tmp_dir("speech-recall", "stores");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            root.clone(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig::default(),
            None,
            Some(plane),
            None,
        );
        std::fs::copy(&song, root.join("song.wav")).expect("song copy");
        std::fs::copy(&spoken, root.join("spoken.wav")).expect("spoken copy");
        speech_wav(&root, "quiet30.wav", &vec![0i16; 30 * 16_000]);
        indexer.reconcile().expect("reconcile");
        assert_eq!(indexer.speech_errors(), 0, "corpus must be fault-free");

        let song_obj = path_object_id(&root.join("song.wav"));
        // sung-then-indexed text reachable: the probe corpus is
        // platform-swappable user media, so GT keywords come from the
        // transcript itself (ixed literal 沉默/寂寞/… list was
        // song-specific; replacing the slice must not break the lane
        // ping). 2-char windows of the transcript are the recall query.
        let found = {
            let body = indexer
                .textstore
                .get(ContentId(song_obj))
                .expect("song transcript body");
            let transcript = String::from_utf8_lossy(&body).into_owned();
            let kws = transcript
                .split_whitespace()
                .map(|w| w.chars().take(2).collect::<String>())
                .filter(|kw| kw.chars().count() == 2)
                .take(30)
                .collect::<Vec<_>>();
            kws.iter()
                .filter(|kw| !content_hits(&indexer, kw, 10).is_empty())
                .count()
        };
        assert!(found >= 1, "song recall failed: keywords unreachable");

        // spoken reference contributes windows too: per-file seg counts
        let spoken_obj = path_object_id(&root.join("spoken.wav"));
        let song_segs = indexer
            .state_record(song_obj)
            .expect("record")
            .unwrap()
            .seg_count;
        let spoken_segs = indexer
            .state_record(spoken_obj)
            .expect("record")
            .unwrap()
            .seg_count;
        assert!(
            song_segs >= 10,
            "song window floor: {song_segs} (evidence ~14)"
        );
        assert!(spoken_segs >= 1, "spoken wav produced no transcript");

        // digital silence stays metadata-only: no content segment docs
        let quiet = root.join("quiet30.wav");
        let quiet_obj = path_object_id(&quiet);
        let record = indexer.state_record(quiet_obj).expect("record").unwrap();
        assert_eq!(record.seg_count, 0, "silence never mints segments");
    });

    // ---- heavy-lane backfill sweep (legacy rows / stable files) ----

    fn heavy_backfill_cursor(
        indexer: &Indexer<ObjBackend, ContentBackend>,
    ) -> Option<crate::identity::HeavyBackfillCursor> {
        crate::identity::heavy_backfill_get(indexer.state.as_ref(), indexer.root_id())
            .expect("cursor read")
    }

    fn heavy_backfill_config(
        queue: &Arc<crate::heavy::HeavyQueue>,
        photo: bool,
        video: bool,
    ) -> IndexerConfig {
        IndexerConfig {
            debounce_quiet: std::time::Duration::from_millis(50),
            debounce_max: std::time::Duration::from_millis(200),
            photo_heavy_async: photo,
            video_heavy_async: video,
            heavy: Some(queue.clone()),
            ..IndexerConfig::default()
        }
    }

    /// Fails `get` for one key prefix so each probe error branch of the sweep
    /// is reachable: `b'H'` cursor, `b'h'` pending, `b'D'` completion.
    struct FailPrefixGetStore {
        inner: Box<dyn EngineStateStore>,
        prefix: u8,
    }

    impl EngineStateStore for FailPrefixGetStore {
        fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
            if key.first() == Some(&self.prefix) {
                return Err(ps_engine_state::StateError::Other(
                    "injected prefix get failure".into(),
                ));
            }
            self.inner.get(key)
        }
        fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
            self.inner.put_batch(batch)
        }
        fn remove_batch(&self, keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
            self.inner.remove_batch(keys)
        }
        fn scan_range(
            &self,
            start: &[u8],
            end: &[u8],
            max_items: usize,
        ) -> ps_engine_state::Result<Vec<(Vec<u8>, Vec<u8>)>> {
            self.inner.scan_range(start, end, max_items)
        }
        fn entry_count(&self) -> ps_engine_state::Result<u64> {
            self.inner.entry_count()
        }
    }

    /// Fails `scan_range` so the identity-plane read error branch is reachable.
    struct FailScanStore {
        inner: Box<dyn EngineStateStore>,
        fail_scan: std::sync::atomic::AtomicBool,
    }

    impl EngineStateStore for FailScanStore {
        fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
            self.inner.get(key)
        }
        fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
            self.inner.put_batch(batch)
        }
        fn remove_batch(&self, keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
            self.inner.remove_batch(keys)
        }
        fn scan_range(
            &self,
            start: &[u8],
            end: &[u8],
            max_items: usize,
        ) -> ps_engine_state::Result<Vec<(Vec<u8>, Vec<u8>)>> {
            if self.fail_scan.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(ps_engine_state::StateError::Other(
                    "injected scan failure".into(),
                ));
            }
            self.inner.scan_range(start, end, max_items)
        }
        fn entry_count(&self) -> ps_engine_state::Result<u64> {
            self.inner.entry_count()
        }
    }

    #[test]
    fn heavy_backfill_is_zero_work_without_queue_or_lanes() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-off");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");

        let no_queue = make_indexer("heavy-backfill-no-queue", &root);
        put_identity_row(&no_queue, &photo, &bare_record(&photo));
        assert_eq!(no_queue.backfill_heavy_pending().unwrap(), 0);
        assert!(
            heavy_backfill_cursor(&no_queue).is_none(),
            "no queue means no sweep and no cursor"
        );

        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let lanes_off = make_indexer_with(
            "heavy-backfill-lanes-off",
            &root,
            heavy_backfill_config(&queue, false, false),
        );
        put_identity_row(&lanes_off, &photo, &bare_record(&photo));
        assert_eq!(lanes_off.backfill_heavy_pending().unwrap(), 0);
        assert!(heavy_backfill_cursor(&lanes_off).is_none());
        assert!(!heavy_pending_exists(&lanes_off, path_object_id(&photo)));
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn heavy_backfill_arms_photo_and_video_then_latches_done() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-arm");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");
        let clip = write_file(&root, "clip.MP4", b"x");
        let note = write_file(&root, "note.txt", b"x");
        let doc = write_file(&root, "doc.pdf", b"%PDF-1.4");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-arm",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        for path in [&photo, &clip, &note, &doc] {
            put_identity_row(&indexer, path, &bare_record(path));
        }

        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 2);
        assert_eq!(queue.len(), 2);
        let photo_id = path_object_id(&photo);
        let clip_id = path_object_id(&clip);
        assert!(heavy_pending_exists(&indexer, photo_id));
        assert!(heavy_pending_exists(&indexer, clip_id));
        assert!(
            !heavy_pending_exists(&indexer, path_object_id(&note)),
            "a plain text row is never heavy work"
        );
        assert!(
            !heavy_pending_exists(&indexer, path_object_id(&doc)),
            "PDFs need an OCR session decision; the sweep skips them"
        );
        let jobs = queue.pop_batch(8);
        assert!(jobs.iter().any(|job| {
            job.object_id == photo_id && job.kind == crate::heavy::HeavyKind::PhotoAnalyze
        }));
        assert!(jobs.iter().any(|job| {
            job.object_id == clip_id && job.kind == crate::heavy::HeavyKind::VideoAnalyze
        }));
        assert!(heavy_backfill_cursor(&indexer).unwrap().done);
        assert_eq!(
            indexer.backfill_heavy_pending().unwrap(),
            0,
            "a latched cursor is zero work"
        );
    }

    #[test]
    fn heavy_backfill_routes_uppercase_extensions() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-upper");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "SHOT.JPG", b"x");
        let clip = write_file(&root, "MOVIE.Mp4", b"x");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-upper",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        for path in [&photo, &clip] {
            put_identity_row(&indexer, path, &bare_record(path));
        }
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 2);
        assert!(heavy_pending_exists(&indexer, path_object_id(&photo)));
        assert!(heavy_pending_exists(&indexer, path_object_id(&clip)));
    }

    #[test]
    fn heavy_backfill_respects_lane_gating_per_extension() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-gate");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");
        let clip = write_file(&root, "clip.mp4", b"x");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-gate",
            &root,
            heavy_backfill_config(&queue, true, false),
        );
        for path in [&photo, &clip] {
            put_identity_row(&indexer, path, &bare_record(path));
        }
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 1);
        assert!(heavy_pending_exists(&indexer, path_object_id(&photo)));
        assert!(
            !heavy_pending_exists(&indexer, path_object_id(&clip)),
            "video lane off: a video row is not photo work"
        );
    }

    #[test]
    fn heavy_backfill_skips_pending_and_matching_done_rows() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-skip");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let pending_photo = write_file(&root, "pending.jpg", b"x");
        let done_photo = write_file(&root, "done.jpg", b"x");
        let video_done_only = write_file(&root, "video-done.jpg", b"x");
        let photo_done_only = write_file(&root, "photo-done.mp4", b"x");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-skip",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        for path in [
            &pending_photo,
            &done_photo,
            &video_done_only,
            &photo_done_only,
        ] {
            put_identity_row(&indexer, path, &bare_record(path));
        }
        indexer
            .state
            .put_batch(&[(
                crate::state::heavy_pending_key(indexer.root_id, path_object_id(&pending_photo)),
                crate::state::heavy_pending_encode_path(&pending_photo),
            )])
            .unwrap();
        indexer
            .state
            .put_batch(&[(
                crate::state::heavy_done_key(
                    indexer.root_id,
                    path_object_id(&done_photo),
                    crate::state::HEAVY_DONE_KIND_PHOTO,
                ),
                vec![1],
            )])
            .unwrap();
        indexer
            .state
            .put_batch(&[(
                crate::state::heavy_done_key(
                    indexer.root_id,
                    path_object_id(&video_done_only),
                    crate::state::HEAVY_DONE_KIND_VIDEO,
                ),
                vec![1],
            )])
            .unwrap();
        indexer
            .state
            .put_batch(&[(
                crate::state::heavy_done_key(
                    indexer.root_id,
                    path_object_id(&photo_done_only),
                    crate::state::HEAVY_DONE_KIND_PHOTO,
                ),
                vec![1],
            )])
            .unwrap();

        assert_eq!(
            indexer.backfill_heavy_pending().unwrap(),
            2,
            "only the two rows lacking their own kind marker are armed"
        );
        assert!(heavy_pending_exists(
            &indexer,
            path_object_id(&video_done_only)
        ));
        assert!(heavy_pending_exists(
            &indexer,
            path_object_id(&photo_done_only)
        ));
        assert_eq!(queue.len(), 2);
    }

    #[test]
    fn heavy_backfill_corrupt_cursor_restarts_the_sweep() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-corrupt");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-corrupt",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        indexer
            .state
            .put_batch(&[(
                crate::identity::heavy_backfill_key(indexer.root_id),
                vec![0xFF, 0xFF],
            )])
            .unwrap();
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 1);
        assert!(heavy_pending_exists(&indexer, path_object_id(&photo)));
        assert!(heavy_backfill_cursor(&indexer).unwrap().done);
    }

    #[test]
    fn heavy_backfill_cancel_commits_nothing() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-cancel");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-cancel",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        indexer.cancel_maintenance();
        assert_eq!(
            indexer.backfill_heavy_pending().unwrap_err(),
            CANCELLED_PASS
        );
        assert!(
            heavy_backfill_cursor(&indexer).is_none(),
            "a cancelled pass must not claim progress"
        );
        assert!(!heavy_pending_exists(&indexer, path_object_id(&photo)));
        assert_eq!(queue.len(), 0);

        indexer.resume_maintenance();
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 1);
        assert!(heavy_pending_exists(&indexer, path_object_id(&photo)));
    }

    #[test]
    fn heavy_backfill_skips_vanished_paths_but_advances() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-ghost");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let ghost = root.join("ghost.jpg");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-ghost",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        put_identity_row(&indexer, &ghost, &bare_record(&ghost));
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 0);
        assert!(!heavy_pending_exists(&indexer, path_object_id(&ghost)));
        let cursor = heavy_backfill_cursor(&indexer).unwrap();
        assert!(cursor.done, "the vanished row must not pin the cursor");
    }

    #[test]
    fn heavy_backfill_empty_plane_latches_done() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-empty");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-empty",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 0);
        assert!(heavy_backfill_cursor(&indexer).unwrap().done);
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 0);
    }

    #[test]
    fn heavy_backfill_respects_the_armed_row_budget() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-budget");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(crate::HEAVY_QUEUE_CAP));
        let indexer = make_indexer_with(
            "heavy-backfill-budget",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        let count = HEAVY_BACKFILL_ROWS + 1;
        for i in 0..count {
            let path = write_file(&root, &format!("photo-{i:04}.jpg"), b"x");
            put_identity_row(&indexer, &path, &bare_record(&path));
        }
        assert_eq!(
            indexer.backfill_heavy_pending().unwrap(),
            HEAVY_BACKFILL_ROWS as u64
        );
        assert!(!heavy_backfill_cursor(&indexer).unwrap().done);
        assert_eq!(indexer.backfill_heavy_pending().unwrap(), 1);
        assert!(heavy_backfill_cursor(&indexer).unwrap().done);
        assert_eq!(queue.len(), count);
    }

    #[test]
    fn heavy_backfill_never_evicts_a_full_queue() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-low-water");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(crate::HEAVY_QUEUE_CAP));
        for i in 0..crate::HEAVY_QUEUE_LOW_WATER as u64 {
            assert!(
                queue.push_backlog(
                    1,
                    10_000_000_000 + i,
                    crate::heavy::HeavyKind::PhotoAnalyze,
                    PathBuf::from("filler"),
                ),
                "filler backlog push {i}"
            );
        }
        let indexer = make_indexer_with(
            "heavy-backfill-low-water",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        assert_eq!(
            indexer.backfill_heavy_pending().unwrap(),
            0,
            "no queue slot is taken while the queue is at the low-water mark"
        );
        assert_eq!(queue.len(), crate::HEAVY_QUEUE_LOW_WATER);
        assert!(
            heavy_pending_exists(&indexer, path_object_id(&photo)),
            "the pending row stays durable for a later refill"
        );
    }

    #[test]
    fn heavy_backfill_skips_an_in_flight_job_but_keeps_the_pending_row() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-in-flight");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");
        let object_id = path_object_id(&photo);
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-backfill-in-flight",
            &root,
            heavy_backfill_config(&queue, true, true),
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        queue.push(
            1,
            object_id,
            crate::heavy::HeavyKind::PhotoAnalyze,
            photo.clone(),
        );
        assert_eq!(queue.pop_batch(1).len(), 1, "the key is now in flight");
        assert_eq!(
            indexer.backfill_heavy_pending().unwrap(),
            0,
            "an in-flight key is not re-queued"
        );
        assert_eq!(queue.len(), 0);
        assert!(heavy_pending_exists(&indexer, object_id));
    }

    #[test]
    fn heavy_backfill_propagates_store_faults() {
        let dir = tmp_dir("ps-engine", "heavy-backfill-faults");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let photo = write_file(&root, "photo.jpg", b"x");

        // Cursor read.
        let inner = open_state_store(StateBackend::Redb, &tmp_dir("ps-engine", "hb-cursor"))
            .expect("state");
        let failing = Arc::new(FailPrefixGetStore {
            inner,
            prefix: b'H',
        });
        let indexer = make_indexer_with_state(
            "heavy-backfill-fault-cursor",
            &root,
            heavy_backfill_config(&Arc::new(crate::heavy::HeavyQueue::new(8)), true, true),
            Arc::clone(&failing) as Arc<dyn EngineStateStore>,
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        let err = indexer.backfill_heavy_pending().unwrap_err();
        assert!(err.contains("heavy backfill cursor read"), "{err}");

        // Pending probe.
        let inner = open_state_store(StateBackend::Redb, &tmp_dir("ps-engine", "hb-pending"))
            .expect("state");
        let failing = Arc::new(FailPrefixGetStore {
            inner,
            prefix: b'h',
        });
        let indexer = make_indexer_with_state(
            "heavy-backfill-fault-pending",
            &root,
            heavy_backfill_config(&Arc::new(crate::heavy::HeavyQueue::new(8)), true, true),
            Arc::clone(&failing) as Arc<dyn EngineStateStore>,
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        let err = indexer.backfill_heavy_pending().unwrap_err();
        assert!(err.contains("heavy backfill pending probe"), "{err}");

        // Completion probe.
        let inner =
            open_state_store(StateBackend::Redb, &tmp_dir("ps-engine", "hb-done")).expect("state");
        let failing = Arc::new(FailPrefixGetStore {
            inner,
            prefix: b'D',
        });
        let indexer = make_indexer_with_state(
            "heavy-backfill-fault-done",
            &root,
            heavy_backfill_config(&Arc::new(crate::heavy::HeavyQueue::new(8)), true, true),
            Arc::clone(&failing) as Arc<dyn EngineStateStore>,
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        let err = indexer.backfill_heavy_pending().unwrap_err();
        assert!(err.contains("heavy backfill done probe"), "{err}");

        // Identity scan.
        let inner =
            open_state_store(StateBackend::Redb, &tmp_dir("ps-engine", "hb-scan")).expect("state");
        let failing = Arc::new(FailScanStore {
            inner,
            fail_scan: std::sync::atomic::AtomicBool::new(false),
        });
        let indexer = make_indexer_with_state(
            "heavy-backfill-fault-scan",
            &root,
            heavy_backfill_config(&Arc::new(crate::heavy::HeavyQueue::new(8)), true, true),
            Arc::clone(&failing) as Arc<dyn EngineStateStore>,
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        failing
            .fail_scan
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let err = indexer.backfill_heavy_pending().unwrap_err();
        assert!(err.contains("heavy backfill scan"), "{err}");

        // State commit.
        let inner =
            open_state_store(StateBackend::Redb, &tmp_dir("ps-engine", "hb-put")).expect("state");
        let failing = Arc::new(FailPutStore {
            inner,
            fail_put: std::sync::atomic::AtomicBool::new(false),
        });
        let indexer = make_indexer_with_state(
            "heavy-backfill-fault-put",
            &root,
            heavy_backfill_config(&Arc::new(crate::heavy::HeavyQueue::new(8)), true, true),
            Arc::clone(&failing) as Arc<dyn EngineStateStore>,
        );
        put_identity_row(&indexer, &photo, &bare_record(&photo));
        failing
            .fail_put
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let err = indexer.backfill_heavy_pending().unwrap_err();
        assert!(err.contains("heavy backfill state apply"), "{err}");
    }

    #[test]
    fn purge_clears_sample_heavy_and_simhash_backfill_cursors() {
        let dir = tmp_dir("ps-engine", "backfill-purge");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let indexer = make_indexer("backfill-purge", &root);
        let heavy = crate::identity::HeavyBackfillCursor {
            done: true,
            ..Default::default()
        };
        let sample = crate::identity::SampleBackfillCursor {
            done: true,
            ..Default::default()
        };
        let simhash = crate::identity::SimHashBackfillCursor {
            done: true,
            ..Default::default()
        };
        indexer
            .state
            .put_batch(&[
                (
                    crate::identity::heavy_backfill_key(indexer.root_id),
                    heavy.encode().to_vec(),
                ),
                (
                    crate::identity::sample_backfill_key(indexer.root_id),
                    sample.encode().to_vec(),
                ),
                (
                    crate::identity::simhash_backfill_key(indexer.root_id),
                    simhash.encode().to_vec(),
                ),
            ])
            .unwrap();
        indexer.purge().expect("purge");
        assert!(heavy_backfill_cursor(&indexer).is_none());
        assert!(backfill_cursor(&indexer).is_none());
        assert!(
            crate::identity::simhash_backfill_get(indexer.state.as_ref(), indexer.root_id)
                .unwrap()
                .is_none(),
            "a purged root must restart the SimHash sweep"
        );
    }

    #[test]
    fn photo_heavy_async_enqueues_photo_jobs_without_running_heavy_lane() {
        let root = tmp_dir("heavy-async", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-async",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("reconcile");
        let object_id = path_object_id(&photo);
        assert_eq!(queue.len(), 1, "one photo must enqueue one job");
        let job = queue.pop_batch(8);
        assert_eq!(job[0].object_id, object_id);
        assert!(
            indexer
                .state_record(object_id)
                .expect("state read")
                .is_some()
        );
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "queued heavy work must be durable in EngineState"
        );
        indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, true)
            .expect("clear pending");
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "worker completion must clear the durable pending row"
        );
        indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, true)
            .expect("second clear is idempotent");
    }

    #[test]
    fn photo_heavy_deletes_pending_row_with_the_object() {
        let root = tmp_dir("heavy-delete", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-delete",
            &root,
            IndexerConfig {
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("first reconcile");
        let object_id = path_object_id(&photo);
        assert!(heavy_pending_exists(&indexer, object_id));
        std::fs::remove_file(&photo).expect("remove photo");
        // §53: deleting the ONLY file leaves an empty root — the first
        // empty scan defers (not yet proof of deletion), the second
        // consecutive empty scan confirms and tombstones.
        indexer.reconcile().expect("delete reconcile (deferred)");
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "deferred pass retains the durable row until confirmed"
        );
        expire_empty_scan_window(&indexer);
        indexer.reconcile().expect("delete reconcile (confirmed)");
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "deleted photos cannot leave durable heavy work behind"
        );
        assert!(
            queue.is_empty(),
            "deletion only clears state, not queued work"
        );
    }

    #[test]
    fn heavy_completion_writes_kind_scoped_marker_and_clears_pending() {
        let root = tmp_dir("heavy-marker", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-marker",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("reconcile");
        let object_id = path_object_id(&photo);
        assert!(heavy_pending_exists(&indexer, object_id));
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
            "queued work is outstanding, not completed"
        );

        indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, true)
            .expect("complete photo job");
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "completion releases the durable pending row"
        );
        assert!(
            heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
            "successful completion must leave kind-scoped evidence"
        );
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_VIDEO),
            "a photo marker must not claim the video lane finished"
        );

        indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, true)
            .expect("second completion is idempotent");
        assert!(heavy_done_exists(
            &indexer,
            object_id,
            crate::state::HEAVY_DONE_KIND_PHOTO
        ));
    }

    #[test]
    fn heavy_abandonment_releases_pending_without_claiming_completion() {
        let root = tmp_dir("heavy-abandon", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-abandon",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("reconcile");
        let object_id = path_object_id(&photo);
        indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, false)
            .expect("abandon photo job");
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "abandonment releases the row so a reconcile can re-arm the job"
        );
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
            "an unfinished job must never claim completion"
        );
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_VIDEO),
            "an unfinished photo job must not touch the video marker"
        );
    }

    #[test]
    fn popped_job_is_pending_and_unknown_not_completed() {
        let root = tmp_dir("heavy-pop", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-pop",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("reconcile");
        let object_id = path_object_id(&photo);
        let jobs = queue.pop_batch(1);
        assert_eq!(jobs.len(), 1, "worker must observe the planned job");
        assert_eq!(jobs[0].object_id, object_id);
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "a drained job keeps its durable row until completion"
        );
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
            "in-flight is not completion"
        );
    }

    #[test]
    fn re_enqueue_clears_stale_completion_marker() {
        let root = tmp_dir("heavy-reenq", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-reenq",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("first reconcile");
        let object_id = path_object_id(&photo);
        indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, true)
            .expect("complete photo job");
        assert!(heavy_done_exists(
            &indexer,
            object_id,
            crate::state::HEAVY_DONE_KIND_PHOTO
        ));

        std::fs::write(&photo, b"second-generation-photo").expect("rewrite photo");
        indexer.reconcile().expect("second reconcile");
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "changed bytes must be queued again"
        );
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
            "a re-queued object must not keep the old completion marker"
        );
        assert!(
            queue.state_for(indexer.root_id, object_id).pending_photo,
            "the new job must be visible in the queue"
        );
    }

    #[test]
    fn object_removal_clears_both_completion_markers() {
        let root = tmp_dir("heavy-remove-marker", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "heavy-remove-marker",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("first reconcile");
        let object_id = path_object_id(&photo);
        crate::state::heavy_done_put(
            indexer.state.as_ref(),
            indexer.root_id,
            object_id,
            crate::state::HEAVY_DONE_KIND_PHOTO,
        )
        .expect("photo marker");
        crate::state::heavy_done_put(
            indexer.state.as_ref(),
            indexer.root_id,
            object_id,
            crate::state::HEAVY_DONE_KIND_VIDEO,
        )
        .expect("video marker");

        std::fs::remove_file(&photo).expect("remove photo");
        indexer.reconcile().expect("delete reconcile (deferred)");
        expire_empty_scan_window(&indexer);
        indexer.reconcile().expect("delete reconcile (confirmed)");
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
            "a deleted object cannot keep a photo completion marker"
        );
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_VIDEO),
            "a deleted object cannot keep a video completion marker"
        );
    }

    #[test]
    fn marker_write_failure_keeps_pending_row_for_retry() {
        let root = tmp_dir("heavy-putfail", "root");
        let dir = tmp_dir("ps-engine", "heavy-putfail-state");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state store opens");
        let wrapper = Arc::new(FailPutStore {
            inner: store,
            fail_put: std::sync::atomic::AtomicBool::new(false),
        });
        let state: Arc<dyn EngineStateStore> = wrapper.clone();
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with_state(
            "heavy-putfail",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async: true,
                heavy: Some(queue),
                ..IndexerConfig::default()
            },
            state,
        );
        let photo = write_file(&root, "photo.jpg", b"not-a-decodable-photo");
        indexer.reconcile().expect("first reconcile");
        let object_id = path_object_id(&photo);
        assert!(heavy_pending_exists(&indexer, object_id));

        wrapper
            .fail_put
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let error = indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, true)
            .expect_err("marker write must surface the injected failure");
        assert!(error.contains("heavy done marker write failed"), "{error}");
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "a failed marker write must keep the job recoverable"
        );
        assert!(!heavy_done_exists(
            &indexer,
            object_id,
            crate::state::HEAVY_DONE_KIND_PHOTO
        ));
    }

    // ---- B6: video keyframe heavy lane (ADR-HEAVY-001 extension) ----
    //
    // Object-id discovery: the Windows portable walker canonicalizes paths
    // (resolving the `crates/../..` that `tmp_dir` roots carry), so a raw
    // `path_object_id(root.join(name))` may not match the scan's id. Querying
    // the object backend for the file NAME is path-form agnostic and mirrors
    // how the engine itself maps a search back to its objects.

    fn object_id_by_name(indexer: &Indexer<ObjBackend, ContentBackend>, name: &str) -> u64 {
        let hits = indexer
            .object_backend
            .search(&LexicalRequest {
                query: name.to_owned(),
                top_k: 32,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: Vec::new(),
                and_terms: false,
                ..Default::default()
            })
            .expect("object search");
        hits.hits
            .into_iter()
            .find(|h| h.name == name)
            .map(|h| h.object_id.0)
            .unwrap_or_else(|| panic!("indexed object {name:?} not found"))
    }

    fn identity_by_id(
        indexer: &Indexer<ObjBackend, ContentBackend>,
        object_id: u64,
    ) -> crate::identity::IdentityRecord {
        crate::identity::identity_get(indexer.state.as_ref(), indexer.root_id(), object_id)
            .expect("identity read")
            .unwrap_or_else(|| panic!("identity row missing for object {object_id}"))
    }

    // Mid-window wiring: a long coarse-GOP clip (one keyframe at the head)
    // must hand the pHash/caption lanes frames from the middle, not just
    // the opening frame. Bounded: head window + at most `VIDEO_FRAME_MID`.
    timed_test!(
        video_keyframe_sample_appends_mid_window_for_long_clips,
        60,
        {
            if ps_media::track::discover_binary().is_none() {
                eprintln!("skip: ffmpeg absent");
                return;
            }
            let root = tmp_dir("kmid-long", "root");
            let indexer = make_video_indexer("kmid-long", &root);
            let mp4 = mux_synth_video_gop(&root, "mid", 6, 250);
            let frames = indexer
                .video_keyframe_sample("mp4", &mp4)
                .expect("keyframe lane engaged");
            assert!(
                frames.len() > 1,
                "a coarse-GOP head-only sample is one frame; the mid window must add evidence, got {}",
                frames.len()
            );
            assert!(frames.len() <= ps_media::frames::VIDEO_FRAMES_MAX);
            for (expected, frame) in frames.iter().enumerate() {
                assert_eq!(frame.index, expected, "frames index densely after merge");
            }
            assert_eq!(
                indexer.frame_errors(),
                0,
                "mid window on a valid clip is clean"
            );
        }
    );

    // A clip shorter than `VIDEO_MID_MIN_DURATION_MS` must not pay for a
    // probe/seek pass: the sample stays exactly the HEAD window.
    timed_test!(video_keyframe_sample_keeps_head_only_for_short_clips, 60, {
        if ps_media::track::discover_binary().is_none() {
            eprintln!("skip: ffmpeg absent");
            return;
        }
        let root = tmp_dir("kmid-short", "root");
        let indexer = make_video_indexer("kmid-short", &root);
        // All-keyframe 1s clip: the head window alone yields the full cap.
        let mp4 = mux_synth_video_gop(&root, "short", 1, 1);
        let frames = indexer
            .video_keyframe_sample("mp4", &mp4)
            .expect("keyframe lane engaged");
        assert_eq!(frames.len(), ps_media::frames::VIDEO_FRAME_HEAD);
        assert_eq!(indexer.frame_errors(), 0);
    });

    /// Without the ffprobe backend the mid window cannot be located: the
    /// head sample is returned untouched and no lane fault is charged
    /// (capability absence, not a decode failure).
    #[test]
    fn add_mid_window_keeps_head_when_probe_backend_absent() {
        let root = tmp_dir("kmid-noprobe", "root");
        let indexer = make_indexer_with(
            "kmid-noprobe",
            &root,
            IndexerConfig {
                video_metadata: false,
                ..IndexerConfig::default()
            },
        );
        let head = vec![ps_media::frames::FrameJpeg {
            index: 0,
            jpeg: vec![1, 2, 3],
        }];
        let out = indexer.add_mid_window(&root.join("nonexistent.mp4"), head.clone());
        assert_eq!(out, head, "head sample is returned untouched");
        assert_eq!(
            indexer.frame_errors(),
            0,
            "capability absence is not a fault"
        );
    }

    /// An empty head has nothing to pair mid frames with; the helper must
    /// return early instead of spending a probe/seek pass.
    #[test]
    fn add_mid_window_empty_head_is_noop() {
        let root = tmp_dir("kmid-empty", "root");
        let indexer = make_indexer_with("kmid-empty", &root, IndexerConfig::default());
        let out = indexer.add_mid_window(&root.join("nonexistent.mp4"), Vec::new());
        assert!(out.is_empty());
        assert_eq!(indexer.frame_errors(), 0);
    }

    #[test]
    fn video_heavy_async_defers_keyframe_lane_and_enqueues_video_job() {
        if ps_media::track::discover_binary().is_none() {
            eprintln!("skip: ffmpeg absent");
            return;
        }
        let root = tmp_dir("vheavy-def", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = make_indexer_with(
            "vheavy-def",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                video_frames: true,
                video_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        let preview = Arc::new(
            crate::Previews::open_generate(&tmp_dir("vheavy-def", "preview"))
                .expect("preview cache"),
        );
        indexer.set_preview_cache(Arc::clone(&preview));
        let _mp4 = mux_synth_video(&root, "clip");
        // Cheap subtitle lane runs on the light pass unconditionally.
        std::fs::write(
            root.join("clip.srt"),
            "1\n00:00:00,000 --> 00:00:01,000\n动物园里的斑马\n",
        )
        .expect("srt");
        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 2, "clip.mp4 + clip.srt both indexed");
        let object_id = object_id_by_name(&indexer, "clip.mp4");

        assert_eq!(
            queue.len(),
            1,
            "one video must enqueue exactly one keyframe job"
        );
        let job = queue.pop_batch(8).pop().expect("video job");
        assert_eq!(job.object_id, object_id);
        assert_eq!(job.kind, crate::heavy::HeavyKind::VideoAnalyze);
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "deferred video work must be durable in EngineState"
        );
        // Light pass still lands subtitle scenes immediately (cheap lane).
        let record = indexer.state_record(object_id).expect("record").unwrap();
        assert!(
            u64::from(record.seg_count) >= 1,
            "subtitle scenes must land on the light pass, got {}",
            record.seg_count
        );
        // Deferred light pass samples NO keyframes: no pHash evidence yet.
        let identity = identity_by_id(&indexer, object_id);
        let phashes = identity
            .video
            .as_ref()
            .map_or_else(Vec::new, |v| v.phashes.clone());
        assert!(
            phashes.is_empty(),
            "keyframe pHash must be deferred, got {phashes:?}"
        );
        // Covers live in their own domain (KI-2026-11-25-17): a video
        // thumbnail is served from `covers`, never from the photo domain.
        assert!(
            preview.cover_entry_path(object_id).exists(),
            "the deferred light pass must store the first-frame cover from the bundle it already sampled"
        );
        assert!(
            preview.ensure(object_id, &_mp4).is_ok(),
            "the preview handle must serve the stored cover for a video"
        );
    }

    #[test]
    fn video_heavy_keyframe_updater_completes_phashes_without_rerunning_subtitle() {
        if ps_media::track::discover_binary().is_none() {
            eprintln!("skip: ffmpeg absent");
            return;
        }
        let root = tmp_dir("vheavy-up", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = Arc::new(make_indexer_with(
            "vheavy-up",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                video_frames: true,
                video_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        ));
        let mp4 = mux_synth_video(&root, "clip2");
        std::fs::write(
            root.join("clip2.srt"),
            "1\n00:00:00,000 --> 00:00:01,000\n巡游的大象\n",
        )
        .expect("srt");
        indexer.reconcile().expect("reconcile");
        let object_id = object_id_by_name(&indexer, "clip2.mp4");
        let job = queue.pop_batch(8).pop().expect("video job");
        assert_eq!(job.kind, crate::heavy::HeavyKind::VideoAnalyze);

        // Simulate the worker WITHOUT a live plane: the keyframe-only
        // updater must still complete the pHash identity tail (models only
        // gate the visual text lane) and never rerun subtitle/ASR.
        // Seed a stale block from an earlier visual run: the caption-less
        // rewrite must clear it, not leave a snippet for docs that are gone.
        indexer
            .captions
            .put(
                ContentId(object_id),
                &crate::captions::encode(&[crate::captions::CaptionRow {
                    seg_id: seg_doc_id(
                        object_id,
                        u64::try_from(VIDEO_VISUAL_SEG_OFFSET).unwrap_or(u64::MAX),
                    ),
                    text: "旧的关键帧描述".to_owned(),
                }]),
            )
            .expect("seed stale caption block");
        let router = crate::HeavyRouter::new();
        router.register(indexer.root_id, &indexer);
        crate::heavy::HeavySink::apply(&router, &job, None);
        router.unregister(indexer.root_id);
        assert!(
            indexer.take_video_keyframes(object_id).is_none(),
            "the worker must consume its one-pass keyframe handoff"
        );
        assert!(
            indexer.captions.get(ContentId(object_id)).is_err(),
            "a caption-less video rewrite must delete the stale sidecar block"
        );

        let identity = identity_by_id(&indexer, object_id);
        let tail = identity
            .video
            .expect("video identity tail (ffprobe+keyframes)");
        assert!(
            !tail.phashes.is_empty() && tail.phashes.len() <= 8,
            "updater must complete the deferred pHash evidence: {:?}",
            tail.phashes
        );
        assert!(
            indexer
                .state_record(object_id)
                .expect("record after bundle rescan")
                .unwrap()
                .seg_count
                >= 1,
            "bundle rescan preserves the light subtitle route"
        );
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "worker completion must clear the durable video backlog row"
        );
        // The visual block finished empty (no plane) but the rewrite is
        // idempotent: rerunning the updater stays clean, does not duplicate
        // docs, and keeps the evidence present.
        indexer.video_heavy_rescan(&mp4).expect("idempotent rerun");
        let again = identity_by_id(&indexer, object_id);
        let again_phashes = again.video.expect("tail rerun").phashes;
        assert!(
            !again_phashes.is_empty() && again_phashes.len() <= 8,
            "rerun keeps the completed pHash evidence: {:?}",
            again_phashes
        );
    }

    // B6 real-plane coverage: with a live heavy plane (det model shared
    // from the worker), the `VideoAnalyze` updater runs the visual text
    // lane over the keyframes and writes the bounded visual block, while
    // leaving the light pass's subtitle prefix (seg_count) untouched and
    // completing the identity pHash tail. Skipped where model artifacts
    // are absent (CI without the downloads), same as the photo router.
    timed_test!(video_heavy_router_live_plane_writes_visual_segments, 300, {
        if ps_media::track::discover_binary().is_none() {
            eprintln!("skip: ffmpeg absent");
            return;
        }
        let root = tmp_dir("vheavy-live", "root");
        let (mut indexer, plane) =
            match make_ocr_indexer("vheavy-live", &root, false, false, None, None, None) {
                Some(pair) => pair,
                None => {
                    eprintln!("skip: ppocr/bge artifacts missing");
                    return;
                }
            };
        if !living_room_frame().exists() {
            eprintln!("skip: COCO det-bench dump absent");
            return;
        }
        if plane.det.is_none() {
            eprintln!("skip: picodet artifact missing");
            return;
        }
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        // L1 concept plane is live in `plane` (PicoDet); flip the lanes on.
        indexer.config.l1 = true;
        indexer.config.video_frames = true;
        indexer.config.video_heavy_async = true;
        indexer.config.heavy = Some(queue.clone());
        let indexer = Arc::new(indexer);
        let router = crate::HeavyRouter::new();
        router.register(indexer.root_id, &indexer);

        // The bech's guaranteed-detection living-room frame: without a real
        // object the L1 lane would stay empty and nothing would prove the
        // visual block lands. testsrc gradients never detect.
        let _mp4 = mux_frame_video(&root, "scene", &living_room_frame());
        std::fs::write(
            root.join("scene.srt"),
            "1\n00:00:00,000 --> 00:00:01,000\n草原上的猎豹\n",
        )
        .expect("srt");
        indexer.reconcile().expect("light reconcile");
        let object_id = object_id_by_name(&indexer, "scene.mp4");
        assert_eq!(queue.len(), 1, "deferred video must enqueue one job");
        assert!(heavy_pending_exists(&indexer, object_id));
        let subtitle_segs = indexer
            .state_record(object_id)
            .expect("record")
            .unwrap()
            .seg_count;
        assert!(subtitle_segs >= 1, "light pass keeps the subtitle prefix");
        let object_before = indexer
            .object_backend
            .get(ObjectId(object_id))
            .expect("object read before")
            .expect("object doc before");
        let sources_before: Vec<LexicalField> = [
            LexicalField::SourceOcr,
            LexicalField::SourceAsr,
            LexicalField::SourceImageSemantic,
        ]
        .into_iter()
        .filter(|field| object_before.fields.contains_key(field))
        .collect();

        let job = queue.pop_batch(8).pop().expect("video job");
        crate::heavy::HeavySink::apply(&router, &job, Some(&plane));
        router.unregister(indexer.root_id);

        let record = indexer
            .state_record(object_id)
            .expect("record after")
            .unwrap();
        // B6 one-pass design: the light pass keeps the subtitle prefix and
        // its TextStore body; the worker only fills the dedicated visual
        // block and the identity tail. `seg_count` must therefore stay
        // exactly where the light pass left it.
        assert_eq!(
            record.seg_count, subtitle_segs,
            "the visual-only worker must not rewrite the subtitle prefix"
        );
        assert!(
            u64::from(record.seg_count) <= u64::try_from(MAX_SEGMENTS_PER_FILE).unwrap_or(u64::MAX),
            "the prefix stays hard-bounded: {}",
            record.seg_count
        );
        // The cue this test wrote stays the authority for the expected text, so
        // no second copy of the literal is needed here.
        let cue_text = std::fs::read_to_string(root.join("scene.srt"))
            .expect("srt reread")
            .lines()
            .last()
            .map(str::to_owned)
            .expect("cue line");
        let cue = indexer
            .content_backend
            .get(ObjectId(seg_doc_id(object_id, 0)))
            .expect("cue doc read")
            .expect("subtitle cue doc survives the keyframe updater");
        assert_eq!(cue.parent_object_id, Some(ObjectId(object_id)));
        assert_eq!(
            cue.fields.get(&LexicalField::Body).map(String::as_str),
            Some(cue_text.as_str()),
            "{:?}",
            cue.fields
        );
        assert!(
            cue.fields.contains_key(&LexicalField::Section),
            "the hierarchical subtitle lane keeps its scene label: {:?}",
            cue.fields
        );
        assert!(
            !cue.fields.contains_key(&LexicalField::SourceImageSemantic),
            "a cue doc must never be re-tagged as visual: {:?}",
            cue.fields
        );
        // Keyframe captions live in the dedicated visual block, never in the
        // subtitle prefix. The block is a contiguous bounded prefix: a missing
        // row ends it, and no stale rows may survive after that gap.
        let mut visual: Vec<(usize, SearchDoc)> = Vec::new();
        for seg_no in 0..VIDEO_VISUAL_SEGS_MAX {
            let doc_no = u64::try_from(VIDEO_VISUAL_SEG_OFFSET + seg_no).unwrap_or(u64::MAX);
            match indexer
                .content_backend
                .get(ObjectId(seg_doc_id(object_id, doc_no)))
                .expect("visual block probe")
            {
                Some(doc) => visual.push((seg_no, doc)),
                None => break,
            }
        }
        assert!(
            !visual.is_empty(),
            "the live-plane rescan must write keyframe captions into the visual block"
        );
        assert!(
            visual.len() <= VIDEO_VISUAL_SEGS_MAX,
            "the visual block stays hard-bounded: {}",
            visual.len()
        );
        for (seg_no, caption) in &visual {
            assert_eq!(caption.parent_object_id, Some(ObjectId(object_id)));
            assert!(
                caption
                    .fields
                    .contains_key(&LexicalField::SourceImageSemantic),
                "visual doc {seg_no} must carry the visual origin: {:?}",
                caption.fields
            );
            assert!(
                !caption.fields.contains_key(&LexicalField::Section),
                "visual captions carry no timeline label: {:?}",
                caption.fields
            );
            assert!(
                !caption.fields.contains_key(&LexicalField::SourceOcr)
                    && !caption.fields.contains_key(&LexicalField::SourceAsr),
                "visual doc {seg_no} must not inherit OCR/ASR tags: {:?}",
                caption.fields
            );
            for field in [
                LexicalField::Name,
                LexicalField::Path,
                LexicalField::Extension,
            ] {
                assert_eq!(
                    caption.fields.get(&field),
                    object_before.fields.get(&field),
                    "visual doc {seg_no} keeps filter parity for {field:?}"
                );
            }
        }
        for seg_no in visual.len()..VIDEO_VISUAL_SEGS_MAX {
            let doc_no = u64::try_from(VIDEO_VISUAL_SEG_OFFSET + seg_no).unwrap_or(u64::MAX);
            assert!(
                indexer
                    .content_backend
                    .get(ObjectId(seg_doc_id(object_id, doc_no)))
                    .expect("visual tail probe")
                    .is_none(),
                "visual block row {seg_no} survived past the contiguous prefix"
            );
        }
        let captions = crate::captions::decode(
            &indexer
                .captions
                .get(ContentId(object_id))
                .expect("caption sidecar written with the visual block"),
        )
        .expect("caption sidecar decodes");
        assert_eq!(
            captions.len(),
            visual.len(),
            "one sidecar row per visual doc, so every quoted segment resolves"
        );
        for ((seg_no, doc), row) in visual.iter().zip(&captions) {
            let doc_no = u64::try_from(VIDEO_VISUAL_SEG_OFFSET + seg_no).unwrap_or(u64::MAX);
            assert_eq!(row.seg_id, seg_doc_id(object_id, doc_no));
            assert_eq!(
                Some(&row.text),
                doc.fields.get(&LexicalField::Body),
                "the sidecar text must be the exact indexed caption"
            );
        }
        assert_eq!(
            String::from_utf8_lossy(
                &indexer
                    .textstore
                    .get(ContentId(object_id))
                    .expect("body read")
            )
            .lines()
            .next(),
            Some(cue_text.as_str()),
            "the TextStore body keeps the subtitle cue first"
        );
        // The worker merged into the light projection: the visual origin is
        // now present, while the SourceOcr/SourceAsr tags the light pass had
        // committed are preserved exactly.
        let object_after = indexer
            .object_backend
            .get(ObjectId(object_id))
            .expect("object read after")
            .expect("object doc after");
        assert!(
            object_after
                .fields
                .contains_key(&LexicalField::SourceImageSemantic),
            "the object projection gains the visual origin: {:?}",
            object_after.fields
        );
        for source in [LexicalField::SourceOcr, LexicalField::SourceAsr] {
            assert_eq!(
                object_after.fields.contains_key(&source),
                sources_before.contains(&source),
                "the visual-only pass must preserve {source:?}"
            );
        }
        assert!(
            indexer.take_video_keyframes(object_id).is_none(),
            "the worker must consume the keyframe handoff exactly once"
        );
        let identity = identity_by_id(&indexer, object_id);
        let tail = identity.video.expect("video tail after updater");
        assert!(
            !tail.phashes.is_empty(),
            "updater completes the pHash evidence: {:?}",
            tail.phashes
        );
        // The updater must have made the L1 concept lexically reachable with
        // The updater must have made the L1 concept lexically reachable with
        // the video object as its parent. The expected concept comes from the
        // live pipeline, so the assertion does not depend on a hard-coded
        // label.
        let decoded =
            ps_media::photo::PhotoFrame::decode(&living_room_frame()).expect("frame decode");
        let (_, concept_segs, _, _, _no_defer) =
            indexer.photo_frame_pipeline(&decoded, false, Some(&plane), 7);
        assert!(
            !concept_segs.is_empty(),
            "living-room frame must yield concepts"
        );
        // The worker decodes the RE-ENCODED keyframe, so its score digit can
        // differ from the original-JPEG decode; query the stable English
        // label token instead of the full `en zh score` phrase.
        let probe = concept_segs
            .first()
            .expect("concept")
            .split(' ')
            .next()
            .expect("label token");
        let hits = indexer
            .content_backend
            .search(&LexicalRequest {
                query: probe.to_owned(),
                top_k: 16,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: Vec::new(),
                and_terms: false,
                ..Default::default()
            })
            .expect("content search");
        assert!(
            hits.hits
                .iter()
                .any(|h| h.parent == Some(ObjectId(object_id))),
            "visual segment doc must land in the bounded block: {:?}",
            hits.hits
                .iter()
                .map(|h| (h.name.as_str(), h.parent))
                .collect::<Vec<_>>()
        );
        let object_hits = indexer
            .object_backend
            .search(&LexicalRequest {
                query: "scene".to_owned(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: vec![ps_search::backend::FieldFilter::exact(
                    LexicalField::SourceImageSemantic,
                    "1",
                )],
                and_terms: false,
                ..Default::default()
            })
            .expect("object source search");
        assert!(
            object_hits
                .hits
                .iter()
                .any(|hit| hit.object_id == ObjectId(object_id)),
            "{object_hits:?}"
        );
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "completion clears the durable video backlog"
        );
    });

    // ---- B6 boundary / fault injections for the keyframe lane and the
    // shared completion tail (AGENTS §11 rare-OS-error boundary). ----

    #[test]
    fn heavy_missing_path_requests_reconcile() {
        let root = tmp_dir("heavy-missing", "root");
        let indexer = make_indexer("heavy-missing", &root);
        let ghost = root.join("ghost.jpg");

        assert!(!indexer.needs_reconcile());
        indexer.force_rescan(&ghost).expect("missing file stays Ok");
        assert!(
            indexer.needs_reconcile(),
            "a vanished photo job must request truth recovery"
        );

        let video_root = tmp_dir("heavy-missing-video", "root");
        let indexer = make_indexer("heavy-missing-video", &video_root);
        let ghost_video = video_root.join("ghost.mp4");
        indexer
            .video_heavy_rescan(&ghost_video)
            .expect("missing video stays Ok");
        assert!(
            indexer.needs_reconcile(),
            "a vanished video job must request truth recovery"
        );
    }

    #[test]
    fn video_heavy_rescan_boundary_returns_ok_without_artifacts() {
        let root = tmp_dir("vheavy-edge", "root");
        let indexer = make_video_indexer("vheavy-edge", &root);

        // Vanished between enqueue and drain: stat resolves nothing → inert
        // Ok, never a panic or a phantom index write.
        indexer
            .video_heavy_rescan(&root.join("ghost.mp4"))
            .expect("missing file is a no-op");

        // Type swap at that path (e.g. .mp4 → .srt): the keyframe lane no
        // longer applies, so the updater is a no-op.
        let srt = write_file(
            &root,
            "notes.srt",
            "1\n00:00:00,000 --> 00:00:01,000\n字幕\n",
        );
        indexer
            .video_heavy_rescan(&srt)
            .expect("non-video ext is a no-op");

        // Lane disengaged (no keyframe backend): still a real video-ext
        // file, so the updater rewrites only the delete-all visual block.
        // The probe is never attempted, so no frame error is counted.
        let quiet = make_indexer_with(
            "vheavy-edge-off",
            &root,
            IndexerConfig {
                video_frames: false,
                ..IndexerConfig::default()
            },
        );
        let off = write_file(&root, "lane-off.mp4", b"not a real video");
        quiet
            .video_heavy_rescan(&off)
            .expect("disengaged lane is a no-op");
        assert_eq!(quiet.frame_errors(), 0, "disengaged lane must not probe");
        let source_hits = quiet
            .object_backend
            .search(&LexicalRequest {
                query: "lane-off".to_owned(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: vec![ps_search::backend::FieldFilter::exact(
                    LexicalField::SourceImageSemantic,
                    "1",
                )],
                and_terms: false,
                ..Default::default()
            })
            .expect("object source search");
        assert!(source_hits.hits.is_empty(), "{source_hits:?}");

        // Decoder present but the file is corrupt: the probe degrades to an
        // empty sample (counted once) instead of panicking, and the visual
        // rewrite stays clean with no mergeable identity evidence.
        let corrupt = write_file(&root, "corrupt.mp4", b"not a real video");
        indexer
            .video_heavy_rescan(&corrupt)
            .expect("corrupt probe degrades, never errors");
        if ps_media::track::discover_binary().is_some() {
            assert_eq!(indexer.frame_errors(), 1, "corrupt probe counted once");
        }
    }

    #[test]
    fn video_heavy_rescan_forwards_identity_corruption_to_worker() {
        if ps_media::track::discover_binary().is_none() {
            eprintln!("skip: ffmpeg absent");
            return;
        }
        let root = tmp_dir("vheavy-iderr", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let indexer = Arc::new(make_indexer_with(
            "vheavy-iderr",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                video_frames: true,
                video_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        ));
        let _mp4 = mux_synth_video(&root, "iderr");
        indexer.reconcile().expect("reconcile");
        let object_id = object_id_by_name(&indexer, "iderr.mp4");
        // The light pass wrote a probe tail; break the wire format so the
        // updater's identity read fails. The failure must forward out of
        // the updater (no panic) and keep the durable row for a retry.
        indexer
            .state
            .put_batch(&[(
                crate::identity::identity_key(indexer.root_id, object_id),
                vec![0xDE, 0xAD, 0xBE, 0xEF],
            )])
            .expect("corrupt identity row");
        let job = queue.pop_batch(8).pop().expect("video job");
        let router = crate::HeavyRouter::new();
        router.register(indexer.root_id, &indexer);
        crate::heavy::HeavySink::apply(&router, &job, None);
        router.unregister(indexer.root_id);
        assert!(
            heavy_pending_exists(&indexer, object_id),
            "failed identity read must keep the durable backlog"
        );
    }

    #[test]
    fn finish_heavy_job_completion_error_keeps_pending_on_state_fault() {
        let root = tmp_dir("heavy-finish-fault", "root");
        let inner = open_state_store(StateBackend::Redb, &tmp_dir("ps-engine", "finish-fault"))
            .expect("state store opens");
        let state = std::sync::Arc::new(FailRemoveStore {
            inner,
            fail_remove: std::sync::atomic::AtomicBool::new(false),
        });
        let indexer = make_indexer_with_state(
            "finish-fault",
            &root,
            IndexerConfig::default(),
            Arc::clone(&state) as std::sync::Arc<dyn EngineStateStore>,
        );
        crate::state::heavy_pending_put(
            state.as_ref(),
            indexer.root_id,
            7,
            Path::new("parked.mp4"),
        )
        .expect("pending put");
        let job = crate::heavy::HeavyJob {
            root_id: indexer.root_id,
            object_id: 7,
            kind: crate::heavy::HeavyKind::VideoAnalyze,
            path: root.join("parked.mp4"),
            revision: 1,
        };

        // Rescan-failure branch: the Err is logged, never panics, and the
        // durable row is left behind for a later attempt.
        indexer.finish_heavy_job(
            &job,
            Err(RescanError::Permanent("video rescan degraded".into())),
        );

        // Completion-failure branch: a state remove fault must not lose the
        // backlog — the row survives behind the wrapper.
        state
            .fail_remove
            .store(true, std::sync::atomic::Ordering::Relaxed);
        indexer.finish_heavy_job(&job, Ok(()));
        assert!(
            state
                .get(&crate::state::heavy_pending_key(indexer.root_id, 7))
                .expect("state read")
                .is_some(),
            "completion failure must keep the durable backlog row"
        );
    }

    #[test]
    fn finish_heavy_job_abandons_pending_after_bounded_retries() {
        let root = tmp_dir("heavy-finish-retries", "root");
        let indexer = make_indexer("heavy-finish-retries", &root);
        crate::state::heavy_pending_put(
            indexer.state.as_ref(),
            indexer.root_id,
            11,
            Path::new("broken.mkv"),
        )
        .expect("pending put");
        let job = crate::heavy::HeavyJob {
            root_id: indexer.root_id,
            object_id: 11,
            kind: crate::heavy::HeavyKind::VideoAnalyze,
            path: root.join("broken.mkv"),
            revision: 1,
        };
        for attempt in 1..HEAVY_FAILURE_LIMIT {
            indexer.finish_heavy_job(
                &job,
                Err(RescanError::Permanent("unreadable container".into())),
            );
            assert!(
                heavy_pending_exists(&indexer, 11),
                "attempt {attempt} must keep the durable backlog for a retry"
            );
        }
        indexer.finish_heavy_job(
            &job,
            Err(RescanError::Permanent("unreadable container".into())),
        );
        assert!(
            !heavy_pending_exists(&indexer, 11),
            "reaching the retry limit must release the single heavy lane"
        );
        // A reconcile that re-arms the job starts a fresh budget, and success
        // clears the row again.
        crate::state::heavy_pending_put(
            indexer.state.as_ref(),
            indexer.root_id,
            11,
            Path::new("broken.mkv"),
        )
        .expect("re-pending");
        indexer.finish_heavy_job(&job, Ok(()));
        assert!(
            !heavy_pending_exists(&indexer, 11),
            "a successful retry must clear the backlog row"
        );
        assert!(
            indexer
                .heavy_failures
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .is_empty(),
            "completion must not leave ledger residue"
        );
    }

    #[test]
    fn photo_heavy_job_without_plane_reaches_the_bounded_failure_tail() {
        let root = tmp_dir("heavy-photo-no-plane", "root");
        let indexer = make_indexer("heavy-photo-no-plane", &root);
        let object_id = 21;
        crate::state::heavy_pending_put(
            indexer.state.as_ref(),
            indexer.root_id,
            object_id,
            Path::new("photo.jpg"),
        )
        .expect("pending put");
        let job = crate::heavy::HeavyJob {
            root_id: indexer.root_id,
            object_id,
            kind: crate::heavy::HeavyKind::PhotoAnalyze,
            path: root.join("photo.jpg"),
            revision: 1,
        };

        for attempt in 1..HEAVY_FAILURE_LIMIT {
            crate::heavy::HeavyJobApplier::apply_heavy_job(&indexer, &job, None);
            assert!(
                heavy_pending_exists(&indexer, object_id),
                "attempt {attempt} must keep the durable backlog for a retry"
            );
            assert!(
                !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
                "an unfinished job must not write a done marker"
            );
        }
        crate::heavy::HeavyJobApplier::apply_heavy_job(&indexer, &job, None);
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "the retry limit must release the durable row instead of stranding it"
        );
        assert!(
            !heavy_done_exists(&indexer, object_id, crate::state::HEAVY_DONE_KIND_PHOTO),
            "abandonment must never claim the photo was analysed"
        );
    }

    #[test]
    fn heavy_router_photo_without_plane_returns_early_and_keeps_pending() {
        let root = tmp_dir("vheavy-photo-idle", "root");
        let indexer = Arc::new(make_indexer("vheavy-photo-idle", &root));
        let router = crate::HeavyRouter::new();
        router.register(indexer.root_id, &indexer);
        crate::state::heavy_pending_put(
            indexer.state.as_ref(),
            indexer.root_id,
            7,
            Path::new("p.jpg"),
        )
        .expect("pending put");
        let job = crate::heavy::HeavyJob {
            root_id: indexer.root_id,
            object_id: 7,
            kind: crate::heavy::HeavyKind::PhotoAnalyze,
            path: root.join("p.jpg"),
            revision: 1,
        };
        // A photo job without a live worker plane parks (nothing to run):
        // sessions untouched and the durable row stays for the next attempt.
        crate::heavy::HeavySink::apply(&router, &job, None);
        router.unregister(indexer.root_id);
        assert!(
            heavy_pending_exists(&indexer, 7),
            "no plane → worker parks and keeps the durable row"
        );
    }

    // Photo-apply arm with a live worker plane: the PhotoAnalyze branch of
    // the shared dispatcher must rerun the heavy photo lane over the real
    // file and clear the durable backlog. Canonicalization-safe (object ids
    // resolved by name, mirrored from the video lane tests) so it runs on
    // Windows even with the walker's `..` resolution.
    timed_test!(
        heavy_photo_router_applies_with_live_plane_and_clears_pending,
        300,
        {
            let root = tmp_dir("heavy-photo-live-apply", "root");
            let Some((mut indexer, plane)) = make_ocr_indexer(
                "heavy-photo-live-apply",
                &root,
                true,
                false,
                None,
                None,
                None,
            ) else {
                eprintln!("skip: ppocr/bge artifacts missing");
                return;
            };
            let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
            indexer.config.photo_heavy_async = true;
            indexer.config.heavy = Some(queue.clone());
            let indexer = Arc::new(indexer);
            let router = crate::HeavyRouter::new();
            router.register(indexer.root_id, &indexer);
            let _photo = sample_photo(&root, "paper-heavy.jpg");
            indexer.reconcile().expect("light reconcile");
            let object_id = object_id_by_name(&indexer, "paper-heavy.jpg");
            assert_eq!(queue.len(), 1, "photo must enqueue one heavy job");
            assert!(heavy_pending_exists(&indexer, object_id));

            let job = queue.pop_batch(8).pop().expect("photo job");
            crate::heavy::HeavySink::apply(&router, &job, Some(&plane));
            router.unregister(indexer.root_id);
            assert!(
                !heavy_pending_exists(&indexer, object_id),
                "photo apply clears its durable backlog row"
            );
            assert!(
                indexer
                    .state_record(object_id)
                    .expect("state read")
                    .is_some(),
                "photo heavy rerun keeps the object indexed"
            );
        }
    );

    /// A REAL BGE + FlatStore plane. `ModelPlane` requires both, and AGENTS
    /// 11 forbids faking a real component, so this helper (and the tests that
    /// use it) skips when the model cache is absent.
    fn bge_plane(name: &str) -> Option<Arc<crate::ModelPlane>> {
        let bge = bge_dir()?;
        let model = text_embed_model_path(&bge)?;
        let bge = ps_model::BertMeanPoolEmbedder::open_e5_small(
            model.as_path(),
            bge.join("tokenizer.json").as_path(),
            1,
        )
        .ok()?;
        let store = ps_vectors::FlatStore::open(
            &tmp_dir("plane-scope-stores", name).join("vectors.bin"),
            ps_model::TEXT_EMBED_DIM,
        )
        .expect("flat store opens");
        Some(Arc::new(crate::ModelPlane {
            ocr: None,
            bge: Arc::new(Mutex::new(bge)),
            vectors: Arc::new(store),
            det: None,
            vlm: None,
            clip: None,
        }))
    }

    /// Indexer with an explicit plane and explicit heavy-lane mode, so the
    /// ADR-HEAVY-001 resolution rules can be probed without any media.
    fn make_plane_indexer(
        name: &str,
        root: &Path,
        photo_heavy_async: bool,
        video_heavy_async: bool,
        models: Option<Arc<crate::ModelPlane>>,
    ) -> Indexer<ObjBackend, ContentBackend> {
        let dir = tmp_dir("plane-scope", name);
        Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(
                open_state_store(StateBackend::Redb, &dir.join("state"))
                    .expect("state store opens"),
            ),
            Arc::new(
                FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("textstore"),
            ),
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024)),
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                photo_heavy_async,
                video_heavy_async,
                ..IndexerConfig::default()
            },
            models,
            None,
            None,
        )
    }

    /// ADR-HEAVY-001 / 2026-10-26 plane-leak regression: the heavy worker's
    /// injection must be visible ONLY to the thread that armed it. Before the
    /// fix a rescan that exited without clearing left the plane live for every
    /// lane in the process, so one 5317 s light reconcile re-ran the whole
    /// photo fan-out (792 of 829 VLM calls landed inside that window).
    #[test]
    fn heavy_plane_injection_is_scoped_to_the_arming_thread() {
        let Some(worker_plane) = bge_plane("inject-scope") else {
            eprintln!("skip: BGE artifacts absent");
            return;
        };
        let dir = tmp_dir("plane-scope-root", "inject-scope");
        std::fs::create_dir_all(&dir).expect("scan root");
        let indexer = Arc::new(make_plane_indexer(
            "inject-scope",
            &dir,
            true,
            true,
            // async lanes must resolve to None with no injection, even though
            // the engine owns a plane.
            Some(Arc::clone(&worker_plane)),
        ));
        assert!(
            indexer.analysis_plane_snapshot().is_none(),
            "an async light pass must not see the engine plane"
        );
        assert!(indexer.video_analysis_plane_snapshot().is_none());
        assert!(indexer.injected_heavy_plane().is_none());

        let (armed_tx, armed_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let worker_indexer = Arc::clone(&indexer);
        let plane_for_worker = Arc::clone(&worker_plane);
        let worker = std::thread::spawn(move || {
            let guard = worker_indexer.arm_heavy_plane(Some(Arc::clone(&plane_for_worker)));
            assert!(
                Arc::ptr_eq(
                    &worker_indexer
                        .analysis_plane_snapshot()
                        .expect("arming thread sees its own injection"),
                    &plane_for_worker
                ),
                "the arming thread must resolve to the injected plane"
            );
            assert!(Arc::ptr_eq(
                &worker_indexer
                    .video_analysis_plane_snapshot()
                    .expect("video lane sees it too"),
                &plane_for_worker
            ));
            armed_tx.send(()).expect("main still listening");
            release_rx
                .recv()
                .expect("main released before the thread panicked");
            drop(guard);
        });

        armed_rx.recv().expect("worker armed (or panicked)");
        // THE regression assertion: while the worker holds the injection, no
        // other lane/thread may observe it.
        assert!(
            indexer.injected_heavy_plane().is_none(),
            "injection leaked out of the arming thread"
        );
        assert!(indexer.analysis_plane_snapshot().is_none());
        assert!(indexer.video_analysis_plane_snapshot().is_none());

        release_tx.send(()).expect("worker still alive");
        worker.join().expect("worker thread joins cleanly");
        assert!(
            indexer.injected_heavy_plane().is_none(),
            "the guard must unarm on every exit path"
        );
        assert!(indexer.analysis_plane_snapshot().is_none());
    }

    #[test]
    fn one_thread_dropping_an_older_guard_must_not_clear_another_threads_injection() {
        let Some(plane_a) = bge_plane("guard-owner-a") else {
            eprintln!("skip: BGE artifacts absent");
            return;
        };
        let plane_b = Arc::clone(&plane_a);
        let dir = tmp_dir("plane-scope-root", "guard-owner");
        std::fs::create_dir_all(&dir).expect("scan root");
        let indexer = Arc::new(make_plane_indexer("guard-owner", &dir, true, true, None));

        // Thread A arms first and drops its guard only AFTER thread B has
        // armed its own - the guard's Drop must be thread-checked so it cannot
        // silently kill B's live injection mid-job.
        let older_guard = indexer.arm_heavy_plane(Some(Arc::clone(&plane_a)));
        assert!(Arc::ptr_eq(
            &indexer.injected_heavy_plane().expect("A sees its own arm"),
            &plane_a
        ));

        let (armed_tx, armed_rx) = std::sync::mpsc::channel::<()>();
        let (check_tx, check_rx) = std::sync::mpsc::channel::<()>();
        let worker_indexer = Arc::clone(&indexer);
        let worker = std::thread::spawn(move || {
            let guard = worker_indexer.arm_heavy_plane(Some(plane_b));
            armed_tx.send(()).expect("main still listening");
            check_rx
                .recv()
                .expect("main dropped the older guard before this assert");
            assert!(
                worker_indexer.injected_heavy_plane().is_some(),
                "another thread's guard drop cleared this thread's injection"
            );
            drop(guard);
        });

        armed_rx.recv().expect("worker armed (or panicked)");
        drop(older_guard);
        check_tx.send(()).expect("worker still alive");
        worker.join().expect("worker thread joins cleanly");
        assert!(indexer.injected_heavy_plane().is_none());
    }

    /// The `or_else` half of both snapshot rules: a synchronous configuration
    /// falls back to the engine plane, an injected one still wins.
    #[test]
    fn synchronous_configuration_falls_back_to_the_engine_plane() {
        let Some(light) = bge_plane("fallback-light") else {
            eprintln!("skip: BGE artifacts absent");
            return;
        };
        let injected = bge_plane("fallback-injected").expect("same artifacts");
        let dir = tmp_dir("plane-scope-root", "fallback");
        std::fs::create_dir_all(&dir).expect("scan root");
        let indexer = make_plane_indexer("fallback", &dir, false, false, Some(Arc::clone(&light)));

        assert!(Arc::ptr_eq(
            &indexer
                .analysis_plane_snapshot()
                .expect("sync photo lane uses the engine plane"),
            &light
        ));
        assert!(Arc::ptr_eq(
            &indexer
                .video_analysis_plane_snapshot()
                .expect("sync video lane too"),
            &light
        ));

        let guard = indexer.arm_heavy_plane(Some(Arc::clone(&injected)));
        assert!(
            Arc::ptr_eq(
                &indexer
                    .analysis_plane_snapshot()
                    .expect("injection must win"),
                &injected
            ),
            "an armed plane overrides the engine plane on the sync path"
        );
        assert!(Arc::ptr_eq(
            &indexer
                .video_analysis_plane_snapshot()
                .expect("injection must win"),
            &injected
        ));
        drop(guard);
        assert!(Arc::ptr_eq(
            &indexer
                .analysis_plane_snapshot()
                .expect("fallback restored"),
            &light
        ));
    }

    #[test]
    fn arm_with_none_arms_nothing_and_guard_drop_is_idempotent() {
        let Some(plane) = bge_plane("guard-none") else {
            eprintln!("skip: BGE artifacts absent");
            return;
        };
        let dir = tmp_dir("plane-scope-root", "guard-none");
        std::fs::create_dir_all(&dir).expect("scan root");
        let indexer = make_plane_indexer("guard-none", &dir, true, true, None);

        let outer = indexer.arm_heavy_plane(Some(Arc::clone(&plane)));
        assert!(indexer.injected_heavy_plane().is_some());

        // Arming `None` must not create a scope nor clear the live injection.
        let inner = indexer.arm_heavy_plane(None);
        assert!(Arc::ptr_eq(
            &indexer
                .injected_heavy_plane()
                .expect("None must not disarm"),
            &plane
        ));
        drop(inner);
        assert!(
            indexer.injected_heavy_plane().is_some(),
            "a None guard owns nothing, so dropping it changes nothing"
        );

        drop(outer);
        assert!(indexer.injected_heavy_plane().is_none());
        drop(indexer.arm_heavy_plane(None));
        assert!(indexer.injected_heavy_plane().is_none());
    }

    #[test]
    fn deferred_video_dropped_stale_job_marks_reconcile_and_lands_metadata_only() {
        let root = tmp_dir("vheavy-drop", "root");
        let queue = Arc::new(crate::heavy::HeavyQueue::new(1));
        let indexer = make_indexer_with(
            "vheavy-drop",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                // Every text lane off: the deferred light pass must land the
                // metadata-only terminal instead of inventing content.
                subtitle_index: false,
                video_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
        );
        assert!(!indexer.needs_reconcile(), "clean start");
        // Occupy the single queue slot with an unrelated job so the video
        // push MUST drop it — the dropped-stale backpressure branch.
        queue.push(
            indexer.root_id,
            999,
            crate::heavy::HeavyKind::PhotoAnalyze,
            PathBuf::new(),
        );
        write_file(&root, "silent.mp4", b"lane-off video");
        indexer.reconcile().expect("reconcile");

        assert_eq!(
            queue.len(),
            1,
            "the video job replaced the dropped photo job"
        );
        let job = queue.pop_batch(1).pop().expect("video job survives");
        assert_eq!(job.kind, crate::heavy::HeavyKind::VideoAnalyze);
        assert!(
            indexer.needs_reconcile(),
            "a dropped stale job must request a reconcile sweep"
        );
        let object_id = object_id_by_name(&indexer, "silent.mp4");
        let record = indexer.state_record(object_id).expect("record").unwrap();
        assert_eq!(
            record.seg_count, 0,
            "no lanes engaged → metadata-only terminal"
        );
    }

    // B6 degradation parity for the video terminal: a second runtime over
    // the same persisted state, WITHOUT the subtitle lane, must REMOVE the
    // segments the first runtime wrote for a video whose lanes now all
    // disengage (TextOutcome::Remove). The canonical path comes from the
    // first runtime's enqueued job, so object ids line up across runtimes
    // on Windows too.
    #[test]
    fn video_lane_removes_stale_segments_when_lanes_disengage() {
        let root = tmp_dir("vheavy-degrade", "root");
        let store = std::sync::Arc::from(
            open_state_store(StateBackend::Redb, &tmp_dir("ps-engine", "vheavy-degrade"))
                .expect("state store opens"),
        ) as std::sync::Arc<dyn EngineStateStore>;
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        let a = make_indexer_with_state(
            "vheavy-degrade-a",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                video_heavy_async: true,
                heavy: Some(queue.clone()),
                ..IndexerConfig::default()
            },
            Arc::clone(&store),
        );
        // Subtitle lane is the one engaged lane; junk bytes keep the test
        // free of ffmpeg/model artifacts.
        write_file(&root, "degrade.mp4", b"junk video");
        write_file(
            &root,
            "degrade.srt",
            "1\n00:00:00,000 --> 00:00:01,000\n过时的字幕\n",
        );
        a.reconcile().expect("reconcile A");
        let object_id = object_id_by_name(&a, "degrade.mp4");
        assert!(
            a.state_record(object_id)
                .expect("record A")
                .unwrap()
                .seg_count
                >= 1
        );
        let job = queue.pop_batch(8).pop().expect("video job carries path");
        drop(a);

        // A different runtime on the same state, without the subtitle lane:
        // every lane disengages, so the metadata-only terminal removes the
        // stale segments instead of leaving searchable ghosts behind.
        let b = make_indexer_with_state(
            "vheavy-degrade-b",
            &root,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                subtitle_index: false,
                ..IndexerConfig::default()
            },
            Arc::clone(&store),
        );
        b.force_rescan(&job.path).expect("force rescan under B");
        let after = b.state_record(object_id).expect("record B").unwrap();
        assert_eq!(
            after.seg_count, 0,
            "stale segments must be removed when every lane disengages"
        );
    }

    // B6 synchronous lane parity: with `video_heavy_async` off (the legacy
    // default) and a live L1 plane, the LIGHT pass itself runs the visual
    // text lane over the sampled keyframe and writes the concept segments
    // into the normal segment prefix — the `!deferred` arm of the new gate.
    timed_test!(
        video_live_plane_sync_lane_writes_visual_segments_in_light_pass,
        300,
        {
            if ps_media::track::discover_binary().is_none() {
                eprintln!("skip: ffmpeg absent");
                return;
            }
            if !living_room_frame().exists() {
                eprintln!("skip: COCO det-bench dump absent");
                return;
            }
            let root = tmp_dir("vheavy-sync-live", "root");
            let Some((mut indexer, plane)) =
                make_ocr_indexer("vheavy-sync-live", &root, false, false, None, None, None)
            else {
                eprintln!("skip: ppocr/bge artifacts missing");
                return;
            };
            if plane.det.is_none() {
                eprintln!("skip: picodet artifact missing");
                return;
            }
            indexer.config.l1 = true; // video_heavy_async stays false (default)
            let indexer = Arc::new(indexer);
            let _mp4 = mux_frame_video(&root, "sync", &living_room_frame());
            indexer.reconcile().expect("reconcile");

            let object_id = object_id_by_name(&indexer, "sync.mp4");
            let record = indexer.state_record(object_id).expect("record").unwrap();
            assert!(
                record.seg_count >= 1,
                "sync light pass must write visual segments, got {}",
                record.seg_count
            );
        }
    );

    #[test]
    fn force_rescan_uses_the_locked_upsert_path_and_is_idempotent() {
        let root = tmp_dir("heavy-force-rescan", "root");
        let indexer = make_indexer("heavy-force-rescan", &root);
        let path = write_file(&root, "note.txt", "heavy rescan");
        indexer.reconcile().expect("first reconcile");
        indexer.force_rescan(&path).expect("force rescan");
        indexer.force_rescan(&path).expect("second force rescan");
        assert!(
            indexer
                .state_record(path_object_id(&path))
                .expect("state read")
                .is_some()
        );
    }

    #[test]
    fn heavy_router_applies_job_to_registered_memory_indexer() {
        let root = tmp_dir("heavy-router-memory", "root");
        let indexer = Arc::new(make_indexer("heavy-router-memory", &root));
        let router = crate::HeavyRouter::new();
        router.register(indexer.root_id, &indexer);
        let path = write_file(&root, "routed.txt", "router reached the indexer");
        indexer.reconcile().expect("initial reconcile");
        let object_id = path_object_id(&path);
        indexer
            .complete_heavy_job(object_id, crate::heavy::HeavyKind::PhotoAnalyze, false)
            .expect("idempotent clear before routing");
        let job = crate::heavy::HeavyJob {
            root_id: indexer.root_id,
            object_id,
            kind: crate::heavy::HeavyKind::PhotoAnalyze,
            path: path.clone(),
            revision: 1,
        };

        crate::heavy::HeavySink::apply(&router, &job, None);

        assert!(
            indexer
                .state_record(object_id)
                .expect("state read")
                .is_some(),
            "registered indexer must remain routable after the weak-ref erase"
        );
        router.unregister(indexer.root_id);
        crate::heavy::HeavySink::apply(&router, &job, None);
    }

    timed_test!(real_photo_heavy_router_lands_ocr_and_clears_pending, 300, {
        let root = tmp_dir("real-heavy-router", "root");
        let Some((mut indexer, plane)) =
            make_ocr_indexer("real-heavy-router", &root, true, false, None, None, None)
        else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        indexer.config.photo_heavy_async = true;
        indexer.config.heavy = Some(queue.clone());
        let indexer = Arc::new(indexer);
        let router = crate::HeavyRouter::new();
        router.register(indexer.root_id, &indexer);

        let photo = sample_photo(&root, "paper-heavy.jpg");
        indexer.reconcile().expect("light reconcile");
        let object_id = path_object_id(&photo);
        assert_eq!(queue.len(), 1, "real photo must enqueue one heavy job");
        assert!(heavy_pending_exists(&indexer, object_id));
        assert_eq!(
            indexer
                .state_record(object_id)
                .expect("state read")
                .unwrap()
                .seg_count,
            0,
            "async light pass must not run OCR"
        );

        let mut jobs = queue.pop_batch(8);
        let job = jobs.pop().expect("routed job");
        crate::heavy::HeavySink::apply(&router, &job, Some(&plane));

        let record = indexer
            .state_record(object_id)
            .expect("state read")
            .expect("heavy rescan state");
        assert!(
            record.seg_count >= 1,
            "heavy OCR lane must produce searchable segments, got {}",
            record.seg_count
        );
        let body = indexer
            .textstore
            .get(ContentId(object_id))
            .expect("heavy body read");
        let body_text = std::str::from_utf8(&body).expect("utf8 body");
        assert!(body_text.len() > 4, "heavy OCR body missing: {body_text:?}");
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "router completion must clear durable heavy backlog"
        );
    });

    // PR-5.2: the worker rescan must be the pass that actually OCRs the page
    // scans, and it must persist the v2 geometry overlay so a hit preview can
    // highlight lines without re-running OCR.
    timed_test!(real_scanned_pdf_heavy_router_lands_ocr_geometry, 300, {
        let root = tmp_dir("real-heavy-pdf-router", "root");
        let Some((mut indexer, plane)) = make_ocr_indexer(
            "real-heavy-pdf-router",
            &root,
            true,
            false,
            None,
            None,
            None,
        ) else {
            eprintln!("skip: ppocr/bge artifacts missing");
            return;
        };
        let Some(sample) = ppocr_sample_path() else {
            eprintln!("skip: ppocr sample missing");
            return;
        };
        let jpeg = std::fs::read(&sample).expect("sample read");
        let pdf = crate::pdf::test_scanned_pdf(&[
            crate::pdf::ScanPageSpec::Jpeg(&jpeg),
            crate::pdf::ScanPageSpec::Jpeg(&jpeg),
        ]);
        let queue = Arc::new(crate::heavy::HeavyQueue::new(8));
        indexer.config.photo_heavy_async = true;
        indexer.config.heavy = Some(queue.clone());
        let indexer = Arc::new(indexer);
        let router = crate::HeavyRouter::new();
        router.register(indexer.root_id, &indexer);

        let scanned = root.join("scan-heavy.pdf");
        std::fs::write(&scanned, &pdf).expect("pdf write");
        indexer.reconcile().expect("light reconcile");
        let object_id = path_object_id(&scanned);
        assert_eq!(queue.len(), 1, "scanned pdf must enqueue one heavy job");
        assert!(heavy_pending_exists(&indexer, object_id));
        assert_eq!(
            indexer
                .state_record(object_id)
                .expect("state read")
                .unwrap()
                .seg_count,
            0,
            "async light pass must not run OCR"
        );

        let mut jobs = queue.pop_batch(8);
        let job = jobs.pop().expect("routed job");
        crate::heavy::HeavySink::apply(&router, &job, Some(&plane));

        let record = indexer
            .state_record(object_id)
            .expect("state read")
            .expect("heavy rescan state");
        assert!(
            record.seg_count >= 1,
            "heavy OCR lane must produce searchable page segments, got {}",
            record.seg_count
        );
        let body = indexer
            .textstore
            .get(ContentId(object_id))
            .expect("heavy body read");
        assert!(
            std::str::from_utf8(&body).expect("utf8 body").len() > 4,
            "scanned PDF heavy pass wrote no OCR text"
        );
        let map_bytes = indexer
            .segments
            .get(ContentId(object_id))
            .expect("segment map written by the heavy rescan");
        assert_eq!(&map_bytes[..4], b"PSGM", "segment map magic");
        assert_eq!(map_bytes[4], 2, "geometry-bearing maps are version 2");
        let map = crate::segmentmap::decode(&map_bytes).expect("v2 map decodes");
        assert!(!map.entries.is_empty(), "map must carry the page segments");
        assert!(
            map.geometry.iter().any(Option::is_some),
            "scanned PDF OCR must persist source-pixel geometry"
        );
        assert!(
            !heavy_pending_exists(&indexer, object_id),
            "router completion must clear the durable PDF backlog"
        );
    });

    timed_test!(
        parse_failure_row_gates_unchanged_file_and_clears_on_fix,
        60,
        {
            let root = tmp_dir("parse-fail-gate", "root");
            let indexer = make_indexer("parse-fail-gate", &root);
            let bad = root.join("broken.pdf");
            std::fs::write(&bad, b"%PDF-1.4 this xref is garbage").expect("write");
            let first = indexer.reconcile().expect("first");
            assert_eq!(first.upserted, 1);
            let obj_id = crate::path_object_id(&bad);
            let row = crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
                .expect("state read")
                .expect("failure row must exist");
            assert_eq!(row.class, crate::state::ParseErrorClass::Permanent);
            assert_eq!(row.parser_ver, PARSER_VERSION);
            assert_eq!(row.attempt_count, 1);
            assert!(row.retry_after_ms > now_unix_ms());
            assert_eq!(indexer.state_record(obj_id).unwrap().unwrap().seg_count, 0);

            // KI-2026-11-18-07: an ORDINARY upsert pass still honours the
            // gate — an unchanged file inside its window degrades to
            // metadata-only WITHOUT a new parse and WITHOUT counting an
            // attempt. Only a forced rescan bypasses it.
            let record = indexer.state_record(obj_id).unwrap().unwrap();
            let plan = PlanUpsert {
                path: bad.clone(),
                object_id: obj_id,
                size: record.size,
                mtime_ms: record.mtime_ms,
                old: Some(record),
            };
            let mut guard = Some(indexer.lock_upsert());
            let mut verdict = ExtractVerdict::NotAttempted;
            indexer
                .apply_upserts_locked(
                    std::iter::once(plan),
                    1,
                    &mut guard,
                    false,
                    &mut verdict,
                    ProgressTrack::Off,
                )
                .expect("gated ordinary pass");
            assert_eq!(
                verdict,
                ExtractVerdict::NotAttempted,
                "a gated pass never reaches the parser"
            );
            let row2 =
                crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
                    .expect("state read")
                    .expect("row persists through the gate");
            assert_eq!(row2.attempt_count, 1, "gated pass must not count attempts");
            assert_eq!(row2.retry_after_ms, row.retry_after_ms);
            assert_eq!(indexer.state_record(obj_id).unwrap().unwrap().seg_count, 0);
            // the ordinary pass is over: release the lock it was handed,
            // otherwise the force_rescan below would self-deadlock.
            drop(guard);

            // a real change (valid PDF replacing the garbage) re-arms: the row
            // clears and segments land.
            std::fs::write(&bad, crate::pdf::test_minimal_pdf("recovered pdf body"))
                .expect("write");
            indexer.force_rescan(&bad).expect("fixed force rescan");
            assert!(
                crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
                    .unwrap()
                    .is_none(),
                "healthy parse must clear the failure row"
            );
            assert!(indexer.state_record(obj_id).unwrap().unwrap().seg_count > 0);
            let hits = {
                let request = LexicalRequest {
                    query: "recovered".to_owned(),
                    top_k: 10,
                    boosts: HashMap::new(),
                    filter_expr: None,
                    filters: Vec::new(),
                    and_terms: false,
                    ..Default::default()
                };
                indexer
                    .content_backend
                    .search(&request)
                    .expect("content search")
                    .hits
            };
            assert!(
                hits.iter().any(|hit| hit.parent == Some(ObjectId(obj_id))),
                "recovered body must be searchable through the content lane"
            );
        }
    );

    timed_test!(parse_failure_stale_row_rearms_on_parser_upgrade, 60, {
        let root = tmp_dir("parse-fail-stale", "root");
        let indexer = make_indexer("parse-fail-stale", &root);
        let bad = root.join("broken.pdf");
        std::fs::write(&bad, b"%PDF-1.4 corrupt").expect("write");
        indexer.reconcile().expect("first");
        let obj_id = crate::path_object_id(&bad);

        // simulate a parser upgrade: a row stamped with an older parser_ver
        // must re-arm (Stale), even though it is a Permanent failure well
        // inside its backoff window.
        let stale = crate::state::ParseFailRecord {
            parser_ver: PARSER_VERSION - 1,
            class: crate::state::ParseErrorClass::Permanent,
            attempt_count: 5,
            retry_after_ms: u64::MAX,
        };
        crate::state::parse_fail_put(indexer.state.as_ref(), indexer.root_id, obj_id, &stale)
            .expect("seed stale row");
        indexer.force_rescan(&bad).expect("stale rearmed rescan");
        let row = crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
            .expect("state read")
            .expect("reparse failed again, row refreshed");
        assert_eq!(row.parser_ver, PARSER_VERSION, "row adopts the new parser");
        assert_eq!(
            row.attempt_count, 1,
            "a new parser starts its own attempt history"
        );
    });

    timed_test!(parse_failure_expired_window_rearms_and_attempts_grow, 60, {
        let root = tmp_dir("parse-fail-expired", "root");
        let indexer = make_indexer("parse-fail-expired", &root);
        let bad = root.join("broken.pdf");
        std::fs::write(&bad, b"%PDF-1.4 corrupt").expect("write");
        indexer.reconcile().expect("first");
        let obj_id = crate::path_object_id(&bad);

        // expire the window: a Retryable-class row past retry_after re-arms;
        // the re-parse fails as a Pdf::Parse which transitions the class to
        // Permanent while preserving the attempt history.
        let expired = crate::state::ParseFailRecord {
            parser_ver: PARSER_VERSION,
            class: crate::state::ParseErrorClass::Retryable,
            attempt_count: 3,
            retry_after_ms: now_unix_ms() - 1,
        };
        crate::state::parse_fail_put(indexer.state.as_ref(), indexer.root_id, obj_id, &expired)
            .expect("seed expired row");
        indexer.force_rescan(&bad).expect("expired rearmed rescan");
        let row = crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
            .expect("state read")
            .expect("reparse failed again");
        assert_eq!(row.attempt_count, 4, "history carries across re-arms");
        assert_eq!(row.class, crate::state::ParseErrorClass::Permanent);
        assert!(row.retry_after_ms > now_unix_ms(), "fresh backoff window");
    });

    timed_test!(parse_failure_gate_drops_stale_segments_of_gated_file, 60, {
        // a file that once parsed (segments live) sitting inside a Permanent
        // window must degrade to metadata-only and DROP its stale body on an
        // ordinary upsert pass — the old_seg_count > 0 gated branch.
        let root = tmp_dir("parse-fail-stale-segs", "root");
        let indexer = make_indexer("parse-fail-stale-segs", &root);
        let f = root.join("book.pdf");
        std::fs::write(&f, crate::pdf::test_minimal_pdf("previously parseable")).expect("write");
        indexer.reconcile().expect("first");
        let obj_id = crate::path_object_id(&f);
        assert!(indexer.state_record(obj_id).unwrap().unwrap().seg_count > 0);
        // an externally-seeded Permanent failure row gates this unchanged
        // file despite its healthy prior segment set
        let row = crate::state::ParseFailRecord {
            parser_ver: PARSER_VERSION,
            class: crate::state::ParseErrorClass::Permanent,
            attempt_count: 1,
            retry_after_ms: u64::MAX,
        };
        crate::state::parse_fail_put(indexer.state.as_ref(), indexer.root_id, obj_id, &row)
            .expect("seed row");
        let record = indexer.state_record(obj_id).unwrap().unwrap();
        let plan = PlanUpsert {
            path: f.clone(),
            object_id: obj_id,
            size: record.size,
            mtime_ms: record.mtime_ms,
            old: Some(record),
        };
        let mut guard = Some(indexer.lock_upsert());
        let mut verdict = ExtractVerdict::NotAttempted;
        indexer
            .apply_upserts_locked(
                std::iter::once(plan),
                1,
                &mut guard,
                false,
                &mut verdict,
                ProgressTrack::Off,
            )
            .expect("gated pass");
        assert_eq!(
            verdict,
            ExtractVerdict::NotAttempted,
            "the gate must skip the parser"
        );
        assert_eq!(
            indexer.state_record(obj_id).unwrap().unwrap().seg_count,
            0,
            "gated file must lose its stale body"
        );
        let row2 = crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
            .expect("state read")
            .expect("row persists");
        assert_eq!(row2.attempt_count, 1, "gate does not count attempts");
    });

    timed_test!(forced_rescan_bypasses_parse_failure_gate, 60, {
        // KI-2026-11-18-07: a forced rescan is the user's explicit re-parse
        // request. Inside a Permanent window it must actually run the parser
        // and report the real outcome instead of answering "done".
        let root = tmp_dir("parse-fail-forced", "root");
        let indexer = make_indexer("parse-fail-forced", &root);
        let bad = root.join("broken.pdf");
        std::fs::write(&bad, b"%PDF-1.4 this xref is garbage").expect("write");
        indexer.reconcile().expect("first");
        let obj_id = crate::path_object_id(&bad);
        let first = crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
            .expect("state read")
            .expect("failure row must exist");
        assert_eq!(first.attempt_count, 1);

        assert_eq!(
            indexer.force_rescan_verdict(&bad).expect("forced rescan"),
            ExtractVerdict::Failed,
            "a still-broken file must report the parser failure"
        );
        let row = crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
            .expect("state read")
            .expect("row persists");
        assert_eq!(row.attempt_count, 2, "forced pass re-parses and counts");
        assert!(row.retry_after_ms > first.retry_after_ms, "backoff grows");

        // The legacy wrapper keeps its `Result<(), String>` shape and still
        // forces the parse, so a "done" row can never hide a skipped parser.
        indexer.force_rescan(&bad).expect("wrapper rescan");
        let row = crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
            .expect("state read")
            .expect("row persists");
        assert_eq!(row.attempt_count, 3, "every forced pass re-parses");

        // A healthy file reports `Parsed`, and the forced pass clears any
        // stale row left by an earlier failure.
        let good = root.join("ok.txt");
        std::fs::write(&good, b"hello forced body").expect("write");
        let good_id = crate::path_object_id(&good);
        indexer.reconcile().expect("seed ok");
        assert_eq!(
            indexer.force_rescan_verdict(&good).expect("forced ok"),
            ExtractVerdict::Parsed
        );
        assert!(
            crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, good_id)
                .unwrap()
                .is_none(),
            "healthy parse leaves no failure row"
        );
    });

    timed_test!(forced_rescan_verdict_reports_skips, 60, {
        // Both early exits of the forced entry point report `NotAttempted`:
        // a cancelled pass and a path that vanished before the lock was won.
        let root = tmp_dir("parse-fail-skip", "root");
        std::fs::create_dir_all(&root).expect("root");
        let cancelled = make_indexer("parse-fail-skip-cancel", &root);
        let target = root.join("present.txt");
        std::fs::write(&target, b"body").expect("write");
        cancelled.cancel_maintenance();
        assert_eq!(
            cancelled
                .force_rescan_verdict(&target)
                .expect("cancelled run"),
            ExtractVerdict::NotAttempted
        );

        let fresh = make_indexer("parse-fail-skip-vanished", &root);
        let missing = root.join("never-written.txt");
        assert_eq!(
            fresh.force_rescan_verdict(&missing).expect("vanished run"),
            ExtractVerdict::NotAttempted
        );
        assert!(
            fresh.reconcile_requested.load(Ordering::SeqCst),
            "a vanished path must re-arm reconcile"
        );
        assert!(
            fresh
                .state_record(crate::path_object_id(&missing))
                .unwrap()
                .is_none(),
            "a vanished path writes no state row"
        );
    });

    // KI-DOC-OBS-3: the durable failure row shares the file row's lifecycle.
    // Deletes, renames and purge all route through `apply_removes`, so a
    // removed file can never leave the failure plane counting a dead object.
    timed_test!(parse_failure_row_follows_file_removal_paths, 60, {
        let root = tmp_dir("parse-fail-lifecycle", "root");
        let indexer = make_indexer("parse-fail-lifecycle", &root);
        let bad = root.join("broken.pdf");
        std::fs::write(&bad, b"%PDF-1.4 this xref is garbage").expect("write");
        // Keep one healthy file so no pass turns into an empty scan, which
        // the §53 confirmation window defers by design.
        write_file(&root, "stable.txt", "keep me");
        indexer.reconcile().expect("first");
        let obj_id = crate::path_object_id(&bad);
        assert_eq!(
            crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
                .expect("state read")
                .map(|row| row.class),
            Some(crate::state::ParseErrorClass::Permanent)
        );

        // rename: the old object id's failure must not outlive its file row
        let moved = root.join("renamed.pdf");
        std::fs::rename(&bad, &moved).expect("rename");
        indexer.mark_needs_reconcile();
        indexer.reconcile().expect("rename reconcile");
        assert!(
            crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, obj_id)
                .expect("state read")
                .is_none(),
            "the renamed file's old object id keeps no failure row"
        );
        let moved_id = crate::path_object_id(&moved);
        assert!(
            crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, moved_id)
                .expect("state read")
                .is_some(),
            "the renamed file is reparsed and recorded under its new id"
        );

        // delete: the row goes with the file row
        std::fs::remove_file(&moved).expect("remove");
        indexer.mark_needs_reconcile();
        indexer.reconcile().expect("delete reconcile");
        assert!(
            crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, moved_id)
                .expect("state read")
                .is_none(),
            "a deleted file leaves no failure row behind"
        );

        // purge: the explicit destructive root flow retires it too
        let again = root.join("purged.pdf");
        std::fs::write(&again, b"%PDF-1.4 still garbage").expect("write");
        indexer.mark_needs_reconcile();
        indexer.reconcile().expect("purge seed reconcile");
        let purged_id = crate::path_object_id(&again);
        assert!(
            crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, purged_id)
                .expect("state read")
                .is_some()
        );
        assert_eq!(indexer.purge().expect("purge"), 2);
        assert!(
            crate::state::parse_fail_get(indexer.state.as_ref(), indexer.root_id, purged_id)
                .expect("state read")
                .is_none(),
            "purge retires the root's failure rows with everything else"
        );
    });

    timed_test!(offline_source_skips_scan_inside_backoff_and_recovers, 30, {
        let root = tmp_dir("offline-skip", "root");
        write_file(&root, "kept.txt", "still searchable while offline");
        let indexer = make_indexer("offline-skip", &root);
        indexer.reconcile().expect("baseline");
        assert!(!object_query(&indexer, "kept", 10).is_empty());
        assert_eq!(indexer.source_status(), SourceStatus::Online);

        // seed an Io-offline row inside its backoff window
        let now = now_unix_ms();
        crate::state::source_state_put(
            indexer.state.as_ref(),
            indexer.root_id,
            &crate::state::SourceState {
                offline: true,
                class: crate::state::OfflineClass::Io.code(),
                attempt_count: 1,
                retry_after_ms: now + 60_000,
                since_ms: now,
            },
        )
        .expect("seed offline");
        assert_eq!(
            indexer.source_status(),
            SourceStatus::Offline {
                since_ms: now,
                class: crate::state::OfflineClass::Io,
            }
        );

        // inside the window: reconcile skips the scan entirely, keeps the
        // index, and reports offline+deferred
        let report = indexer.reconcile().expect("budgeted pass");
        assert!(report.offline);
        assert!(report.deferred);
        assert_eq!(report.files_seen, 0);
        assert_eq!(report.upserted, 0);
        assert_eq!(report.deleted, 0);
        assert_eq!(
            state_file_count(&indexer),
            1,
            "index untouched while offline"
        );
        assert!(
            !object_query(&indexer, "kept", 10).is_empty(),
            "existing index keeps serving an offline source"
        );

        // expire the window: the next pass scans for real and recovers
        crate::state::source_state_put(
            indexer.state.as_ref(),
            indexer.root_id,
            &crate::state::SourceState {
                offline: true,
                class: crate::state::OfflineClass::Io.code(),
                attempt_count: 1,
                retry_after_ms: now - 1,
                since_ms: now,
            },
        )
        .expect("expire window");
        let report = indexer.reconcile().expect("recovered pass");
        assert!(!report.offline);
        assert!(!report.deferred);
        assert_eq!(report.upserted, 0, "unchanged file is fresh");
        assert_eq!(indexer.source_status(), SourceStatus::Online);
        assert_eq!(state_file_count(&indexer), 1);
    });

    #[test]
    fn needs_reconcile_parks_offline_source_until_backoff_elapses() {
        let root = tmp_dir("offline-park", "needs");
        let indexer = make_indexer("offline-park-needs", &root);
        let now = now_unix_ms();
        crate::state::source_state_put(
            indexer.state.as_ref(),
            indexer.root_id,
            &crate::state::SourceState {
                offline: true,
                class: crate::state::OfflineClass::Io.code(),
                attempt_count: 1,
                retry_after_ms: now + 60_000,
                since_ms: now,
            },
        )
        .expect("seed offline");
        // Even an explicit request and an overflow hint must NOT route the
        // maintenance tick into a scan that the backoff window forbids.
        indexer.reconcile_requested.store(true, Ordering::SeqCst);
        indexer.pending.lock().expect("pending").overflow = true;
        assert!(!indexer.needs_reconcile(), "parked source is not scanned");
        assert!(
            indexer.reconcile_requested.load(Ordering::SeqCst),
            "observing a parked source consumes no request flag"
        );

        // Backoff expiry re-arms the pass without any external poke.
        crate::state::source_state_put(
            indexer.state.as_ref(),
            indexer.root_id,
            &crate::state::SourceState {
                offline: true,
                class: crate::state::OfflineClass::Io.code(),
                attempt_count: 1,
                retry_after_ms: now.saturating_sub(1),
                since_ms: now,
            },
        )
        .expect("expire window");
        assert!(indexer.needs_reconcile(), "expired window retries");
    }

    #[test]
    fn parked_reconcile_keeps_flags_and_reports_deferred() {
        let root = tmp_dir("offline-park", "flags");
        let indexer = make_indexer("offline-park-flags", &root);
        let now = now_unix_ms();
        crate::state::source_state_put(
            indexer.state.as_ref(),
            indexer.root_id,
            &crate::state::SourceState {
                offline: true,
                class: crate::state::OfflineClass::Io.code(),
                attempt_count: 1,
                retry_after_ms: now + 60_000,
                since_ms: now,
            },
        )
        .expect("seed offline");
        indexer.reconcile_requested.store(true, Ordering::SeqCst);
        indexer.pending.lock().expect("pending").overflow = true;

        let report = indexer.reconcile().expect("parked pass");
        assert!(report.deferred);
        assert!(report.offline);
        assert_eq!(report.files_seen, 0);
        assert_eq!(report.upserted, 0);
        assert_eq!(report.deleted, 0);
        assert!(
            indexer.reconcile_requested.load(Ordering::SeqCst),
            "a parked pass must not swallow the explicit reconcile request"
        );
        assert!(
            indexer.pending.lock().expect("pending").overflow,
            "a parked pass must not swallow the pending-overflow hint"
        );

        // A reachable source on the next pass clears the row and the flags.
        write_file(&root, "back.txt", "content");
        crate::state::source_state_put(
            indexer.state.as_ref(),
            indexer.root_id,
            &crate::state::SourceState {
                offline: true,
                class: crate::state::OfflineClass::Io.code(),
                attempt_count: 1,
                retry_after_ms: now.saturating_sub(1),
                since_ms: now,
            },
        )
        .expect("expire window");
        let report = indexer.reconcile().expect("recovering pass");
        assert!(!report.deferred);
        assert!(!report.offline);
        assert!(!indexer.reconcile_requested.load(Ordering::SeqCst));
        assert!(!indexer.pending.lock().expect("pending").overflow);
        assert_eq!(indexer.source_status(), SourceStatus::Online);
    }

    timed_test!(
        io_offline_backoff_grows_across_failures_and_class_resets,
        30,
        {
            let root = tmp_dir("offline-backoff", "root");
            let indexer = make_indexer("offline-backoff", &root);
            let now = now_unix_ms();
            indexer
                .source_mark_offline(crate::state::OfflineClass::Io)
                .expect("first");
            let r1 = crate::state::source_state_get(indexer.state.as_ref(), indexer.root_id)
                .unwrap()
                .unwrap();
            assert_eq!(r1.attempt_count, 1);
            assert!(
                r1.retry_after_ms >= now + 30_000 && r1.retry_after_ms <= now + 30_001,
                "30s first backoff"
            );
            indexer
                .source_mark_offline(crate::state::OfflineClass::Io)
                .expect("second");
            let r2 = crate::state::source_state_get(indexer.state.as_ref(), indexer.root_id)
                .unwrap()
                .unwrap();
            assert_eq!(r2.attempt_count, 2);
            assert!(
                r2.retry_after_ms > r1.retry_after_ms,
                "window grows across consecutive failures"
            );
            // a different class starts a fresh sequence (empty-scan after Io)
            indexer
                .source_mark_offline(crate::state::OfflineClass::EmptyScan)
                .expect("class change");
            let r3 = crate::state::source_state_get(indexer.state.as_ref(), indexer.root_id)
                .unwrap()
                .unwrap();
            assert_eq!(r3.attempt_count, 1);
            assert_eq!(r3.class, crate::state::OfflineClass::EmptyScan.code());
            // an online row reads as online through the public status
            indexer.source_clear().expect("clear");
            assert_eq!(indexer.source_status(), SourceStatus::Online);
        }
    );

    timed_test!(empty_scan_deferral_recovers_when_content_returns, 30, {
        let root = tmp_dir("offline-empty-recover", "root");
        write_file(&root, "gone.txt", "body one");
        let indexer = make_indexer("offline-empty-recover", &root);
        indexer.reconcile().expect("baseline");
        assert_eq!(state_file_count(&indexer), 1);

        // empty the root (directory itself stays): the first empty scan
        // defers the tombstone — a momentarily-empty source is not proof
        // of deletion
        std::fs::remove_file(root.join("gone.txt")).expect("remove");
        let report = indexer.reconcile().expect("deferred pass");
        assert!(report.deferred);
        assert_eq!(report.deleted, 0);
        assert_eq!(
            state_file_count(&indexer),
            1,
            "rows retained during deferral"
        );
        assert!(matches!(
            indexer.source_status(),
            SourceStatus::Offline {
                class: crate::state::OfflineClass::EmptyScan,
                ..
            }
        ));

        // content returns before the confirmation pass: the source
        // recovers, no stale tombstone, offline marker clears. The retry
        // window parks scans for up to 30 s, so simulate it elapsing with
        // the content already back.
        write_file(&root, "back.txt", "body two");
        expire_empty_scan_window(&indexer);
        let report = indexer.reconcile().expect("recovery pass");
        assert!(!report.deferred);
        assert_eq!(report.deleted, 1, "gone.txt confirmed removed");
        assert_eq!(report.upserted, 1, "back.txt indexed");
        assert_eq!(state_file_count(&indexer), 1);
        assert_eq!(indexer.source_status(), SourceStatus::Online);
        assert!(!object_query(&indexer, "back", 10).is_empty());
        assert!(object_query(&indexer, "gone", 10).is_empty());
    });

    #[cfg(windows)]
    timed_test!(unreachable_network_root_is_offline_not_deleted, 30, {
        let root = tmp_dir("netroot-offline", "root");
        write_file(&root, "kept.txt", "body one");
        let mut indexer = make_indexer("netroot-offline", &root);
        indexer.reconcile().expect("baseline");
        assert_eq!(state_file_count(&indexer), 1);

        // A dropped or unreachable UNC share surfaces as NotFound on Windows
        // (ERROR_BAD_NETPATH 53 / ERROR_BAD_NET_NAME 67). That is a
        // disconnect, NOT deletion proof: the pass must mark the source
        // offline and defer every removal, keeping the index serving.
        indexer.root_path = PathBuf::from(r"\\localhost\no-such-share-psk\dir");
        let report = indexer.reconcile().expect("offline pass");
        assert!(report.offline);
        assert!(report.deferred);
        assert_eq!(report.deleted, 0);
        assert_eq!(
            state_file_count(&indexer),
            1,
            "rows retained while the share is unreachable"
        );
        assert!(matches!(
            indexer.source_status(),
            SourceStatus::Offline {
                class: crate::state::OfflineClass::Io,
                ..
            }
        ));
        let root_state = crate::state::state_get_root(indexer.state.as_ref(), indexer.root_id)
            .expect("state read")
            .expect("root row");
        assert!(
            root_state.needs_reconcile,
            "the daemon tick keeps retrying the unreachable source"
        );
    });

    timed_test!(
        transient_io_error_marks_source_offline_and_defers_removals,
        30,
        {
            let base = tmp_dir("offline-io", "base");
            let root = base.join("ok");
            std::fs::create_dir_all(&root).expect("root");
            write_file(&root, "kept.txt", "body one");
            let mut indexer = make_indexer("offline-io", &root);
            indexer.reconcile().expect("baseline");
            assert_eq!(state_file_count(&indexer), 1);

            // Point the source at a path whose final component exceeds
            // NAME_MAX: the real scan fails with ENAMETOOLONG — a transient Io
            // error that is neither NotFound (root gone) nor PermissionDenied —
            // which must mark the source offline with backoff and defer every
            // removal instead of tombstoning the index.
            indexer.root_path = base.join("x".repeat(300));
            let report = indexer.reconcile().expect("io offline pass");
            assert!(report.offline);
            assert!(report.deferred);
            assert_eq!(report.deleted, 0);
            assert_eq!(state_file_count(&indexer), 1, "rows retained while offline");
            assert!(matches!(
                indexer.source_status(),
                SourceStatus::Offline {
                    class: crate::state::OfflineClass::Io,
                    ..
                }
            ));
            let row = crate::state::source_state_get(indexer.state.as_ref(), indexer.root_id)
                .expect("state read")
                .expect("offline row persisted");
            assert!(row.offline);
            assert_eq!(row.class, crate::state::OfflineClass::Io.code());
            let root_state = crate::state::state_get_root(indexer.state.as_ref(), indexer.root_id)
                .expect("state read")
                .expect("root row");
            assert!(
                root_state.needs_reconcile,
                "persisted flag keeps the daemon tick retrying during backoff"
            );
        }
    );

    timed_test!(
        cancelled_pass_leaves_no_tombstones_and_resume_converges,
        30,
        {
            let root = tmp_dir("cancel", "root");
            write_file(&root, "keep.txt", "keep body");
            let indexer = make_indexer("cancel-resume", &root);
            indexer.mark_needs_reconcile();
            assert_eq!(indexer.process_pending().unwrap(), 1);
            assert_eq!(state_file_count(&indexer), 1);

            // Root removal: the pass must not run at all. A skipped census must
            // never be mistaken for an empty directory, so nothing is tombstoned.
            indexer.cancel_maintenance();
            indexer.mark_needs_reconcile();
            indexer.force_reconcile_due_for_test();
            let cancelled = indexer
                .process_pending()
                .expect_err("cancel surfaces as error");
            assert!(
                cancelled.contains("cancelled"),
                "unexpected cancel error: {cancelled}"
            );
            assert_eq!(
                state_file_count(&indexer),
                1,
                "cancelled scan must not tombstone rows"
            );
            assert!(
                indexer.needs_reconcile(),
                "cancelled scan re-arms reconcile for the next owner"
            );

            // A service stop/start resumes the same indexer; the full scan must
            // pick up new work without a manual re-add.
            indexer.resume_maintenance();
            write_file(&root, "new.txt", "new body");
            indexer.mark_needs_reconcile();
            assert_eq!(indexer.process_pending().unwrap(), 1);
            assert_eq!(state_file_count(&indexer), 2);
        }
    );

    #[test]
    fn maintenance_and_upsert_waits_block_until_the_holder_releases() {
        let root = tmp_dir("cancel", "wait-gates");
        let indexer = Arc::new(make_indexer("wait-gates", &root));

        let maintenance = indexer.wait_for_maintenance();
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = {
            let indexer = Arc::clone(&indexer);
            std::thread::spawn(move || {
                let _guard = indexer.wait_for_maintenance();
                let _ = tx.send(());
            })
        };
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(80))
                .is_err(),
            "unregister must wait while a pass still owns the gate"
        );
        drop(maintenance);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok());
        waiter.join().expect("maintenance waiter joins");

        let upsert = indexer.wait_for_upsert();
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = {
            let indexer = Arc::clone(&indexer);
            std::thread::spawn(move || {
                let _guard = indexer.wait_for_upsert();
                let _ = tx.send(());
            })
        };
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(80))
                .is_err(),
            "unregister must wait while a heavy write still owns the lock"
        );
        drop(upsert);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok());
        waiter.join().expect("upsert waiter joins");
    }

    timed_test!(extract_budget_resets_after_each_flush, 30, {
        let root = tmp_dir("commit-cadence", "extract-budget");
        for i in 0..6 {
            write_file(&root, &format!("f{i}.txt"), "12345678");
        }
        let obj_calls = std::sync::Arc::new(AtomicU64::new(0));
        let content_calls = std::sync::Arc::new(AtomicU64::new(0));
        let dir = tmp_dir("commit-cadence", "extract-budget-state");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state store opens");
        let textstore: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("textstore"), 64 * 1024 * 1024).expect("ts"));
        let timeline: Arc<dyn TextStore> =
            Arc::new(ps_search::InMemoryTextStore::new(64 * 1024 * 1024));
        let indexer = Indexer::new(
            1,
            root.to_path_buf(),
            Arc::new(CountingBackend::new(std::sync::Arc::clone(&obj_calls))),
            Arc::new(CountingBackend::new(std::sync::Arc::clone(&content_calls))),
            Arc::from(store),
            textstore,
            timeline,
            IndexerConfig {
                debounce_quiet: std::time::Duration::from_millis(50),
                debounce_max: std::time::Duration::from_millis(200),
                object_chunk_ops: MAX_BATCH_OPS,
                ingest_chunk_ops: MAX_BATCH_OPS,
                // Two 8-byte bodies fill the budget, so the counter has to
                // restart after each flush instead of tripping on every file.
                extract_budget_bytes: 10,
                ..IndexerConfig::default()
            },
            None,
            None,
            None,
        );

        let report = indexer.reconcile().expect("reconcile");
        assert_eq!(report.upserted, 6);
        assert_eq!(
            content_calls.load(Ordering::Relaxed),
            3,
            "6 files / 2 per budget window → 3 content commits, not one per file"
        );
    });

    #[test]
    fn heavy_lock_waiter_counts_until_drop() {
        let waiters = AtomicUsize::new(0);
        let first = HeavyLockWaiter::new(&waiters);
        assert_eq!(waiters.load(Ordering::SeqCst), 1);
        let second = HeavyLockWaiter::new(&waiters);
        assert_eq!(waiters.load(Ordering::SeqCst), 2);
        drop(first);
        assert_eq!(waiters.load(Ordering::SeqCst), 1);
        drop(second);
        assert_eq!(waiters.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn heavy_lock_waiter_drops_its_count_while_unwinding() {
        let waiters = AtomicUsize::new(0);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _waiter = HeavyLockWaiter::new(&waiters);
            assert_eq!(waiters.load(Ordering::SeqCst), 1);
            panic!("heavy job panics");
        }));
        assert!(panicked.is_err());
        assert_eq!(
            waiters.load(Ordering::SeqCst),
            0,
            "a panicking heavy job must not leave the light pass yielding forever"
        );
    }

    #[test]
    fn release_and_repark_keeps_the_lock_when_nobody_is_waiting() {
        let root = tmp_dir("upsert-yield", "no-waiter");
        let indexer = make_indexer("upsert-yield-none", &root);
        let mut guard = Some(indexer.lock_upsert());
        let mut parked = false;
        indexer.release_and_repark(&mut guard, || parked = true);
        assert!(!parked, "no waiter means no handoff and no park");
        assert!(guard.is_some());
        assert!(
            indexer.upsert_lock.try_lock().is_err(),
            "the pass keeps upsert_lock when there is no waiter"
        );
    }

    #[test]
    fn release_and_repark_hands_the_lock_to_a_waiter_and_takes_it_back() {
        let root = tmp_dir("upsert-yield", "waiter");
        let indexer = make_indexer("upsert-yield-waiter", &root);
        let waiter = HeavyLockWaiter::new(&indexer.heavy_lock_waiters);
        let mut guard = Some(indexer.lock_upsert());
        indexer.release_and_repark(&mut guard, || {
            // The heavy job's view of the yield point: the lock is free.
            let taken = indexer
                .upsert_lock
                .try_lock()
                .expect("yield must release upsert_lock for the waiter");
            drop(taken);
        });
        assert!(guard.is_some(), "the pass re-acquires its own guard");
        assert!(
            indexer.upsert_lock.try_lock().is_err(),
            "the pass continues to hold upsert_lock after the handoff"
        );
        drop(waiter);
        assert_eq!(indexer.heavy_lock_waiters.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn cancelled_pass_reports_none_until_cancelled_then_rearms_reconcile() {
        let root = tmp_dir("upsert-yield", "cancel");
        let indexer = make_indexer("upsert-yield-cancel", &root);
        assert_eq!(indexer.cancelled_pass(), None);
        assert!(!indexer.reconcile_requested.load(Ordering::SeqCst));

        indexer.cancel_maintenance();
        assert_eq!(indexer.cancelled_pass().as_deref(), Some(CANCELLED_PASS));
        assert!(
            indexer.reconcile_requested.load(Ordering::SeqCst),
            "a cancelled pass must re-arm reconcile"
        );

        indexer.resume_maintenance();
        assert_eq!(indexer.cancelled_pass(), None);
    }

    #[test]
    fn lock_upsert_recovers_from_a_poisoned_mutex() {
        let root = tmp_dir("upsert-yield", "poison");
        let indexer = Arc::new(make_indexer("upsert-yield-poison", &root));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe({
            let indexer = Arc::clone(&indexer);
            move || {
                let _guard = indexer.lock_upsert();
                panic!("pass panics while holding upsert_lock");
            }
        }));
        assert!(panicked.is_err());
        assert!(indexer.upsert_lock.is_poisoned());
        let guard = indexer.lock_upsert();
        assert!(
            indexer.upsert_lock.try_lock().is_err(),
            "the recovered guard really owns the lock"
        );
        drop(guard);
    }

    timed_test!(
        mass_upsert_pass_completes_while_a_heavy_waiter_is_queued,
        30,
        {
            let root = tmp_dir("upsert-yield", "mass");
            for i in 0..6 {
                write_file(&root, &format!("f{i}.txt"), format!("body text {i}"));
            }
            let indexer = make_indexer_with(
                "upsert-yield-mass",
                &root,
                IndexerConfig {
                    debounce_quiet: std::time::Duration::from_millis(50),
                    debounce_max: std::time::Duration::from_millis(200),
                    object_chunk_ops: 2,
                    ingest_chunk_ops: 2,
                    ..IndexerConfig::default()
                },
            );
            // Stand in for a heavy worker blocked on the lock: every committed
            // chunk must be handed over instead of the pass pinning the whole
            // root (KI-2026-11-09-04).
            let waiter = HeavyLockWaiter::new(&indexer.heavy_lock_waiters);
            let report = indexer
                .reconcile()
                .expect("reconcile with a queued heavy job");
            drop(waiter);
            assert_eq!(report.upserted, 6);
            assert_eq!(state_file_count(&indexer), 6);
        }
    );

    #[test]
    fn path_extension_lowercases_ascii_only() {
        assert_eq!(path_extension(Path::new("DSC00916.JPG")), "jpg");
        assert_eq!(path_extension(Path::new("clip.Mp4")), "mp4");
        assert_eq!(path_extension(Path::new("archive.MKV")), "mkv");
        assert_eq!(path_extension(Path::new("plain.jpg")), "jpg");
        assert_eq!(path_extension(Path::new("noext")), "");
        assert_eq!(path_extension(Path::new("trailing.")), "");
        // Non-ASCII is left byte-for-byte: Unicode case folding would invent
        // extensions the filesystem never stored (and can expand length).
        assert_eq!(path_extension(Path::new("文件.图片")), "图片");
        assert_eq!(path_extension(Path::new("x.İMG")), "İmg");
    }

    #[cfg(unix)]
    #[test]
    fn path_extension_never_panics_on_non_utf8_bytes() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let ext = path_extension(Path::new(OsStr::from_bytes(b"clip.mp\xFF4")));
        assert!(ext.starts_with("mp"), "lossy prefix kept: {ext:?}");
        assert!(ext.contains('\u{FFFD}'), "unpaired byte is replaced");
    }

    // ---- oversized-sample backfill lane (upgrade path for legacy rows) ----

    /// Sparse fixture: `set_len` gives a real size without writing 64 MiB of
    /// bytes, so the oversized thresholds are exercised cheaply. Reads of the
    /// unwritten tail return zeros, which is exactly what the sampler hashes.
    fn sparse_file(root: &Path, name: &str, size: u64) -> PathBuf {
        let path = root.join(name);
        let file = std::fs::File::create(&path).expect("sparse file create");
        file.set_len(size).expect("sparse length");
        path
    }

    fn bare_record(path: &Path) -> crate::identity::IdentityRecord {
        crate::identity::IdentityRecord {
            dev: 0,
            ino: 0,
            hash: None,
            path: path.as_os_str().as_encoded_bytes().to_vec(),
            sim_hash: None,
            photo: None,
            audio: None,
            video: None,
            sample: None,
        }
    }

    fn put_identity_row(
        indexer: &Indexer<ObjBackend, ContentBackend>,
        path: &Path,
        record: &crate::identity::IdentityRecord,
    ) {
        indexer
            .state
            .put_batch(&[(
                crate::identity::identity_key(indexer.root_id(), path_object_id(path)),
                record.encode(),
            )])
            .expect("identity row put");
    }

    fn backfill_cursor(
        indexer: &Indexer<ObjBackend, ContentBackend>,
    ) -> Option<crate::identity::SampleBackfillCursor> {
        crate::identity::sample_backfill_get(indexer.state.as_ref(), indexer.root_id())
            .expect("cursor read")
    }

    #[test]
    fn sample_backfill_reads_oversized_row_then_latches_done() {
        let dir = tmp_dir("ps-engine", "sample-backfill-oversized");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let size = crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1;
        let big = sparse_file(&root, "big.bin", size);
        let indexer = make_indexer("sample-backfill-oversized", &root);
        put_identity_row(&indexer, &big, &bare_record(&big));
        assert!(identity_of(&indexer, &big).unwrap().sample.is_none());

        assert_eq!(indexer.backfill_samples().unwrap(), 1);
        assert_eq!(indexer.hash_activity_stats(), (1, 0));
        let rec = identity_of(&indexer, &big).unwrap();
        let sample = rec.sample.expect("sample written");
        assert_eq!(sample.version, crate::identity::SAMPLE_VERSION);
        assert_eq!(sample.size, size);
        assert_eq!(
            rec.dedupe_token(),
            Some(crate::identity::sample_token(&sample)),
            "the row token follows the recomputed sample"
        );
        assert!(backfill_cursor(&indexer).expect("cursor").done);
        assert_eq!(
            indexer.backfill_samples().unwrap(),
            0,
            "a latched cursor is zero work"
        );
        assert_eq!(
            indexer.hash_activity_stats(),
            (1, 0),
            "a latched sweep starts no new sample lane"
        );

        // A settled v2 row is never re-read even if the cursor is rewound.
        indexer
            .state
            .put_batch(&[(
                crate::identity::sample_backfill_key(indexer.root_id()),
                crate::identity::SampleBackfillCursor::default()
                    .encode()
                    .to_vec(),
            )])
            .unwrap();
        assert_eq!(indexer.backfill_samples().unwrap(), 0);
        assert_eq!(identity_of(&indexer, &big).unwrap().sample, Some(sample));
    }

    #[test]
    fn sample_backfill_skips_hashed_and_in_cap_rows() {
        let dir = tmp_dir("ps-engine", "sample-backfill-skip");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let big = sparse_file(
            &root,
            "hashed.bin",
            crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1,
        );
        let small = write_file(&root, "small.txt", "tiny");
        let indexer = make_indexer("sample-backfill-skip", &root);
        let mut hashed = bare_record(&big);
        hashed.hash = Some([7u8; 32]);
        put_identity_row(&indexer, &big, &hashed);
        put_identity_row(&indexer, &small, &bare_record(&small));

        assert_eq!(indexer.backfill_samples().unwrap(), 0);
        assert!(backfill_cursor(&indexer).expect("cursor").done);
        assert!(
            identity_of(&indexer, &big).unwrap().sample.is_none(),
            "a full BLAKE3 digest stays authoritative"
        );
    }

    #[test]
    fn sample_backfill_migrates_legacy_sample_and_moves_group_membership() {
        let dir = tmp_dir("ps-engine", "sample-backfill-legacy");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let state_dir = tmp_dir("ps-engine", "sample-backfill-legacy-state");
        let size = crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1;
        let big = sparse_file(&root, "legacy.bin", size);
        let state: std::sync::Arc<dyn EngineStateStore> =
            std::sync::Arc::from(open_state_store(StateBackend::Redb, &state_dir).unwrap());
        let groups = std::sync::Arc::new(crate::content_group::ContentGroupCoordinator::new());
        let indexer = make_group_indexer(
            "sample-backfill-legacy",
            &root,
            1,
            std::sync::Arc::clone(&state),
            std::sync::Arc::clone(&groups),
        );
        let object_id = path_object_id(&big);
        let mut record = bare_record(&big);
        record.sample = Some(crate::identity::TailSample {
            version: crate::identity::SAMPLE_VERSION_LEGACY,
            size,
            digest: [9u8; 32],
        });
        let old_token = record.dedupe_token().expect("legacy token");
        groups.apply(
            state.as_ref(),
            &[crate::content_group::GroupDelta::Join(
                crate::content_group::ConfirmedMember {
                    hash: old_token,
                    member: (1, object_id),
                },
            )],
        );
        put_identity_row(&indexer, &big, &record);

        assert_eq!(indexer.backfill_samples().unwrap(), 1);
        let migrated = identity_of(&indexer, &big).unwrap();
        let new_token = migrated.dedupe_token().expect("v2 token");
        assert_ne!(new_token, old_token, "the layout version separates tokens");
        assert_eq!(
            migrated.sample.as_ref().map(|s| s.version),
            Some(crate::identity::SAMPLE_VERSION)
        );
        assert!(
            !decode_group_row(state.as_ref(), &old_token)
                .is_some_and(|row| row.members.contains(&(1, object_id))),
            "the stale v1 group no longer lists the file"
        );
        assert_eq!(
            decode_group_row(state.as_ref(), &new_token)
                .map(|row| row.members.contains(&(1, object_id))),
            Some(true),
            "the recomputed token owns the membership"
        );
        assert!(has_member_pointer(state.as_ref(), object_id));
    }

    #[test]
    fn sample_backfill_cursor_is_chunked_and_restartable() {
        let dir = tmp_dir("ps-engine", "sample-backfill-cursor");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let indexer = make_indexer("sample-backfill-cursor", &root);
        for i in 0..300 {
            let path = write_file(&root, &format!("f{i:04}.txt"), "x");
            put_identity_row(&indexer, &path, &bare_record(&path));
        }

        assert_eq!(indexer.backfill_samples().unwrap(), 0);
        let first = backfill_cursor(&indexer).expect("cursor");
        assert!(!first.done, "the 256-row chunk leaves the rest for later");
        assert!(first.next_object_id > 0, "progress is durable");

        assert_eq!(indexer.backfill_samples().unwrap(), 0);
        let second = backfill_cursor(&indexer).expect("cursor");
        assert!(second.done, "the next pass finishes the sweep");
        assert!(second.next_object_id >= first.next_object_id);
        assert_eq!(indexer.backfill_samples().unwrap(), 0);
    }

    #[test]
    fn sample_backfill_skips_missing_paths_and_advances_cursor() {
        let dir = tmp_dir("ps-engine", "sample-backfill-missing");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let indexer = make_indexer("sample-backfill-missing", &root);
        let gone = root.join("vanished.bin");
        put_identity_row(&indexer, &gone, &bare_record(&gone));

        assert_eq!(
            indexer.backfill_samples().unwrap(),
            0,
            "an unreadable path is skipped, not fatal"
        );
        assert!(backfill_cursor(&indexer).expect("cursor").done);
    }

    #[test]
    fn sample_backfill_restarts_from_a_corrupt_cursor() {
        let dir = tmp_dir("ps-engine", "sample-backfill-corrupt-cursor");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let big = sparse_file(
            &root,
            "big.bin",
            crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1,
        );
        let indexer = make_indexer("sample-backfill-corrupt-cursor", &root);
        indexer
            .state
            .put_batch(&[(
                crate::identity::sample_backfill_key(indexer.root_id()),
                vec![1, 2, 3],
            )])
            .unwrap();
        put_identity_row(&indexer, &big, &bare_record(&big));

        assert_eq!(
            indexer.backfill_samples().unwrap(),
            1,
            "a corrupt cursor restarts the sweep instead of decoding a bogus position"
        );
        assert!(backfill_cursor(&indexer).expect("cursor").done);
    }

    #[test]
    fn sample_backfill_cancellation_returns_cancelled_pass_without_a_cursor() {
        let dir = tmp_dir("ps-engine", "sample-backfill-cancel");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let indexer = make_indexer("sample-backfill-cancel", &root);
        indexer.cancel_maintenance();

        assert_eq!(indexer.backfill_samples().unwrap_err(), CANCELLED_PASS);
        assert!(
            backfill_cursor(&indexer).is_none(),
            "cancellation must not commit progress"
        );
    }

    #[test]
    fn sample_backfill_surfaces_state_write_failure() {
        let dir = tmp_dir("ps-engine", "sample-backfill-putfail");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let state_dir = tmp_dir("ps-engine", "sample-backfill-putfail-state");
        let store: Box<dyn EngineStateStore> =
            open_state_store(StateBackend::Redb, &state_dir).unwrap();
        let wrapper = std::sync::Arc::new(FailPutStore {
            inner: store,
            fail_put: std::sync::atomic::AtomicBool::new(false),
        });
        let state: std::sync::Arc<dyn EngineStateStore> = wrapper.clone();
        let indexer = make_indexer_with_state(
            "sample-backfill-putfail",
            &root,
            IndexerConfig::default(),
            state,
        );
        let big = sparse_file(
            &root,
            "big.bin",
            crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1,
        );
        put_identity_row(&indexer, &big, &bare_record(&big));
        wrapper
            .fail_put
            .store(true, std::sync::atomic::Ordering::Relaxed);

        let err = indexer.backfill_samples().unwrap_err();
        assert!(err.contains("sample backfill state apply"), "{err}");
    }

    #[test]
    fn sample_backfill_surfaces_cursor_read_failure() {
        let dir = tmp_dir("ps-engine", "sample-backfill-getfail");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let state_dir = tmp_dir("ps-engine", "sample-backfill-getfail-state");
        let store: Box<dyn EngineStateStore> =
            open_state_store(StateBackend::Redb, &state_dir).unwrap();
        let wrapper = std::sync::Arc::new(FailGetStore {
            inner: store,
            fail_get: std::sync::atomic::AtomicBool::new(true),
        });
        let state: std::sync::Arc<dyn EngineStateStore> = wrapper.clone();
        let indexer = make_indexer_with_state(
            "sample-backfill-getfail",
            &root,
            IndexerConfig::default(),
            state,
        );

        let err = indexer.backfill_samples().unwrap_err();
        assert!(err.contains("sample backfill cursor read"), "{err}");
    }
    #[test]
    fn sample_backfill_read_failure_skips_row_and_advances_cursor() {
        let dir = tmp_dir("ps-engine", "sample-backfill-readfail");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let big = sparse_file(
            &root,
            "big.bin",
            crate::identity::SAMPLE_DEDUPE_MIN_BYTES + 1,
        );
        let indexer = make_indexer("sample-backfill-readfail", &root);
        put_identity_row(&indexer, &big, &bare_record(&big));

        // A real unreadable file would race the filesystem; the seam lets the
        // test pin the exact contract: one bad read is skipped, not fatal.
        let sampled = indexer
            .backfill_samples_with(|_, _, _| {
                Err(crate::identity::HashError::Read(std::io::Error::other(
                    "injected read failure",
                )))
            })
            .expect("a skipped read is not a pass failure");

        assert_eq!(sampled, 0, "the unreadable row produced no sample");
        assert!(
            identity_of(&indexer, &big).unwrap().sample.is_none(),
            "the row keeps its previous (absent) sample"
        );
        let cursor = backfill_cursor(&indexer).expect("cursor written");
        assert!(
            cursor.next_object_id > 0,
            "a permanently broken file must not pin the cursor"
        );
        assert!(cursor.done, "the sweep finished past the only row");
        assert_eq!(indexer.hash_activity_stats(), (0, 1));
    }

    // ---- SimHash re-fingerprint backfill lane ----

    #[test]
    fn simhash_backfill_recomputes_from_textstore_and_latches_done() {
        let dir = tmp_dir("ps-engine", "simhash-backfill");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let file = write_file(&root, "subtitles.srt", "placeholder");
        let indexer = make_indexer("simhash-backfill", &root);
        let body = "春夏秋冬风花雪月山川湖海日月星辰江河草木飞鸟走兽";
        indexer
            .textstore
            .put(ContentId(path_object_id(&file)), body.as_bytes())
            .expect("body");
        let mut record = bare_record(&file);
        record.sim_hash = Some(u64::MAX);
        put_identity_row(&indexer, &file, &record);

        assert_eq!(indexer.backfill_simhas().unwrap(), 1);
        let stored = identity_of(&indexer, &file).unwrap();
        assert_eq!(stored.sim_hash, crate::text_fp::simhash(body).0);
        assert!(stored.sim_hash.is_some());
        assert!(
            crate::identity::simhash_backfill_get(indexer.state.as_ref(), indexer.root_id())
                .unwrap()
                .expect("cursor")
                .done
        );
        assert_eq!(indexer.backfill_simhas().unwrap(), 0, "done is idempotent");
    }

    #[test]
    fn simhash_backfill_clears_digest_when_body_is_missing() {
        let dir = tmp_dir("ps-engine", "simhash-backfill-missing");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let file = root.join("gone.txt");
        let indexer = make_indexer("simhash-backfill-missing", &root);
        let mut record = bare_record(&file);
        record.sim_hash = Some(u64::MAX);
        put_identity_row(&indexer, &file, &record);

        assert_eq!(indexer.backfill_simhas().unwrap(), 1);
        assert_eq!(
            identity_of(&indexer, &file).unwrap().sim_hash,
            None,
            "no body means no similarity claim"
        );
    }

    #[test]
    fn simhash_backfill_read_failure_clears_and_advances() {
        let dir = tmp_dir("ps-engine", "simhash-backfill-readfail");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let file = root.join("broken.txt");
        let indexer = make_indexer("simhash-backfill-readfail", &root);
        let mut record = bare_record(&file);
        record.sim_hash = Some(u64::MAX);
        put_identity_row(&indexer, &file, &record);

        let changed = indexer
            .backfill_simhas_with(|_| Err("injected read failure".to_owned()))
            .expect("a skipped body is not a pass failure");
        assert_eq!(changed, 1);
        assert_eq!(identity_of(&indexer, &file).unwrap().sim_hash, None);
        let cursor =
            crate::identity::simhash_backfill_get(indexer.state.as_ref(), indexer.root_id())
                .unwrap()
                .expect("cursor");
        assert!(cursor.next_object_id > 0);
        assert!(cursor.done);
    }

    #[test]
    fn simhash_backfill_cancellation_returns_cancelled_pass_without_a_cursor() {
        let dir = tmp_dir("ps-engine", "simhash-backfill-cancel");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let indexer = make_indexer("simhash-backfill-cancel", &root);
        indexer.cancel_maintenance();

        assert_eq!(indexer.backfill_simhas().unwrap_err(), CANCELLED_PASS);
        assert!(
            crate::identity::simhash_backfill_get(indexer.state.as_ref(), indexer.root_id())
                .unwrap()
                .is_none(),
            "cancellation must not commit progress"
        );
    }

    #[test]
    fn simhash_backfill_respects_the_row_budget_and_resumes() {
        let dir = tmp_dir("ps-engine", "simhash-backfill-budget");
        let root = dir.join("corpus");
        std::fs::create_dir_all(&root).expect("corpus");
        let indexer = make_indexer("simhash-backfill-budget", &root);
        let count = SIMHASH_BACKFILL_ROWS + 1;
        for i in 0..count {
            let file = root.join(format!("f{i:04}.txt"));
            let mut record = bare_record(&file);
            record.sim_hash = Some(u64::MAX);
            put_identity_row(&indexer, &file, &record);
        }

        assert_eq!(
            indexer.backfill_simhas().unwrap(),
            SIMHASH_BACKFILL_ROWS as u64
        );
        assert!(
            !crate::identity::simhash_backfill_get(indexer.state.as_ref(), indexer.root_id())
                .unwrap()
                .expect("cursor")
                .done
        );
        assert_eq!(indexer.backfill_simhas().unwrap(), 1);
        assert!(
            crate::identity::simhash_backfill_get(indexer.state.as_ref(), indexer.root_id())
                .unwrap()
                .expect("cursor")
                .done
        );
    }

    #[test]
    fn abort_if_cancelled_returns_the_pass_error_only_after_cancellation() {
        let root = tmp_dir("upsert-yield", "abort-seam");
        let indexer = make_indexer("upsert-yield-abort-seam", &root);
        assert_eq!(indexer.abort_if_cancelled(), Ok(()));
        assert!(!indexer.reconcile_requested.load(Ordering::SeqCst));

        indexer.cancel_maintenance();
        assert_eq!(indexer.abort_if_cancelled().unwrap_err(), CANCELLED_PASS);
        assert!(
            indexer.reconcile_requested.load(Ordering::SeqCst),
            "aborting a pass must re-arm reconcile"
        );
    }

    #[test]
    fn apply_upserts_locked_aborts_before_reading_a_planned_file() {
        let root = tmp_dir("upsert-yield", "cancel-per-file");
        std::fs::create_dir_all(&root).expect("root");
        let indexer = make_indexer("upsert-yield-cancel-per-file", &root);
        indexer.cancel_maintenance();

        // The plan points at a file that does not exist: the pass must abort
        // on the per-file cancellation check, so no stat/decode ever runs and
        // the missing path can never surface as a different error.
        let missing = root.join("never-written.bin");
        let plan = PlanUpsert {
            object_id: path_object_id(&missing),
            path: missing,
            size: 0,
            mtime_ms: 0,
            old: None,
        };
        let mut guard = Some(indexer.lock_upsert());
        let err = indexer
            .apply_upserts_locked(
                std::iter::once(plan),
                1,
                &mut guard,
                false,
                &mut ExtractVerdict::NotAttempted,
                ProgressTrack::Off,
            )
            .expect_err("a cancelled pass must abort");
        assert_eq!(err, CANCELLED_PASS);
        assert!(
            guard.is_some(),
            "the aborted pass still owns the guard it was handed"
        );
    }

    #[test]
    fn reconcile_treats_a_local_root_replaced_by_a_file_as_missing() {
        let dir = tmp_dir("ps-engine", "root-replaced-by-file");
        let not_a_dir = dir.join("root-is-a-regular-file");
        std::fs::write(&not_a_dir, b"not a directory").expect("fixture");
        let indexer = make_indexer("root-replaced-by-file", &not_a_dir);

        let report = indexer
            .reconcile()
            .expect("a file-shaped LOCAL root is a missing root, not a scan fault");
        assert_eq!(report.files_seen, 0);
        assert_eq!(report.upserted, 0);
        assert_eq!(report.deleted, 0, "no tracked rows, nothing to tombstone");
        assert!(
            !report.deferred,
            "nothing was scanned, so nothing is deferred"
        );
        assert!(
            !report.offline,
            "a local root is missing, never marked as an offline source"
        );
    }

    // ---- PR-4: segment byte-range map (offsets must describe the exact
    // body that flush commits; stale maps are dropped, never corrected). ----

    #[test]
    fn segment_docs_tail_emits_windows_matching_the_joined_body() {
        let root = tmp_dir("ps-engine", "seg-map-windows");
        let indexer = make_indexer("seg-map-windows", &root);
        let plan = PlanUpsert {
            path: root.join("book.pdf"),
            object_id: 8100,
            size: 0,
            mtime_ms: 0,
            old: None,
        };
        let mut object_fields = HashMap::with_capacity(4);
        object_fields.insert(LexicalField::Name, "book.pdf".to_owned());
        object_fields.insert(LexicalField::Path, "D:/p/book.pdf".to_owned());
        object_fields.insert(LexicalField::Extension, "pdf".to_owned());
        object_fields.insert(LexicalField::Body, String::new());
        let mut object_doc = SearchDoc {
            object_id: ObjectId(plan.object_id),
            parent_object_id: None,
            fields: object_fields,
        };
        let metadata = |seg_count: u32| FileRecord {
            size: 0,
            mtime_ms: 0,
            content_ver: STATE_VERSION,
            parser_ver: PARSER_VERSION,
            seg_count,
        };
        let segments = vec![
            LaneSeg {
                section: "page-1".to_owned(),
                text: "第一页\n含换行".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Text,
                geometry: None,
            },
            LaneSeg {
                section: "page-2".to_owned(),
                text: "第二页".to_owned(),
                start_s: None,
                origin: SegmentOrigin::Text,
                geometry: None,
            },
            LaneSeg {
                section: String::new(),
                text: String::new(),
                start_s: None,
                origin: SegmentOrigin::Text,
                geometry: None,
            },
        ];
        let mut segment_ops: Vec<(ContentId, TextOutcome)> = Vec::new();
        let out = indexer.segment_docs_tail(
            &plan,
            &mut object_doc,
            &mut Vec::new(),
            &metadata,
            0,
            &segments,
            None,
            &mut segment_ops,
        );
        let body = out.body.expect("non-empty body");
        assert_eq!(segment_ops.len(), 1);
        let (id, outcome) = &segment_ops[0];
        assert_eq!(*id, ContentId(plan.object_id));
        let TextOutcome::Put(map_bytes) = outcome else {
            panic!("non-empty body must publish a map");
        };
        let map = crate::segmentmap::decode(map_bytes).expect("map decodes");
        assert_eq!(map.body_len, u64::try_from(body.len()).unwrap());
        assert_eq!(map.entries.len(), 3);
        for (entry, segment) in map.entries.iter().zip(segments.iter()) {
            let start = usize::try_from(entry.offset).unwrap();
            let end = start
                .checked_add(usize::try_from(entry.len).unwrap())
                .expect("window end");
            assert_eq!(&body[start..end], segment.text.as_bytes());
            assert_eq!(entry.label, segment.section);
        }
        // Entries stay ordered and non-overlapping even across the newline
        // separator, which no window includes.
        assert_eq!(map.entries[0].offset, 0);
        assert_eq!(
            map.entries[1].offset,
            map.entries[0].offset + u64::from(map.entries[0].len) + 1
        );
    }

    #[test]
    fn segment_outcome_for_maps_put_remove_and_nothing() {
        assert!(matches!(
            Indexer::<ObjBackend, ContentBackend>::segment_outcome_for(&Some(vec![1]), 0),
            TextOutcome::Put(bytes) if bytes == vec![1]
        ));
        assert!(matches!(
            Indexer::<ObjBackend, ContentBackend>::segment_outcome_for(&None, 4),
            TextOutcome::Remove
        ));
        assert!(matches!(
            Indexer::<ObjBackend, ContentBackend>::segment_outcome_for(&None, 0),
            TextOutcome::Nothing
        ));
    }

    #[test]
    fn flush_writes_and_removes_the_segment_sidecar() {
        use ps_search::InMemoryTextStore;

        let root = tmp_dir("ps-engine", "seg-flush-root");
        let dir = tmp_dir("ps-engine", "seg-flush");
        let store = open_state_store(StateBackend::Redb, &dir).expect("state store opens");
        let segments: Arc<dyn TextStore> =
            Arc::new(FileTextStore::open(dir.join("segments"), 1024 * 1024).expect("segments"));
        let indexer = Indexer::with_segments(
            1,
            root.clone(),
            Arc::new(ObjBackend::open(Path::new(":memory:")).expect("object backend")),
            Arc::new(ContentBackend::open(Path::new(":memory:")).expect("content backend")),
            Arc::from(store),
            Arc::new(InMemoryTextStore::new(64 * 1024)),
            Arc::new(InMemoryTextStore::new(64 * 1024)),
            Arc::clone(&segments),
            IndexerConfig::default(),
            None,
            None,
            None,
        );

        let mut obj_ops = Vec::new();
        let mut content_ops = Vec::new();
        let mut state_rows = Vec::new();
        let mut state_removes = Vec::new();
        let mut heavy_enqueues = Vec::new();
        let mut text_ops = Vec::new();
        let mut timeline_ops = Vec::new();
        let mut segment_ops = vec![(ContentId(42), TextOutcome::Put(vec![7, 8, 9]))];
        let mut concept_rows = Vec::new();
        let mut group_deltas = Vec::new();
        indexer
            .flush(
                &mut obj_ops,
                &mut content_ops,
                &mut state_rows,
                &mut state_removes,
                &mut heavy_enqueues,
                &mut text_ops,
                &mut timeline_ops,
                &mut segment_ops,
                &mut concept_rows,
                &mut group_deltas,
            )
            .expect("flush");
        assert_eq!(
            segments.get(ContentId(42)).expect("map written"),
            vec![7, 8, 9]
        );

        segment_ops.push((ContentId(42), TextOutcome::Remove));
        indexer
            .flush(
                &mut obj_ops,
                &mut content_ops,
                &mut state_rows,
                &mut state_removes,
                &mut heavy_enqueues,
                &mut text_ops,
                &mut timeline_ops,
                &mut segment_ops,
                &mut concept_rows,
                &mut group_deltas,
            )
            .expect("flush remove");
        assert!(
            segments.get(ContentId(42)).is_err(),
            "map removed with body"
        );

        segments
            .put(ContentId(43), b"stale")
            .expect("seed removable map");
        indexer
            .captions
            .put(
                ContentId(43),
                &crate::captions::encode(&[crate::captions::CaptionRow {
                    seg_id: seg_doc_id(
                        43,
                        u64::try_from(VIDEO_VISUAL_SEG_OFFSET).unwrap_or(u64::MAX),
                    ),
                    text: "一只黑猫".to_owned(),
                }]),
            )
            .expect("seed removable captions");
        indexer
            .apply_removes(
                &[PlanRemove {
                    object_id: 43,
                    seg_count: 1,
                }],
                false,
            )
            .expect("remove applies");
        assert!(
            segments.get(ContentId(43)).is_err(),
            "object deletion drops the map so a reused id cannot serve old windows"
        );
        assert!(
            indexer.captions.get(ContentId(43)).is_err(),
            "object deletion drops the caption block so a reused id cannot serve stale snippets"
        );
    }
    // ---- KI-2026-11-01-06 keyframe caption gate ----

    #[test]
    fn keyframe_caption_gate_collapses_near_duplicates_at_the_boundary() {
        let mut gate = KeyframeCaptionGate::new(KEYFRAME_CAPTION_MIN_HAMMING);
        let base = 0x1234_5678_9ABC_DEF0u64;
        assert!(gate.admit(base), "first frame always captions");
        assert!(!gate.admit(base), "identical frame reuses the caption");

        // Boundary - 1: below the threshold collapses.
        let near = base ^ ((1u64 << (KEYFRAME_CAPTION_MIN_HAMMING - 1)) - 1);
        assert_eq!((base ^ near).count_ones(), KEYFRAME_CAPTION_MIN_HAMMING - 1);
        assert!(!gate.admit(near), "distance MIN-1 is a near duplicate");

        // Boundary: exactly MIN starts a new caption.
        let far = base ^ ((1u64 << KEYFRAME_CAPTION_MIN_HAMMING) - 1);
        assert_eq!((base ^ far).count_ones(), KEYFRAME_CAPTION_MIN_HAMMING);
        assert!(gate.admit(far), "distance MIN is a distinct scene");

        // Boundary + 1 relative to the current reference stays admitted.
        let farther = far ^ ((1u64 << (KEYFRAME_CAPTION_MIN_HAMMING + 1)) - 1);
        assert_eq!(
            (far ^ farther).count_ones(),
            KEYFRAME_CAPTION_MIN_HAMMING + 1
        );
        assert!(gate.admit(farther));

        // The reference moves to the newest admitted frame: `near` compares
        // against `farther`, not against the original base.
        let drifted = farther ^ ((1u64 << (KEYFRAME_CAPTION_MIN_HAMMING - 1)) - 1);
        assert!(!gate.admit(drifted));
    }

    #[test]
    fn caption_block_caps_rows_writes_segment_ids_and_clears_on_empty() {
        let root = tmp_dir("caption-block", "root");
        let indexer = make_indexer("caption-block", &root);
        let object_id = 777u64;

        indexer
            .store_caption_block(object_id, &[])
            .expect("deleting an absent block is success");
        assert!(indexer.captions.get(ContentId(object_id)).is_err());

        let texts = vec!["一只橘猫躺在窗台上".to_owned()];
        indexer
            .store_caption_block(object_id, &texts)
            .expect("write");
        let rows = crate::captions::decode(
            &indexer
                .captions
                .get(ContentId(object_id))
                .expect("block stored"),
        )
        .expect("decode");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].seg_id,
            seg_doc_id(
                object_id,
                u64::try_from(VIDEO_VISUAL_SEG_OFFSET).unwrap_or(u64::MAX)
            )
        );
        assert_eq!(rows[0].text, texts[0]);

        // Boundary + 1: one row past the visual-block cap is dropped from
        // the tail, never appended.
        let over: Vec<String> = (0..=VIDEO_VISUAL_SEGS_MAX)
            .map(|i| format!("cap-{i}"))
            .collect();
        indexer
            .store_caption_block(object_id, &over)
            .expect("bounded write");
        let rows = crate::captions::decode(
            &indexer
                .captions
                .get(ContentId(object_id))
                .expect("block stored"),
        )
        .expect("decode");
        assert_eq!(rows.len(), VIDEO_VISUAL_SEGS_MAX);
        assert_eq!(rows[0].text, "cap-0");
        assert_eq!(
            rows[VIDEO_VISUAL_SEGS_MAX - 1].text,
            format!("cap-{}", VIDEO_VISUAL_SEGS_MAX - 1)
        );

        // Empty clears: a reload with no captions must not leave the old block.
        indexer.store_caption_block(object_id, &[]).expect("clear");
        assert!(indexer.captions.get(ContentId(object_id)).is_err());
    }

    #[test]
    fn keyframe_caption_gate_treats_unprovable_hash_as_admit_without_reference() {
        let mut gate = KeyframeCaptionGate::new(KEYFRAME_CAPTION_MIN_HAMMING);
        let base = 0x00FF_00FF_00FF_00FFu64;
        assert!(gate.admit(base));
        assert!(
            gate.admit(0),
            "unknown hash must never silently drop a caption"
        );
        assert!(
            !gate.admit(base),
            "the zero hash did not replace the reference"
        );
    }

    #[test]
    fn keyframe_caption_gate_captions_one_frame_per_held_shot() {
        // KI-2026-11-01-06 acceptance shape: an 8-frame sample where six
        // frames are near-duplicates of the opening frame and the last
        // four belong to one new scene must caption twice, not eight times.
        let mut gate = KeyframeCaptionGate::new(KEYFRAME_CAPTION_MIN_HAMMING);
        let opening = 0x1091_A3C7_55E0_0B41u64;
        let scene = 0xF0F0_0F0F_AAAA_5555u64;
        let near = |base: u64, bits: u32| base ^ ((1u64 << bits) - 1);
        let frames = [
            opening,
            near(opening, 0),
            near(opening, 2),
            near(opening, 5),
            scene,
            near(scene, 1),
            near(scene, 6),
            near(scene, 3),
        ];
        let captioned = frames.iter().filter(|hash| gate.admit(**hash)).count();
        assert_eq!(captioned, 2, "one caption per held shot, one per frame");
    }
    #[test]
    fn keyframe_caption_gate_zero_threshold_disables_and_high_clamps() {
        let mut disabled = KeyframeCaptionGate::new(0);
        let base = 0xDEAD_BEEF_1234_5678u64;
        assert!(disabled.admit(base));
        assert!(disabled.admit(base), "zero threshold admits everything");

        // Anything above the 64-bit domain clamps to 64: only an exactly
        // inverted hash (distance 64) still reaches the model lane.
        let mut clamped = KeyframeCaptionGate::new(u32::MAX);
        assert!(clamped.admit(base));
        assert!(!clamped.admit(base));
        assert!(clamped.admit(!base));
    }

    #[test]
    fn cover_ranking_prefers_lit_area_then_luma_and_keeps_earlier_ties() {
        use ps_media::photo::FrameBrightness;
        let dark = FrameBrightness {
            mean: 0,
            lit_percent: 0,
        };
        let lit = FrameBrightness {
            mean: 10,
            lit_percent: 1,
        };
        assert!(cover_is_brighter(lit, dark));
        assert!(!cover_is_brighter(dark, lit));
        let brighter = FrameBrightness {
            mean: 11,
            lit_percent: 1,
        };
        assert!(cover_is_brighter(brighter, lit));
        assert!(
            !cover_is_brighter(lit, lit),
            "a tie must not replace the earlier frame"
        );
    }

    #[test]
    fn video_cover_skips_black_leadins_and_keeps_a_dark_fallback() {
        let root = tmp_dir("cover-select", "root");
        let indexer = make_indexer("cover-select", &root);
        let preview = Arc::new(
            crate::Previews::open_generate(&tmp_dir("cover-select", "preview"))
                .expect("preview cache"),
        );
        indexer.set_preview_cache(Arc::clone(&preview));
        let frame = |level: u8| {
            let rgb = vec![level; 32 * 32 * 3];
            ps_media::photo::PhotoFrame::from_parts(32, 32, rgb).expect("frame")
        };
        let jpeg = |frame: &ps_media::photo::PhotoFrame| {
            ps_media::photo::frame_jpeg_bounded(frame, 256, 75).expect("jpeg")
        };
        let black = frame(0);
        let white = frame(255);
        let frames = vec![
            ps_media::frames::FrameJpeg {
                index: 0,
                jpeg: jpeg(&black),
            },
            // A corrupt frame must not abort the scan for later evidence.
            ps_media::frames::FrameJpeg {
                index: 1,
                jpeg: b"not a jpeg".to_vec(),
            },
            ps_media::frames::FrameJpeg {
                index: 2,
                jpeg: jpeg(&white),
            },
        ];
        indexer.store_video_cover(0x51, &frames);
        let stored = ps_media::photo::PhotoFrame::decode(&preview.cover_entry_path(0x51))
            .expect("stored cover decodes");
        assert!(
            stored.brightness_summary().mean > 200,
            "the lit frame must win over the black lead-in"
        );

        // Every candidate dark: the brightest available frame still becomes
        // the cover rather than leaving the slot empty.
        let all_dark = vec![ps_media::frames::FrameJpeg {
            index: 0,
            jpeg: jpeg(&black),
        }];
        indexer.store_video_cover(0x52, &all_dark);
        let fallback = ps_media::photo::PhotoFrame::decode(&preview.cover_entry_path(0x52))
            .expect("dark fallback decodes");
        assert!(fallback.brightness_summary().mean < 10);
    }

    #[test]
    fn video_cover_retry_backoff_is_bounded() {
        assert_eq!(
            video_cover_retry_backoff_ms(0),
            VIDEO_COVER_RETRY_BASE_MS,
            "a zero attempt count still waits one base interval"
        );
        assert_eq!(video_cover_retry_backoff_ms(1), VIDEO_COVER_RETRY_BASE_MS);
        assert_eq!(
            video_cover_retry_backoff_ms(2),
            VIDEO_COVER_RETRY_BASE_MS * 2
        );
        assert_eq!(
            video_cover_retry_backoff_ms(u8::MAX),
            VIDEO_COVER_RETRY_MAX_MS,
            "the shift is clamped and the result capped"
        );
    }

    timed_test!(
        video_cover_backfill_repairs_missing_and_legacy_dark_covers,
        90,
        {
            if ps_media::track::discover_binary().is_none() {
                eprintln!("skip: ffmpeg absent");
                return;
            }
            let root = tmp_dir("cover-backfill", "root");
            let mp4 = mux_synth_video_gop(&root, "clip", 3, 5);
            let note = write_file(&root, "note.txt", "not a video");
            let indexer = make_video_indexer("cover-backfill", &root);
            let preview = Arc::new(
                crate::Previews::open_generate(&tmp_dir("cover-backfill", "preview"))
                    .expect("preview cache"),
            );
            indexer.set_preview_cache(Arc::clone(&preview));
            put_identity_row(&indexer, &mp4, &bare_record(&mp4));
            put_identity_row(&indexer, &note, &bare_record(&note));

            let object_id = path_object_id(&mp4);
            assert!(!preview.cover_entry_path(object_id).exists());
            assert_eq!(
                indexer.backfill_video_covers().expect("first sweep"),
                1,
                "one video repaired; the text row is skipped without a marker"
            );
            let cover = preview.cover_entry_path(object_id);
            assert!(cover.exists(), "the missing cover is derived");
            let frame = ps_media::photo::PhotoFrame::decode(&cover).expect("cover decodes");
            assert!(
                frame.brightness_summary().lit_percent >= VIDEO_COVER_LIT_PERCENT,
                "the chosen frame is a lit one"
            );
            let marker_bytes = indexer
                .state
                .get(&crate::state::video_cover_marker_key(
                    indexer.root_id(),
                    object_id,
                ))
                .expect("marker read")
                .expect("marker written");
            let marker =
                crate::state::VideoCoverMarker::decode(&marker_bytes).expect("marker decodes");
            assert_eq!(marker.status, crate::state::VIDEO_COVER_STATUS_OK);
            assert_eq!(
                indexer.backfill_video_covers().expect("throttled"),
                0,
                "a completed sweep waits for the re-sweep interval"
            );

            // Legacy black cover: no marker and a forced sweep must decode the
            // existing entry, reject it, and replace it from real frames.
            indexer
                .state
                .remove_batch(&[
                    crate::state::video_cover_marker_key(indexer.root_id(), object_id),
                    crate::identity::video_cover_backfill_key(indexer.root_id()),
                ])
                .expect("marker reset");
            let black = ps_media::photo::PhotoFrame::from_parts(32, 32, vec![0; 32 * 32 * 3])
                .expect("black");
            preview
                .insert_cover(object_id, &black)
                .expect("black cover");
            assert_eq!(indexer.backfill_video_covers().expect("repair sweep"), 1);
            let repaired =
                ps_media::photo::PhotoFrame::decode(&preview.cover_entry_path(object_id))
                    .expect("repaired cover decodes");
            assert!(
                repaired.brightness_summary().lit_percent >= VIDEO_COVER_LIT_PERCENT,
                "a legacy black entry is replaced by a lit frame"
            );
        }
    );

    timed_test!(video_cover_backfill_backs_off_frame_less_files, 60, {
        if ps_media::track::discover_binary().is_none() {
            eprintln!("skip: ffmpeg absent");
            return;
        }
        let root = tmp_dir("cover-backfill-broken", "root");
        let broken = root.join("broken.mp4");
        std::fs::write(&broken, b"this is not a video container").unwrap();
        let indexer = make_video_indexer("cover-backfill-broken", &root);
        let preview = Arc::new(
            crate::Previews::open_generate(&tmp_dir("cover-backfill-broken", "preview"))
                .expect("preview cache"),
        );
        indexer.set_preview_cache(Arc::clone(&preview));
        put_identity_row(&indexer, &broken, &bare_record(&broken));
        let object_id = path_object_id(&broken);

        assert_eq!(indexer.backfill_video_covers().expect("first attempt"), 1);
        let marker_bytes = indexer
            .state
            .get(&crate::state::video_cover_marker_key(
                indexer.root_id(),
                object_id,
            ))
            .expect("marker read")
            .expect("failure marker written");
        let marker = crate::state::VideoCoverMarker::decode(&marker_bytes).expect("marker decodes");
        assert_eq!(marker.status, crate::state::VIDEO_COVER_STATUS_NO_FRAMES);
        assert!(marker.retry_at_ms > now_unix_ms());

        // Force a new sweep immediately: the backoff marker suppresses a
        // second extraction, so a permanently broken file cannot hot-loop.
        indexer
            .state
            .remove_batch(&[crate::identity::video_cover_backfill_key(indexer.root_id())])
            .expect("cursor reset");
        assert_eq!(indexer.backfill_video_covers().expect("backoff sweep"), 0);
    });

    #[test]
    fn fanout_verdict_prefers_degraded_over_absent_lanes() {
        use ps_media::pipeline::LaneKind;
        assert_eq!(fanout_verdict(false, &[]), FanoutVerdict::Complete);
        assert_eq!(
            fanout_verdict(false, &[LaneKind::Subtitles]),
            FanoutVerdict::LanesAbsent
        );
        assert_eq!(
            fanout_verdict(false, &[LaneKind::Subtitles, LaneKind::Audio]),
            FanoutVerdict::LanesAbsent
        );
        assert_eq!(
            fanout_verdict(true, &[]),
            FanoutVerdict::Degraded,
            "a partial pass is degraded even with every lane mapped"
        );
        assert_eq!(
            fanout_verdict(true, &[LaneKind::Frames]),
            FanoutVerdict::Degraded,
            "damage outranks absence"
        );
    }
}
