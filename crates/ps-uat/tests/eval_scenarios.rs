//! A.5.5 查询精度评测口径端到端验证（authority doc 附录 A.5.5）。
//!
//! Runs the ACTUAL release daemons (kill-on-close ownership, same as
//! scenarios.rs), ingests the deterministic ps-eval judgment corpus,
//! issues every judgment query over real IPC, and scores the returned
//! top-5 ranking with P@k / MRR / nDCG. This is the gate A.5.2 / A.5.3 /
//! A.5.4 and every ranking-constant change must pass: it proves a change
//! does not regress the judgment set before it may be promoted.

#![allow(clippy::doc_markdown)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use ps_eval::{EvalReport, judgment_set_v1};
use ps_ipc::{Request, Response};
use ps_uat::{Daemons, request, spawn_pair, wait_converged};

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
        let full = corpus.join(file.rel_path);
        std::fs::create_dir_all(full.parent().expect("fixture has parent dir"))
            .expect("create fixture parent");
        std::fs::write(&full, file.content).expect("write fixture");
    }
    corpus
}

fn run_judgment_eval() -> EvalReport {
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

    let case = judgment_set_v1();
    let k = 5usize;
    let mut ranked_by_query: Vec<Vec<String>> = Vec::new();
    for judgment in &case.judgments {
        let response = request(&daemons.query_endpoint, Duration::from_secs(20), || {
            Request::Search {
                query: judgment.query.to_owned(),
                top_k: k,
            }
        })
        .expect("search responds");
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
        ranked_by_query.push(ranked);
    }

    EvalReport::score(&case, &ranked_by_query, k)
}

/// The A.5.5 gate: the judgment set must score a healthy baseline over
/// the real ranking chain. This is deliberately conservative (well below
/// the achievable ceiling) so it only fails on a real regression, not on
/// environment noise; the printed numbers are the baseline to tighten
/// against as A.5.2/3/4 land.
#[test]
fn e2e_judgment_eval_baseline_gate() {
    let report = run_judgment_eval();
    println!("A.5.5 judgment set k={}:", report.k);
    for row in &report.per_query {
        println!(
            "  {:>24}  P@k={:.3} R@k={:.3} MRR={:.3} nDCG={:.3}  [{}]",
            row.query,
            row.precision,
            row.recall,
            row.mrr,
            row.ndcg,
            row.ranked.join(", ")
        );
    }
    println!(
        "  avg  P@k={:.3} R@k={:.3} MRR={:.3} nDCG={:.3}",
        report.avg_precision(),
        report.avg_recall(),
        report.avg_mrr(),
        report.avg_ndcg()
    );
    // Every query must surface at least one relevant hit (recall > 0).
    assert!(
        report.per_query.iter().all(|row| row.recall > 0.0),
        "every judgment query must surface at least one relevant hit"
    );
    // Averages must clear a deliberately conservative floor so a
    // regression in the ranking chain fails the gate loudly.
    assert!(report.avg_recall() >= 0.5, "avg recall floor: {report:?}");
    assert!(report.avg_mrr() >= 0.4, "avg mrr floor: {report:?}");
    assert!(report.avg_ndcg() >= 0.5, "avg ndcg floor: {report:?}");
    // One hard correctness spot: the CJK name-exact hit must rank first.
    let pku = report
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
    let mr = report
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
