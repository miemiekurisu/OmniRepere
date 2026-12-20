//! Batch 1A/1C bridge services.
//!
//! `IndexIngestVisitor`: streaming scanner → backend batches (used by
//! `Engine::scan_root`). `IndexService`: the daemon-side maintenance plane
//! driving per-root watchers and incremental indexing (Batch 1B/1C, doc
//! §11/§12/§52): one loop thread reconciles business-truth roots with the
//! engine registry, then ticks every live indexer via `process_pending`
//! (which routes through `reconcile` whenever a reconcile source is set).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::Engine;
use ps_engine_state::EngineStateStore;
use ps_fs::{ScanVisitor, ScannedFile, WatchMode};
use ps_search::backend::{IndexOp, LexicalField, SearchBackend, SearchDoc};

const INGEST_CHUNK: usize = 2_000;
/// Bounded commit retry policy (ADR-SEARCH-002): the upstream Windows race
/// fails ~1/20 commits; exponential backoff 250ms*2^k over 4 attempts ≈ 3.75s
/// then the batch is skipped (warn + continue) so one busy window never
/// stalls the scan. A later rescan heals the gap.
const RETRY_ATTEMPTS: u32 = 4;
const RETRY_BACKOFF_BASE_MS: u64 = 250;

pub struct IndexIngestVisitor<'a, B: SearchBackend> {
    backend: &'a B,
    root_id: u64,
    state: &'a dyn EngineStateStore,
    pending: Vec<IndexOp>,
    pending_records: Vec<(u64, crate::state::FileRecord)>,
    files_seen: u64,
    /// Root cause of the last failed flush, if any (ADR-SEARCH-002).
    error: Option<String>,
    /// Sticky quick-scan state fault; unlike backend batches it must stop.
    state_error: Option<String>,
    /// Files whose batch was skipped after commit failures.
    skipped_files: u64,
}

impl<'a, B: SearchBackend> IndexIngestVisitor<'a, B> {
    pub fn new(backend: &'a B, root_id: u64, state: &'a dyn EngineStateStore) -> Self {
        Self {
            backend,
            root_id,
            state,
            pending: Vec::with_capacity(INGEST_CHUNK),
            pending_records: Vec::with_capacity(INGEST_CHUNK),
            files_seen: 0,
            error: None,
            state_error: None,
            skipped_files: 0,
        }
    }

    /// Flushes the pending batch with bounded retry (ADR-SEARCH-002): the
    /// upstream Windows commit race fails ~1/20 commits; failing batches are
    /// skipped (warn + continue) and healed by the next rescan.
    pub fn flush(&mut self) -> Result<(), String> {
        if let Some(err) = self.state_error.clone() {
            return Err(err);
        }
        if let Some(err) = self.error.clone() {
            return Err(err);
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut last_err: Option<String> = None;
        for attempt in 0..=RETRY_ATTEMPTS {
            match self.backend.apply_batch(&self.pending) {
                Ok(_token) => {
                    let records = std::mem::take(&mut self.pending_records)
                        .into_iter()
                        .map(|(object_id, record)| {
                            (
                                crate::state::file_key(self.root_id, object_id),
                                record.encode().to_vec(),
                            )
                        })
                        .collect::<Vec<_>>();
                    if let Err(e) = self.state.put_batch(&records) {
                        let deletes = self
                            .pending
                            .iter()
                            .filter_map(|op| match op {
                                IndexOp::Upsert(doc) => Some(IndexOp::Delete(doc.object_id)),
                                IndexOp::Delete(_) => None,
                            })
                            .collect::<Vec<_>>();
                        if let Err(delete_err) = self.backend.apply_batch(&deletes) {
                            self.state_error =
                                Some(format!("quick scan state rollback failed: {delete_err}"));
                            self.error = self.state_error.clone();
                            return Err(self
                                .state_error
                                .clone()
                                .unwrap_or_else(|| "state error".into()));
                        }
                        self.pending.clear();
                        self.state_error = Some(format!("quick scan state write failed: {e}"));
                        self.error = self.state_error.clone();
                        return Err(self
                            .state_error
                            .clone()
                            .unwrap_or_else(|| "state error".into()));
                    }
                    self.pending.clear();
                    return Ok(());
                }
                Err(e) => {
                    last_err = Some(e.to_string());
                    if attempt < RETRY_ATTEMPTS {
                        std::thread::sleep(Duration::from_millis(RETRY_BACKOFF_BASE_MS << attempt));
                    }
                }
            }
        }
        let msg = last_err.unwrap_or_else(|| "ingest failed with no error detail".to_owned());
        self.error = Some(msg.clone());
        Err(msg)
    }

    /// Root-cause failure recorded by the last failed flush, if any.
    pub fn error(&self) -> Option<&String> {
        self.error.as_ref()
    }

    /// Files whose batch was skipped after commit failures (warn policy).
    pub fn skipped_files(&self) -> u64 {
        self.skipped_files
    }

    /// Drops the failed batch: warn + continue. A refused writer lock must
    /// not stall the whole scan; a later rescan heals the gap.
    fn skip_pending(&mut self) {
        let bad = std::mem::take(&mut self.pending);
        self.pending_records.clear();
        self.skipped_files += bad.len() as u64;
        self.error = None;
        tracing::warn!(
            skipped = bad.len() as u64,
            "ingest batch skipped after repeated commit failures; rescan will heal the gap"
        );
    }
}

impl<B: SearchBackend> ScanVisitor for IndexIngestVisitor<'_, B> {
    fn visit(&mut self, file: &ScannedFile) -> bool {
        let mut fields = HashMap::with_capacity(4);
        fields.insert(LexicalField::Name, file.file_name.clone());
        // single truth: the full physical path as display projection (doc §34)
        fields.insert(LexicalField::Path, file.path.to_string_lossy().into_owned());
        // The Extension field is a lowercase type token: the heavy pass
        // normalizes it through `path_extension`, and `extension_filters`
        // lowercases the query side, so a `jpg` lane also claims a DSLR
        // `.JPG` light-pass row instead of silently dropping it (doc §17.1).
        fields.insert(LexicalField::Extension, file.extension.to_ascii_lowercase());
        fields.insert(
            LexicalField::Body,
            String::new(), // content search lands with ContentIndex (1D)
        );
        let doc = SearchDoc {
            object_id: ps_search::ObjectId(crate::path_object_id(&file.path)),
            parent_object_id: None,
            fields,
        };
        self.pending.push(IndexOp::Upsert(doc));
        let modified_ms = file
            .modified
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |duration| {
                u64::try_from(duration.as_millis()).unwrap_or(0)
            });
        let object_id = crate::path_object_id(&file.path);
        self.pending_records.push((
            object_id,
            crate::state::FileRecord {
                size: file.size,
                mtime_ms: modified_ms,
                content_ver: 0,
                parser_ver: 0,
                seg_count: 0,
            },
        ));
        self.files_seen += 1;
        if self.pending.len() >= INGEST_CHUNK && self.flush().is_err() {
            if self.state_error.is_some() {
                return false;
            }
            self.skip_pending();
        }
        true
    }
}

/// Knobs for the maintenance loop. All bounded (doc §6/§52).
#[derive(Debug, Clone)]
pub struct IndexServiceConfig {
    /// Maintenance loop period: registry reconciliation + indexer ticks.
    pub tick: Duration,
    /// Watch strategy handed to every registered root.
    pub watch: WatchMode,
    /// Per-root watcher queue cap (drop-new + reconcile on overflow).
    pub queue_cap: usize,
    /// Per-root indexer policy (debounce windows, reconcile cadence,
    /// scan/content budgets).
    pub indexer: crate::indexer::IndexerConfig,
    /// Fixed root-maintenance worker count. Values below 1 normalize to 1
    /// and values above [`ROOT_WORKERS_MAX`] clamp to the hard cap, so the
    /// service never creates an unbounded thread set.
    pub root_workers: usize,
}

impl Default for IndexServiceConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(200),
            watch: WatchMode::Native,
            queue_cap: 8_192,
            indexer: crate::indexer::IndexerConfig::default(),
            root_workers: ROOT_WORKERS_DEFAULT,
        }
    }
}

/// Default root-worker count: one root may spend minutes on a cold scan while
/// the second worker keeps every other root moving.
pub const ROOT_WORKERS_DEFAULT: usize = 2;
/// Hard cap on root-maintenance workers (AGENTS.md §1: bounded threads).
pub const ROOT_WORKERS_MAX: usize = 4;
/// Hard cap on queued root ids. Enqueue is deduped per root, so this only
/// bounds the number of distinct roots awaiting a pass.
const ROOT_TASK_QUEUE_CAP: usize = 4_096;

#[must_use]
fn normalize_root_workers(count: usize) -> usize {
    count.clamp(1, ROOT_WORKERS_MAX)
}

/// Bounded, deduplicating handoff between the maintenance loop and the fixed
/// root workers. `scheduled` stays set while a root is queued OR running, so
/// a long pass receives exactly one outstanding task.
#[derive(Debug, Default)]
struct RootTaskState {
    queue: VecDeque<u64>,
    scheduled: HashSet<u64>,
    closed: bool,
}

#[derive(Debug)]
struct RootTaskQueue {
    state: Mutex<RootTaskState>,
    signal: Condvar,
    cap: usize,
}

/// Outcome of one scheduling attempt. The distinct variants matter to the
/// maintenance loop: only `Full`/`Closed` stop the whole tick, whereas
/// `AlreadyScheduled` is per-root and must not starve higher root ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnqueueOutcome {
    Enqueued,
    AlreadyScheduled,
    Full,
    Closed,
}

impl RootTaskQueue {
    fn new(cap: usize) -> Self {
        Self {
            state: Mutex::new(RootTaskState::default()),
            signal: Condvar::new(),
            cap: cap.max(1),
        }
    }

    /// Queues one pass for `root_id`. A root that is already queued/running is
    /// reported separately from a full or closed queue, so one busy root
    /// cannot stop the caller from scheduling its siblings.
    fn try_enqueue(&self, root_id: u64) -> EnqueueOutcome {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if state.closed {
            return EnqueueOutcome::Closed;
        }
        if state.scheduled.contains(&root_id) {
            return EnqueueOutcome::AlreadyScheduled;
        }
        if state.queue.len() >= self.cap {
            return EnqueueOutcome::Full;
        }
        state.queue.push_back(root_id);
        state.scheduled.insert(root_id);
        self.signal.notify_one();
        EnqueueOutcome::Enqueued
    }

    fn pop(&self, stop: &AtomicBool) -> Option<u64> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        loop {
            if state.closed || stop.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(root_id) = state.queue.pop_front() {
                return Some(root_id);
            }
            state = self
                .signal
                .wait_timeout(state, Duration::from_millis(200))
                .unwrap_or_else(|poison| poison.into_inner())
                .0;
        }
    }

    fn finish(&self, root_id: u64) {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .scheduled
            .remove(&root_id);
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        state.closed = true;
        self.signal.notify_all();
    }
}

/// Runs the daemon-side indexing loop on one dedicated thread.
pub struct IndexService {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    queue: Arc<RootTaskQueue>,
    workers: Vec<JoinHandle<()>>,
    engine: Arc<Engine>,
}

impl IndexService {
    /// Starts with defaults (200 ms tick, native watcher, 8k queue cap).
    pub fn start(engine: Arc<Engine>) -> Self {
        Self::start_with(engine, IndexServiceConfig::default())
    }

    pub fn start_with(engine: Arc<Engine>, config: IndexServiceConfig) -> Self {
        // Config -> engine lane policy handoff. `register_root` overrides the
        // per-root lanes with the engine's live policy, so missing durable
        // keys must be seeded here or the mapped `[index]` flags are
        // discarded. This never overwrites a value the settings UI saved.
        let lanes = crate::AnalysisLanes {
            l2: config.indexer.l2,
            l2_clip: config.indexer.l2_clip,
            video_frames: config.indexer.video_frames,
            video_asr_seconds: config.indexer.video_asr_seconds,
            concepts: config.indexer.concepts,
        };
        if let Err(e) = engine.seed_analysis_lanes_from_config(lanes) {
            tracing::error!(
                error = %e,
                "analysis lane config seed failed; keeping the persisted policy"
            );
        }
        // A stop/start cycle on the same Engine resumes roots that an earlier
        // stop cancelled. Unregister replaces the indexer instead of resuming.
        if let Ok(snapshot) = engine.runtime_snapshot() {
            for (_, indexer) in snapshot {
                indexer.resume_maintenance();
            }
        }
        let worker_count = normalize_root_workers(config.root_workers);
        let stop = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(RootTaskQueue::new(ROOT_TASK_QUEUE_CAP));
        let mut workers = Vec::with_capacity(worker_count);
        for worker_index in 0..worker_count {
            let engine = Arc::clone(&engine);
            let queue = Arc::clone(&queue);
            let stop = Arc::clone(&stop);
            match std::thread::Builder::new()
                .name(format!("ps-index-root-{worker_index}"))
                .spawn(move || root_worker_loop(engine, queue, stop))
            {
                Ok(handle) => workers.push(handle),
                Err(e) => tracing::error!(
                    worker = worker_index,
                    error = %e,
                    "root maintenance worker spawn failed"
                ),
            }
        }
        let queue_for_loop = Arc::clone(&queue);
        let engine_for_loop = Arc::clone(&engine);
        let thread = {
            let stop = Arc::clone(&stop);
            match std::thread::Builder::new()
                .name("ps-index-service".into())
                .spawn(move || {
                    maintenance_loop(engine_for_loop, config, stop, queue_for_loop);
                }) {
                Ok(handle) => Some(handle),
                // engine stays functional without the loop: callers handle
                // a None thread same as a stopped service
                Err(e) => {
                    tracing::error!(error = %e, "index service thread spawn failed");
                    None
                }
            }
        };
        Self {
            stop,
            thread,
            queue,
            workers,
            engine,
        }
    }

    /// Stops the loop thread. Does NOT unregister roots: shutdown paths call
    /// `Engine::shutdown_indexers` explicitly after the loop is joined.
    /// In-flight maintenance is cancelled first so every join is bounded by
    /// one file-level cancellation check rather than a whole cold scan.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        cancel_all_maintenance(&self.engine);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.queue.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Signals every registered indexer to abort its current maintenance pass.
fn cancel_all_maintenance(engine: &Engine) {
    match engine.runtime_snapshot() {
        Ok(snapshot) => {
            for (_, indexer) in snapshot {
                indexer.cancel_maintenance();
            }
        }
        Err(e) => tracing::warn!(error = %e, "indexer snapshot failed during shutdown"),
    }
}

/// Fixed worker body: one bounded maintenance pass per dequeued root.
///
/// `scheduled` is cleared by an RAII guard rather than a trailing call: a
/// panicking pass (e.g. an indexer invariant) must not pin its root as
/// permanently scheduled, which would silently starve that root forever.
struct RootTaskCompletion<'a> {
    queue: &'a RootTaskQueue,
    root_id: u64,
}

impl Drop for RootTaskCompletion<'_> {
    fn drop(&mut self) {
        self.queue.finish(self.root_id);
    }
}

fn root_worker_loop(engine: Arc<Engine>, queue: Arc<RootTaskQueue>, stop: Arc<AtomicBool>) {
    while let Some(root_id) = queue.pop(&stop) {
        let _completion = RootTaskCompletion {
            queue: &queue,
            root_id,
        };
        // Resolve through the live registry (never a stale enqueue-time Arc):
        // an unregistered root must not be resurrected by a queued task.
        let Some(indexer) = engine.runtime_indexer(root_id) else {
            continue;
        };
        if stop.load(Ordering::SeqCst) || indexer.maintenance_cancelled() {
            continue;
        }
        // One pass per root: a second worker that dequeues the same root
        // while the first is still scanning simply retries on a later tick.
        let Some(_gate) = indexer.try_maintenance_gate() else {
            continue;
        };
        if stop.load(Ordering::SeqCst) || indexer.maintenance_cancelled() {
            continue;
        }
        // A failed pass may have skipped batches; re-arm the full reconcile so
        // the next pass heals it (doc §24). Cancellation is not a failure and
        // must not re-arm anything.
        if let Err(e) = indexer.process_pending()
            && !indexer.maintenance_cancelled()
        {
            indexer.mark_needs_reconcile();
            tracing::warn!(root = root_id, error = %e, "indexer pass failed; reconcile re-armed");
        }
        // Sample backfill is its own lane: it only rewrites identity rows the
        // ingest pass already committed, so a failure here must not re-arm a
        // full reconcile. Cancellation is normal shutdown, not an error.
        run_sample_backfill_lane(
            root_id,
            &stop,
            || indexer.maintenance_cancelled(),
            || indexer.backfill_samples(),
        );
        // SimHash re-fingerprint: one bounded pass per maintenance tick until
        // the durable cursor latches. A digest change is not a content-group
        // move, so force one duplicate-plane publication or the query mirror
        // keeps showing stale similar badges.
        let simhash_changed = run_simhash_backfill_lane(
            root_id,
            &stop,
            || indexer.maintenance_cancelled(),
            || indexer.backfill_simhas(),
        );
        if simhash_changed > 0 {
            engine.mark_dup_plane_dirty();
        }
        // Heavy backfill arms pending rows for media objects the async lanes
        // never saw (indexes built before them, or files whose bytes never
        // changed). Same cancel-safe/idempotent contract as the sample lane.
        run_heavy_backfill_lane(
            root_id,
            &stop,
            || indexer.maintenance_cancelled(),
            || indexer.backfill_heavy_pending(),
        );
        // Video-cover self-heal: derives missing, black, or LRU-evicted
        // covers from the same bounded extractor ingest uses. The governor
        // gate keeps it away from foreground search; the pass itself has a
        // wall-clock ceiling and a per-pass repair count.
        if engine.policy.decide(ps_exec::governor::Pool::Maintenance)
            == ps_exec::governor::Decision::Run
        {
            run_video_cover_backfill_lane(
                root_id,
                &stop,
                || indexer.maintenance_cancelled(),
                || indexer.backfill_video_covers(),
            );
        }
        // PR-5.0: targeted re-analysis is its own bounded lane. One pass
        // drains at most `REANALYZE_DRAIN_PER_PASS` rows, so a request burst
        // can never displace ingest or search; a state-store fault is a
        // warning and the rows stay durable for the next pass.
        if !stop.load(Ordering::SeqCst) && !indexer.maintenance_cancelled() {
            match engine.drain_reanalyze_queue(root_id, indexer.as_ref()) {
                Ok(0) => {}
                Ok(done) => {
                    tracing::debug!(root = root_id, done, "re-analysis jobs finished")
                }
                Err(e) => {
                    tracing::warn!(root = root_id, error = %e, "re-analysis lane deferred")
                }
            }
        }
        drop(_gate);
    }
}

/// Runs the heavy-lane backfill pass for one maintenance pass.
///
/// Same contract as [`run_sample_backfill_lane`]: a stop or cancellation is
/// shutdown and stays silent, and a fault is a warning because the durable
/// cursor and already-armed pending rows make the next pass a resume. It must
/// never re-arm a full reconcile: this lane only reads the identity plane and
/// writes pending rows the ingest path would have written itself.
fn run_heavy_backfill_lane(
    root_id: u64,
    stop: &AtomicBool,
    is_cancelled: impl Fn() -> bool,
    pass: impl FnOnce() -> Result<u64, String>,
) {
    if stop.load(Ordering::SeqCst) || is_cancelled() {
        return;
    }
    let Err(e) = pass() else {
        return;
    };
    if is_cancelled() {
        return;
    }
    tracing::warn!(root = root_id, error = %e, "heavy backfill pass deferred");
}

/// Runs the video-cover self-heal pass for one maintenance pass.
///
/// Same failure contract as the other lanes: cancellation is shutdown, a
/// state/extractor fault is a warning because the durable cursor and the
/// per-object markers make the next pass a resume.
fn run_video_cover_backfill_lane(
    root_id: u64,
    stop: &AtomicBool,
    is_cancelled: impl Fn() -> bool,
    pass: impl FnOnce() -> Result<u64, String>,
) {
    if stop.load(Ordering::SeqCst) || is_cancelled() {
        return;
    }
    match pass() {
        Ok(0) => {}
        Ok(touched) => {
            tracing::debug!(root = root_id, touched, "video cover self-heal pass");
        }
        Err(e) => {
            if is_cancelled() {
                return;
            }
            tracing::warn!(root = root_id, error = %e, "video cover self-heal pass deferred");
        }
    }
}

/// Runs the sample-backfill lane for one maintenance pass.
///
/// The lane is cancel-safe and idempotent, so a failure is a warning rather
/// than a reconcile re-arm: the next pass retries from the same durable
/// cursor. A stop request observed before or after the pass means shutdown,
/// not a fault, and must stay silent.
fn run_sample_backfill_lane(
    root_id: u64,
    stop: &AtomicBool,
    is_cancelled: impl Fn() -> bool,
    pass: impl FnOnce() -> Result<u64, String>,
) {
    if stop.load(Ordering::SeqCst) || is_cancelled() {
        return;
    }
    let Err(e) = pass() else {
        return;
    };
    if is_cancelled() {
        return;
    }
    tracing::warn!(root = root_id, error = %e, "sample backfill pass deferred");
}

/// Runs the SimHash re-fingerprint lane for one maintenance pass.
///
/// Same cancel-safe contract as [`run_sample_backfill_lane`]: a stop or
/// cancellation is shutdown and stays silent, and a fault is a warning because
/// the durable cursor makes the next pass a resume. Returns the number of
/// identity rows whose digest changed so the caller can force one duplicate
/// plane republication.
fn run_simhash_backfill_lane(
    root_id: u64,
    stop: &AtomicBool,
    is_cancelled: impl Fn() -> bool,
    pass: impl FnOnce() -> Result<u64, String>,
) -> u64 {
    if stop.load(Ordering::SeqCst) || is_cancelled() {
        return 0;
    }
    match pass() {
        Ok(changed) => changed,
        Err(e) => {
            if !is_cancelled() {
                tracing::warn!(root = root_id, error = %e, "simhash backfill pass deferred");
            }
            0
        }
    }
}

/// Duplicate-plane publication cadence. One pass reads every group row, so it
/// runs on a far slower clock than the ingest tick and only when the group
/// plane actually moved.
const DUP_PUBLISH_INTERVAL: Duration = Duration::from_secs(10);

/// Lexical segment governance cadence (doc §38C). Merging is pure
/// maintenance: it runs on a far slower clock than the ingest tick and the
/// engine caps how many merges one pass may start, so a busy scanner never
/// competes with a rewrite storm.
const COMPACT_INTERVAL: Duration = Duration::from_secs(10);

/// KI-2026-11-16-06: heavy-backlog arming cadence. `refill_heavy_backlog`
/// walks the durable object table (bounded pages) whenever the in-memory
/// queue is idle, and the queue is idle almost all of the time on a settled
/// index. Running that walk on every 200 ms tick produced the measured
/// ~100 KB/s idle read plus 1-2.5% single core. The heavy lane applies one
/// batch for far longer than this interval, so 5 s loses no throughput and
/// cannot duplicate work: arming still requires an empty queue AND zero
/// in-flight jobs.
const HEAVY_REFILL_INTERVAL: Duration = Duration::from_secs(5);

/// One reachability `stat` pass per watcher root per minute. Slow enough to
/// add no measurable NAS load (one metadata call per root per minute) and
/// fast enough that a dropped share degrades long before the 300 s reconcile
/// cadence would notice it (KI-2026-11-14-07).
const WATCH_PROBE_INTERVAL_MS: u64 = 60_000;

/// True when the probe pass is due; arms the next deadline. `now_ms` is the
/// maintenance loop monotonic clock, the same one the attach backoff uses.
fn probe_due(clock: &mut Option<u64>, now_ms: u64) -> bool {
    match *clock {
        Some(due) if now_ms < due => false,
        _ => {
            *clock = Some(now_ms.saturating_add(WATCH_PROBE_INTERVAL_MS));
            true
        }
    }
}

fn maintenance_loop(
    engine: Arc<crate::Engine>,
    config: IndexServiceConfig,
    stop: Arc<AtomicBool>,
    queue: Arc<RootTaskQueue>,
) {
    let mut dup_clock: Option<std::time::Instant> = None;
    let mut compact_clock: Option<std::time::Instant> = None;
    let mut parse_gc_clock: Option<std::time::Instant> = None;
    let mut heavy_clock: Option<std::time::Instant> = None;
    // Watcher-attach retries are clocked relative to the loop start so the
    // gate is a plain integer comparison (deterministic, unit-testable).
    let loop_started = std::time::Instant::now();
    let mut attach_clock: HashMap<u64, u64> = HashMap::new();
    let mut probe_clock: Option<u64> = None;
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if !engine.is_paused() {
            let now_ms = u64::try_from(loop_started.elapsed().as_millis()).unwrap_or(u64::MAX);
            if let Err(e) = registry_step(&engine, &config, &mut attach_clock, now_ms) {
                tracing::warn!(error = %e, "registry reconciliation failed; retrying next tick");
            }
            // A dropped SMB handle never reaches the notify sink on Windows,
            // so every Watching root is stat-ed on a slow cadence. Runs after
            // registry_step so a root that just attached is validated on the
            // same tick; the probe itself is per-source gated and off-thread.
            if probe_due(&mut probe_clock, now_ms) {
                let dispatched = engine.probe_live_watchers();
                if dispatched > 0 {
                    tracing::debug!(roots = dispatched, "watch reachability probes dispatched");
                }
            }
            tick_step(&engine, &queue, &mut heavy_clock);
            dup_plane_step(&engine, &mut dup_clock);
            compact_step(&engine, &mut compact_clock);
            parse_fail_gc_step(&engine, &mut parse_gc_clock);
        }
        std::thread::sleep(config.tick);
    }
}

/// Runs at most one bounded segment-governance pass per
/// [`COMPACT_INTERVAL`]. Failures are warn-and-retry: a stale segment layout
/// costs query latency, never correctness, and the next interval converges
/// one merge further.
fn compact_step(engine: &Arc<crate::Engine>, clock: &mut Option<std::time::Instant>) {
    if clock.is_some_and(|at| at.elapsed() < COMPACT_INTERVAL) {
        return;
    }
    if let Err(e) = engine.compact_planes() {
        tracing::warn!(error = %e, "lexical segment governance deferred");
    }
    // Both outcomes re-arm the clock, so a persistent failure cannot turn
    // into a merge attempt every tick.
    *clock = Some(std::time::Instant::now());
}

/// Parse-failure orphan sweep cadence (KI-DOC-OBS-3). The sweep is a bounded
/// state walk whose input only appears through deletes and renames, so it runs
/// on a far slower clock than the ingest tick. The first pass runs right after
/// startup, which retires rows left behind by older builds.
const PARSE_FAIL_GC_INTERVAL: Duration = Duration::from_secs(3_600);

/// Runs one bounded orphan sweep per [`PARSE_FAIL_GC_INTERVAL`]. Failures are
/// warn-and-retry: a stale failure count is diagnostics-only and the next
/// interval converges, so this must never disturb indexing.
fn parse_fail_gc_step(engine: &Arc<crate::Engine>, clock: &mut Option<std::time::Instant>) {
    if clock.is_some_and(|at| at.elapsed() < PARSE_FAIL_GC_INTERVAL) {
        return;
    }
    // Roots register one or two ticks after the maintenance loop starts, so a
    // pass with no root can retire nothing. Arming the hourly clock there hid
    // orphan rows for a full interval (staging kept 318 rows after restart).
    if engine
        .registered_roots()
        .map(|roots| roots.is_empty())
        .unwrap_or(false)
    {
        return;
    }
    match engine.gc_orphan_parse_fail_step() {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "retired orphaned parse-failure rows"),
        Err(e) => tracing::warn!(error = %e, "parse-failure orphan sweep deferred"),
    }
    // Both outcomes re-arm the clock, so a persistent failure cannot turn
    // into a plane walk on every tick.
    *clock = Some(std::time::Instant::now());
}

/// Publishes the duplicate plane at most once per [`DUP_PUBLISH_INTERVAL`],
/// and only when the group plane moved (the engine itself decides that).
/// Failures are warn-and-retry on the next interval: the query mirror degrades
/// to "no known duplicates", never to a wrong answer.
fn dup_plane_step(engine: &Arc<crate::Engine>, clock: &mut Option<std::time::Instant>) {
    if clock.is_some_and(|at| at.elapsed() < DUP_PUBLISH_INTERVAL) {
        return;
    }
    if let Err(e) = engine.publish_dup_plane() {
        tracing::warn!(error = %e, "duplicate plane publication deferred");
    }
    // Both outcomes re-arm the clock, so a persistent failure cannot turn into
    // a full-plane scan every tick.
    *clock = Some(std::time::Instant::now());
}

/// First watcher-attach retry delay for a root that degraded.
const ATTACH_RETRY_FIRST_MS: u64 = 5_000;
/// Cap for the watcher-attach retry backoff (bounded, AGENTS.md §1).
const ATTACH_RETRY_MAX_MS: u64 = 300_000;
/// Hard bound on the per-root attach retry clock (one entry per enabled root;
/// the step prunes gone/disabled roots and evicts at this cap).
const ATTACH_RETRY_ROOT_CAP: usize = 4096;

/// Backoff (ms) before the next attach retry for a root that already failed
/// `attempts` times: 5 s, then doubling up to [`ATTACH_RETRY_MAX_MS`]. The
/// shift is clamped *before* the multiply so any attempt count stays finite.
fn attach_retry_backoff_ms(attempts: u32) -> u64 {
    let shift = attempts.saturating_sub(1).min(16);
    ATTACH_RETRY_FIRST_MS
        .saturating_mul(1_u64 << shift)
        .min(ATTACH_RETRY_MAX_MS)
}

/// Decides whether `root_id` may dispatch another watcher attach now, arming
/// the next due stamp when it may: 5 s, then 10 s, 20 s … up to the cap.
/// `now_ms` is milliseconds since the maintenance loop started; the clock holds
/// at most [`ATTACH_RETRY_ROOT_CAP`] entries and evicts the soonest-due one
/// beyond it.
fn attach_retry_due(
    clock: &mut HashMap<u64, u64>,
    root_id: u64,
    attempts: u32,
    now_ms: u64,
) -> bool {
    let step_ms = attach_retry_backoff_ms(attempts);
    match clock.get(&root_id).copied() {
        // First time the loop sees this root degraded: arm a full window and
        // wait, so the first retry is not on the very next tick.
        None => {
            arm_attach_retry(clock, root_id, now_ms, step_ms);
            false
        }
        Some(due) if now_ms < due => false,
        Some(_) => {
            // This call dispatches one more attempt, so the next window is
            // already sized for attempt `attempts + 1` (5 s, 10 s, 20 s …).
            let next = attach_retry_backoff_ms(attempts.saturating_add(1));
            arm_attach_retry(clock, root_id, now_ms, next);
            true
        }
    }
}

/// Records the next due stamp for one root, keeping the clock bounded by
/// [`ATTACH_RETRY_ROOT_CAP`] (beyond it, one of the soonest-due entries makes
/// room, so every root still gets periodic service).
fn arm_attach_retry(clock: &mut HashMap<u64, u64>, root_id: u64, now_ms: u64, step_ms: u64) {
    if clock.len() >= ATTACH_RETRY_ROOT_CAP
        && !clock.contains_key(&root_id)
        && let Some(soonest) = clock
            .iter()
            .min_by_key(|(_, due)| **due)
            .map(|(key, _)| *key)
    {
        clock.remove(&soonest);
    }
    clock.insert(root_id, now_ms.saturating_add(step_ms));
}

/// Brings business truth (enabled roots) and the engine registry in line:
/// register missing enabled roots, unregister those gone or disabled.
/// Registration failures are bounded retries on a doubling backoff, never
/// panics and never one full watcher restart per tick.
fn registry_step(
    engine: &Arc<crate::Engine>,
    config: &IndexServiceConfig,
    attach_clock: &mut HashMap<u64, u64>,
    now_ms: u64,
) -> Result<(), String> {
    // Single-root rebuilds hold the same gate while they stop, purge, and
    // arm a root, so this step can never re-register it mid-purge.
    let _maintenance = engine.root_maintenance_guard()?;
    // A share that disappeared under a live watcher leaves the handle
    // silently dead; degrade it here so the same step re-attaches it on
    // the bounded backoff instead of never noticing (KI-2026-11-14-07).
    for root_id in engine.expire_dead_watchers() {
        tracing::warn!(
            root = root_id,
            "watch handle lost; root degraded for re-attach"
        );
    }
    let roots = match engine.roots_for_registry(engine.root_registry_now_ms()) {
        Ok(roots) => roots,
        Err(e) => {
            // transient (store lock/IO): skip this tick, retry with backoff
            tracing::warn!(error = %e, "business roots unavailable; skipping registry step");
            return Ok(());
        }
    };
    let mut wanted: std::collections::HashMap<u64, String> =
        HashMap::with_capacity(roots.roots.len());
    for root in roots.roots.iter() {
        if !root.enabled {
            continue;
        }
        let root_id = u64::try_from(root.id).unwrap_or(u64::MAX);
        wanted.insert(root_id, root.path.clone());
    }
    for root_id in engine.registered_roots().unwrap_or_default() {
        if !wanted.contains_key(&root_id)
            && let Err(e) = engine.unregister_root(root_id)
        {
            tracing::warn!(root = root_id, error = %e, "unregister failed");
        }
    }
    attach_clock.retain(|root_id, _| wanted.contains_key(root_id));
    for (root_id, path) in wanted {
        if let Some(attach) = engine.root_attach(root_id)
            && attach.phase == crate::AttachPhase::Degraded
            && !attach_retry_due(attach_clock, root_id, attach.attempts, now_ms)
        {
            // Degraded and still inside the backoff window: keep indexing from
            // the scan (`tick_step`) without touching the filesystem again.
            continue;
        }
        engine.retry_root_attach(root_id);
        if let Err(e) = engine.register_root(
            root_id,
            std::path::PathBuf::from(&path),
            config.watch,
            config.queue_cap,
            config.indexer.clone(),
        ) {
            tracing::warn!(root = root_id, path = %path, error = %e, "root registration deferred");
        }
    }
    Ok(())
}

/// Schedules one bounded maintenance pass per live root. The maintenance
/// loop never executes a pass itself: a cold reconcile can run for minutes,
/// and doing it inline would stall registry reconciliation, duplicate-plane
/// publication and every other root behind it.
fn tick_step(
    engine: &Arc<crate::Engine>,
    queue: &RootTaskQueue,
    heavy_clock: &mut Option<std::time::Instant>,
) {
    // §49: refresh the governor's signal snapshot (cheap cached reads) at
    // the tick cadence; decisions below come from this snapshot.
    engine.policy.refresh();
    // ADR-HEAVY-001: refill only when the bounded in-memory queue has drained.
    // A longer durable backlog is armed for reconcile by the capped scan.
    // KI-2026-11-16-06: gated like `compact_step` so a settled index does not
    // scan the durable object table every tick.
    if !heavy_clock.is_some_and(|at| at.elapsed() < HEAVY_REFILL_INTERVAL) {
        if let Err(e) = engine.refill_heavy_backlog() {
            tracing::warn!(error = %e, "heavy backlog refill failed");
        }
        // Re-arm on both outcomes so a persistent failure cannot retry per tick.
        *heavy_clock = Some(std::time::Instant::now());
    }
    // Paused parks the parse/index tick entirely (work stays pending in
    // the bounded queues; Eco still ticks — metadata incremental).
    if engine.policy.decide(ps_exec::governor::Pool::Parser) != ps_exec::governor::Decision::Run {
        return;
    }
    let mut snapshot = match engine.runtime_snapshot() {
        Ok(fetched) => fetched,
        Err(e) => {
            tracing::warn!(error = %e, "indexer snapshot failed");
            return;
        }
    };
    // Deterministic order keeps the head of the bounded queue stable across
    // ticks; `scheduled` dedupes roots that are already queued or running.
    snapshot.sort_unstable_by_key(|(root_id, _)| *root_id);
    for (root_id, indexer) in snapshot {
        if indexer.maintenance_cancelled() {
            continue;
        }
        match queue.try_enqueue(root_id) {
            EnqueueOutcome::Enqueued => {}
            // This root already has an outstanding pass. Keep walking the
            // snapshot: lower root ids must not starve higher ones.
            EnqueueOutcome::AlreadyScheduled => continue,
            // Queue full or service stopping: leave the remaining roots for
            // the next tick rather than growing an unbounded backlog.
            EnqueueOutcome::Full | EnqueueOutcome::Closed => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::tmp_dir;
    use crate::timed_test;
    use ps_ipc::{Request, Response, RootStatus, SearchHit};
    use std::time::Instant;

    fn make_engine(name: &str) -> Arc<Engine> {
        let dir = tmp_dir("ps-engine", name);
        Arc::new(Engine::open(&dir).expect("engine opens"))
    }

    fn make_config(watch: WatchMode) -> IndexServiceConfig {
        IndexServiceConfig {
            tick: Duration::from_millis(40),
            watch,
            queue_cap: 1_024,
            // tight debounce windows keep the convergence waits short and
            // deterministic inside the watchdog budget (timed_test 8s cap)
            indexer: crate::indexer::IndexerConfig {
                debounce_quiet: Duration::from_millis(120),
                debounce_max: Duration::from_millis(300),
                reconcile_cadence: Duration::from_secs(65),
                ..crate::indexer::IndexerConfig::default()
            },
            root_workers: ROOT_WORKERS_DEFAULT,
        }
    }

    fn poll_until<T>(label: &str, secs: u64, mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(value) = probe() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "condition not reached before deadline: {label}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait_attach(
        engine: &Arc<Engine>,
        root_id: u64,
        want: crate::AttachPhase,
    ) -> crate::RootAttach {
        for _ in 0..240 {
            if let Some(attach) = engine.root_attach(root_id)
                && attach.phase == want
            {
                return attach;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!(
            "root {root_id} never reached attach phase {want:?} (last: {:?})",
            engine.root_attach(root_id)
        );
    }

    #[test]
    fn compact_step_waits_a_full_interval_between_passes() {
        let engine = make_engine("service-compact-clock");
        let mut clock: Option<Instant> = None;
        compact_step(&engine, &mut clock);
        let armed = clock.expect("first pass arms the clock");
        // Inside the interval the step is a no-op, so a 200 ms ingest tick can
        // never turn into a merge attempt every tick.
        compact_step(&engine, &mut clock);
        assert_eq!(
            clock.expect("clock stays armed"),
            armed,
            "the interval gate must not re-arm mid-window"
        );
        assert!(armed.elapsed() < COMPACT_INTERVAL);
    }

    #[test]
    fn tick_step_rearms_the_heavy_refill_clock_only_after_the_interval() {
        let engine = make_engine("service-heavy-clock");
        let queue = RootTaskQueue::new(4);
        let mut clock: Option<Instant> = None;
        tick_step(&engine, &queue, &mut clock);
        let armed = clock.expect("first tick arms the heavy clock");
        // KI-2026-11-16-06: inside the window the durable backlog scan must
        // not run again, otherwise a settled index turns the 200 ms tick into
        // a state-table walk.
        tick_step(&engine, &queue, &mut clock);
        assert_eq!(
            clock.expect("clock stays armed"),
            armed,
            "the interval gate must not re-arm mid-window"
        );
        assert!(armed.elapsed() < HEAVY_REFILL_INTERVAL);
    }

    // KI-DOC-OBS-3: both success shapes and the failure path re-arm the
    // hourly sweep clock. A removed row must take the info branch, a poisoned
    // registry must take the warn branch, and neither may leave the clock
    // unarmed -- otherwise a persistent failure would walk the plane on every
    // 200 ms tick.
    #[test]
    fn parse_fail_gc_step_covers_removal_and_failure_arms_the_clock() {
        let engine = make_engine("service-parse-gc-clock");
        let root = tmp_dir("ps-engine", "service-parse-gc-clock-root");
        std::fs::create_dir_all(&root).expect("root dir");
        // `handle(AddRoot)` only files the business row; the service registry
        // attaches roots, so the test registers the runtime root directly.
        let rid = 1u64;
        Arc::clone(&engine)
            .register_root(
                rid,
                root,
                WatchMode::Native,
                8,
                crate::indexer::IndexerConfig::default(),
            )
            .expect("register root");
        crate::state::parse_fail_put(
            engine.state.as_ref(),
            rid,
            4_242,
            &crate::state::ParseFailRecord::ZERO,
        )
        .expect("seed failure row");

        let mut clock: Option<Instant> = None;
        parse_fail_gc_step(&engine, &mut clock);
        assert!(
            crate::state::parse_fail_get(engine.state.as_ref(), rid, 4_242)
                .expect("probe")
                .is_none(),
            "the seeded orphan is retired in the first pass"
        );
        let armed = clock.expect("first pass arms the clock");
        // Inside the interval the step is a no-op and must not re-arm.
        parse_fail_gc_step(&engine, &mut clock);
        assert_eq!(clock.expect("clock stays armed"), armed);

        // Force the window open, then poison the registry so the step takes
        // the failure branch instead of touching state.
        clock = Some(Instant::now() - PARSE_FAIL_GC_INTERVAL - Duration::from_millis(1));
        let doomed = Arc::clone(&engine);
        let _ = std::thread::spawn(move || {
            let _guard = doomed.indexers.lock().expect("registry lock");
            panic!("poison the registry lock on purpose");
        })
        .join();
        parse_fail_gc_step(&engine, &mut clock);
        assert!(
            clock.is_some_and(|at| at.elapsed() < PARSE_FAIL_GC_INTERVAL),
            "a failed sweep re-arms the clock instead of retrying every tick"
        );
    }

    // KI-DOC-OBS-3 startup ordering: the maintenance loop's first tick runs
    // before the registry has attached any root. That pass must not arm the
    // hourly clock, or orphan rows survive until the next interval.
    #[test]
    fn parse_fail_gc_step_waits_for_a_registered_root_before_arming() {
        let engine = make_engine("service-parse-gc-no-root");
        let rid = 1u64;
        crate::state::parse_fail_put(
            engine.state.as_ref(),
            rid,
            4_242,
            &crate::state::ParseFailRecord::ZERO,
        )
        .expect("seed failure row");
        let mut clock: Option<Instant> = None;
        parse_fail_gc_step(&engine, &mut clock);
        assert!(
            clock.is_none(),
            "an empty registry must not arm the hourly clock"
        );
        assert!(
            crate::state::parse_fail_get(engine.state.as_ref(), rid, 4_242)
                .expect("probe")
                .is_some(),
            "nothing is retired while no root is registered"
        );

        let root = tmp_dir("ps-engine", "service-parse-gc-no-root-root");
        std::fs::create_dir_all(&root).expect("root dir");
        Arc::clone(&engine)
            .register_root(
                rid,
                root,
                WatchMode::Native,
                8,
                crate::indexer::IndexerConfig::default(),
            )
            .expect("register root");
        parse_fail_gc_step(&engine, &mut clock);
        assert!(
            crate::state::parse_fail_get(engine.state.as_ref(), rid, 4_242)
                .expect("probe")
                .is_none(),
            "the next tick retires the orphan once the root exists"
        );
        assert!(clock.is_some(), "a completed sweep arms the clock");
    }

    #[test]
    fn attach_retry_backoff_doubles_then_caps_without_overflow() {
        assert_eq!(attach_retry_backoff_ms(0), ATTACH_RETRY_FIRST_MS);
        assert_eq!(attach_retry_backoff_ms(1), 5_000);
        assert_eq!(attach_retry_backoff_ms(2), 10_000);
        assert_eq!(attach_retry_backoff_ms(4), 40_000);
        assert_eq!(attach_retry_backoff_ms(9), 300_000);
        assert_eq!(attach_retry_backoff_ms(64), ATTACH_RETRY_MAX_MS);
        assert_eq!(attach_retry_backoff_ms(u32::MAX), ATTACH_RETRY_MAX_MS);
    }

    #[test]
    fn attach_retry_due_waits_a_full_window_then_doubles() {
        let mut clock: HashMap<u64, u64> = HashMap::new();
        // First sight arms a window instead of dispatching on the next tick.
        assert!(!attach_retry_due(&mut clock, 7, 1, 0));
        assert!(!attach_retry_due(&mut clock, 7, 1, 4_999));
        assert!(attach_retry_due(&mut clock, 7, 1, 5_000));
        assert!(!attach_retry_due(&mut clock, 7, 2, 14_999));
        assert!(attach_retry_due(&mut clock, 7, 2, 15_000));
        // Windows are per-root.
        assert!(!attach_retry_due(&mut clock, 8, 1, 15_000));
        assert!(attach_retry_due(&mut clock, 8, 1, 20_000));
    }

    #[test]
    fn attach_retry_clock_stays_bounded_at_the_root_cap() {
        let mut clock: HashMap<u64, u64> = HashMap::new();
        for root_id in 0..=(ATTACH_RETRY_ROOT_CAP as u64 + 4) {
            attach_retry_due(&mut clock, root_id, 1, root_id);
            assert!(clock.len() <= ATTACH_RETRY_ROOT_CAP, "cap breached");
        }
        assert_eq!(clock.len(), ATTACH_RETRY_ROOT_CAP);
    }

    timed_test!(
        registry_step_backs_off_watcher_retries_for_a_degraded_root,
        30,
        {
            let engine = make_engine("service-attach-backoff");
            let corpus = tmp_dir("ps-engine", "service-attach-backoff-corpus");
            std::fs::create_dir_all(&corpus).expect("corpus dir");
            let root_id = add_root(&engine, &corpus, "gone-after-add");
            let rid = u64::try_from(root_id).expect("positive root id");
            std::fs::remove_dir_all(&corpus).expect("remove corpus so the watcher cannot start");

            let cfg = make_config(WatchMode::PollWith(Duration::from_millis(80)));
            let mut clock: HashMap<u64, u64> = HashMap::new();
            let _ = registry_step(&engine, &cfg, &mut clock, 0);
            let settled = wait_attach(&engine, rid, crate::AttachPhase::Degraded);
            assert_eq!(settled.attempts, 1, "{settled:?}");

            // Twenty ticks inside the first window: still exactly one dispatch.
            for step in 1..20 {
                let _ = registry_step(&engine, &cfg, &mut clock, step * 100);
            }
            assert_eq!(engine.root_attach(rid).map(|a| a.attempts), Some(1));

            // Past the window it dispatches once more, then backs off again.
            let _ = registry_step(&engine, &cfg, &mut clock, 6_000);
            let second = wait_attach(&engine, rid, crate::AttachPhase::Degraded);
            assert_eq!(engine.root_attach(rid).map(|a| a.attempts), Some(2));
            assert_eq!(second.phase, crate::AttachPhase::Degraded, "{second:?}");
            let _ = registry_step(&engine, &cfg, &mut clock, 6_100);
            assert_eq!(engine.root_attach(rid).map(|a| a.attempts), Some(2));

            // Disabled roots leave the retry clock alone.
            match engine.handle(Request::SetRoot {
                id: root_id,
                enabled: false,
            }) {
                Response::Ack { .. } => {}
                other => panic!("disable failed: {other:?}"),
            }
            let _ = registry_step(&engine, &cfg, &mut clock, 7_000);
            assert!(clock.is_empty(), "clock pruned: {clock:?}");
        }
    );

    timed_test!(registry_step_degrades_a_lost_watch_handle, 30, {
        let engine = make_engine("service-watch-lost");
        let corpus = tmp_dir("ps-engine", "service-watch-lost-corpus");
        std::fs::create_dir_all(&corpus).expect("corpus dir");
        let root_id = add_root(&engine, &corpus, "lost-watch");
        let rid = u64::try_from(root_id).expect("positive root id");
        let cfg = make_config(WatchMode::PollWith(Duration::from_millis(80)));
        let mut clock: HashMap<u64, u64> = HashMap::new();
        let _ = registry_step(&engine, &cfg, &mut clock, 0);
        let watching = wait_attach(&engine, rid, crate::AttachPhase::Watching);
        assert!(engine.mark_root_watch_lost(rid), "live watcher marked lost");
        let _ = registry_step(&engine, &cfg, &mut clock, 1_000);
        let degraded = wait_attach(&engine, rid, crate::AttachPhase::Degraded);
        assert_eq!(
            degraded.attempts,
            watching.attempts.saturating_add(1),
            "{degraded:?}"
        );
    });

    fn add_root(engine: &Engine, corpus: &std::path::Path, label: &str) -> i64 {
        let ack = engine.handle(Request::AddRoot {
            root: corpus.to_string_lossy().into_owned(),
            label: label.to_owned(),
        });
        match ack {
            Response::Ack { message } => message
                .split_whitespace()
                .nth(1)
                .and_then(|word| word.parse::<i64>().ok())
                .unwrap_or_else(|| panic!("no root id in {message:?}")),
            other => panic!("{other:?}"),
        }
    }

    fn search_hits(engine: &Engine, query: &str) -> Vec<SearchHit> {
        match engine.handle(Request::Search {
            query: query.to_owned(),
            top_k: 10,
        }) {
            Response::SearchFound { hits, .. } => hits,
            other => panic!("search failed: {other:?}"),
        }
    }

    fn root_status(engine: &Engine, id: i64) -> Option<RootStatus> {
        match engine.handle(Request::IndexStatus) {
            Response::IndexInfo { status } => status.roots.into_iter().find(|root| root.id == id),
            other => panic!("{other:?}"),
        }
    }

    fn wait_status(
        label: &str,
        engine: &Engine,
        root_id: i64,
        secs: u64,
        cond: impl Fn(&RootStatus) -> bool,
    ) -> RootStatus {
        poll_until(label, secs, || {
            root_status(engine, root_id).filter(|status| cond(status))
        })
    }

    #[derive(Debug)]
    struct AlwaysFailBackend;

    impl SearchBackend for AlwaysFailBackend {
        fn open(_dir: &std::path::Path) -> ps_search::backend::LexicalResult<Self> {
            Ok(Self)
        }

        fn apply_batch(
            &self,
            _ops: &[IndexOp],
        ) -> ps_search::backend::LexicalResult<ps_search::backend::CommitToken> {
            Err(ps_search::backend::LexicalError::Backend(
                "commit race".to_owned(),
            ))
        }

        fn search(
            &self,
            _request: &ps_search::backend::LexicalRequest,
        ) -> ps_search::backend::LexicalResult<ps_search::backend::LexicalTopK> {
            Ok(ps_search::backend::LexicalTopK {
                generation_id: 0,
                hits: Vec::new(),
            })
        }

        fn get(
            &self,
            _object_id: ps_search::ObjectId,
        ) -> ps_search::backend::LexicalResult<Option<SearchDoc>> {
            Ok(None)
        }

        fn reload(&self) -> ps_search::backend::LexicalResult<()> {
            Ok(())
        }

        fn compact(
            &self,
            _budget: ps_search::backend::CompactBudget,
        ) -> ps_search::backend::LexicalResult<()> {
            Ok(())
        }

        fn stats(&self) -> ps_search::backend::LexicalResult<ps_search::backend::SearchStats> {
            Ok(ps_search::backend::SearchStats {
                ..ps_search::backend::SearchStats::default()
            })
        }
    }

    timed_test!(
        index_ingest_visitor_skips_batch_after_repeated_commit_failures,
        30,
        {
            let backend = AlwaysFailBackend;
            let root = tmp_dir("ps-engine", "visitor-fail");
            let state = ps_engine_state::open_state_store(
                ps_engine_state::StateBackend::Journal,
                &root.join("state"),
            )
            .expect("visitor state");
            let mut visitor = IndexIngestVisitor::new(&backend, 1, state.as_ref());

            for i in 0..INGEST_CHUNK {
                let path = root.join(format!("file-{i}.txt"));
                visitor.visit(&ScannedFile {
                    file_name: format!("file-{i}.txt"),
                    extension: "txt".to_owned(),
                    path,
                    size: 1,
                    modified: None,
                });
            }

            assert!(
                visitor.pending.is_empty(),
                "failed batch is skipped instead of retried forever"
            );
            assert_eq!(
                visitor.skipped_files(),
                u64::try_from(INGEST_CHUNK).expect("chunk fits u64")
            );
            assert!(
                visitor.error().is_none(),
                "skip clears the sticky commit error for later chunks"
            );
            assert!(visitor.flush().is_ok(), "empty flush succeeds");
        }
    );

    // Watchdog = 25s of in-body poll deadlines + 30s slack; the deadlines
    // are the failure signal, the watchdog only catches a wedged thread.
    // Regression (2026-10-20): the `[index]` lane flags used to die in
    // `register_root`, which always takes the policy from the engine's live
    // atomics — every real daemon therefore indexed photos without L2/CLIP
    // while the config (and the GUI) claimed the semantic lanes were on.
    timed_test!(start_with_seeds_engine_lane_policy_from_config, 30, {
        let engine = make_engine("service-lane-seed");
        let mut config = make_config(WatchMode::PollWith(Duration::from_millis(20)));
        config.indexer.l2 = true;
        config.indexer.l2_clip = true;
        // Every optional analysis lane defaults off (KI-2026-12-09-01);
        // this test pins the config→policy bridge, so opt in explicitly.
        config.indexer.video_frames = true;
        config.indexer.video_asr_seconds = 61;
        config.indexer.concepts = false;
        let mut service = IndexService::start_with(Arc::clone(&engine), config);
        let status = engine.index_status().expect("index status");
        service.stop();
        assert!(status.l2, "config l2 must reach the engine policy");
        assert!(
            status.l2_clip,
            "config l2_clip must reach the engine policy"
        );
        assert!(
            status.video_frames,
            "config video_frames must reach the engine policy"
        );
        assert_eq!(status.video_asr_seconds, 61);
        assert!(
            !status.concepts,
            "config concepts must reach the engine policy"
        );
    });

    timed_test!(service_registers_and_indexes_enabled_root, 55, {
        let engine = make_engine("service-basic");
        let corpus = tmp_dir("ps-engine", "service-basic-corpus");
        std::fs::write(corpus.join("hello.txt"), "greetings body words").unwrap();
        let root_id = add_root(&engine, &corpus, "basic");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(80))),
        );
        let _status = wait_status(
            "initial reconcile indexes 1 file",
            &engine,
            root_id,
            20,
            |status| status.indexed_files == 1 && status.watcher_alive,
        );
        // needs_reconcile may legitimately re-arm at any moment from
        // watcher-side io-error events; settle within a bounded window
        // instead of racing the flag release exactly once
        let settled = wait_status(
            "reconcile flag clears after clean pass",
            &engine,
            root_id,
            5,
            |status| !status.needs_reconcile,
        );
        assert!(!settled.needs_reconcile);
        service.stop();
    });

    // Watchdog = 180s of in-body poll deadlines + 30s slack; the deadlines
    // are the failure signal, the watchdog only catches a wedged thread.
    timed_test!(create_modify_delete_converge_through_service, 210, {
        let engine = make_engine("service-cmd");
        let corpus = tmp_dir("ps-engine", "service-cmd-corpus");
        std::fs::write(corpus.join("alpha.txt"), "seed text".as_bytes()).unwrap();
        let root_id = add_root(&engine, &corpus, "cmd");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(80))),
        );
        // This test asserts create/modify/delete convergence, not the idle
        // gate: a parallel test runner can hold system CPU above the 90 %
        // ingest floor for the whole window, which parks the tick by design
        // (KI-2026-11-14-01) rather than by defect. Pin both the tier and the
        // latched sample so the convergence assertion observes the indexer
        // instead of host load; the gate itself is covered by
        // `governor_paused_override_parks_tick_and_resume_drains`.
        engine
            .policy
            .set_mode_override(Some(ps_exec::governor::GovernorMode::Aggressive));
        engine.policy.force_idle_sample(0.0);
        wait_status(
            "initial reconcile indexes 1 file",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );

        // create
        std::fs::write(corpus.join("novel.txt"), "brandnew word".as_bytes()).unwrap();
        wait_status(
            "create converges indexed_files == 2",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 2,
        );
        let indexed = poll_until("brandnew becomes searchable", 30, || {
            let hits = search_hits(&engine, "brandnew");
            (!hits.is_empty()).then_some(hits)
        });
        assert!(
            indexed.iter().any(|hit| hit.name.contains("novel")),
            "create became searchable: {indexed:?}"
        );

        // modify: the old body token disappears, the new one appears.
        // The rewrite deliberately lands fast (well under one second of the
        // create event): regressions to second-resolution change detection
        // must be caught here, not only in ps-fs watcher unit tests.
        std::fs::write(corpus.join("novel.txt"), "replaced text".as_bytes()).unwrap();
        poll_until("brandnew disappears after modify", 30, || {
            let hits = search_hits(&engine, "brandnew");
            hits.is_empty().then_some(())
        });
        let replaced = poll_until("replaced becomes searchable", 30, || {
            let hits = search_hits(&engine, "replaced");
            (!hits.is_empty()).then_some(hits)
        });
        assert!(
            replaced.iter().any(|hit| hit.name.contains("novel")),
            "modify became searchable: {replaced:?}"
        );

        // delete (Gone)
        std::fs::remove_file(corpus.join("novel.txt")).unwrap();
        wait_status(
            "delete converges indexed_files == 1",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );
        service.stop();
        engine.policy.set_mode_override(None);
    });

    // ---- §49 ResourceGovernor wiring ------------------------------------

    timed_test!(governor_paused_override_parks_tick_and_resume_drains, 60, {
        let engine = make_engine("governor-park");
        let corpus = tmp_dir("ps-engine", "governor-park-corpus");
        let root_id = add_root(&engine, &corpus, "governor");

        // Override Paused (§49.2: user may park background work). The
        // registry step keeps running — the root still attaches; the
        // PARSE tick is what parks.
        engine
            .policy
            .set_mode_override(Some(ps_exec::governor::GovernorMode::Paused));
        assert_eq!(
            engine.policy.current_mode(),
            ps_exec::governor::GovernorMode::Paused
        );

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        std::fs::write(corpus.join("parked.txt"), "parked body text".as_bytes()).unwrap();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(150));
            assert!(
                root_status(&engine, root_id).unwrap().indexed_files == 0,
                "governor Paused parks the parse tick"
            );
        }

        // Release to the signal-driven auto tier: the parked work drains.
        engine.policy.set_mode_override(None);
        let status = wait_status(
            "governor resume drains parked files",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );
        assert_eq!(status.indexed_files, 1);
        service.stop();
    });

    timed_test!(governor_foreground_query_defers_background_tick, 30, {
        let engine = make_engine("governor-fg");
        // The auto tier is Balanced on a signal-less desktop; a live
        // foreground query must flip background pools to Defer (§49).
        engine.policy.refresh();
        assert_eq!(
            engine.policy.decide(ps_exec::governor::Pool::Parser),
            ps_exec::governor::Decision::Run,
            "no foreground query: background may run"
        );
        {
            let _guard = crate::enter_foreground_query(&engine.policy);
            engine.policy.refresh();
            assert_eq!(
                engine.policy.decide(ps_exec::governor::Pool::Parser),
                ps_exec::governor::Decision::Defer,
                "live foreground query defers background pools"
            );
            // the query pool itself NEVER defers
            assert_eq!(
                engine.policy.decide(ps_exec::governor::Pool::Query),
                ps_exec::governor::Decision::Run
            );
        }
        engine.policy.refresh();
        assert_eq!(
            engine.policy.decide(ps_exec::governor::Pool::Parser),
            ps_exec::governor::Decision::Run,
            "guard drop releases the deferral"
        );
        // aggressive ignores foreground pressure (user's explicit choice)
        engine
            .policy
            .set_mode_override(Some(ps_exec::governor::GovernorMode::Aggressive));
        {
            let _guard = crate::enter_foreground_query(&engine.policy);
            engine.policy.refresh();
            assert_eq!(
                engine.policy.decide(ps_exec::governor::Pool::Parser),
                ps_exec::governor::Decision::Run,
                "aggressive overrides foreground deferral"
            );
        }
        engine.policy.set_mode_override(None);
    });

    // Watchdog = 110s of in-body poll deadlines + 30s slack; the deadlines
    // are the failure signal, the watchdog only catches a wedged thread.
    timed_test!(pause_freezes_and_resume_drains, 140, {
        let engine = make_engine("service-pause");
        let corpus = tmp_dir("ps-engine", "service-pause-corpus");
        let _corpus = std::fs::create_dir_all(&corpus);
        let root_id = add_root(&engine, &corpus, "pause");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        // settle: the empty root converges once
        wait_status(
            "empty root reconciles once",
            &engine,
            root_id,
            20,
            |status| !status.needs_reconcile,
        );

        let _ = engine.handle(Request::IndexControl {
            action: ps_ipc::IndexAction::Pause,
        });

        std::fs::write(corpus.join("frozen.txt"), "hold body".as_bytes()).unwrap();
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(150));
            assert!(
                root_status(&engine, root_id).unwrap().indexed_files == 0,
                "paused service must not index"
            );
        }

        let _ = engine.handle(Request::IndexControl {
            action: ps_ipc::IndexAction::Resume,
        });
        // Load-sensitive: the service thread shares the scheduler with
        // every other parallel test process; the condition itself is a
        // poll-tick away, only scheduling latency varies.
        wait_status(
            "resume drains paused create",
            &engine,
            root_id,
            90,
            |status| status.indexed_files == 1,
        );
        service.stop();
    });

    // Watchdog = 60s of in-body poll deadlines + 30s slack; the deadlines
    // are the failure signal, the watchdog only catches a wedged thread.
    timed_test!(remove_root_purges_docs_state_and_registry, 90, {
        let engine = make_engine("service-remove");
        let corpus = tmp_dir("ps-engine", "service-remove-corpus");
        std::fs::write(corpus.join("victim.txt"), "doomed body".as_bytes()).unwrap();
        let root_id = add_root(&engine, &corpus, "remove");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        wait_status("victim indexed", &engine, root_id, 30, |status| {
            status.indexed_files == 1
        });
        // Progress advances as each plan is ingested (KI-2026-11-25-09), so
        // the search commit can trail the counter by one bounded flush.
        poll_until("victim searchable", 30, || {
            (!search_hits(&engine, "doomed").is_empty()).then_some(())
        });

        let _ = engine.handle(Request::RemoveRoot { id: root_id });
        poll_until("doomed purged from search", 30, || {
            search_hits(&engine, "doomed").is_empty().then_some(())
        });
        match engine.handle(Request::ListRoots) {
            Response::RootList { roots } => assert!(roots.is_empty(), "{roots:?}"),
            other => panic!("{other:?}"),
        }
        service.stop();
    });

    // Watchdog = 50s of in-body poll deadlines + 30s slack; the deadlines
    // are the failure signal, the watchdog only catches a wedged thread.
    timed_test!(disabled_root_unregisters_but_keeps_data, 80, {
        let engine = make_engine("service-disable");
        let corpus = tmp_dir("ps-engine", "service-disable-corpus");
        std::fs::write(corpus.join("kept.txt"), "persist body".as_bytes()).unwrap();
        let root_id = add_root(&engine, &corpus, "disable");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        wait_status(
            "kept indexed before disable",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );
        // `indexed_files` advances per ingest plan, before the commit flush
        // (KI-2026-11-25-09). Disabling cancels maintenance, which would drop a
        // plan that is counted but not yet durable; the contract under test is
        // "committed data survives unregister", so wait for a durable read.
        poll_until("kept searchable before disable", 30, || {
            (!search_hits(&engine, "persist").is_empty()).then_some(())
        });

        let _ = engine.handle(Request::SetRoot {
            id: root_id,
            enabled: false,
        });
        let status = wait_status(
            "watcher torn down after disable",
            &engine,
            root_id,
            20,
            |status| !status.watcher_alive,
        );
        assert!(!status.watcher_alive);
        assert!(
            !search_hits(&engine, "persist").is_empty(),
            "unregister keeps indexed data"
        );
        service.stop();
    });

    timed_test!(legacy_scanroot_still_streams_object_plane, 60, {
        let engine = make_engine("legacy-scan");
        let corpus = tmp_dir("ps-engine", "legacy-scan-corpus");
        std::fs::write(corpus.join("报表摩托车.xlsx"), b"x").unwrap();
        let response = engine.handle(Request::ScanRoot {
            root: corpus.to_string_lossy().into_owned(),
        });
        assert!(
            matches!(response, Response::ScanDone { files: 1, .. }),
            "{response:?}"
        );
    });

    #[test]
    fn root_worker_count_is_clamped_to_the_bounded_range() {
        assert_eq!(normalize_root_workers(0), 1);
        assert_eq!(normalize_root_workers(1), 1);
        assert_eq!(normalize_root_workers(ROOT_WORKERS_MAX), ROOT_WORKERS_MAX);
        assert_eq!(
            normalize_root_workers(ROOT_WORKERS_MAX + 1),
            ROOT_WORKERS_MAX
        );
        assert_eq!(normalize_root_workers(usize::MAX), ROOT_WORKERS_MAX);
    }

    #[test]
    fn root_task_queue_dedupes_scheduled_roots_and_enforces_the_cap() {
        let queue = RootTaskQueue::new(2);
        assert_eq!(queue.try_enqueue(1), EnqueueOutcome::Enqueued);
        assert_eq!(
            queue.try_enqueue(1),
            EnqueueOutcome::AlreadyScheduled,
            "a queued root must not get a second outstanding task"
        );
        assert_eq!(queue.try_enqueue(2), EnqueueOutcome::Enqueued);
        assert_eq!(
            queue.try_enqueue(3),
            EnqueueOutcome::Full,
            "queue full: the backlog must not grow past the cap"
        );

        let stop = AtomicBool::new(false);
        assert_eq!(queue.pop(&stop), Some(1));
        assert_eq!(
            queue.try_enqueue(1),
            EnqueueOutcome::AlreadyScheduled,
            "a running root stays scheduled until finish"
        );
        queue.finish(1);
        assert_eq!(
            queue.try_enqueue(1),
            EnqueueOutcome::Enqueued,
            "finished root is schedulable again"
        );
    }

    #[test]
    fn root_task_queue_busy_root_does_not_mask_queue_capacity() {
        let queue = RootTaskQueue::new(2);
        assert_eq!(queue.try_enqueue(1), EnqueueOutcome::Enqueued);
        // A sibling must be schedulable while root 1 is outstanding. The
        // maintenance loop treats AlreadyScheduled as `continue`, so this is
        // the regression guard against multi-root starvation.
        assert_eq!(queue.try_enqueue(2), EnqueueOutcome::Enqueued);
        assert_eq!(
            queue.try_enqueue(1),
            EnqueueOutcome::AlreadyScheduled,
            "dedupe is per root, not a global stop"
        );
        assert_eq!(queue.try_enqueue(3), EnqueueOutcome::Full);
    }

    #[test]
    fn root_task_queue_close_unblocks_pop_and_rejects_enqueue() {
        let queue = Arc::new(RootTaskQueue::new(4));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = {
            let queue = Arc::clone(&queue);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || tx.send(queue.pop(&stop)).ok())
        };
        // Let the worker reach the idle wait, then close: pop returns None
        // immediately instead of parking until the next timed wakeup.
        std::thread::sleep(Duration::from_millis(30));
        queue.close();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(None));
        assert_eq!(
            queue.try_enqueue(9),
            EnqueueOutcome::Closed,
            "closed queue accepts no new work"
        );
        worker.join().expect("pop worker joins");
    }

    #[test]
    fn tick_step_keeps_scheduling_after_an_already_scheduled_root() {
        let engine = make_engine("service-root-fairness");
        let corpus_a = tmp_dir("ps-engine", "service-root-fairness-a");
        let corpus_b = tmp_dir("ps-engine", "service-root-fairness-b");
        std::fs::write(corpus_a.join("a.txt"), "alpha").unwrap();
        std::fs::write(corpus_b.join("b.txt"), "beta").unwrap();
        let root_a = u64::try_from(add_root(&engine, &corpus_a, "a")).unwrap();
        let root_b = u64::try_from(add_root(&engine, &corpus_b, "b")).unwrap();
        assert!(root_a < root_b, "root ids must follow insertion order");

        let cfg = make_config(WatchMode::PollWith(Duration::from_millis(60)));
        let mut clock = HashMap::new();
        registry_step(&engine, &cfg, &mut clock, 0).expect("registry step");

        let queue = RootTaskQueue::new(4);
        assert_eq!(queue.try_enqueue(root_a), EnqueueOutcome::Enqueued);
        let mut heavy_clock = None;
        tick_step(&engine, &queue, &mut heavy_clock);

        let state = queue
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        assert!(
            state.queue.contains(&root_b),
            "root {root_b} must be scheduled even though lower root {root_a} is busy: {:?}",
            state.queue
        );
    }

    #[test]
    fn root_task_queue_stop_flag_unblocks_pop() {
        let queue = RootTaskQueue::new(4);
        let stop = AtomicBool::new(true);
        assert_eq!(queue.pop(&stop), None);
    }

    timed_test!(service_stop_then_start_resumes_root_maintenance, 60, {
        let engine = make_engine("service-restart");
        let corpus = tmp_dir("ps-engine", "service-restart-corpus");
        std::fs::write(corpus.join("first.txt"), "first body").unwrap();
        let root_id = add_root(&engine, &corpus, "restart");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        wait_status("first file indexed", &engine, root_id, 30, |status| {
            status.indexed_files == 1
        });
        service.stop();

        // A stop/start cycle must resume the same indexer (unregister would
        // replace it). New work has to flow without re-adding the root.
        std::fs::write(corpus.join("second.txt"), "second body").unwrap();
        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        wait_status("second file indexed", &engine, root_id, 30, |status| {
            status.indexed_files == 2
        });
        service.stop();
    });

    #[test]
    fn sample_backfill_lane_reports_only_uncancelled_failures() {
        use std::cell::Cell;

        let stop = AtomicBool::new(false);
        let cancelled = Cell::new(false);
        let ran = Cell::new(0u32);
        let failing = || -> Result<u64, String> {
            ran.set(ran.get() + 1);
            Err("boom".to_string())
        };

        // A stop request observed before the pass means shutdown: no work,
        // and no warning to log.
        stop.store(true, Ordering::SeqCst);
        run_sample_backfill_lane(1, &stop, || cancelled.get(), failing);
        assert_eq!(ran.get(), 0, "a stopped lane must not run the pass");
        stop.store(false, Ordering::SeqCst);

        // Same for a cancellation already observed.
        cancelled.set(true);
        run_sample_backfill_lane(1, &stop, || cancelled.get(), failing);
        assert_eq!(ran.get(), 0, "a cancelled lane must not run the pass");
        cancelled.set(false);

        // A failure while idle is reported (the warn arm).
        run_sample_backfill_lane(1, &stop, || cancelled.get(), failing);
        assert_eq!(ran.get(), 1);

        // A failure that raced a cancellation is shutdown, not a fault.
        let fail_then_cancel = || -> Result<u64, String> {
            ran.set(ran.get() + 1);
            cancelled.set(true);
            Err("boom".to_string())
        };
        run_sample_backfill_lane(1, &stop, || cancelled.get(), fail_then_cancel);
        assert_eq!(ran.get(), 2);
        cancelled.set(false);

        // A successful pass reports nothing.
        run_sample_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(3)
            },
        );
        assert_eq!(ran.get(), 3);
    }

    #[test]
    fn video_cover_backfill_lane_reports_only_uncancelled_failures() {
        use std::cell::Cell;

        let stop = AtomicBool::new(false);
        let cancelled = Cell::new(false);
        let ran = Cell::new(0u32);

        stop.store(true, Ordering::SeqCst);
        run_video_cover_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(1)
            },
        );
        assert_eq!(ran.get(), 0, "a stopped lane must not run the pass");
        stop.store(false, Ordering::SeqCst);

        cancelled.set(true);
        run_video_cover_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(1)
            },
        );
        assert_eq!(ran.get(), 0, "a cancelled lane must not run the pass");
        cancelled.set(false);

        // A real fault while idle takes the warning arm.
        run_video_cover_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Err("boom".to_owned())
            },
        );
        assert_eq!(ran.get(), 1);

        // A fault that raced cancellation is shutdown, not a warning.
        run_video_cover_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                cancelled.set(true);
                Err("boom".to_owned())
            },
        );
        assert_eq!(ran.get(), 2);
        cancelled.set(false);

        run_video_cover_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(0)
            },
        );
        run_video_cover_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(3)
            },
        );
        assert_eq!(ran.get(), 4);
    }

    #[test]
    fn simhash_backfill_lane_returns_changes_and_only_reports_real_failures() {
        use std::cell::Cell;

        let stop = AtomicBool::new(false);
        let cancelled = Cell::new(false);
        let ran = Cell::new(0u32);

        stop.store(true, Ordering::SeqCst);
        let changed = run_simhash_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(9)
            },
        );
        assert_eq!(changed, 0);
        assert_eq!(ran.get(), 0, "a stopped lane must not run the pass");
        stop.store(false, Ordering::SeqCst);

        cancelled.set(true);
        let changed = run_simhash_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(9)
            },
        );
        assert_eq!(changed, 0);
        assert_eq!(ran.get(), 0, "a cancelled lane must not run the pass");
        cancelled.set(false);

        let changed = run_simhash_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Err("boom".to_owned())
            },
        );
        assert_eq!(changed, 0, "a failure has no rows to publish");
        assert_eq!(ran.get(), 1);

        let changed = run_simhash_backfill_lane(
            1,
            &stop,
            || cancelled.get(),
            || {
                ran.set(ran.get() + 1);
                Ok(3)
            },
        );
        assert_eq!(changed, 3);
        assert_eq!(ran.get(), 2);
    }

    // Boundary: the probe pass must fire exactly once per interval, including
    // on the deadline tick itself, and must never overflow the deadline.
    #[test]
    fn probe_due_fires_once_per_interval() {
        let mut clock = None;
        assert!(probe_due(&mut clock, 0), "first pass always dispatches");
        assert_eq!(clock, Some(WATCH_PROBE_INTERVAL_MS));
        assert!(!probe_due(&mut clock, 1));
        assert!(!probe_due(&mut clock, WATCH_PROBE_INTERVAL_MS - 1));
        assert!(probe_due(&mut clock, WATCH_PROBE_INTERVAL_MS));
        assert_eq!(clock, Some(WATCH_PROBE_INTERVAL_MS * 2));
        assert!(!probe_due(&mut clock, WATCH_PROBE_INTERVAL_MS * 2 - 1));
        assert!(probe_due(&mut clock, WATCH_PROBE_INTERVAL_MS * 2));
        assert!(probe_due(&mut clock, u64::MAX), "saturating deadline");
        assert_eq!(clock, Some(u64::MAX));
        assert!(probe_due(&mut clock, u64::MAX), "deadline reached again");
    }
}
