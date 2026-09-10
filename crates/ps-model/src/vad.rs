#![forbid(unsafe_code)]
//! ps-model — Batch 3E first slice: Silero VAD (speech activity detection).
//!
//! Streaming wrapper over the Silero v5 ONNX graph: 512-sample @ 16kHz
//! frames, persistent hidden state, speech/silence hysteresis emitting
//! bounded segment ranges. ModelPool-only caller pattern (1 worker),
//! so `&mut self` is sufficient (ADR-EXEC-001 thread families).
//!
//! Artifact: onnx-community/silero-vad (MIT; MODEL_BOM entry).

use std::path::Path;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum VadError {
    #[error("vad artifact corrupt: {0}")]
    Corrupt(String),
    #[error("vad unsupported: {0}")]
    Unsupported(String),
    #[error("vad runtime error: {0}")]
    Runtime(String),
}

pub type VadResult<T> = Result<T, VadError>;

/// Silero v5 expects 16 kHz PCM.
pub const VAD_SAMPLE_RATE: u32 = 16_000;
/// Core window (model constraint): 512 samples ≈ 32ms @16k.
pub const VAD_WINDOW: usize = 512;
/// Speech starts above this probability.
pub const VAD_ON_PROB: f32 = 0.5;
/// Silence that stays below this probability counts toward closing.
pub const VAD_OFF_PROB: f32 = 0.35;
/// ~0.25s of consecutive low-prob frames close a speech segment.
pub const VAD_OFF_FRAMES: usize = 8;
/// Segmentation floor: shorter ranges are noise, drop them.
pub const VAD_MIN_SEGMENT_SAMPLES: usize = (VAD_SAMPLE_RATE as usize) / 10; // 100ms

/// Aggregated speech segments in samples: [start, end).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadSegment {
    pub start: usize,
    pub end: usize,
}

impl VadSegment {
    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Online state machine: consume per-frame speech probability, emit
/// closed segments (long enough) as they fire. Pure logic — fully
/// unit-tested (floor edge, hysteresis band, reopen).
#[derive(Debug, Default)]
pub struct VadTracker {
    closed: Vec<VadSegment>,
    open: Option<usize>,
    off_run: usize,
    frame: usize,
}

impl VadTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn frame_start(&self) -> usize {
        self.frame * VAD_WINDOW
    }

    /// Feed one frame's speech probability and settle the machine.
    pub fn push(&mut self, prob: f32) {
        let start = self.frame_start();
        if prob >= VAD_ON_PROB {
            if self.open.is_none() {
                self.open = Some(start);
            }
            self.off_run = 0;
        } else if prob >= VAD_OFF_PROB {
            // hysteresis band: hold, do not count toward the off-run
            self.off_run = 0;
        } else if self.open.is_some() {
            self.off_run += 1;
            if self.off_run >= VAD_OFF_FRAMES {
                if let Some(open) = self.open.take() {
                    let segment = VadSegment {
                        start: open,
                        end: start + VAD_WINDOW,
                    };
                    if segment.len() >= VAD_MIN_SEGMENT_SAMPLES {
                        self.closed.push(segment);
                    }
                }
                self.off_run = 0;
            }
        }
        self.frame += 1;
    }

    /// Segments closed so far (drains them out of the buffer).
    pub fn take_closed(&mut self) -> Vec<VadSegment> {
        std::mem::take(&mut self.closed)
    }

    /// Closes any open segment at the current frame and returns all
    /// closed segments (final drain).
    pub fn finalize(&mut self) -> Vec<VadSegment> {
        if let Some(open) = self.open.take() {
            let segment = VadSegment {
                start: open,
                end: self.frame_start(),
            };
            if segment.len() >= VAD_MIN_SEGMENT_SAMPLES {
                self.closed.push(segment);
            }
            self.off_run = 0;
        }
        self.take_closed()
    }
}

/// Silero VAD session: Ort graph + persistent hidden state.
pub struct SileroVad {
    session: ort::session::Session,
    state: Vec<f32>,
}

impl SileroVad {
    /// `threads=1` — ModelPool serialization keeps CPU budget flat.
    pub fn open(model_path: &Path, threads: usize) -> VadResult<Self> {
        if !model_path.exists() {
            return Err(VadError::Runtime(format!(
                "missing model: {}",
                model_path.display()
            )));
        }
        let session = ort::session::Session::builder()
            .map_err(|e| VadError::Runtime(e.to_string()))?
            .with_intra_threads(threads.max(1))
            .map_err(|e| VadError::Runtime(e.to_string()))?
            .commit_from_file(model_path)
            .map_err(|e| VadError::Corrupt(format!("session: {e}")))?;
        Ok(Self {
            session,
            state: vec![0f32; 2 * 128],
        })
    }

    /// Diagnostic: input tensor names + declared shapes (for wiring
    /// different Silero exports without guessing).
    pub fn input_specs(&self) -> Vec<String> {
        self.session
            .inputs()
            .iter()
            .map(|o| format!("{}:{:?}", o.name(), o.dtype()))
            .collect()
    }

    /// Feeds exactly one 512-sample window; returns speech probability
    /// and advances the hidden state.
    pub fn frame_prob(&mut self, window: &[f32]) -> VadResult<f32> {
        if window.len() != VAD_WINDOW {
            return Err(VadError::Unsupported(format!(
                "window must be {VAD_WINDOW} samples, got {}",
                window.len()
            )));
        }
        let input: Vec<f32> = window.to_vec();
        let state = self.state.clone();
        let outputs = self
            .session
            .run(ort::inputs![
                "input" => ort::value::Tensor::from_array(([1usize, VAD_WINDOW], input))
                    .map_err(|e| VadError::Runtime(e.to_string()))?,
                "state" => ort::value::Tensor::from_array(([2usize, 1, 128], state))
                    .map_err(|e| VadError::Runtime(e.to_string()))?,
                "sr" => ort::value::Tensor::from_array(((), vec![VAD_SAMPLE_RATE as i64]))
                    .map_err(|e| VadError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| VadError::Runtime(e.to_string()))?;
        let (shape, data) = outputs["output"]
            .try_extract_tensor::<f32>()
            .map_err(|e| VadError::Runtime(e.to_string()))?;
        if data.is_empty() {
            return Err(VadError::Corrupt("empty output".to_owned()));
        }
        let _ = shape;
        if let Some(next) = outputs.get("stateN") {
            let (_s, next_state) = next
                .try_extract_tensor::<f32>()
                .map_err(|e| VadError::Runtime(e.to_string()))?;
            self.state.copy_from_slice(next_state);
        }
        Ok(data[data.len() - 1])
    }

    /// Scan a bounded PCM buffer (f32 mono), return speech ranges.
    /// Allocation beyond the output vector is O(1) (one window copy).
    pub fn scan(&mut self, pcm: &[f32]) -> VadResult<Vec<VadSegment>> {
        let mut tracker = VadTracker::new();
        let frames = pcm.len() / VAD_WINDOW;
        for f in 0..frames {
            let window = &pcm[f * VAD_WINDOW..(f + 1) * VAD_WINDOW];
            tracker.push(self.frame_prob(window)?);
        }
        Ok(tracker.finalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames_of(prob: f32, count: usize, tracker: &mut VadTracker) {
        for _ in 0..count {
            tracker.push(prob);
        }
    }

    #[test]
    fn tracker_speech_then_silence_closes_one_segment() {
        let mut tracker = VadTracker::new();
        frames_of(0.9, 40, &mut tracker);
        frames_of(0.0, VAD_OFF_FRAMES, &mut tracker);
        let closed = tracker.take_closed();
        assert_eq!(closed.len(), 1, "{closed:?}");
        assert_eq!(closed[0].start, 0);
        assert_eq!(closed[0].end, (40 + VAD_OFF_FRAMES) * VAD_WINDOW);
        assert!(tracker.take_closed().is_empty(), "drained");
    }

    #[test]
    fn tracker_sub_floor_noise_is_dropped() {
        // Auto-close always carries 8 trailing silence frames (9*512 =
        // 4608 ≥ floor), so dropping only happens on the finalize path:
        // a 2-frame blip (1024 < 1600) must vanish.
        let mut tracker = VadTracker::new();
        frames_of(0.9, 2, &mut tracker);
        assert!(tracker.finalize().is_empty());
        // 3 frames = 1536 < 1600 also below the (non-512-multiple) floor
        let mut tracker = VadTracker::new();
        frames_of(0.9, 3, &mut tracker);
        assert!(tracker.finalize().is_empty());
    }

    #[test]
    fn tracker_floor_plus_one_is_kept() {
        // 4 frames = 2048 ≥ 1600 via finalize.
        let mut tracker = VadTracker::new();
        frames_of(0.9, 4, &mut tracker);
        let closed = tracker.finalize();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].len(), 4 * VAD_WINDOW);
    }

    #[test]
    fn tracker_hysteresis_band_holds_segment_open() {
        let mut tracker = VadTracker::new();
        frames_of(0.9, 20, &mut tracker);
        // band frames (0.35..=0.5) neither open nor count toward close
        frames_of(0.4, 3, &mut tracker);
        assert!(tracker.take_closed().is_empty(), "band must not close");
        frames_of(0.0, VAD_OFF_FRAMES, &mut tracker);
        assert_eq!(tracker.take_closed().len(), 1);
    }

    #[test]
    fn tracker_finalize_closes_trailing_open_segment() {
        let mut tracker = VadTracker::new();
        frames_of(0.9, 30, &mut tracker);
        let closed = tracker.finalize();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].end, 30 * VAD_WINDOW);
        assert!(tracker.finalize().is_empty());
    }

    #[test]
    fn tracker_reopens_after_close() {
        let mut tracker = VadTracker::new();
        frames_of(0.9, 40, &mut tracker);
        frames_of(0.0, VAD_OFF_FRAMES, &mut tracker);
        assert_eq!(tracker.take_closed().len(), 1);
        frames_of(0.9, 40, &mut tracker);
        let closed = tracker.finalize();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].start, 48 * VAD_WINDOW);
    }

    #[test]
    fn vad_segment_len_and_empty() {
        let segment = VadSegment {
            start: 100,
            end: 160,
        };
        assert_eq!(segment.len(), 60);
        assert!(!segment.is_empty());
        let reversed = VadSegment {
            start: 160,
            end: 100,
        };
        assert_eq!(reversed.len(), 0);
        assert!(reversed.is_empty());
    }
}
