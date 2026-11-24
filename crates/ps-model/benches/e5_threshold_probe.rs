//! e5 similarity calibration probe (pre-release doc C2 line 208 / B7 gate 2).
//!
//! `VECTOR_MIN_SIMILARITY = 0.60` was inherited from the old BGE lane. Switching
//! to multilingual-e5-small changes the cosine scale (e5 query/passage pairs
//! sit higher than BGE pairs), so the gate has to be re-measured instead of
//! assumed. This probe reports the two distributions the threshold sits
//! between:
//!
//! * labelled pairs: `query:` vs `passage:` vectors from the real
//!   `ps_eval::judgment_set_v1()` corpus (positives vs negatives), and
//! * the real vision-lane `vectors.bin` of the staging index (unlabelled,
//!   opened READ-ONLY, never written): per-query top similarity and how many
//!   rows clear each candidate threshold.
//!
//! Run (release, int8, intra=1 — same shape as `embed_cpu_bench`):
//!
//! ```text
//! PS_BENCH_THRESHOLD_RUN=1 cargo bench -p ps-model --bench e5_threshold_probe
//! ```
//!
//! Nothing is written anywhere; the staging store is only read.
#![allow(linker_messages)]

use std::collections::HashSet;
use std::path::PathBuf;

use ps_eval::judgment_set_v1;
use ps_model::{BertMeanPoolEmbedder, TEXT_EMBED_DIM};
use ps_vectors::FlatStore;

/// Candidate gates. 0.60 is the shipped value under review.
const THRESHOLDS: [f64; 8] = [0.50, 0.55, 0.58, 0.60, 0.65, 0.70, 0.75, 0.80];

/// Production gate is `max(floor, ratio * top1)` (see
/// `ps-engine::admit_semantic_hits`; the text plane ships
/// `SEMANTIC_RELATIVE_RATIO_TEXT = 0.98`), so the ratio has to be calibrated on
/// the same model as the floor. These are the candidates the sweep scores.
const RELATIVE_RATIOS: [f64; 9] = [0.80, 0.85, 0.90, 0.92, 0.94, 0.95, 0.96, 0.97, 0.98];

/// Same mixed-script query surface as `embed_cpu_bench`.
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

/// A fixture body shorter than this carries no semantics worth embedding
/// (empty `.mp4` placeholders, one-word decoys); it is excluded from the
/// document side so the positive/negative split stays meaningful.
const MIN_BODY_CHARS: usize = 8;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/ps-model has a repo root two levels up")
        .to_path_buf()
}

fn env_path(key: &str, default: PathBuf) -> PathBuf {
    std::env::var(key).map(PathBuf::from).unwrap_or(default)
}

/// Cosine similarity; both sides are L2-normalised by the embedder, but the
/// norms are applied again so a future change cannot silently distort the
/// calibration numbers.
fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (x, y) in a.iter().zip(b.iter()) {
        let (x, y) = (f64::from(*x), f64::from(*y));
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    dot / (na.sqrt() * nb.sqrt())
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

fn sorted(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(|a, b| a.partial_cmp(b).expect("no NaN similarities"));
    v
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("PS_BENCH_THRESHOLD_RUN").as_deref() != Ok("1") {
        println!("e5_threshold_probe: skipped (set PS_BENCH_THRESHOLD_RUN=1 to run)");
        return Ok(());
    }

    let root = repo_root();
    let model = env_path(
        "PS_BENCH_EMBED_MODEL",
        root.join("_tmp/downloads/e5small/model_quantized.onnx"),
    );
    let tokenizer = env_path(
        "PS_BENCH_EMBED_TOKENIZER",
        root.join("_tmp/downloads/e5small/tokenizer.json"),
    );
    if !model.exists() || !tokenizer.exists() {
        println!(
            "e5_threshold_probe: skipped (artifacts absent: {} / {})",
            model.display(),
            tokenizer.display()
        );
        return Ok(());
    }

    let threads = std::env::var("PS_BENCH_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(1);

    println!("== e5 similarity calibration (release / int8 ONNX / intra={threads}) ==");
    println!("model:     {}", model.display());
    println!("tokenizer: {}", tokenizer.display());

    let mut embedder = BertMeanPoolEmbedder::open_e5_small(&model, &tokenizer, threads)?;
    assert_eq!(embedder.embed_dim(), TEXT_EMBED_DIM);
    let _ = embedder.embed_query("warm-up query")?;
    let _ = embedder.embed_passage("warm-up passage")?;

    // ---- labelled pairs from the judgment corpus --------------------------
    let case = judgment_set_v1();
    let mut doc_paths: Vec<String> = Vec::new();
    let mut doc_vecs: Vec<Vec<f32>> = Vec::new();
    for fixture in &case.corpus {
        let chars = fixture
            .content
            .chars()
            .filter(|c| !c.is_whitespace())
            .count();
        if chars < MIN_BODY_CHARS {
            continue;
        }
        doc_paths.push(fixture.rel_path.clone());
        doc_vecs.push(embedder.embed_passage(&fixture.content)?);
    }

    let mut positives: Vec<f64> = Vec::new();
    let mut negatives: Vec<f64> = Vec::new();
    let mut contributing_queries = 0usize;
    // Per-query false-positive counts at the shipped gate (0.60).
    let mut worst_fp: Vec<(String, usize, usize)> = Vec::new();
    // 1-based rank of every positive inside its query's full document list.
    let mut positive_ranks: Vec<usize> = Vec::new();
    let mut positives_in_top5 = 0usize;
    let mut positives_at_rank1 = 0usize;
    // (top1 of the query, per-doc rows) so the production gate shape can be
    // scored after the absolute sweep. 318 queries x 133 rows is tiny.
    let mut per_query_rows: Vec<(f64, Vec<(f64, bool)>)> = Vec::new();

    for judgment in &case.judgments {
        let relevant: HashSet<&str> = judgment.relevant.iter().map(|r| r.id.as_str()).collect();
        let query_vec = embedder.embed_query(&judgment.query)?;
        let mut had_positive = false;
        let mut fp = 0usize;
        let mut neg = 0usize;
        let mut rows: Vec<(f64, bool)> = Vec::with_capacity(doc_paths.len());
        for (path, vec) in doc_paths.iter().zip(doc_vecs.iter()) {
            let sim = cosine(&query_vec, vec);
            // Judgment ids are fixture basenames (`plan.md`), while the corpus
            // stores repo-relative paths (`project/quarterly/plan.md`).
            let base = path.rsplit('/').next().unwrap_or(path.as_str());
            let is_positive = relevant.contains(base);
            if is_positive {
                positives.push(sim);
                had_positive = true;
            } else {
                negatives.push(sim);
                neg += 1;
                if sim >= 0.60 {
                    fp += 1;
                }
            }
            rows.push((sim, is_positive));
        }
        if had_positive {
            contributing_queries += 1;
        }
        if fp > 0 {
            worst_fp.push((judgment.query.clone(), fp, neg));
        }
        // Rank check: absolute cosine is scale-shifted for e5, so whether the
        // positives still sit at the top of each query's list is the property
        // a rank-relative gate would exploit.
        rows.sort_by(|a, b| b.0.partial_cmp(&a.0).expect("no NaN similarities"));
        if let Some((top1, _)) = rows.first().copied() {
            per_query_rows.push((top1, rows.clone()));
        }
        for (rank0, (_sim, is_positive)) in rows.iter().enumerate() {
            if *is_positive {
                positive_ranks.push(rank0 + 1);
                if rank0 < 5 {
                    positives_in_top5 += 1;
                }
                if rank0 == 0 {
                    positives_at_rank1 += 1;
                }
            }
        }
    }

    let pos = sorted(positives);
    let neg = sorted(negatives);
    println!();
    println!(
        "labelled pairs: {} judgments, {} docs embedded, {} judgments with >=1 embedded positive",
        case.judgments.len(),
        doc_paths.len(),
        contributing_queries
    );
    println!(
        "  positives n={}  p5={:.3} p50={:.3} p95={:.3}",
        pos.len(),
        percentile(&pos, 0.05),
        percentile(&pos, 0.50),
        percentile(&pos, 0.95)
    );
    println!(
        "  negatives n={}  p50={:.3} p95={:.3} p99={:.3} max={:.3}",
        neg.len(),
        percentile(&neg, 0.50),
        percentile(&neg, 0.95),
        percentile(&neg, 0.99),
        percentile(&neg, 1.0)
    );

    println!();
    println!("  gate   TPR(pos>=gate)  FPR(neg>=gate)  mean neg/query above gate");
    let per_query_neg = case.judgments.len().max(1) as f64;
    for &t in &THRESHOLDS {
        let tpr = if pos.is_empty() {
            0.0
        } else {
            pos.iter().filter(|s| **s >= t).count() as f64 / pos.len() as f64
        };
        let fpr = if neg.is_empty() {
            0.0
        } else {
            neg.iter().filter(|s| **s >= t).count() as f64 / neg.len() as f64
        };
        // Approximate: negatives are spread evenly across judgments.
        let mean_above = if neg.is_empty() {
            0.0
        } else {
            neg.iter().filter(|s| **s >= t).count() as f64 / per_query_neg
        };
        println!("  {t:.2}   {tpr:14.3}  {fpr:14.3}  {mean_above:24.2}");
    }

    // Fine sweep: the operating points an absolute gate can actually reach on
    // this model, plus the equal-error point.
    println!();
    println!("  fine sweep (0.700..0.950 step 0.010): gate TPR FPR");
    let mut best_equal_error = (0.0f64, 0.0f64, 0.0f64);
    let mut best_gap = f64::NEG_INFINITY;
    let mut first_le_1pct: Option<(f64, f64)> = None;
    let mut first_le_5pct: Option<(f64, f64)> = None;
    let mut first_le_10pct: Option<(f64, f64)> = None;
    for step in 0..=25 {
        let t = 0.70 + step as f64 * 0.01;
        let tpr = if pos.is_empty() {
            0.0
        } else {
            pos.iter().filter(|s| **s >= t).count() as f64 / pos.len() as f64
        };
        let fpr = if neg.is_empty() {
            0.0
        } else {
            neg.iter().filter(|s| **s >= t).count() as f64 / neg.len() as f64
        };
        println!("  {t:.3}       {tpr:.3}  {fpr:.3}");
        let gap = tpr - fpr;
        if gap > best_gap {
            best_gap = gap;
            best_equal_error = (t, tpr, fpr);
        }
        if fpr <= 0.01 && first_le_1pct.is_none() {
            first_le_1pct = Some((t, tpr));
        }
        if fpr <= 0.05 && first_le_5pct.is_none() {
            first_le_5pct = Some((t, tpr));
        }
        if fpr <= 0.10 && first_le_10pct.is_none() {
            first_le_10pct = Some((t, tpr));
        }
    }
    println!();
    println!(
        "  best TPR-FPR point: gate {:.3} (TPR {:.3}, FPR {:.3})",
        best_equal_error.0, best_equal_error.1, best_equal_error.2
    );
    match first_le_1pct {
        Some((t, tpr)) => println!("  lowest gate with FPR<=1%:  {t:.3} (TPR {tpr:.3})"),
        None => println!("  lowest gate with FPR<=1%:  none up to 0.950"),
    }
    match first_le_5pct {
        Some((t, tpr)) => println!("  lowest gate with FPR<=5%:  {t:.3} (TPR {tpr:.3})"),
        None => println!("  lowest gate with FPR<=5%:  none up to 0.950"),
    }
    match first_le_10pct {
        Some((t, tpr)) => println!("  lowest gate with FPR<=10%: {t:.3} (TPR {tpr:.3})"),
        None => println!("  lowest gate with FPR<=10%: none up to 0.950"),
    }

    let total_pos = positive_ranks.len();
    if total_pos > 0 {
        let mut ranks = positive_ranks.clone();
        ranks.sort_unstable();
        println!();
        println!(
            "  rank of positives ({} docs/query): top1 {:.1}%, top5 {:.1}%, median rank {}",
            doc_paths.len(),
            100.0 * positives_at_rank1 as f64 / total_pos as f64,
            100.0 * positives_in_top5 as f64 / total_pos as f64,
            ranks[ranks.len() / 2]
        );
    }

    println!();
    println!("  queries with negatives above the shipped 0.60 gate:");
    worst_fp.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (query, fp, neg_count) in worst_fp.iter().take(10) {
        println!("    {query:?}  {fp}/{neg_count} negatives >= 0.60");
    }
    if worst_fp.is_empty() {
        println!("    none");
    }

    // ---- production gate shape: max(floor, ratio * top1) ------------------
    //
    // top1 here is the best row of the whole store for that query (positives
    // and negatives alike), which is exactly what the engine sees. A ratio of
    // 1.0 degenerates to "keep only exact ties with top1"; lower ratios keep
    // more of the plateau. The floor is applied on top, unchanged.
    println!();
    println!("  production gate max(floor, r*top1) -- TPR / FPR / mean rows kept per query");
    println!("  ratio  floor  TPR    FPR    rows/query");
    for &floor in &[0.60f64, 0.0f64] {
        for &ratio in &RELATIVE_RATIOS {
            let (mut kept_pos, mut total_pos) = (0usize, 0usize);
            let (mut kept_neg, mut total_neg) = (0usize, 0usize);
            let mut rows_kept = 0usize;
            for (top1, rows) in &per_query_rows {
                let gate = floor.max(ratio * top1);
                for (sim, is_pos) in rows {
                    if *sim >= gate {
                        rows_kept += 1;
                        if *is_pos {
                            kept_pos += 1;
                        } else {
                            kept_neg += 1;
                        }
                    }
                    if *is_pos {
                        total_pos += 1;
                    } else {
                        total_neg += 1;
                    }
                }
            }
            let tpr = if total_pos == 0 {
                0.0
            } else {
                kept_pos as f64 / total_pos as f64
            };
            let fpr = if total_neg == 0 {
                0.0
            } else {
                kept_neg as f64 / total_neg as f64
            };
            let rows_per_query = rows_kept as f64 / per_query_rows.len().max(1) as f64;
            println!("  {ratio:.2}   {floor:.2}   {tpr:.3}  {fpr:.3}  {rows_per_query:10.1}");
        }
    }

    // ---- real vision-lane vectors (read-only) -----------------------------
    let vectors_bin = env_path(
        "PS_BENCH_VECTORS_BIN",
        root.join("_tmp/staging/OmniRepere/Release/data/vectors.bin"),
    );
    println!();
    if !vectors_bin.exists() {
        println!("real store: skipped ({} absent)", vectors_bin.display());
        return Ok(());
    }
    let store = match FlatStore::open_read_only(&vectors_bin, TEXT_EMBED_DIM) {
        Ok(store) => store,
        Err(err) => {
            println!("real store: skipped ({}: {err})", vectors_bin.display());
            return Ok(());
        }
    };
    println!(
        "real vision-lane store: {} rows, {} (read-only)",
        store.len(),
        vectors_bin.display()
    );
    println!("  query                          top1   top5mean  rows>=.55 >=.60 >=.65 >=.70");
    for query in QUERIES {
        let query_vec = embedder.embed_query(query)?;
        let hits = store.search(&query_vec, 50)?;
        let top1 = hits.first().map(|h| f64::from(h.similarity)).unwrap_or(0.0);
        let top5: Vec<f64> = hits
            .iter()
            .take(5)
            .map(|h| f64::from(h.similarity))
            .collect();
        let top5_mean = if top5.is_empty() {
            0.0
        } else {
            top5.iter().sum::<f64>() / top5.len() as f64
        };
        let count = |t: f64| hits.iter().filter(|h| f64::from(h.similarity) >= t).count();
        println!(
            "  {:<30}  {top1:.3}  {top5_mean:.3}      {:3}  {:3}  {:3}  {:3}",
            query,
            count(0.55),
            count(0.60),
            count(0.65),
            count(0.70)
        );
    }

    Ok(())
}
