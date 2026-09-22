//! Bounded merge telemetry (doc §38C.1 / B0 merge 收口).
//!
//! Every `compact()` merge records its input segment count, live docs in,
//! live docs out, output bytes written (the merge side of write
//! amplification) and wall-clock duration. Counters accumulate with
//! `saturating_add` so the meter itself can never overflow; the recent-run
//! ring is hard-capped so memory stays bounded no matter how long the
//! daemon runs.

use std::collections::VecDeque;

/// Hard cap on retained recent merge runs (bounded memory).
pub const MERGE_RING: usize = 16;

/// Cumulative, saturation-clamped merge counters exposed on
/// [`crate::SearchStats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MergeCounters {
    pub runs: u64,
    /// Total input segments consumed across all merge runs.
    pub input_segments: u64,
    /// Total live docs read as merge input (the `WA_merge` share of docs).
    pub input_docs: u64,
    /// Total live docs written as merge output.
    pub output_docs: u64,
    /// Total bytes written to new segments (merge write-amplification side).
    pub output_bytes: u64,
    pub elapsed_ms: u64,
}

impl MergeCounters {
    /// Zeroed counters (const: usable from `const fn` constructors).
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            runs: 0,
            input_segments: 0,
            input_docs: 0,
            output_docs: 0,
            output_bytes: 0,
            elapsed_ms: 0,
        }
    }
}

/// One completed merge operation (ring entry; bounded size).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRun {
    pub input_count: u32,
    pub input_docs: u64,
    pub output_id: Option<String>,
    pub output_docs: u64,
    pub output_bytes: u64,
    pub elapsed_ms: u64,
}

/// Accumulates merge telemetry: cumulative counters plus a bounded ring of
/// the most recent runs.
#[derive(Debug, Clone, Default)]
pub struct MergeMeter {
    counters: MergeCounters,
    recent: VecDeque<MergeRun>,
}

impl MergeMeter {
    /// Empty meter: zero counters, empty ring.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            counters: MergeCounters::zero(),
            recent: VecDeque::new(),
        }
    }

    /// Records one completed merge run. All counters saturate at `u64::MAX`;
    /// the ring drops the oldest entry past [`MERGE_RING`].
    pub fn record(&mut self, run: MergeRun) {
        let counters = &mut self.counters;
        counters.runs = counters.runs.saturating_add(1);
        counters.input_segments = counters
            .input_segments
            .saturating_add(u64::from(run.input_count));
        counters.input_docs = counters.input_docs.saturating_add(run.input_docs);
        counters.output_docs = counters.output_docs.saturating_add(run.output_docs);
        counters.output_bytes = counters.output_bytes.saturating_add(run.output_bytes);
        counters.elapsed_ms = counters.elapsed_ms.saturating_add(run.elapsed_ms);
        self.recent.push_back(run);
        while self.recent.len() > MERGE_RING {
            self.recent.pop_front();
        }
    }

    /// Cumulative counters.
    #[must_use]
    pub fn counters(&self) -> MergeCounters {
        self.counters
    }

    /// Most recent runs, oldest first, at most [`MERGE_RING`] entries.
    pub fn recent(&self) -> impl Iterator<Item = &MergeRun> {
        self.recent.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input_count: u32, input_docs: u64, output_docs: u64, bytes: u64, ms: u64) -> MergeRun {
        MergeRun {
            input_count,
            input_docs,
            output_id: Some("seg-out".into()),
            output_docs,
            output_bytes: bytes,
            elapsed_ms: ms,
        }
    }

    #[test]
    fn meter_accumulates_counters() {
        let mut meter = MergeMeter::new();
        meter.record(run(4, 400, 399, 10_000, 5));
        meter.record(run(8, 700, 690, 20_000, 7));
        let counters = meter.counters();
        assert_eq!(counters.runs, 2);
        assert_eq!(counters.input_segments, 12);
        assert_eq!(counters.input_docs, 1_100);
        assert_eq!(counters.output_docs, 1_089);
        assert_eq!(counters.output_bytes, 30_000);
        assert_eq!(counters.elapsed_ms, 12);
    }

    #[test]
    fn ring_drops_oldest_past_cap() {
        let mut meter = MergeMeter::new();
        for i in 0..(MERGE_RING + 5) {
            let i = u64::try_from(i).expect("index fits u64");
            meter.record(run(1, i, i, 1, 1));
        }
        let recent: Vec<&MergeRun> = meter.recent().collect();
        assert_eq!(recent.len(), MERGE_RING);
        // The five oldest runs fell off the ring.
        assert_eq!(recent[0].input_docs, u64::try_from(5).unwrap());
        assert_eq!(
            recent[MERGE_RING - 1].input_docs,
            u64::try_from(MERGE_RING + 4).unwrap()
        );
        // Counters still counted every run.
        assert_eq!(
            meter.counters().runs,
            u64::try_from(MERGE_RING + 5).unwrap()
        );
    }

    #[test]
    fn counters_saturate_at_u64_max() {
        let mut meter = MergeMeter::new();
        meter.record(run(u32::MAX, u64::MAX, u64::MAX, u64::MAX, u64::MAX));
        let counters = meter.counters();
        assert_eq!(counters.runs, 1);
        assert_eq!(counters.input_segments, u64::from(u32::MAX));
        assert_eq!(counters.input_docs, u64::MAX);
        // A second record: doc/byte counters saturate at u64::MAX instead of
        // overflowing. input_segments is u32 per run, so two runs simply
        // accumulate (it structurally cannot reach u64::MAX).
        meter.record(run(u32::MAX, u64::MAX, u64::MAX, u64::MAX, u64::MAX));
        let counters = meter.counters();
        assert_eq!(counters.runs, 2);
        assert_eq!(counters.input_segments, u64::from(u32::MAX) * 2);
        assert_eq!(counters.input_docs, u64::MAX);
        assert_eq!(counters.output_docs, u64::MAX);
        assert_eq!(counters.output_bytes, u64::MAX);
        assert_eq!(counters.elapsed_ms, u64::MAX);
    }

    #[test]
    fn merge_run_zero_fields_default_safe() {
        // Zero-length output (all inputs empty) must not poison the meter.
        let mut meter = MergeMeter::new();
        meter.record(MergeRun {
            input_count: 2,
            input_docs: 0,
            output_id: None,
            output_docs: 0,
            output_bytes: 0,
            elapsed_ms: 0,
        });
        assert_eq!(meter.counters().runs, 1);
        assert_eq!(meter.counters().input_segments, 2);
        assert_eq!(meter.counters().output_bytes, 0);
    }
}
