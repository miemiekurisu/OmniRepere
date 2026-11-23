//! Text-embedding runtime PoC: multilingual-e5-small through ort
//! (int8-quantized export).
//!
//! Skips entirely when `_tmp/downloads/e5small/` artifacts are absent (CI
//! without model cache) — the session path is exercised here, pure logic is
//! unit-tested in the lib.

use std::path::PathBuf;

use ps_model::{BertMeanPoolEmbedder, TEXT_EMBED_DIM, TextEmbedder};

struct TextEmbedArtifacts {
    model: PathBuf,
    tokenizer: PathBuf,
}

fn artifacts() -> Option<TextEmbedArtifacts> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/e5small");
    let model = [
        "model_quantized.onnx",
        "onnx_model_quantized.onnx",
        "onnx_model.onnx",
    ]
    .iter()
    .map(|name| root.join(name))
    .find(|path| path.is_file())?;
    let tokenizer = root.join("tokenizer.json");
    if model.exists() && tokenizer.exists() {
        Some(TextEmbedArtifacts { model, tokenizer })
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

fn open_session() -> Option<BertMeanPoolEmbedder> {
    let arts = artifacts()?;
    Some(
        BertMeanPoolEmbedder::open_e5_small(&arts.model, &arts.tokenizer, 1).expect("session open"),
    )
}

#[test]
fn text_embed_unit_norm_and_dim() {
    let Some(mut embedder) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let query = embedder.embed_query("帮我找一本小说").expect("embed");
    assert_eq!(query.len(), TEXT_EMBED_DIM);
    assert_eq!(embedder.embed_dim(), TEXT_EMBED_DIM);
    let norm: f32 = query.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-3, "norm={norm}");
}

#[test]
fn text_embed_semantic_relevance_ordering() {
    let Some(mut embedder) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let q = "帮我找一本主角击败恶魔的小说";
    let good = "少年历尽磨难终于打败了魔王拯救了世界";
    let bad = "数据库索引写入放大优化";
    let query = embedder.embed_query(q).expect("query embed");
    let passages = embedder
        .embed_passages(&[good, bad])
        .expect("passage embed");
    let sim_good = cosine(&query, &passages[0]);
    let sim_bad = cosine(&query, &passages[1]);
    eprintln!("sim(good)={sim_good:.4} sim(bad)={sim_bad:.4}");
    assert!(
        sim_good > sim_bad,
        "relevance broken: good={sim_good} bad={sim_bad}"
    );
}

#[test]
fn text_embed_cross_lingual_query_retrieval() {
    let Some(mut embedder) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    // English query -> Chinese passage and vice versa must beat an unrelated
    // passage. This is the core reason for the multilingual switch.
    let en_query = embedder
        .embed_query("a movie about motorcycles racing")
        .expect("en query");
    let zh_passage = embedder
        .embed_passage("一部关于摩托车飙车的动作电影")
        .expect("zh passage");
    let unrelated = embedder
        .embed_passage("数据库索引写入放大优化")
        .expect("unrelated");
    let related = cosine(&en_query, &zh_passage);
    let noise = cosine(&en_query, &unrelated);
    eprintln!("cross-lingual sim(related)={related:.4} noise={noise:.4}");
    assert!(
        related > noise + 0.05,
        "cross-lingual retrieval broken: related={related} noise={noise}"
    );
}

#[test]
fn text_embed_batch_matches_single_run_within_tolerance() {
    let Some(mut embedder) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let single = embedder
        .embed_passages(&["摩托车飙车的电影"])
        .expect("single");
    let batched = embedder
        .embed_passages(&["摩托车飙车的电影", "数据库索引优化"])
        .expect("batched");
    // Padding a longer neighbor must not move the vector meaningfully.
    let drifted = cosine(&single[0], &batched[0]);
    assert!(
        drifted > 0.99,
        "padding instability: cos(single, batched)={drifted}"
    );
}

#[test]
fn text_embed_rejects_oversize_text() {
    // Pure-path check: no session needed when the guard trips first —
    // but embed() requires a session; build with a real tokenizer even
    // without the model file (session None) is impossible, so instead
    // assert the guard through encode-level behavior with session.
    let Some(mut embedder) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    let huge = "长".repeat(2 * ps_model::MAX_EMBED_TEXT_BYTES);
    let err = embedder.embed(&[huge.as_str()]).unwrap_err();
    assert!(matches!(err, ps_model::ModelError::Unsupported(_)));
}

#[test]
fn text_embed_empty_batch_returns_empty() {
    let Some(mut embedder) = open_session() else {
        eprintln!("skip: model artifacts missing");
        return;
    };
    assert!(embedder.embed(&[]).expect("embed").is_empty());
    assert!(embedder.embed_passages(&[]).expect("embed").is_empty());
}

#[test]
fn text_embed_throughput_smoke() {
    let Some(mut embedder) = open_session() else {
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
        embedder.embed_passages(&refs).expect("embed");
    }
    let total = started.elapsed();
    eprintln!(
        "int8 multilingual-e5-small: {:.1} ms/text (batch of 4, {} rounds)",
        total.as_millis() as f64 / (rounds * 4) as f64,
        rounds
    );
}

#[test]
fn text_embed_length_graded_bench() {
    // Speed scales linearly with token count on BERT-style encoders.
    // Query texts (~10 tok) are cheap; document texts up to the 512
    // cap dominate indexing cost. Graded corpus: 20/100/300/500 tok.
    let Some(mut embedder) = open_session() else {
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
        embedder.embed_passages(&texts).expect("embed"); // warmup
        let started = std::time::Instant::now();
        let rounds = 4;
        for _ in 0..rounds {
            embedder.embed_passages(&texts).expect("embed");
        }
        let per = started.elapsed().as_secs_f64() * 1000.0 / (rounds * 8) as f64;
        eprintln!(
            "[~{tokens} tok] {per:.2} ms/text -> {:.0} docs/s",
            1000.0 / per
        );
    }
}

#[test]
fn text_embed_fp32_vs_int8_bench() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/e5small");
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
    let mut f32_session = BertMeanPoolEmbedder::open_e5_small(&fp32, &tokz, 1).expect("fp32 open");
    let base = "日常生活里常见的词语罗列出来测试编码速度水火雷电山石田土人口手";
    let mut medium = String::new();
    while medium.chars().count() < 120 {
        medium.push_str(base);
        medium.push_str(&medium.len().to_string());
    }
    let texts = vec![medium.as_str(); 8];
    let started = std::time::Instant::now();
    f32_session.embed_passages(&texts).expect("fp32 embed");
    let fp32_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = std::time::Instant::now();
    int8.embed_passages(&texts).expect("int8 embed");
    let int8_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "[~120 tok batch8] fp32 {:.2} ms/text, int8 {:.2} ms/text",
        fp32_ms / 8.0,
        int8_ms / 8.0
    );
}
