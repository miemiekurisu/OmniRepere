//! Batch 3E PoC: Silero VAD through ort (onnx-community export).
//!
//! Skips when `_tmp/downloads/silero-vad/` artifacts are absent (CI
//! without cache). Synthetic-input contract test: we do not own
//! labeled speech fixtures yet (Batch 3E exit adds the recall corpus),
//! so these assert runtime invariants, not speech accuracy.

use std::path::PathBuf;

use ps_model::vad::{SileroVad, VAD_MIN_SEGMENT_SAMPLES, VAD_WINDOW};

fn model() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/silero-vad");
    let fp32 = dir.join("onnx_model.onnx");
    let int8 = dir.join("onnx_model_quantized.onnx");
    let fp32_ready = fp32.exists();
    let quant_ready = int8.exists();
    if fp32_ready {
        Some(fp32)
    } else if quant_ready {
        Some(int8)
    } else {
        None
    }
}

fn encoder() -> Option<(SileroVad, &'static str)> {
    let path = model()?;
    let variant = if path.to_string_lossy().contains("quantized") {
        "int8"
    } else {
        "fp32"
    };
    Some((SileroVad::open(&path, 1).expect("session opens"), variant))
}

#[test]
fn vad_session_contract_and_determinism() {
    let Some((mut vad, variant)) = encoder() else {
        eprintln!("skip: silero-vad artifacts missing");
        return;
    };
    eprintln!("input_specs={:?}", vad.input_specs());
    // window length contract
    assert!(matches!(
        vad.frame_prob(&vec![0f32; VAD_WINDOW - 1]),
        Err(ps_model::vad::VadError::Unsupported(_))
    ));
    let window: Vec<f32> = (0..VAD_WINDOW)
        .map(|i| 0.1 * (i as f32 / 32.0).sin())
        .collect();
    let a = vad.frame_prob(&window).expect("frame ok");
    let b = vad.frame_prob(&window).expect("frame ok");
    assert!(
        (0f32..=1f32).contains(&a) && (0f32..=1f32).contains(&b),
        "prob must be in [0,1]: a={a} b={b}"
    );
    // Same window twice back-to-back may differ (hidden state evolves);
    // two FRESH sessions on the same frames must agree exactly.
    let fresh = SileroVad::open(&model().expect("re-check"), 1).expect("fresh session");
    drop(vad);
    let mut vad2 = fresh;
    let c = vad2.frame_prob(&window).expect("frame ok");
    let d = vad2.frame_prob(&window).expect("frame ok");
    assert!(
        (a - c).abs() < 1e-6 && (b - d).abs() < 1e-6,
        "cross-session replay diverged: a={a} c={c} b={b} d={d}"
    );
    eprintln!("[{variant}] frame_prob(window)={a:.4}→{b:.4} (stateful)");
}

#[test]
fn vad_scan_splits_speech_ranges_monotonic() {
    let Some((mut vad, _)) = encoder() else {
        eprintln!("skip: silero-vad artifacts missing");
        return;
    };
    // 2s synthetic mix: sine bursts + low-level noise gaps.
    let mut pcm = Vec::with_capacity(2 * 16000);
    for i in 0..2 * 16000 {
        let burst = (i / 3200) % 2 == 0;
        let v = if burst {
            (i as f32 * 0.08).sin() * 0.5
        } else {
            0.05 * ((i as f32 * 0.011).sin())
        };
        pcm.push(v);
    }
    let started = std::time::Instant::now();
    let segments = vad.scan(&pcm).expect("scan ok");
    let elapsed = started.elapsed();
    eprintln!(
        "scan 2s pcm in {elapsed:.1?} ({} windows), segments={:?}",
        2 * 16000 / VAD_WINDOW,
        segments
            .iter()
            .map(|s| (s.start, s.end))
            .collect::<Vec<_>>()
    );
    // monotonic + floor semantics, whatever the model decides
    let mut last = 0usize;
    for segment in &segments {
        assert!(
            segment.start >= last,
            "overlapping/retro segments: {segments:?}"
        );
        assert!(segment.end > segment.start, "empty segment");
        assert!(
            segment.len() >= VAD_MIN_SEGMENT_SAMPLES
                || (segment.len() < VAD_MIN_SEGMENT_SAMPLES && segment.is_empty()),
            "floor tie"
        );
        assert!(
            segment.len() >= VAD_MIN_SEGMENT_SAMPLES,
            "segments below floor must not surface"
        );
        last = segment.end;
    }
    let throughput = 2f64 / elapsed.as_secs_f64().max(1e-9);
    eprintln!("[rtx={throughput:.5}] realtime factor");
}

#[test]
fn vad_segment_len_and_empty() {
    use ps_model::vad::VadSegment;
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

#[test]
fn vad_missing_model_errors() {
    // Repo-local scratch (AGENTS §15 + owner rule: no project-external
    // writes; probe path stays non-existent).
    let ghost = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/tests/ps-model/ps-vad-must-not-exist.onnx");
    assert!(matches!(
        SileroVad::open(&ghost, 1),
        Err(ps_model::vad::VadError::Runtime(_))
    ));
}
