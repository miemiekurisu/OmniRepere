//! Gated integration for the Dolphin-CTC backend (ADR-MODEL-004).
//!
//! Runs only when both environments are set:
//!   SHERPA_ONNX_DLL_DIR — dir with sherpa-onnx-c-api.dll (+onnxruntime.dll)
//!   PS_ASR_DOLPHIN_DIR  — dir with model.int8.onnx + tokens.txt + test_wavs/
//! Everything otherwise prints a skip line and passes as empty.

#![cfg(with_sherpa)]

use ps_asr::{AsrBackend, AsrError, DolphinBackend, DolphinConfig};
use std::path::PathBuf;

fn dolphin_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("PS_ASR_DOLPHIN_DIR").ok()?);
    let ready = dir.join("model.int8.onnx").is_file() && dir.join("tokens.txt").is_file();
    ready.then_some(dir)
}

fn make_cfg(dol: &std::path::Path) -> DolphinConfig {
    DolphinConfig {
        model_onnx: dol.join("model.int8.onnx"),
        tokens_txt: dol.join("tokens.txt"),
        lib_dir: Some(PathBuf::from(
            std::env::var("SHERPA_ONNX_DLL_DIR").expect("dll dir set with_sherpa"),
        )),
        num_threads: 2,
    }
}

#[test]
fn missing_dll_dir_is_structured_not_found() {
    let cfg = DolphinConfig {
        model_onnx: PathBuf::from("definitely-not.onnx"),
        tokens_txt: PathBuf::from("definitely-not.txt"),
        lib_dir: Some(PathBuf::from("Q:/no/such/dll-dir-here")),
        num_threads: 1,
    };
    match DolphinBackend::new(cfg) {
        Ok(_) => panic!("bogus dll dir accepted"),
        Err(err) => assert!(matches!(err, AsrError::NotFound(_)), "got: {err}"),
    }
}

#[test]
fn corrupt_onnx_is_confined_to_spawned_process() {
    // sherpa-onnx aborts (foreign C++ exception) the host process on a
    // corrupt ONNX file. Product rule (ADR-MODEL-004 §shipped-artifacts):
    // model packs are sha256-verified at load (MODEL_BOM) and user files
    // never reach this API, so the abort risk stays confined to the
    // upstream library. Test the boundary in a spawn: the EXE dies, the
    // suite survives.
    let Some(_dol) = dolphin_dir() else {
        eprintln!("skip: PS_ASR_DOLPHIN_DIR not set");
        return;
    };
    let exe = std::env::current_exe().expect("exe");
    let out = std::process::Command::new(exe)
        .arg("corrupt_onnx_child")
        .env("PS_ASR_CORRUPT_CHILD", "1")
        .output()
        .expect("spawn self");
    assert!(
        !out.status.success(),
        "corrupt-model child must abort/die, got success"
    );
}

/// Invoked only by `corrupt_onnx_is_confined_to_spawned_process`.
#[test]
fn corrupt_onnx_child() {
    if std::env::var("PS_ASR_CORRUPT_CHILD").is_err() {
        eprintln!("skip: child-entry only");
        return;
    }
    let dol = dolphin_dir().expect("parent verified");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/tests/ps-asr/badmodel");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let model = dir.join("not-a-model.onnx");
    std::fs::write(&model, b"\x00\x01garbage").expect("write junk");
    let cfg = DolphinConfig {
        model_onnx: model,
        tokens_txt: dol.join("tokens.txt"),
        lib_dir: PathBuf::from(std::env::var("SHERPA_ONNX_DLL_DIR").expect("set")).into(),
        num_threads: 1,
    };
    // Either structured Corrupt (newer sherpa) or a foreign abort (the
    // observed 1.13.7 behavior) — both acceptable confinement outcomes.
    let _ = DolphinBackend::new(cfg);
    eprintln!("child survived with structured error (no abort)");
}

#[test]
fn transcribes_reference_chinese_wav_with_timestamps() {
    let Some(dol) = dolphin_dir() else {
        eprintln!("skip: PS_ASR_DOLPHIN_DIR not set");
        return;
    };
    let backend = DolphinBackend::new(make_cfg(&dol)).expect("backend opens");
    let wave = ps_asr::wav::read_pcm16_mono(&dol.join("test_wavs/0.wav")).expect("read wav");
    let out = backend.transcribe(&wave, 16_000).expect("transcribe");
    assert!(out.text.chars().count() >= 10, "text too short: {out:?}");
    assert!(out.tokens.len() >= 5, "tokens too few: {out:?}");
    for (a, b) in out
        .tokens
        .iter()
        .map(|t| t.ts)
        .zip(out.tokens.iter().skip(1).map(|t| t.ts))
    {
        assert!(b >= a, "timestamps not monotonic: {a} -> {b}");
    }
    let last = out.tokens.last().expect("some").ts;
    let dur = wave.len() as f32 / 16_000.0;
    assert!(last <= dur + 1.0, "timestamp {last} beyond audio {dur}");
    match out.lang.as_str() {
        "zh" | "" => {}
        other => panic!("unexpected lang {other}"),
    }
    // Realtime budget: RTF must stay far below 1.0 (measured ~0.025 SH mem).
    let t0 = std::time::Instant::now();
    let _ = backend.transcribe(&wave, 16_000).expect("warm re-run");
    let rtf = t0.elapsed().as_secs_f32() / dur;
    assert!(
        rtf < 0.35,
        "RTF regressed badly: {rtf} (ADR-MODEL-004 expects ~0.025-0.053)"
    );
}

fn song_corpus_file(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/dolphin-test")
        .join(name);
    path.is_file().then_some(path)
}

/// Music vs speech quality baselines (KI-2026-11-18-02).
///
/// The previous gate fed a 60 s *instrumental intro* slice to the backend
/// and demanded more than 40 characters. Measured on the staged Dolphin
/// INT8 pack (2026-11-18, 2 threads, release, `_tmp/dolphin-test`):
///
/// | slice | chars | tokens | admission |
/// |---|---|---|---|
/// | vocal05_60s (sung verse) | 128 | 84 | Ok |
/// | vocal02_60s | 108 | 72 | Ok |
/// | vocal13_90s (60 s of it) | 66 | 47 | Ok |
/// | track13_60s | 17 | 10 | Ok |
/// | jazz60s (instrumental) | 191 | 64 | Ok (hallucinated English) |
/// | song60s (instrumental intro) | 4 | 4 | Ok |
/// | silence60s / tone60s | 0 | 1 | NoLetters |
///
/// So the failure was the fixture expectation, not a slicing bug: the 60 s
/// window of `song60s.wav` is the track's instrumental intro (10 s windows
/// measure 0-9 chars; RMS stays below 0.13 until 20 s). The product lane
/// never feeds a whole 60 s anyway - the engine VAD-gates and then applies
/// `speech_admission` per window. These tests pin what the backend really
/// does on each material class, and are not skipped when artifacts exist.
#[test]
fn transcribes_real_vocal_song_slice_60s() {
    let Some(dol) = dolphin_dir() else {
        eprintln!("skip: PS_ASR_DOLPHIN_DIR not set");
        return;
    };
    let Some(song) = song_corpus_file("vocal05_60s.wav") else {
        eprintln!("skip: vocal05_60s.wav not present");
        return;
    };
    let backend = DolphinBackend::new(make_cfg(&dol)).expect("backend opens");
    let wave = ps_asr::wav::read_pcm16_mono(&song).expect("read vocal slice");
    assert_eq!(wave.len(), 60 * 16_000, "slice is a fixed 60s window");
    let t0 = std::time::Instant::now();
    let out = backend
        .transcribe(&wave, 16_000)
        .expect("transcribe vocals");
    let rtf = t0.elapsed().as_secs_f32() / 60.0;
    eprintln!(
        "BASELINE vocal05_60s chars={} tokens={} rtf={rtf:.3}",
        out.text.chars().count(),
        out.tokens.len()
    );
    assert!(rtf < 0.35, "song RTF regressed: {rtf}");
    assert!(
        out.text.chars().count() >= 40,
        "sung verse transcript too short: {}",
        out.text
    );
    assert!(
        out.tokens.len() >= 20,
        "word-timestamp density too low: {}",
        out.tokens.len()
    );
    assert!(
        ps_asr::speech_admitted(&ps_asr::SpeechEvidence {
            text: &out.text,
            tokens: &out.tokens,
            confidence: out.confidence,
            window_seconds: 60.0,
        }),
        "sung verse must pass the admission gate"
    );
    assert!(backend.available());
}

#[test]
fn instrumental_intro_slice_is_bounded() {
    let Some(dol) = dolphin_dir() else {
        eprintln!("skip: PS_ASR_DOLPHIN_DIR not set");
        return;
    };
    let Some(song) = song_corpus_file("song60s.wav") else {
        eprintln!("skip: song60s.wav not present");
        return;
    };
    let backend = DolphinBackend::new(make_cfg(&dol)).expect("backend opens");
    let wave = ps_asr::wav::read_pcm16_mono(&song).expect("read song slice");
    assert_eq!(wave.len(), 60 * 16_000, "slice is a fixed 60s window");
    let t0 = std::time::Instant::now();
    let out = backend.transcribe(&wave, 16_000).expect("transcribe song");
    let rtf = t0.elapsed().as_secs_f32() / 60.0;
    eprintln!(
        "BASELINE song60s chars={} tokens={} rtf={rtf:.3} text={:?}",
        out.text.chars().count(),
        out.tokens.len(),
        out.text
    );
    assert!(rtf < 0.35, "instrumental RTF regressed: {rtf}");
    assert!(
        out.text.chars().count() <= 16,
        "instrumental intro produced a long transcript: {}",
        out.text
    );
    assert!(
        out.tokens.len() <= 8,
        "instrumental intro produced dense timestamps: {}",
        out.tokens.len()
    );
}

#[test]
fn silence_and_pure_tone_are_refused() {
    let Some(dol) = dolphin_dir() else {
        eprintln!("skip: PS_ASR_DOLPHIN_DIR not set");
        return;
    };
    let backend = DolphinBackend::new(make_cfg(&dol)).expect("backend opens");
    for name in ["silence60s.wav", "tone60s.wav"] {
        let Some(path) = song_corpus_file(name) else {
            eprintln!("skip: {name} not present");
            continue;
        };
        let wave = ps_asr::wav::read_pcm16_mono(&path).expect("read slice");
        let secs = wave.len() as f32 / 16_000.0;
        let out = backend.transcribe(&wave, 16_000).expect("transcribe slice");
        let verdict = ps_asr::speech_admission(&ps_asr::SpeechEvidence {
            text: &out.text,
            tokens: &out.tokens,
            confidence: out.confidence,
            window_seconds: secs,
        });
        eprintln!(
            "BASELINE {name} chars={} tokens={} verdict={verdict:?}",
            out.text.chars().count(),
            out.tokens.len()
        );
        assert!(
            out.text.is_empty(),
            "{name} must not yield text: {}",
            out.text
        );
        assert!(
            verdict.is_err(),
            "{name} must be refused by the admission gate, got {verdict:?}"
        );
    }
}
/// Batch 3E-3a vertical: ps-media decode (real 24-bit FLAC) -> Dolphin.
/// Need `song.flac` next to the ffmpeg slice (dev artifact from the
/// 2026-09-10 session), i.e. the raw user file, plus the dolphin pack.
#[test]
fn decodes_real_flac_24bit_48k_then_transcribes() {
    let Some(dol) = dolphin_dir() else {
        eprintln!("skip: PS_ASR_DOLPHIN_DIR not set");
        return;
    };
    let flac = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/dolphin-test/song.flac");
    if !flac.is_file() {
        eprintln!("skip: raw flac not present");
        return;
    }
    // 24-bit/48 kHz stereo real song into the usual 16k mono cap.
    let dec = ps_media::audio::decode_to_mono_f32(&flac, 16_000, 60 * 16_000).expect("decodes");
    assert_eq!(dec.target_rate, 16_000);
    assert_eq!(dec.samples.len(), 60 * 16_000, "borrowed 60s fully");
    assert!(dec.truncated, "song is longer than the 60s cap");
    assert!(
        dec.samples.iter().take(16000).any(|s| s.abs() > 1e-4),
        "stream reads as digital silence"
    );
    let backend = DolphinBackend::new(make_cfg(&dol)).expect("backend opens");
    let out = backend
        .transcribe(&dec.samples, 16_000)
        .expect("transcribe");
    assert!(!out.text.is_empty(), "empty transcript: {out:?}");
    assert!(
        out.tokens.len() > 30,
        "timestamp density: {}",
        out.tokens.len()
    );
    // Pipeline-level probe (Recognition-quality regression is the 3E
    // exit recall corpus, not this test): with singing-induced CER the
    // exact keyword set is unstable, so require at least one lyric
    // keyword plus overall text volume.
    let probes = ["沉默", "影子", "属于", "故事", "爱的"];
    let hits = probes.iter().filter(|kw| out.text.contains(**kw)).count();
    assert!(
        hits >= 1 && out.text.chars().count() > 40,
        "expected ≥1 lyric keyword of {probes:?} in: {}",
        out.text
    );
}
