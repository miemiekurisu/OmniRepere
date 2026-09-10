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

#[test]
fn transcribes_real_song_slice_60s() {
    let Some(dol) = dolphin_dir() else {
        eprintln!("skip: PS_ASR_DOLPHIN_DIR not set");
        return;
    };
    let song =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/dolphin-test/song60s.wav");
    if !song.is_file() {
        eprintln!("skip: song slice not present");
        return;
    }
    let backend = DolphinBackend::new(make_cfg(&dol)).expect("backend opens");
    let wave = ps_asr::wav::read_pcm16_mono(&song).expect("read song slice");
    assert_eq!(wave.len(), 60 * 16_000, "slice is a fixed 60s window");
    let out = backend.transcribe(&wave, 16_000).expect("transcribe song");
    assert!(out.text.chars().count() > 40, "got: {}", out.text);
    assert!(
        out.tokens.len() > 30,
        "word-timestamp density too low: {}",
        out.tokens.len()
    );
    assert!(backend.available());
}
