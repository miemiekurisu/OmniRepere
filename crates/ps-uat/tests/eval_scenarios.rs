//! A.5.5 查询精度评测口径端到端验证（authority doc 附录 A.5.5）。
//!
//! Runs the ACTUAL release daemons (kill-on-close ownership, same as
//! scenarios.rs), ingests the deterministic ps-eval judgment corpus,
//! issues every judgment query over real IPC, and scores the returned
//! ranking on the k = 5 / 20 / 50 windows with P@k / R@k / MRR / nDCG.
//! Per-query latency is sampled 7x and reported at p50 / p95 / p99 -
//! informational only (AGENTS §14: a single Instant measurement is not
//! formal evidence), so no flaky latency assert. This is the gate
//! A.5.2 / A.5.3 / A.5.4 and every ranking-constant change must pass it:
//! it proves a change does not regress the judgment set before promotion.

#![allow(clippy::doc_markdown)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ps_eval::{EvalReport, judgment_set_v1};
use ps_ipc::{Request, Response};
use ps_uat::{Daemons, request, spawn_pair, wait_converged};

/// Query window fetched from the daemon per judgment. Must be >= the
/// largest scoring window so every k below is a genuine prefix of the
/// same ranking rather than a fresh (and possibly threshold-filtered) one.
const QUERY_K: usize = 50;
/// Scoring windows. Each is evaluated over a prefix of the same ranking.
const SCORE_K: &[usize] = &[5, 20, 50];
/// Latency samples per judgment query (informational percentile report).
const LATENCY_SAMPLES: usize = 7;
/// Percentiles reported per query and aggregated across all queries.
const LATENCY_PERCENTILES: &[f64] = &[50.0, 95.0, 99.0];

static DIR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn eval_root(name: &str) -> PathBuf {
    let run = DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/e2e")
        .join(format!("{name}-{}-{run}", std::process::id()));
    std::fs::create_dir_all(dir.parent().expect("e2e parent")).expect("create e2e parent");
    std::fs::create_dir(&dir).expect("create fresh e2e dir");
    dir
}

/// Writes the deterministic judgment corpus to disk. The corpus lives
/// under `_tmp` (AGENTS §15) and is regenerable from ps-eval's code.
fn materialize_corpus(root: &Path) -> PathBuf {
    let corpus = root.join("corpus");
    std::fs::create_dir(&corpus).expect("create corpus dir");
    let case = judgment_set_v1();
    for file in &case.corpus {
        let full = corpus.join(&file.rel_path);
        std::fs::create_dir_all(full.parent().expect("fixture has parent dir"))
            .expect("create fixture parent");
        std::fs::write(&full, &file.content).expect("write fixture");
    }
    corpus
}

/// One query's evaluated evidence: the ranking from the first sample
/// (deterministic for a converged index) plus the latency sample series
/// and a count of any sample whose ranking diverged from the first.
struct QueryEval {
    query: String,
    ranked: Vec<String>,
    latencies: Vec<Duration>,
    divergent_samples: usize,
}

fn search_topk(daemons: &Daemons, query: &str, top_k: usize) -> (Vec<String>, Duration) {
    let start = Instant::now();
    let response = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::Search {
            query: query.to_owned(),
            top_k,
        }
    })
    .expect("search responds");
    let elapsed = start.elapsed();
    let Response::SearchFound { hits, .. } = response else {
        panic!("search must return SearchFound, got {response:?}");
    };
    let ranked: Vec<String> = hits
        .iter()
        .map(|hit| {
            Path::new(&hit.path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    (ranked, elapsed)
}

/// Nearest-rank percentile over an ascending-sorted Duration slice
/// (1-based rank = ceil(q/100 * n), clamped). n == 0 yields zero.
fn percentile_ms(sorted: &[Duration], q: f64) -> Duration {
    let n = sorted.len();
    if n == 0 {
        return Duration::ZERO;
    }
    let rank = ((q / 100.0) * n as f64).ceil().max(1.0);
    let idx = (rank as usize).clamp(1, n) - 1;
    sorted[idx]
}

fn fmt_ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1000.0)
}

fn run_judgment_eval() -> Vec<QueryEval> {
    let data_dir = eval_root("eval-a55");
    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");
    let corpus = materialize_corpus(&data_dir);

    let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: corpus.to_string_lossy().into_owned(),
            label: "eval-corpus".to_owned(),
        }
    })
    .expect("AddRoot reaches indexd");
    assert!(matches!(response, Response::Ack { .. }), "{response:?}");

    wait_converged(&daemons.query_endpoint, Duration::from_secs(120)).expect("corpus converges");

    // doc §74 generation publication (GP-1): the READ-ONLY query daemon must
    // report the cross-process generations the INGEST daemon published —
    // reaching a converged corpus means at least one commit per lexical
    // plane, so the watermark must read back >= 2 (fresh default is 1).
    let status = match request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::IndexStatus
    })
    .expect("IndexStatus over real daemons")
    {
        Response::IndexInfo { status } => status,
        other => panic!("IndexStatus must return IndexInfo: {other:?}"),
    };
    assert!(status.object_generation >= 2, "object gen {status:?}");
    assert!(status.content_generation >= 2, "content gen {status:?}");

    let case = judgment_set_v1();
    let mut evals = Vec::with_capacity(case.judgments.len());
    for judgment in &case.judgments {
        let mut latencies = Vec::with_capacity(LATENCY_SAMPLES);
        let mut baseline: Option<Vec<String>> = None;
        let mut divergent = 0usize;
        for _ in 0..LATENCY_SAMPLES {
            let (ranked, elapsed) = search_topk(&daemons, &judgment.query, QUERY_K);
            latencies.push(elapsed);
            match baseline.as_ref() {
                None => baseline = Some(ranked),
                Some(first) => {
                    if &ranked != first {
                        divergent += 1;
                    }
                }
            }
        }
        latencies.sort_unstable();
        evals.push(QueryEval {
            query: judgment.query.to_owned(),
            ranked: baseline.expect("at least one sample"),
            latencies,
            divergent_samples: divergent,
        });
    }
    evals
}

/// The A.5.5 gate: the judgment set must score a healthy baseline over
/// the real ranking chain on every scoring window. This is deliberately
/// conservative (well below the achievable ceiling) so it only fails on a
/// real regression, not on environment noise; the printed numbers are the
/// baseline to tighten against as A.5.2/3/4 land. Latency percentiles are
/// printed for visibility but never asserted (informational only).
#[test]
fn e2e_judgment_eval_baseline_gate() {
    let evals = run_judgment_eval();
    let case = judgment_set_v1();
    assert_eq!(evals.len(), case.judgments.len(), "one eval per judgment");

    // Same ranking re-scored on every window (window is a prefix cut).
    let reports: Vec<EvalReport> = SCORE_K
        .iter()
        .copied()
        .map(|k| {
            let cut: Vec<Vec<String>> = evals
                .iter()
                .map(|e| e.ranked.iter().take(k).cloned().collect())
                .collect();
            EvalReport::score(&case, &cut, k)
        })
        .collect();

    println!(
        "A.5.5 judgment set (query k={QUERY_K}, scoring windows {SCORE_K:?}, {LATENCY_SAMPLES} latency samples/query):"
    );
    println!(
        "  {:>28}  R@5 R@20 R@50  MRR@20 nDCG@20  p50/p95/p99 ms  [top5]",
        "query"
    );
    for (i, eval) in evals.iter().enumerate() {
        let lt = LATENCY_PERCENTILES
            .iter()
            .map(|&q| fmt_ms(percentile_ms(&eval.latencies, q)))
            .collect::<Vec<_>>()
            .join("/");
        let r5 = reports[0].per_query[i].recall;
        let r20 = reports[1].per_query[i].recall;
        let r50 = reports[2].per_query[i].recall;
        let mr = reports[1].per_query[i].mrr;
        let ndgc = reports[1].per_query[i].ndcg;
        println!(
            "  {:>28}  {:.3} {:.3} {:.3}  {:.3}   {:.3}  {:>16}  [{}]",
            eval.query,
            r5,
            r20,
            r50,
            mr,
            ndgc,
            lt,
            eval.ranked
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
        if eval.divergent_samples > 0 {
            eprintln!(
                "  WARN: query {:?} ranking diverged in {} of {} samples",
                eval.query,
                eval.divergent_samples,
                LATENCY_SAMPLES - 1
            );
        }
    }

    let avg = |wi: usize, f: fn(&ps_eval::PerQueryEval) -> f64| -> f64 {
        let rows = &reports[wi].per_query;
        if rows.is_empty() {
            return 0.0;
        }
        rows.iter().map(f).sum::<f64>() / rows.len() as f64
    };
    println!(
        "  avg  R@5={:.3} R@20={:.3} R@50={:.3}  MRR@20={:.3} nDCG@20={:.3}  MRR@5={:.3} nDCG@5={:.3}",
        avg(0, |p| p.recall),
        avg(1, |p| p.recall),
        avg(2, |p| p.recall),
        avg(1, |p| p.mrr),
        avg(1, |p| p.ndcg),
        avg(0, |p| p.mrr),
        avg(0, |p| p.ndcg),
    );

    // Aggregate latency distribution across every sample of every query.
    let mut all_lat = Vec::new();
    for eval in &evals {
        all_lat.extend(eval.latencies.iter().copied());
    }
    all_lat.sort_unstable();
    println!(
        "  latency-all  p50={}ms p95={}ms p99={}ms  ({} samples)",
        fmt_ms(percentile_ms(&all_lat, 50.0)),
        fmt_ms(percentile_ms(&all_lat, 95.0)),
        fmt_ms(percentile_ms(&all_lat, 99.0)),
        all_lat.len()
    );

    // Every query must surface at least one relevant hit on the smallest
    // window (recall@5 > 0).
    assert!(
        reports[0].per_query.iter().all(|row| row.recall > 0.0),
        "every judgment query must surface at least one relevant hit in k=5"
    );
    // Averages must clear a deliberately conservative floor on every
    // measured window so a regression in the ranking chain fails loudly.
    for (wi, &k) in SCORE_K.iter().enumerate() {
        assert!(
            avg(wi, |p| p.recall) >= 0.5,
            "avg recall floor for k={k}: {reports:?}"
        );
    }
    assert!(avg(1, |p| p.mrr) >= 0.4, "avg MRR@20 floor: {reports:?}");
    assert!(avg(1, |p| p.ndcg) >= 0.5, "avg nDCG@20 floor: {reports:?}");
    assert!(avg(2, |p| p.ndcg) >= 0.5, "avg nDCG@50 floor: {reports:?}");
    // One hard correctness spot: the CJK name-exact hit must rank first.
    let pku = reports[0]
        .per_query
        .iter()
        .find(|row| row.query == "北京大学")
        .expect("北京大学 judgment present");
    assert_eq!(
        pku.ranked.first().map(String::as_str),
        Some("北京大学招生简章.txt"),
        "CJK name-exact must rank first: {pku:?}"
    );
    // A.5.3 proximity ladder: the contiguous phrase must outrank the
    // inverted form when both carry every token (AND-of-terms recall with
    // phrase boost on top).
    let mr = reports[0]
        .per_query
        .iter()
        .find(|row| row.query == "meeting report")
        .expect("meeting report judgment present");
    assert_eq!(
        mr.ranked.first().map(String::as_str),
        Some("meeting report.txt"),
        "contiguous phrase must rank first over inverted form: {mr:?}"
    );
}
