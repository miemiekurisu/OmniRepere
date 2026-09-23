//! A.5.5 查询精度评测口径（authority doc 附录 A.5.5）。
//!
//! 小而确定、可再生的**判定集**（fixture 语料 + `query → relevant
//! object_ids`）与 P@k / MRR / nDCG 指标，作为 A.5.2 / A.5.3 / A.5.4 及
//! 全部排序常量调参的统一验收 gate。纯函数 + 确定性生成，无文件 IO；
//! 评测执行（真实 daemon + 灌语料 + 查询）在 `ps-uat`。
//!
//! 边界（A.4 纪律）：判定语料 small / deterministic / redistributable
//! （代码即数据）；指标在 top-k 有界窗口上计算；无每查询新分配状态。

use std::collections::HashSet;

/// Precision@k: share of the top-k ranked identifiers that are relevant.
/// `k == 0` yields 0.0 (no window to be precise about).
pub fn precision_at_k(ranked: &[&str], relevant: &HashSet<&str>, k: usize) -> f64 {
    if k == 0 || ranked.is_empty() {
        return 0.0;
    }
    let window = &ranked[..k.min(ranked.len())];
    let hit = window.iter().filter(|id| relevant.contains(*id)).count();
    hit as f64 / k as f64
}

/// Recall@k: share of the relevant set found inside the top-k window.
/// An empty relevant set yields 0.0 (nothing to recall).
pub fn recall_at_k(ranked: &[&str], relevant: &HashSet<&str>, k: usize) -> f64 {
    if k == 0 || ranked.is_empty() || relevant.is_empty() {
        return 0.0;
    }
    let window = &ranked[..k.min(ranked.len())];
    let hit = window.iter().filter(|id| relevant.contains(*id)).count();
    hit as f64 / relevant.len() as f64
}

/// Mean reciprocal rank of the first relevant identifier: `1 / rank`
/// (1-based), 0.0 when nothing relevant is ranked at all.
pub fn mrr(ranked: &[&str], relevant: &HashSet<&str>) -> f64 {
    for (rank, id) in ranked.iter().enumerate() {
        if relevant.contains(id) {
            return 1.0 / (rank as f64 + 1.0);
        }
    }
    0.0
}

/// nDCG@k with binary relevance (1 if in the relevant set, else 0).
/// DCG@k = Σ rel_i / log2(i+1); IDCG@k is the same sum over the top
/// `min(k, |relevant|)` perfect ranks. An empty relevant set (or `k == 0`)
/// yields 0.0.
pub fn ndcg_at_k(ranked: &[&str], relevant: &HashSet<&str>, k: usize) -> f64 {
    if k == 0 || ranked.is_empty() || relevant.is_empty() {
        return 0.0;
    }
    let window = &ranked[..k.min(ranked.len())];
    let dcg = window
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let rel = if relevant.contains(id) { 1.0 } else { 0.0 };
            rel / (i as f64 + 2.0).log2()
        })
        .sum::<f64>();
    let idcg = (0..relevant.len().min(window.len()))
        .map(|i| 1.0 / (i as f64 + 2.0).log2())
        .sum::<f64>();
    if idcg == 0.0 { 0.0 } else { dcg / idcg }
}

/// One fixture file of the judgment corpus. `rel_path` is the stable,
/// object-id-independent identity the judgments refer to (the evaluator
/// matches returned hits against the file's basename).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureFile {
    pub rel_path: &'static str,
    pub content: &'static str,
}

/// One judgment: a query plus the set of fixture files (by `rel_path`)
/// considered relevant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgment {
    pub query: &'static str,
    pub relevant: &'static [&'static str],
}

/// A complete judgment set: corpus + queries. Deterministic by
/// construction (all `&'static`), small and redistributable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalCase {
    pub corpus: Vec<FixtureFile>,
    pub judgments: Vec<Judgment>,
}

/// The v1 judgment set (A.5.5): covers the signals the ranking chain must
/// get right — exact-name, content-only, path-only, CJK-name, CJK exact /
/// multi-version, mixed CJK-EN, English exact / AND, long-CJK, AND-of-terms,
/// prefix and a decoy that must not rank for any query.
pub fn judgment_set_v1() -> EvalCase {
    let corpus = vec![
        FixtureFile {
            rel_path: "reports/quarterly report.txt",
            content: "quarterly report quarterly report quarterly report",
        },
        FixtureFile {
            rel_path: "reports/quarterly brief.txt",
            content: "brief status notes",
        },
        FixtureFile {
            rel_path: "reports/deep body.txt",
            content: "quarterly figures figures figures report details",
        },
        FixtureFile {
            rel_path: "reports/meeting report.txt",
            content: "meeting report for the week",
        },
        FixtureFile {
            rel_path: "reports/report meeting.txt",
            content: "notes from the meeting",
        },
        FixtureFile {
            rel_path: "reports/meeting notes.txt",
            content: "quarterly report discussion notes",
        },
        FixtureFile {
            rel_path: "reports/annual budget.txt",
            content: "annual budget annual budget annual",
        },
        FixtureFile {
            rel_path: "notes/Q3 summary.txt",
            content: "quarterly summary of results",
        },
        FixtureFile {
            rel_path: "docs/北京大学招生简章.txt",
            content: "北京大学 招生 简章 内容",
        },
        FixtureFile {
            rel_path: "videos/北京欢迎你.mp4",
            content: "",
        },
        FixtureFile {
            rel_path: "project/quarterly/plan.md",
            content: "plan for the project",
        },
        FixtureFile {
            rel_path: "misc/random notes.txt",
            content: "unrelated decoy text that matches no query",
        },
        FixtureFile {
            rel_path: "docs/季度经营分析.txt",
            content: "关于季度经营数据的分析报告 季度经营分析报告 数据 明细 汇总",
        },
        FixtureFile {
            rel_path: "design/设计说明v1.txt",
            content: "三层 架构 设计 说明 版本一",
        },
        FixtureFile {
            rel_path: "design/设计说明v2.txt",
            content: "三层 架构 设计 说明 版本二 修订",
        },
        FixtureFile {
            rel_path: "en/apple.txt",
            content: "a crisp apple recipe for baking",
        },
        FixtureFile {
            rel_path: "en/banana bread.txt",
            content: "banana bread with walnuts",
        },
        FixtureFile {
            rel_path: "mixed/Microsoft 发布会纪要.txt",
            content: "Microsoft 发布会 纪要 要点",
        },
    ];
    let judgments = vec![
        Judgment {
            query: "quarterly report",
            // A.5.3 AND-of-terms widens recall to every doc carrying both
            // terms (contiguous phrase outranks the loose AND, so the
            // contiguous fixture still leads). deep body.txt holds both
            // words non-contiguously and is judged relevant at the lower
            // rung of the proximity ladder.
            relevant: &["quarterly report.txt", "meeting notes.txt", "deep body.txt"],
        },
        Judgment {
            query: "quarterly",
            // Every fixture carrying the term anywhere (name, body or
            // path segment) is relevant. k=5 caps the window, so the
            // weakest content-only row (deep body.txt) is judged
            // separately by the `figures` query instead.
            relevant: &[
                "quarterly report.txt",
                "meeting notes.txt",
                "Q3 summary.txt",
                "plan.md",
                "quarterly brief.txt",
            ],
        },
        Judgment {
            query: "annual",
            relevant: &["annual budget.txt"],
        },
        Judgment {
            query: "北京大学",
            relevant: &["北京大学招生简章.txt"],
        },
        Judgment {
            query: "北京",
            relevant: &["北京大学招生简章.txt", "北京欢迎你.mp4"],
        },
        Judgment {
            query: "quar",
            // Prefix evidence: the name of the report, the path segment
            // `quarterly/` under which plan.md lives, and the name of the
            // brief (content-only deep body.txt is covered by `figures`).
            relevant: &["quarterly report.txt", "plan.md", "quarterly brief.txt"],
        },
        Judgment {
            query: "plan",
            relevant: &["plan.md"],
        },
        Judgment {
            query: "meeting report",
            // A.5.3 proximity ladder: both fixtures carry both terms, but
            // the contiguous phrase (meeting report.txt) must rank above
            // the inverted form (report meeting.txt).
            relevant: &["meeting report.txt", "report meeting.txt"],
        },
        Judgment {
            query: "figures",
            // Content-only evidence: the term lives solely in deep
            // body.txt's body, never in any name or path (cross-plane
            // coverage check for the RRF fusion).
            relevant: &["deep body.txt"],
        },
        Judgment {
            query: "brief",
            // Name-first evidence: the term is in quarterly brief.txt's
            // name (and body), and in no other fixture.
            relevant: &["quarterly brief.txt"],
        },
        Judgment {
            query: "季度经营分析",
            // CJK exact-name: every token in the Chinese filename, and only
            // that fixture's body repeats it.
            relevant: &["季度经营分析.txt"],
        },
        Judgment {
            query: "经营分析报告",
            // CJK three-word query fully contained (contiguously indexed) in
            // the body; the spurious cross-boundary bigram of a spaced
            // two-word query (e.g. 季度报告 -> 度报) is a documented chain
            // limitation and is deliberately NOT judged here.
            relevant: &["季度经营分析.txt"],
        },
        Judgment {
            query: "设计说明",
            // CJK exact-name across two versions of the same document
            // (distinct basenames keep the basename-matching unambiguable).
            relevant: &["设计说明v1.txt", "设计说明v2.txt"],
        },
        Judgment {
            query: "apple",
            // English exact + ambiguity: only the apple fixture matches;
            // the banana decoy must not rank for it.
            relevant: &["apple.txt"],
        },
        Judgment {
            query: "apple recipe",
            // English AND-of-terms, single-hit.
            relevant: &["apple.txt"],
        },
        Judgment {
            query: "Microsoft 发布会",
            // Mixed CJK-EN: the query mixes a Latin token and two CJK
            // tokens that all live in the same fixture name+body.
            relevant: &["Microsoft 发布会纪要.txt"],
        },
        Judgment {
            query: "发布会纪要",
            // CJK exact-name covering the CJK tail of the mixed name.
            relevant: &["Microsoft 发布会纪要.txt"],
        },
        Judgment {
            query: "关于季度经营数据的分析报告",
            // Long CJK query whose full token sequence is indexed verbatim by
            // the fixture body; AND semantics must still surface it in k=5.
            relevant: &["季度经营分析.txt"],
        },
    ];
    EvalCase { corpus, judgments }
}

/// Per-query evaluation result over a top-`k` window of ranked
/// identifiers (already trimmed to `k`).
#[derive(Debug, Clone, PartialEq)]
pub struct PerQueryEval {
    pub query: String,
    pub k: usize,
    /// Ranked identifiers returned for this query (top-k names), in order.
    pub ranked: Vec<String>,
    pub precision: f64,
    pub recall: f64,
    pub mrr: f64,
    pub ndcg: f64,
}

/// Aggregated evaluation report over every judgment in a set.
#[derive(Debug, Clone, PartialEq)]
pub struct EvalReport {
    pub k: usize,
    pub per_query: Vec<PerQueryEval>,
}

impl EvalReport {
    /// Evaluates every judgment of `case` against the ranked identifiers
    /// supplied per query by the caller (already in final ranking order,
    /// capped at `k`).
    pub fn score(case: &EvalCase, ranked_by_query: &[Vec<String>], k: usize) -> Self {
        let per_query = case
            .judgments
            .iter()
            .zip(ranked_by_query)
            .map(|(judgment, ranked)| {
                let relevant: HashSet<&str> = judgment.relevant.iter().copied().collect();
                let window: Vec<String> = ranked.iter().take(k).cloned().collect();
                let refs: Vec<&str> = window.iter().map(String::as_str).collect();
                let precision = precision_at_k(&refs, &relevant, k);
                let recall = recall_at_k(&refs, &relevant, k);
                let mrr = mrr(&refs, &relevant);
                let ndcg = ndcg_at_k(&refs, &relevant, k);
                PerQueryEval {
                    query: judgment.query.to_owned(),
                    k,
                    ranked: window,
                    precision,
                    recall,
                    mrr,
                    ndcg,
                }
            })
            .collect();
        Self { k, per_query }
    }

    pub fn avg_precision(&self) -> f64 {
        average(&self.per_query, |p| p.precision)
    }

    pub fn avg_recall(&self) -> f64 {
        average(&self.per_query, |p| p.recall)
    }

    pub fn avg_mrr(&self) -> f64 {
        average(&self.per_query, |p| p.mrr)
    }

    pub fn avg_ndcg(&self) -> f64 {
        average(&self.per_query, |p| p.ndcg)
    }
}

fn average(rows: &[PerQueryEval], pick: impl Fn(&PerQueryEval) -> f64) -> f64 {
    if rows.is_empty() {
        return 0.0;
    }
    rows.iter().map(&pick).sum::<f64>() / rows.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set<'a>(ids: &'a [&'a str]) -> HashSet<&'a str> {
        ids.iter().copied().collect()
    }

    #[test]
    fn precision_at_k_basic_and_empty_cases() {
        let rel = set(&["a", "b"]);
        assert_eq!(precision_at_k(&["a", "c"], &rel, 1), 1.0);
        assert_eq!(precision_at_k(&["c", "a"], &rel, 2), 0.5);
        assert_eq!(precision_at_k(&["c", "d"], &rel, 2), 0.0);
        assert_eq!(precision_at_k(&[], &rel, 2), 0.0, "empty ranked");
        assert_eq!(precision_at_k(&["a"], &rel, 0), 0.0, "k zero");
        assert_eq!(precision_at_k(&["a", "b"], &rel, 5), 0.4, "k beyond len");
        assert_eq!(precision_at_k(&["x"], &set(&[]), 1), 0.0, "empty relevant");
    }

    #[test]
    fn recall_at_k_basic_and_empty_cases() {
        let rel = set(&["a", "b", "c"]);
        assert_eq!(recall_at_k(&["a"], &rel, 1), 1.0 / 3.0);
        assert_eq!(recall_at_k(&["a", "b", "c"], &rel, 3), 1.0);
        assert_eq!(recall_at_k(&["x", "y"], &rel, 2), 0.0);
        assert_eq!(recall_at_k(&[], &rel, 2), 0.0);
        assert_eq!(recall_at_k(&["a"], &rel, 0), 0.0);
        assert_eq!(
            recall_at_k(&["a", "b"], &set(&[]), 2),
            0.0,
            "empty relevant"
        );
    }

    #[test]
    fn mrr_ranks_first_relevant_hit() {
        let rel = set(&["b"]);
        assert_eq!(mrr(&["a", "b", "c"], &rel), 0.5);
        assert_eq!(mrr(&["b"], &rel), 1.0);
        assert_eq!(mrr(&["a", "c"], &rel), 0.0, "no relevant");
        assert_eq!(mrr(&[], &rel), 0.0, "empty ranked");
        assert_eq!(mrr(&["a"], &set(&[])), 0.0, "empty relevant");
    }

    #[test]
    fn ndcg_rewards_relevant_early_and_respects_window() {
        let rel = set(&["a", "b", "c"]);
        // Perfect ranking: DCG == IDCG.
        assert!((ndcg_at_k(&["a", "b", "c"], &rel, 3) - 1.0).abs() < 1e-9);
        // Reversed ranking still recovers everything by k=3 -> nDCG == 1.
        assert!((ndcg_at_k(&["c", "b", "a"], &rel, 3) - 1.0).abs() < 1e-9);
        // Late hits within the window cost DCG.
        let late = ndcg_at_k(&["x", "y", "a"], &rel, 3);
        assert!(late > 0.0 && late < 1.0, "late hit lowers nDCG: {late}");
        // Irrelevant-only window.
        assert_eq!(ndcg_at_k(&["x", "y", "z"], &rel, 3), 0.0);
        // Edge cases.
        assert_eq!(ndcg_at_k(&["a"], &rel, 0), 0.0, "k zero");
        assert_eq!(ndcg_at_k(&["a", "b"], &set(&[]), 2), 0.0, "empty relevant");
        assert_eq!(ndcg_at_k(&[], &rel, 3), 0.0, "empty ranked");
    }

    #[test]
    fn judgment_set_is_deterministic_and_self_consistent() {
        let first = judgment_set_v1();
        let second = judgment_set_v1();
        assert_eq!(first, second, "generation must be deterministic");
        let names: HashSet<&str> = first
            .corpus
            .iter()
            .map(|f| f.rel_path.rsplit('/').next().expect("rel path has base"))
            .collect();
        assert_eq!(
            names.len(),
            first.corpus.len(),
            "every fixture basename must be unique (matching is by basename)"
        );
        for judgment in &first.judgments {
            assert!(!judgment.query.is_empty());
            assert!(!judgment.relevant.is_empty(), "no empty relevant set");
            for path in judgment.relevant {
                let name = path.rsplit('/').next().expect("relevant has base");
                assert!(
                    names.contains(name),
                    "judgment {judgment:?} references unknown fixture {name}"
                );
            }
        }
    }

    #[test]
    fn report_averages_over_queries_and_handles_empty() {
        let case = judgment_set_v1();
        // Give each query a ranked window identical to its relevant set
        // (perfect recall/ndcg, precision = |relevant|/k capped).
        let ranked_by_query: Vec<Vec<String>> = case
            .judgments
            .iter()
            .map(|j| j.relevant.iter().map(|p| p.to_string()).collect())
            .collect();
        let report = EvalReport::score(&case, &ranked_by_query, 5);
        assert_eq!(report.per_query.len(), case.judgments.len());
        assert_eq!(report.avg_recall(), 1.0);
        assert_eq!(report.avg_ndcg(), 1.0);
        assert!((report.avg_mrr() - 1.0).abs() < 1e-9);
        assert!(report.avg_precision() > 0.0);
        let empty = EvalReport::score(&case, &[], 5);
        assert_eq!(empty.avg_precision(), 0.0);
        assert_eq!(empty.avg_recall(), 0.0);
        assert_eq!(empty.avg_mrr(), 0.0);
        assert_eq!(empty.avg_ndcg(), 0.0);
    }

    #[test]
    fn report_skips_ids_missing_from_a_short_ranked_window() {
        let case = EvalCase {
            corpus: vec![],
            judgments: vec![Judgment {
                query: "q",
                relevant: &["a", "b", "c", "d"],
            }],
        };
        // Return fewer hits than k; missing relevant ids simply do not
        // count, no panic.
        let ranked: Vec<String> = vec!["a".to_string()];
        let report = EvalReport::score(&case, &[ranked], 5);
        let row = &report.per_query[0];
        assert_eq!(row.ranked.len(), 1);
        assert_eq!(row.precision, 0.2, "one relevant of a k=5 window");
        assert_eq!(row.recall, 0.25, "one of four relevant");
        assert!((row.mrr - 1.0).abs() < 1e-9);
    }
}
