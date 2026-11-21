//! Heavy-lane queue + worker (§9.1/§9.2, §49.2, §70A — ADR-HEAVY-001).
//!
//! Architecture ruling (user, 2026-09-16): file arrivals are random and
//! sparse, while user-facing indexing must be FAST. Heavy model work
//! (OCR / PicoDet / CLIP / VLM) therefore never blocks the light pass:
//! the light reconcile lands object/text/segment docs immediately and
//! ENQUEUES heavy work; a single ModelPool worker drains it when the
//! governor allows (`decide(Model) == Run`), and DROPS the model
//! sessions after an idle TTL — measured session open is < 0.5 s per
//! artifact and the residency tax is ~1.24 GiB, so batch-on-demand
//! beats standby (bench: `model-session-load.md`).
//!
//! Phase 1 scope: photos. B6 (v1.4.2) adds the video keyframe lane: the
//! light video pass keeps subtitle + bounded ASR and DEFERS the expensive
//! keyframe work (frame extract -> RGB decode -> L1/L2 visual inference ->
//! pHash identity) to this queue. The worker's `VideoAnalyze` updater is a
//! specialized keyframe-only path - it never re-runs subtitle/ASR, so the
//! one-read rule and the light-pass latency budget both hold.
//!
//! Boundness (§9.1): the queue is hard-capped; a push that finds the
//! cap full coalesces (same `(object_id, kind)` key replaced in place,
//! newest gen wins) and, when even that cannot fit, drops the OLDEST
//! job and flags the root for reconcile — a file storm can never grow
//! the queue unbounded.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ps_exec::governor::{Decision, Pool};

/// Heavy work categories (Phase 1: the photo analysis fan-out).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeavyKind {
    /// One decode → OCR + PicoDet + CLIP embed (+ VLM caption when live):
    /// the full §58 fan-out over a single re-decode.
    PhotoAnalyze,
    /// B6 4B-3: keyframe-only video updater. One bounded keyframe sample
    /// feeds BOTH the visual text lane (L1 concepts + L2 captions) and the
    /// identity pHash tail. Never re-runs subtitle or ASR (the light pass
    /// already committed those), so the one-read rule holds for video too.
    VideoAnalyze,
}

impl HeavyKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            HeavyKind::PhotoAnalyze => "photo",
            HeavyKind::VideoAnalyze => "video",
        }
    }
}

/// One pending heavy job. `gen` increments per re-enqueue so the worker
/// can skip stale duplicates without a second state lookup.
#[derive(Debug, Clone)]
pub struct HeavyJob {
    pub root_id: u64,
    pub object_id: u64,
    pub kind: HeavyKind,
    pub path: PathBuf,
    pub revision: u64,
}

/// Per-object heavy-lane evidence as of one instant.
///
/// KI-2026-11-01-08: the durable `b'h'` row alone cannot answer "is this
/// file already analysed?" because it disappears on completion AND on
/// abandonment. This snapshot is the queue's share of the answer; the
/// caller combines it with the durable row and the completion marker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeavyObjectState {
    pub pending_photo: bool,
    pub pending_video: bool,
    pub in_flight_photo: bool,
    pub in_flight_video: bool,
}

#[derive(Debug)]
struct Slot {
    jobs: VecDeque<HeavyJob>,
    index: HashMap<(u64, u64, HeavyKind), ()>,
    /// Keys handed to a worker drain by `pop_batch` and not finished yet.
    /// The durable `b'h'` row survives until the job COMPLETES, so this set -
    /// not the pending index - is what tells a refill "that job is being
    /// applied right now". Bounded by `HEAVY_BATCH` per live drain.
    in_flight: HashSet<(u64, u64, HeavyKind)>,
    dropped_oldest: u64,
    generation: u64,
}

/// Bounded, coalescing heavy queue. Shared between indexer threads
/// (producers) and the heavy worker (consumer).
#[derive(Debug)]
pub struct HeavyQueue {
    inner: Mutex<Slot>,
    signal: Condvar,
    cap: usize,
}

impl HeavyQueue {
    /// `cap` is the hard bound (§9.1). Must be > 0.
    pub fn new(cap: usize) -> Self {
        Self {
            inner: Mutex::new(Slot {
                jobs: VecDeque::new(),
                index: HashMap::new(),
                in_flight: HashSet::new(),
                dropped_oldest: 0,
                generation: 0,
            }),
            signal: Condvar::new(),
            cap: cap.max(1),
        }
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    /// Enqueue with coalescing. Returns `(pending_count, dropped_oldest)`.
    /// Policy when full: replace the oldest job (it is the furthest from
    /// user attention) and return it so the caller can keep a durable
    /// backlog row and/or mark its root NEED_RECONCILE. The affected file
    /// stays reachable through reconcile/pending recovery, never lost
    /// silently.
    pub fn push(
        &self,
        root_id: u64,
        object_id: u64,
        kind: HeavyKind,
        path: PathBuf,
    ) -> (usize, Option<HeavyJob>) {
        self.push_inner(root_id, object_id, kind, path, false)
            .unwrap_or((0, None))
    }

    /// Re-queue work recovered from the DURABLE backlog (refill tick, restart
    /// recovery) and report whether it was accepted.
    ///
    /// A `b'h'` pending row is deleted only when the job COMPLETES, so a
    /// refill that fires while a popped batch is in flight used to re-queue
    /// exactly the jobs the worker was applying at that moment (measured cost
    /// per cold index: +14 VLM, +14 OCR, +21 full-image pipelines, +8
    /// keyframe VLM, plus duplicate segment rebuilds). Backlog recovery is
    /// idempotent-by-key, so the safe move is to skip and retry on the next
    /// tick. Real change events keep using [`HeavyQueue::push`], which MUST
    /// still queue a file that changed while its previous analysis runs.
    pub fn push_backlog(
        &self,
        root_id: u64,
        object_id: u64,
        kind: HeavyKind,
        path: PathBuf,
    ) -> bool {
        self.push_inner(root_id, object_id, kind, path, true)
            .is_some()
    }

    /// `skip_in_flight` is checked under the SAME lock that mutates the
    /// pending set, so a concurrent `pop_batch` can never slip a key into
    /// `in_flight` between the check and the insert. `None` = rejected
    /// because the key is being applied right now.
    fn push_inner(
        &self,
        root_id: u64,
        object_id: u64,
        kind: HeavyKind,
        path: PathBuf,
        skip_in_flight: bool,
    ) -> Option<(usize, Option<HeavyJob>)> {
        let mut slot = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let key = (root_id, object_id, kind);
        if skip_in_flight && slot.in_flight.contains(&key) {
            return None;
        }
        let mut dropped = None;
        if slot.index.contains_key(&key) {
            // coalesce in place: bump the existing entry's gen by replacing
            // it (search is bounded by cap, and coalesced keys are rare)
            if let Some(pos) = slot
                .jobs
                .iter()
                .position(|job| (job.root_id, job.object_id, job.kind) == key)
            {
                slot.generation = slot.generation.wrapping_add(1);
                slot.jobs[pos].revision = slot.generation;
            }
        } else {
            while slot.jobs.len() >= self.cap {
                if let Some(oldest) = slot.jobs.pop_front() {
                    slot.index
                        .remove(&(oldest.root_id, oldest.object_id, oldest.kind));
                    slot.dropped_oldest = slot.dropped_oldest.wrapping_add(1);
                    dropped = Some(oldest);
                } else {
                    break;
                }
            }
            slot.generation = slot.generation.wrapping_add(1);
            let revision = slot.generation;
            slot.jobs.push_back(HeavyJob {
                root_id,
                object_id,
                kind,
                path,
                revision,
            });
            slot.index.insert(key, ());
            self.signal.notify_one();
        }
        Some((slot.jobs.len(), dropped))
    }

    /// Pop up to `max` jobs (FIFO). Non-blocking.
    pub fn remove(&self, root_id: u64, object_id: u64, kind: HeavyKind) -> bool {
        let mut slot = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let key = (root_id, object_id, kind);
        if !slot.index.contains_key(&key) {
            return false;
        }
        if let Some(pos) = slot
            .jobs
            .iter()
            .position(|job| (job.root_id, job.object_id, job.kind) == key)
        {
            slot.jobs.remove(pos);
        }
        slot.index.remove(&key);
        true
    }

    /// Pop up to `max` jobs (FIFO) and mark them in-flight until
    /// [`HeavyQueue::release_in_flight`] runs for the batch. Marking happens
    /// in the same critical section as the removal so there is no window
    /// where a job is neither queued nor tracked.
    pub fn pop_batch(&self, max: usize) -> Vec<HeavyJob> {
        let mut slot = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let take = max.min(slot.jobs.len());
        let jobs: Vec<HeavyJob> = slot.jobs.drain(..take).collect();
        for job in &jobs {
            let key = (job.root_id, job.object_id, job.kind);
            slot.index.remove(&key);
            slot.in_flight.insert(key);
        }
        jobs
    }

    /// Clear the in-flight markers for a drained batch. Every exit path of a
    /// drain must reach this (the worker does it through `InFlightGuard`),
    /// otherwise an abandoned batch's durable rows could never be re-queued
    /// again inside the same process.
    pub fn release_in_flight(&self, jobs: &[HeavyJob]) {
        if jobs.is_empty() {
            return;
        }
        let mut slot = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for job in jobs {
            slot.in_flight
                .remove(&(job.root_id, job.object_id, job.kind));
        }
    }

    pub fn in_flight_len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .in_flight
            .len()
    }

    /// Point-in-time evidence for one `(root, object)` pair. One lock
    /// acquisition; never scans the queue.
    #[must_use]
    pub fn state_for(&self, root_id: u64, object_id: u64) -> HeavyObjectState {
        let slot = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        HeavyObjectState {
            pending_photo: slot
                .index
                .contains_key(&(root_id, object_id, HeavyKind::PhotoAnalyze)),
            pending_video: slot
                .index
                .contains_key(&(root_id, object_id, HeavyKind::VideoAnalyze)),
            in_flight_photo: slot.in_flight.contains(&(
                root_id,
                object_id,
                HeavyKind::PhotoAnalyze,
            )),
            in_flight_video: slot.in_flight.contains(&(
                root_id,
                object_id,
                HeavyKind::VideoAnalyze,
            )),
        }
    }

    /// Blocks up to `timeout` until at least one job is pending.
    /// Returns true when a job is available.
    pub fn wait_for_job(&self, timeout: Duration, stop: &AtomicBool) -> bool {
        let mut slot = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let deadline = Instant::now() + timeout;
        loop {
            if stop.load(Ordering::SeqCst) {
                return false;
            }
            if !slot.jobs.is_empty() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (guard, _timed_out) = self
                .signal
                .wait_timeout(slot, deadline.saturating_duration_since(now))
                .unwrap_or_else(|poison| poison.into_inner());
            slot = guard;
        }
    }

    /// Wakes a worker blocked in `wait_for_job` without enqueueing work.
    /// Used by shutdown so stop latency is not bounded by the worker tick.
    pub fn wake(&self) {
        self.signal.notify_all();
    }

    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .jobs
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Jobs dropped under cap pressure since construction (reconcile signal).
    pub fn dropped_oldest(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .dropped_oldest
    }
}

/// Worker policy inputs, injected so tests can drive the state machine
/// without real signals.
pub trait HeavyPolicy: Send + Sync {
    fn decide(&self) -> Decision;
}

/// Real policy: the governor's Model decision.
pub struct GovernorPolicy {
    pub policy: std::sync::Arc<crate::ResourcePolicy>,
}

impl HeavyPolicy for GovernorPolicy {
    fn decide(&self) -> Decision {
        self.policy.decide(Pool::Model)
    }
}

/// Always-run policy (tests / Aggressive-style forcing).
pub struct AlwaysRun;

impl HeavyPolicy for AlwaysRun {
    fn decide(&self) -> Decision {
        Decision::Run
    }
}

/// Consumed jobs are handed to this sink together with the live session
/// plane (`None` when artifacts are broken — the sink must degrade, the
/// worker already parked on the tick in that case).
pub trait HeavySink: Send + Sync {
    fn apply(&self, job: &HeavyJob, plane: Option<&Arc<crate::ModelPlane>>);
}

impl<T: HeavySink + ?Sized> HeavySink for std::sync::Arc<T> {
    fn apply(&self, job: &HeavyJob, plane: Option<&Arc<crate::ModelPlane>>) {
        (**self).apply(job, plane)
    }
}

/// Type-erased target of a routed heavy job. The concrete implementation is
/// the owning `Indexer`, but the router only holds weak dynamic references so
/// tests and future backends are not coupled to the production backend types.
pub(crate) trait HeavyJobApplier: Send + Sync {
    fn apply_heavy_job(&self, job: &HeavyJob, plane: Option<&Arc<crate::ModelPlane>>);
}

/// Session holder the worker owns: opened on the FIRST job that needs it,
/// dropped after `idle_ttl` with an empty queue. Sessions are worker-
/// thread-private — no cross-thread sharing, no lock contention.
pub trait HeavySessions: Send {
    /// Open (or reuse) the heavy sessions; `false` memoizes failure so a
    /// broken artifact dir cannot hot-loop opens.
    fn ensure_open(&mut self) -> bool;
    /// Drop every session (RSS returns to baseline).
    fn unload(&mut self);
    fn is_open(&self) -> bool;
    /// The live plane while open (`None` = closed or failed).
    fn plane(&self) -> Option<Arc<crate::ModelPlane>>;
}

/// Bounded worker scheduling knobs.
pub struct HeavyWorkerOptions {
    /// Jobs drained per wake.
    pub batch: usize,
    /// Idle time after which heavy sessions unload.
    pub idle_ttl: Duration,
    /// Queue/governor re-check cadence.
    pub tick: Duration,
}

/// The heavy worker main loop. Runs until `stop` fires.
///
/// Cadence:
/// 1. `policy.decide() != Run` → park on the tick (work stays queued).
/// 2. Queue empty → idle bookkeeping; after `idle_ttl` unload sessions.
/// 3. Otherwise drain up to `batch` jobs through the sink.
///
/// Returns the final queue length (diagnostics; should be 0 on clean
/// stops after drains, or whatever was pending on forced shutdown).
pub fn run_heavy_worker(
    queue: &HeavyQueue,
    policy: &dyn HeavyPolicy,
    sessions: &mut dyn HeavySessions,
    sink: &dyn HeavySink,
    stop: &std::sync::atomic::AtomicBool,
    options: &HeavyWorkerOptions,
) -> usize {
    tracing::info!(
        batch = options.batch,
        idle_ttl_ms = %options.idle_ttl.as_millis(),
        tick_ms = %options.tick.as_millis(),
        "heavy worker started"
    );
    let mut idle_since: Option<Instant> = None;
    loop {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            tracing::info!(pending = queue.len(), "heavy worker stopped (idle check)");
            return queue.len();
        }
        match policy.decide() {
            Decision::Run => {}
            // Defer/Skip: work stays queued, and the sessions still drop on the
            // TTL. Gating the TTL on an empty queue pinned the whole heavy
            // plane (CLIP towers plus the `llama-server` child, ~2 GiB) behind a
            // backlog the daemon had deliberately stopped draining; the durable
            // `b'h'` rows keep that work alive, so releasing here costs a re-open
            // (measured < 0.5 s per artifact set) and never a job.
            Decision::Defer | Decision::Skip => {
                if sessions.is_open() {
                    idle_since.get_or_insert_with(Instant::now);
                    if idle_since.is_some_and(|since| since.elapsed() >= options.idle_ttl) {
                        sessions.unload();
                        tracing::info!("heavy sessions unloaded after idle ttl (policy parked)");
                        idle_since = None;
                    }
                }
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    tracing::info!(
                        pending = queue.len(),
                        "heavy worker stopped (policy parked)"
                    );
                    return queue.len();
                }
                std::thread::sleep(options.tick);
                continue;
            }
        }
        if queue.is_empty() {
            if sessions.is_open() {
                idle_since.get_or_insert_with(Instant::now);
                if idle_since.is_some_and(|since| since.elapsed() >= options.idle_ttl) {
                    sessions.unload();
                    tracing::info!("heavy sessions unloaded after idle ttl (queue empty)");
                    idle_since = None;
                }
            }
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                tracing::info!("heavy worker stopped (queue empty)");
                return 0;
            }
            queue.wait_for_job(options.tick, stop);
            continue;
        }
        // Work is pending: sessions must be live (open cost < 0.5 s,
        // measured), the drain proceeds in bounded batches.
        if !sessions.ensure_open() {
            // Artifacts broken: nothing this worker can do — park so a
            // re-check happens at the next tick instead of hot-looping.
            std::thread::sleep(options.tick);
            continue;
        }
        idle_since = None;
        let jobs = InFlightGuard::new(queue, queue.pop_batch(options.batch));
        let plane = sessions.plane();
        for job in jobs.jobs() {
            // Cancellation is checked between jobs. A popped-but-unapplied
            // job is not lost: its durable `b'h'` row remains for refill,
            // reconcile, or restart recovery - and leaving the scope here is
            // what releases the in-flight marker that makes that refill
            // possible again inside this same process.
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                tracing::info!(pending = queue.len(), "heavy worker stopped (mid-batch)");
                return queue.len();
            }
            sink.apply(job, plane.as_ref());
        }
    }
}

/// Releases a drain's in-flight markers when the drain scope exits (normal
/// end, stop, or unwind). This is what keeps the marker set bounded to one
/// batch and keeps an abandoned batch recoverable from its durable rows.
struct InFlightGuard<'a> {
    queue: &'a HeavyQueue,
    jobs: Vec<HeavyJob>,
}

impl<'a> InFlightGuard<'a> {
    fn new(queue: &'a HeavyQueue, jobs: Vec<HeavyJob>) -> Self {
        Self { queue, jobs }
    }

    fn jobs(&self) -> &[HeavyJob] {
        &self.jobs
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.queue.release_in_flight(&self.jobs);
    }
}

#[cfg(test)]
mod tests;
