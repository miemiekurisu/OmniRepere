//! Batch 3F L3 PoC: DeepVision lane face against the elected
//! Qwen3.5-0.8B GGUF weights via `llama-server` (ADR-MODEL-005 §6c).
//!
//! Skips entirely when the elected artifacts are absent (CI without the
//! bake-off dump). The pure-logic surface is unit-tested in the lib;
//! this file proves the real engine path: spawn, caption, shutdown.

use std::path::PathBuf;

use ps_model::{LlamaServerConfig, VlmEngineKind, open_vlm};

struct VlmArtifacts {
    exe: PathBuf,
    model: PathBuf,
    mmproj: PathBuf,
    zebra: PathBuf,
    camels: PathBuf,
}

fn artifacts() -> Option<VlmArtifacts> {
    let exe_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/vlm-lamacpp");
    #[cfg(windows)]
    let exe = exe_dir.join("bin/llama-server.exe");
    #[cfg(not(windows))]
    let exe = exe_dir.join("bin/llama-server");
    let model = exe_dir.join("Qwen3.5-0.8B-Q8_0.gguf");
    let mmproj = exe_dir.join("mmproj-F16.gguf");
    let thumbs =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/det-bench/thumbs");
    let zebra = thumbs.join("DSC01003.thumb.jpg");
    let camels = thumbs.join("DSC01000.thumb.jpg");
    let ready =
        exe.is_file() && model.is_file() && mmproj.is_file() && zebra.is_file() && camels.is_file();
    ready.then_some(VlmArtifacts {
        exe,
        model,
        mmproj,
        zebra,
        camels,
    })
}

fn elected_cfg(arts: &VlmArtifacts) -> LlamaServerConfig {
    LlamaServerConfig {
        exe: arts.exe.clone(),
        model: arts.model.clone(),
        mmproj: arts.mmproj.clone(),
        threads: 2,
        ctx_tokens: 8192,
        max_new_tokens: 48,
        startup_deadline_secs: 120,
        request_deadline_secs: 120,
    }
}

#[test]
fn describe_photos_and_shutdown_closes_port() {
    let Some(arts) = artifacts() else { return };
    let mut vlm =
        open_vlm(VlmEngineKind::LlamaServer(elected_cfg(&arts))).expect("llama-server spawn");
    assert!(vlm.ready(), "server should answer /health");

    let prompt = ps_model::DEFAULT_CAPTION_PROMPT;
    let zebra = std::fs::read(&arts.zebra).expect("zebra thumb");
    let text = vlm.describe(&zebra, prompt).expect("zebra caption");
    assert!(
        text.to_ascii_lowercase().contains("zebra"),
        "zebra caption missing subject: {text}"
    );

    let camels = std::fs::read(&arts.camels).expect("camels thumb");
    let text = vlm.describe(&camels, prompt).expect("camels caption");
    assert!(
        text.to_ascii_lowercase().contains("camel"),
        "camels caption missing subject: {text}"
    );

    // Explicit shutdown: /health must stop answering and describe must
    // fail structurally — the scheduler relies on both to unload the
    // 1 GB model mid-session.
    vlm.stop();
    assert!(!vlm.ready(), "port should refuse /health after stop");
    let err = vlm
        .describe(&zebra, prompt)
        .expect_err("describe after stop is a runtime error");
    assert!(matches!(err, ps_model::ModelError::Runtime(_)));
}

#[test]
fn vlm_child_process_down_fails_fast() {
    let Some(arts) = artifacts() else { return };
    let mut cfg = elected_cfg(&arts);
    cfg.model = PathBuf::from("nonexistent.gguf");
    let err = match open_vlm(VlmEngineKind::LlamaServer(cfg)) {
        Err(e) => e,
        Ok(_) => panic!("missing model must fail validation"),
    };
    assert!(matches!(err, ps_model::ModelError::NotFound(_)));
}
