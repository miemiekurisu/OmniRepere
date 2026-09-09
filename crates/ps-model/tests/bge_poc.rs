//! Batch 3B PoC: BGE-small-zh-v1.5 through ort (int8-quantized export).
//!
//! Skips entirely when `_tmp/downloads/bge-small-zh-v1.5/` artifacts are
//! absent (CI without model cache) — the session path is exercised here,
//! pure logic is unit-tested in the lib.

use std::path::PathBuf;

use ps_model::{BgeSmallZh, TextEmbedder};

struct BgeArtifacts {
    model: PathBuf,
    tokenizer: PathBuf,
}

fn artifacts() -> Option<BgeArtifacts> {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/bge-small-zh-v1.5");
    let model = root.join("onnx_model_quantized.onnx");
    let tokenizer = root.join("tokenizer.json");
    if model.exists() && tokenizer.exists() {
        Some(BgeArtifacts { model, tokenizer })
    } else {
        None
    }
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (na.max(1e-9) * nb.max(1e-9))
}

fn open_session() -> Option<BgeSmallZh> {
    let arts = artifacts()?;
    Some(BgeSmallZh::open(&arts.model, &arts.tokenizer, 1).expect("session open"))
}

#[test]
fn bge_unit_norm_and_dim() {
    let Some(mut bge) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let vecs = bge.embed(&["帮我找一本小说"]).expect("embed");
    assert_eq!(vecs.len(), 1);
    assert_eq!(vecs[0].len(), 512);
    let norm: f32 = vecs[0].iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-3, "norm={norm}");
}

#[test]
fn bge_semantic_relevance_ordering() {
    let Some(mut bge) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let q = "帮我找一本主角击败恶魔的小说";
    let good = "少年历尽磨难终于打败了魔王拯救了世界";
    let bad = "数据库索引写入放大优化";
    let query = format!("为这个句子生成表示以用于检索相关文章：{q}");
    let texts = vec![query.as_str(), good, bad];
    let vecs = bge.embed(&texts).expect("embed");
    let sim_good = cosine(&vecs[0], &vecs[1]);
    let sim_bad = cosine(&vecs[0], &vecs[2]);
    eprintln!("sim(good)={sim_good:.4} sim(bad)={sim_bad:.4}");
    assert!(
        sim_good > sim_bad,
        "relevance broken: good={sim_good} bad={sim_bad}"
    );
}

#[test]
fn bge_batch_matches_single_run_within_tolerance() {
    let Some(mut bge) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let single = bge.embed(&["摩托车飙车的电影"]).expect("single");
    let batched = bge
        .embed(&["摩托车飙车的电影", "数据库索引优化"])
        .expect("batched");
    // Padding a longer neighbor must not move the vector meaningfully.
    let drifted = cosine(&single[0], &batched[0]);
    assert!(
        drifted > 0.99,
        "padding instability: cos(single, batched)={drifted}"
    );
}

#[test]
fn bge_rejects_oversize_text() {
    // Pure-path check: no session needed when the guard trips first —
    // but embed() requires a session; build with a real tokenizer even
    // without the model file (session None) is impossible, so instead
    // assert the guard through encode-level behavior with session.
    let Some(mut bge) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let huge = "长".repeat(2 * ps_model::MAX_EMBED_TEXT_BYTES);
    let err = bge.embed(&[huge.as_str()]).unwrap_err();
    assert!(matches!(err, ps_model::ModelError::Unsupported(_)));
}

#[test]
fn bge_empty_batch_returns_empty() {
    let Some(mut bge) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    assert!(bge.embed(&[]).expect("embed").is_empty());
}

#[test]
fn bge_throughput_smoke() {
    let Some(mut bge) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let texts: Vec<String> = vec![
        "帮我找一本主角击败恶魔的小说".to_owned(),
        "摩托车飙车的动作电影".to_owned(),
        "适合做海报的旅游照片".to_owned(),
        "数据库写入放大优化".to_owned(),
    ];
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let started = std::time::Instant::now();
    let rounds = 3;
    for _ in 0..rounds {
        bge.embed(&refs).expect("embed");
    }
    let total = started.elapsed();
    eprintln!(
        "int8 bge-small-zh: {:.1} ms/text (batch of 4, {} rounds)",
        total.as_millis() as f64 / (rounds * 4) as f64,
        rounds
    );
}

#[test]
fn bge_length_graded_bench() {
    // Speed scales linearly with token count on BERT-style encoders.
    // Query texts (~10 tok) are cheap; document texts up to the 512
    // cap dominate indexing cost. Graded corpus: 20/100/300/500 tok.
    let Some(mut bge) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    for tokens in [20usize, 100, 300, 500] {
        // Chinese ~1 token/char; pad with varied filler to avoid
        // tokenizer merging identical repeats.
        let base = "日常生活里常见的词语罗列出来测试编码速度水火雷电山石田土人口手";
        let mut text = String::new();
        while text.chars().count() < tokens {
            text.push_str(base);
            let _ = text.len();
            text.push_str(&text.len().to_string());
        }
        let texts = vec![text.as_str(); 8];
        bge.embed(&texts).expect("embed"); // warmup
        let started = std::time::Instant::now();
        let rounds = 4;
        for _ in 0..rounds {
            bge.embed(&texts).expect("embed");
        }
        let per = started.elapsed().as_secs_f64() * 1000.0 / (rounds * 8) as f64;
        eprintln!(
            "[~{tokens} tok] {per:.2} ms/text -> {:.0} docs/s",
            1000.0 / per
        );
    }
}

#[test]
fn bge_fp32_vs_int8_bench() {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/bge-small-zh-v1.5");
    let fp32 = root.join("onnx_model.onnx");
    let tokz = root.join("tokenizer.json");
    let Some(mut int8) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    if !fp32.exists() {
        eprintln!("skip: fp32 artifact missing");
        return;
    }
    let mut f32_session = BgeSmallZh::open(&fp32, &tokz, 1).expect("fp32 open");
    let base = "日常生活里常见的词语罗列出来测试编码速度水火雷电山石田土人口手";
    let mut medium = String::new();
    while medium.chars().count() < 120 {
        medium.push_str(base);
        medium.push_str(&medium.len().to_string());
    }
    let texts = vec![medium.as_str(); 8];
    let started = std::time::Instant::now();
    f32_session.embed(&texts).expect("fp32 embed");
    let fp32_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = std::time::Instant::now();
    int8.embed(&texts).expect("int8 embed");
    let int8_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "[~120 tok batch8] fp32 {:.2} ms/text, int8 {:.2} ms/text",
        fp32_ms / 8.0,
        int8_ms / 8.0
    );
}
