//! Project-native CPU benchmark for the text-embedding lane.
//!
//! Closes the release gate recorded in
//! `documents/pre_release/...整合方案_2026-11-23.md` (B7 / C2 line 209):
//! "ps-model 自有 CPU benchmark（release / int8 / intra=1）：query p50/p95 +
//! FlatExact 扫描端到端 << 800 ms".
//!
//! Deliberately dependency-free (`harness = false`): no Criterion, so the
//! workspace gains no new dev dependency; the vector scan uses the in-repo
//! `ps_vectors::FlatStore` (the real production store), not a mock.
//!
//! Run (release, int8, intra=1 — exactly the gate's wording):
//!
//! ```text
//! PS_BENCH_RUN=1 cargo bench -p ps-model --bench embed_cpu_bench
//! ```
//!
//! `PS_BENCH_RUN` is required so that `cargo test --all-targets` and
//! `cargo llvm-cov --all-targets` do not execute this (they only compile it).
//!
//! Every generated artifact lands under `_tmp/bench-results/` and is removed
//! again at the end; nothing here is committed.
//
// The MSVC linker echoes its banner on stdout under a Chinese locale, which
// rustc reports as `linker_messages`; it is informational, not a defect.
#![allow(linker_messages)]

use std::path::PathBuf;
use std::time::Instant;

use ps_model::{BertMeanPoolEmbedder, TEXT_EMBED_DIM};
use ps_vectors::FlatStore;

/// Mixed CN / EN / mixed-script queries: the realistic query surface the
/// gate cares about (not synthetic token ids).
const QUERIES: [&str; 16] = [
    "猫",
    "高跟鞋",
    "电脑",
    "会议记录 2024",
    "invoice 2024 march",
    "北京大学的招生简章",
    "café latte 照片",
    "holiday photo beach sunset",
    "docker compose 端口映射",
    "合同 附件 扫描件",
    "Paranormal Activity 2007",
    "réunion de projet",
    "机器学习 模型 量化",
    "birthday party group photo",
    "电影 韩国 喜剧",
    "quarterly report q3 revenue",
];

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

fn env_f64(key: &str, default: f64) -> f64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| *v > 0.0)
        .unwrap_or(default)
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/ps-model has a repo root two levels up")
        .to_path_buf()
}

/// Nearest-rank percentile over an ascending slice (p in 0.0..=1.0).
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (p * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

fn stats(mut samples: Vec<f64>) -> (f64, f64, f64) {
    samples.sort_by(|a, b| a.partial_cmp(b).expect("no NaN timings"));
    let mean = samples.iter().sum::<f64>() / samples.len().max(1) as f64;
    (percentile(&samples, 0.50), percentile(&samples, 0.95), mean)
}

fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("PS_BENCH_RUN").as_deref() != Ok("1") {
        println!("embed_cpu_bench: skipped (set PS_BENCH_RUN=1 to run)");
        return Ok(());
    }

    let root = repo_root();
    let model = std::env::var("PS_BENCH_EMBED_MODEL")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("_tmp/downloads/e5small/model_quantized.onnx"));
    let tokenizer = std::env::var("PS_BENCH_EMBED_TOKENIZER")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("_tmp/downloads/e5small/tokenizer.json"));
    if !model.exists() || !tokenizer.exists() {
        println!(
            "embed_cpu_bench: skipped (artifacts absent: {} / {})",
            model.display(),
            tokenizer.display()
        );
        return Ok(());
    }

    let threads = env_usize("PS_BENCH_THREADS", 1);
    let rows = env_usize("PS_BENCH_VECTORS", 100_000);
    let embed_iters = env_usize("PS_BENCH_EMBED_ITERS", 60);
    let scan_iters = env_usize("PS_BENCH_SCAN_ITERS", 20);
    let max_p95_ms = env_f64("PS_BENCH_MAX_P95_MS", 800.0);

    println!("== ps-model CPU bench (release / int8 ONNX / intra={threads}) ==");
    println!("model:     {}", model.display());
    println!("tokenizer: {}", tokenizer.display());

    let mut embedder = BertMeanPoolEmbedder::open_e5_small(&model, &tokenizer, threads)?;
    assert_eq!(embedder.embed_dim(), TEXT_EMBED_DIM);

    // Warm-up: first forward pays lazy ONNX allocation + page faults.
    for q in QUERIES.iter().take(4) {
        let _ = embedder.embed_query(q)?;
    }

    let mut embed_samples = Vec::with_capacity(embed_iters);
    for i in 0..embed_iters {
        let q = QUERIES[i % QUERIES.len()];
        let started = Instant::now();
        let vector = embedder.embed_query(q)?;
        embed_samples.push(started.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(vector.len(), TEXT_EMBED_DIM);
    }

    // ---- FlatExact scan over the real store (streaming path, no resident
    // cache: resident_budget = 0 forces the on-disk scan) ----
    let bench_dir = root.join("_tmp/bench-results/flat-exact");
    std::fs::create_dir_all(&bench_dir)?;
    let store_path = bench_dir.join("vectors.bin");
    let _ = std::fs::remove_file(&store_path);

    let store = FlatStore::open_with_resident_budget(&store_path, TEXT_EMBED_DIM, 0)?;
    let mut state = 0x2545_F491u32;
    let rows_u64 = rows as u64;
    // object_id 0 is reserved by the store ("no row"), so synth ids start at 1.
    for id in 1..=rows_u64 {
        let mut vector = Vec::with_capacity(TEXT_EMBED_DIM);
        for _ in 0..TEXT_EMBED_DIM {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            vector.push(((state >> 16) as f32 / 65_535.0) - 0.5);
        }
        l2_normalize(&mut vector);
        store.upsert(id, &vector)?;
    }
    println!(
        "store:     {rows} rows x {TEXT_EMBED_DIM}d ({} MiB on disk)",
        TEXT_EMBED_DIM * rows * 4 / (1024 * 1024)
    );

    let mut scan_samples = Vec::with_capacity(scan_iters);
    for i in 0..scan_iters {
        let query = embedder.embed_query(QUERIES[i % QUERIES.len()])?;
        let started = Instant::now();
        let hits = store.search(&query, 50)?;
        scan_samples.push(started.elapsed().as_secs_f64() * 1000.0);
        assert!(!hits.is_empty());
    }

    // ---- End-to-end: embed + scan, the user-visible "semantic lane" wire ----
    let mut e2e_samples = Vec::with_capacity(scan_iters);
    for i in 0..scan_iters {
        let q = QUERIES[i % QUERIES.len()];
        let started = Instant::now();
        let query = embedder.embed_query(q)?;
        let hits = store.search(&query, 50)?;
        e2e_samples.push(started.elapsed().as_secs_f64() * 1000.0);
        assert!(!hits.is_empty());
    }

    drop(store);
    let _ = std::fs::remove_file(&store_path);

    let (embed_p50, embed_p95, embed_mean) = stats(embed_samples);
    let (scan_p50, scan_p95, scan_mean) = stats(scan_samples);
    let (e2e_p50, e2e_p95, e2e_mean) = stats(e2e_samples);

    println!();
    println!("phase                     p50 ms    p95 ms    mean ms");
    println!("embed_query               {embed_p50:8.2}  {embed_p95:8.2}  {embed_mean:8.2}");
    println!("flat_exact_scan(top50)    {scan_p50:8.2}  {scan_p95:8.2}  {scan_mean:8.2}");
    println!("embed+scan (e2e)          {e2e_p50:8.2}  {e2e_p95:8.2}  {e2e_mean:8.2}");
    println!();
    println!("gate: e2e p95 <= {max_p95_ms:.0} ms (doc B7/C2)");

    if e2e_p95 > max_p95_ms {
        println!("FAIL: e2e p95 {e2e_p95:.2} ms exceeds {max_p95_ms:.0} ms");
        return Err(format!("semantic lane p95 {e2e_p95:.2} ms over budget").into());
    }
    println!("PASS");
    Ok(())
}
