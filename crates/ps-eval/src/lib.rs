//! A.5.5 查询精度评测口径（authority doc 附录 A.5.5）。
//!
//! 小而确定、可再生的**判定集**（fixture 语料 + `query → relevant
//! object_ids`）与 P@k / MRR / nDCG 指标，作为 A.5.2 / A.5.3 / A.5.4 及
//! 全部排序常量调参的统一验收 gate。纯函数 + 确定性生成，无文件 IO；
//! 评测执行（真实 daemon + 灌语料 + 查询）在 `ps-uat`。
//!
//! 边界（A.4 纪律）：判定语料 small / deterministic / redistributable
//! （代码即数据）；指标在 top-k 有界窗口上计算；无每查询新分配状态。

use std::collections::{BTreeMap, HashSet};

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
    /// Ranking category this judgment belongs to (doc 附录 B.2 step 1
    /// taxonomy, as far as the v1 corpus can express it). Averages hide a
    /// class sitting at zero, so every metric is also reported per class.
    pub class: &'static str,
    pub relevant: &'static [&'static str],
}

/// Judgment classes of the v1 set. These are slugs from the doc 附录 B.2
/// candidate taxonomy (filename/path exact · partial · CJK · body text ·
/// AND intent); graded relevance, OCR/semantic and mixed CJK+ASCII classes
/// need corpus the v1 set does not have and are deliberately absent.
pub const CLASS_FILENAME_EXACT: &str = "filename-exact";
/// Query is a prefix/stem of the matching name (or a sub-string of a CJK name).
pub const CLASS_PARTIAL: &str = "partial";
/// Non-ASCII name evidence.
pub const CLASS_CJK_NAME: &str = "cjk-name";
/// The term lives only inside the document body (cross-plane coverage).
pub const CLASS_BODY_TEXT: &str = "body-text";
/// The term is matched on more than one plane (name + body/path) at once.
pub const CLASS_MULTI_PLANE: &str = "multi-plane";
/// Multi-term query whose intent is the conjunction (proximity ladder).
pub const CLASS_AND_INTENT: &str = "and-intent";

/// Every published judgment class, in one place, so a consumer (and the
/// corpus self-consistency test) can reject an unknown class instead of
/// silently bucketing a typo into a brand-new one.
pub const JUDGMENT_CLASSES: [&str; 6] = [
    CLASS_FILENAME_EXACT,
    CLASS_PARTIAL,
    CLASS_CJK_NAME,
    CLASS_BODY_TEXT,
    CLASS_MULTI_PLANE,
    CLASS_AND_INTENT,
];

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
            class: CLASS_AND_INTENT,
            // A.5.3 AND-of-terms widens recall to every doc carrying both
            // terms (contiguous phrase outranks the loose AND, so the
            // contiguous fixture still leads). deep body.txt holds both
            // words non-contiguously and is judged relevant at the lower
            // rung of the proximity ladder.
            relevant: &["quarterly report.txt", "meeting notes.txt", "deep body.txt"],
        },
        Judgment {
            query: "quarterly",
            class: CLASS_MULTI_PLANE,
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
            class: CLASS_FILENAME_EXACT,
            relevant: &["annual budget.txt"],
        },
        Judgment {
            query: "北京大学",
            class: CLASS_CJK_NAME,
            relevant: &["北京大学招生简章.txt"],
        },
        Judgment {
            query: "北京",
            class: CLASS_PARTIAL,
            relevant: &["北京大学招生简章.txt", "北京欢迎你.mp4"],
        },
        Judgment {
            query: "quar",
            class: CLASS_PARTIAL,
            // Prefix evidence: the name of the report, the path segment
            // `quarterly/` under which plan.md lives, and the name of the
            // brief (content-only deep body.txt is covered by `figures`).
            relevant: &["quarterly report.txt", "plan.md", "quarterly brief.txt"],
        },
        Judgment {
            query: "plan",
            class: CLASS_PARTIAL,
            relevant: &["plan.md"],
        },
        Judgment {
            query: "meeting report",
            class: CLASS_AND_INTENT,
            // A.5.3 proximity ladder: both fixtures carry both terms, but
            // the contiguous phrase (meeting report.txt) must rank above
            // the inverted form (report meeting.txt).
            relevant: &["meeting report.txt", "report meeting.txt"],
        },
        Judgment {
            query: "figures",
            class: CLASS_BODY_TEXT,
            // Content-only evidence: the term lives solely in deep
            // body.txt's body, never in any name or path (cross-plane
            // coverage check for the RRF fusion).
            relevant: &["deep body.txt"],
        },
        Judgment {
            query: "brief",
            class: CLASS_FILENAME_EXACT,
            // Name-first evidence: the term is in quarterly brief.txt's
            // name (and body), and in no other fixture.
            relevant: &["quarterly brief.txt"],
        },
        Judgment {
            query: "季度经营分析",
            class: CLASS_CJK_NAME,
            // CJK exact-name: every token in the Chinese filename, and only
            // that fixture's body repeats it.
            relevant: &["季度经营分析.txt"],
        },
        Judgment {
            query: "经营分析报告",
            class: CLASS_BODY_TEXT,
            // CJK three-word query fully contained (contiguously indexed) in
            // the body; the spurious cross-boundary bigram of a spaced
            // two-word query (e.g. 季度报告 -> 度报) is a documented chain
            // limitation and is deliberately NOT judged here.
            relevant: &["季度经营分析.txt"],
        },
        Judgment {
            query: "设计说明",
            class: CLASS_CJK_NAME,
            // CJK exact-name across two versions of the same document
            // (distinct basenames keep the basename-matching unambiguable).
            relevant: &["设计说明v1.txt", "设计说明v2.txt"],
        },
        Judgment {
            query: "apple",
            class: CLASS_FILENAME_EXACT,
            // English exact + ambiguity: only the apple fixture matches;
            // the banana decoy must not rank for it.
            relevant: &["apple.txt"],
        },
        Judgment {
            query: "apple recipe",
            class: CLASS_AND_INTENT,
            // English AND-of-terms, single-hit.
            relevant: &["apple.txt"],
        },
        Judgment {
            query: "Microsoft 发布会",
            class: CLASS_MULTI_PLANE,
            // Mixed CJK-EN: the query mixes a Latin token and two CJK
            // tokens that all live in the same fixture name+body.
            relevant: &["Microsoft 发布会纪要.txt"],
        },
        Judgment {
            query: "发布会纪要",
            class: CLASS_CJK_NAME,
            // CJK exact-name covering the CJK tail of the mixed name.
            relevant: &["Microsoft 发布会纪要.txt"],
        },
        Judgment {
            query: "关于季度经营数据的分析报告",
            class: CLASS_AND_INTENT,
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
    /// Judgment class carried through from [`Judgment::class`].
    pub class: String,
    pub k: usize,
    /// Ranked identifiers returned for this query (top-k names), in order.
    pub ranked: Vec<String>,
    pub precision: f64,
    pub recall: f64,
    pub mrr: f64,
    pub ndcg: f64,
}

/// Aggregated metrics of every judgment sharing one class.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassSummary {
    pub class: String,
    pub queries: usize,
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
                    class: judgment.class.to_owned(),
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

    /// Per-class averages ordered by class name (deterministic, so two
    /// runs diff cleanly). This is where a ranking change actually shows
    /// up: a healthy average can hide one class collapsed to zero.
    #[must_use]
    pub fn by_class(&self) -> Vec<ClassSummary> {
        let mut buckets: BTreeMap<&str, Vec<&PerQueryEval>> = BTreeMap::new();
        for row in &self.per_query {
            buckets.entry(row.class.as_str()).or_default().push(row);
        }
        buckets
            .into_iter()
            .map(|(class, rows)| ClassSummary {
                class: class.to_owned(),
                queries: rows.len(),
                precision: average(&rows, |row| row.precision),
                recall: average(&rows, |row| row.recall),
                mrr: average(&rows, |row| row.mrr),
                ndcg: average(&rows, |row| row.ndcg),
            })
            .collect()
    }
}

fn average<T>(rows: &[T], pick: impl Fn(&T) -> f64) -> f64 {
    if rows.is_empty() {
        return 0.0;
    }
    rows.iter().map(&pick).sum::<f64>() / rows.len() as f64
}

/// Nearest-rank percentile of an ascending sample set: index
/// `round(pct / 100 × (n − 1))`, clamped into range. An empty sample set
/// yields `0` — nothing was measured, and a percentile is never a panic.
#[must_use]
pub fn percentile(sorted: &[u128], pct: f64) -> u128 {
    let Some((&first, rest)) = sorted.split_first() else {
        return 0;
    };
    if rest.is_empty() {
        return first;
    }
    let last = sorted.len() - 1;
    let index = ((pct / 100.0) * (last as f64)).round() as i128;
    sorted[index.clamp(0, last as i128) as usize]
}

/// Latency profile of one set of wall-clock query samples in microseconds.
/// `samples == 0` with every field `0` is the honest "nothing measured"
/// answer, not a fast result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LatencySummary {
    pub samples: usize,
    pub min_us: u128,
    pub p50_us: u128,
    pub p95_us: u128,
    pub p99_us: u128,
    pub max_us: u128,
    pub mean_us: u128,
}

impl LatencySummary {
    const NOTHING_MEASURED: Self = Self {
        samples: 0,
        min_us: 0,
        p50_us: 0,
        p95_us: 0,
        p99_us: 0,
        max_us: 0,
        mean_us: 0,
    };
}

/// Sums a sample set without ever wrapping (a pathological clock must
/// saturate, not produce a negative mean).
fn sum_samples(samples: &[u128]) -> u128 {
    samples
        .iter()
        .fold(0u128, |total, sample| total.saturating_add(*sample))
}

/// Copies, sorts and summarises one sample set. Bounded by the caller's
/// repetition count — the bench caps `repeats`, so this allocation is too.
#[must_use]
pub fn summarize(samples_us: &[u128]) -> LatencySummary {
    if samples_us.is_empty() {
        return LatencySummary::NOTHING_MEASURED;
    }
    let mut sorted = samples_us.to_vec();
    sorted.sort_unstable();
    let mean = sum_samples(&sorted).saturating_div(sorted.len() as u128);
    LatencySummary {
        samples: sorted.len(),
        min_us: sorted[0],
        p50_us: percentile(&sorted, 50.0),
        p95_us: percentile(&sorted, 95.0),
        p99_us: percentile(&sorted, 99.0),
        max_us: sorted[sorted.len() - 1],
        mean_us: mean,
    }
}

/// One measured query handed to [`RankingProfile::build`]: the final
/// ranking (in engine order, up to the fetch depth) plus the timed
/// wall-clock samples that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfiledQuery {
    pub query: String,
    pub ranked: Vec<String>,
    pub samples_us: Vec<u128>,
}

/// One judgment: its metrics paired with that query's own latency.
#[derive(Debug, Clone, PartialEq)]
pub struct PerQueryProfile {
    pub eval: PerQueryEval,
    pub latency: LatencySummary,
}

/// doc 附录 B.2 step 4 artifact: per-query metrics + latency, the per-class
/// breakdown, and the pooled latency of the whole run. Pairing is by
/// position — `profiled` is the judgment set in order, so a short vector
/// simply leaves the trailing queries unmeasured rather than misaligned.
#[derive(Debug, Clone, PartialEq)]
pub struct RankingProfile {
    pub report: EvalReport,
    pub per_query: Vec<PerQueryProfile>,
    pub by_class: Vec<ClassSummary>,
    pub overall: LatencySummary,
}

impl RankingProfile {
    /// Scores `profiled` against `case` at window `k` and folds the latency
    /// samples in. Allocation is bounded by queries × fetch depth (ranked
    /// ids) plus queries × repeats (pooled samples) — both caller-capped.
    #[must_use]
    pub fn build(case: &EvalCase, profiled: &[ProfiledQuery], k: usize) -> Self {
        let ranked_by_query: Vec<Vec<String>> =
            profiled.iter().map(|row| row.ranked.clone()).collect();
        let report = EvalReport::score(case, &ranked_by_query, k);
        let pooled_len = profiled.iter().fold(0usize, |total, row| {
            total.saturating_add(row.samples_us.len())
        });
        let mut pooled: Vec<u128> = Vec::with_capacity(pooled_len);
        let per_query = report
            .per_query
            .iter()
            .zip(profiled)
            .map(|(eval, measured)| {
                pooled.extend(measured.samples_us.iter().copied());
                PerQueryProfile {
                    eval: eval.clone(),
                    latency: summarize(&measured.samples_us),
                }
            })
            .collect();
        Self {
            by_class: report.by_class(),
            overall: summarize(&pooled),
            per_query,
            report,
        }
    }

    /// Recall of the same run at a second, wider window (B.2 asks for
    /// Recall@20 AND @50). The caller must have fetched at least `depth`
    /// rows; a narrower fetch simply scores the window it has.
    #[must_use]
    pub fn recall_at(&self, case: &EvalCase, profiled: &[ProfiledQuery], depth: usize) -> f64 {
        let ranked_by_query: Vec<Vec<String>> =
            profiled.iter().map(|row| row.ranked.clone()).collect();
        EvalReport::score(case, &ranked_by_query, depth).avg_recall()
    }

    /// The `ranking-profile-v1.json` document (B.2 step 4). Deterministic:
    /// same input bytes, same output bytes.
    #[must_use]
    pub fn to_json(&self) -> String {
        let latency = |row: &LatencySummary| {
            serde_json::json!({
                "samples": row.samples,
                "min_us": row.min_us,
                "p50_us": row.p50_us,
                "p95_us": row.p95_us,
                "p99_us": row.p99_us,
                "max_us": row.max_us,
                "mean_us": row.mean_us,
            })
        };
        let document = serde_json::json!({
            "schema": "ranking-profile-v1",
            "k": self.report.k,
            "overall": {
                "precision": self.report.avg_precision(),
                "recall": self.report.avg_recall(),
                "mrr": self.report.avg_mrr(),
                "ndcg": self.report.avg_ndcg(),
                "latency": latency(&self.overall),
            },
            "classes": self
                .by_class
                .iter()
                .map(|row| {
                    serde_json::json!({
                        "class": row.class,
                        "queries": row.queries,
                        "precision": row.precision,
                        "recall": row.recall,
                        "mrr": row.mrr,
                        "ndcg": row.ndcg,
                    })
                })
                .collect::<Vec<_>>(),
            "queries": self
                .per_query
                .iter()
                .map(|row| {
                    serde_json::json!({
                        "query": row.eval.query,
                        "class": row.eval.class,
                        "returned": row.eval.ranked.len(),
                        "precision": row.eval.precision,
                        "recall": row.eval.recall,
                        "mrr": row.eval.mrr,
                        "ndcg": row.eval.ndcg,
                        "ranked": row.eval.ranked,
                        "latency": latency(&row.latency),
                    })
                })
                .collect::<Vec<_>>(),
        });
        document.to_string()
    }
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
            assert!(
                JUDGMENT_CLASSES.contains(&judgment.class),
                "undocumented judgment class {:?}: publish it as a constant",
                judgment.class
            );
            for path in judgment.relevant {
                let name = path.rsplit('/').next().expect("relevant has base");
                assert!(
                    names.contains(name),
                    "judgment {judgment:?} references unknown fixture {name}"
                );
            }
        }
        // Every published class must actually be exercised, or a class
        // silently stops being measured while still showing up as a constant.
        let used: HashSet<&str> = first.judgments.iter().map(|j| j.class).collect();
        for class in JUDGMENT_CLASSES {
            assert!(
                used.contains(class),
                "class {class:?} is published but never judged"
            );
        }
        assert_eq!(
            used.len(),
            JUDGMENT_CLASSES.len(),
            "no class may be missing: {used:?}"
        );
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
                class: CLASS_PARTIAL,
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

    #[test]
    fn percentile_covers_empty_single_and_every_rank_position() {
        assert_eq!(
            percentile(&[], 50.0),
            0,
            "nothing measured is 0, never a panic"
        );
        assert_eq!(
            percentile(&[42], 0.0),
            42,
            "one sample is its own percentile"
        );
        assert_eq!(percentile(&[42], 99.0), 42);
        // n = 5 ⇒ last index 4: index = round(pct / 100 × 4).
        let five = [10u128, 20, 30, 40, 50];
        assert_eq!(percentile(&five, 0.0), 10);
        assert_eq!(percentile(&five, 25.0), 20, "round(1.0) is index 1");
        assert_eq!(percentile(&five, 50.0), 30, "round(2.0) is index 2");
        assert_eq!(percentile(&five, 95.0), 50, "round(3.8) is index 4");
        assert_eq!(percentile(&five, 99.0), 50);
        assert_eq!(percentile(&five, 100.0), 50);
        // Out-of-range percentages clamp; they never index out of bounds.
        assert_eq!(percentile(&five, -5.0), 10, "negative clamps to the floor");
        assert_eq!(
            percentile(&five, 1_000.0),
            50,
            "absurd clamps to the ceiling"
        );
        // A float→integer cast saturates instead of wrapping, so a poisoned
        // percentage cannot become a wild index.
        assert_eq!(percentile(&five, f64::NAN), 10, "NaN casts to index 0");
        assert_eq!(percentile(&five, f64::INFINITY), 50);
        assert_eq!(percentile(&five, f64::NEG_INFINITY), 10);
        // Boundary±1 around a rounding tie: n = 11 ⇒ last index 10.
        let eleven: Vec<u128> = (0..11).collect();
        assert_eq!(percentile(&eleven, 24.0), 2, "round(2.4) is index 2");
        assert_eq!(
            percentile(&eleven, 25.0),
            3,
            "round(2.5) rounds half away from zero"
        );
        assert_eq!(percentile(&eleven, 26.0), 3, "round(2.6) is index 3");
    }

    #[test]
    fn summarize_sorts_and_never_wraps_the_mean() {
        assert_eq!(
            summarize(&[]),
            LatencySummary::NOTHING_MEASURED,
            "no samples is an honest zero, not a fast answer"
        );
        // Unsorted input must still yield the right min / max / percentiles.
        let three = summarize(&[30, 10, 20]);
        assert_eq!(three.samples, 3);
        assert_eq!(three.min_us, 10);
        assert_eq!(three.p50_us, 20);
        assert_eq!(three.p95_us, 30);
        assert_eq!(three.p99_us, 30);
        assert_eq!(three.max_us, 30);
        assert_eq!(three.mean_us, 20, "60 / 3");
        // One sample collapses every statistic onto itself.
        assert_eq!(
            summarize(&[7]),
            LatencySummary {
                samples: 1,
                min_us: 7,
                p50_us: 7,
                p95_us: 7,
                p99_us: 7,
                max_us: 7,
                mean_us: 7,
            }
        );
        // Pathological clock values: the sum saturates, so the mean is biased
        // low rather than wrapping into a plausible-looking fake number.
        let huge = summarize(&[u128::MAX, u128::MAX, 0]);
        assert_eq!(huge.min_us, 0);
        assert_eq!(huge.max_us, u128::MAX);
        assert_eq!(
            huge.mean_us,
            u128::MAX / 3,
            "saturated sum, never a wrapped mean"
        );
    }

    #[test]
    fn by_class_averages_each_class_in_deterministic_order() {
        let case = judgment_set_v1();
        let ranked: Vec<Vec<String>> = case
            .judgments
            .iter()
            .map(|j| j.relevant.iter().map(|p| (*p).to_owned()).collect())
            .collect();
        let report = EvalReport::score(&case, &ranked, 5);
        let classes = report.by_class();
        let queries: usize = classes.iter().map(|row| row.queries).sum();
        assert_eq!(
            queries,
            case.judgments.len(),
            "every query belongs to exactly one class"
        );
        let names: Vec<&str> = classes.iter().map(|row| row.class.as_str()).collect();
        assert!(
            names.windows(2).all(|pair| pair[0] <= pair[1]),
            "class rows must be name-ordered so runs diff cleanly: {names:?}"
        );
        assert_eq!(
            classes.len(),
            JUDGMENT_CLASSES.len(),
            "one row per published class: {names:?}"
        );
        assert!(
            classes
                .iter()
                .all(|row| row.recall == 1.0 && row.ndcg == 1.0),
            "a perfect ranking must score 1.0 in every class: {classes:?}"
        );
        // An empty report has no classes and divides nothing.
        let empty = EvalReport {
            k: 5,
            per_query: vec![],
        };
        assert!(empty.by_class().is_empty());
        // A single-row class averages exactly itself.
        let single = EvalReport {
            k: 1,
            per_query: vec![PerQueryEval {
                query: "q".into(),
                class: "only".into(),
                k: 1,
                ranked: vec!["a".into()],
                precision: 1.0,
                recall: 0.5,
                mrr: 1.0,
                ndcg: 0.5,
            }],
        };
        assert_eq!(
            single.by_class(),
            vec![ClassSummary {
                class: "only".into(),
                queries: 1,
                precision: 1.0,
                recall: 0.5,
                mrr: 1.0,
                ndcg: 0.5,
            }]
        );
    }

    #[test]
    fn ranking_profile_pairs_by_position_and_pools_only_measured_queries() {
        let case = judgment_set_v1();
        let profiled: Vec<ProfiledQuery> = case
            .judgments
            .iter()
            .enumerate()
            .map(|(index, judgment)| ProfiledQuery {
                query: judgment.query.to_owned(),
                ranked: judgment.relevant.iter().map(|p| (*p).to_owned()).collect(),
                samples_us: vec![
                    u128::try_from(index).expect("small") * 100 + 100,
                    u128::try_from(index).expect("small") * 200 + 200,
                ],
            })
            .collect();
        let profile = RankingProfile::build(&case, &profiled, 5);
        assert_eq!(profile.per_query.len(), case.judgments.len());
        for (row, judgment) in profile.per_query.iter().zip(&case.judgments) {
            assert_eq!(row.eval.query, judgment.query, "pairing must be positional");
            assert_eq!(row.eval.class, judgment.class, "class must carry through");
            assert_eq!(row.latency.samples, 2, "own samples only");
        }
        assert_eq!(
            profile.overall.samples,
            case.judgments.len() * 2,
            "pooled latency covers exactly the measured queries"
        );
        assert_eq!(profile.overall.min_us, 100);
        // (n-1)*200 + 200 = n*200; derived (not hardcoded) so growth of the
        // v1 judgment set cannot silently drift this boundary check.
        let max_expected = u128::try_from(case.judgments.len())
            .expect("small set")
            .saturating_mul(200);
        assert_eq!(profile.overall.max_us, max_expected);
        // A short measurement set truncates the report AND the sample pool:
        // unmeasured queries cannot leak latency into the profile.
        let short = RankingProfile::build(&case, &profiled[..2], 5);
        assert_eq!(short.per_query.len(), 2, "zip truncates, never misaligns");
        assert_eq!(short.overall.samples, 4);
        assert!(short.report.avg_recall() > 0.0);
        // Nothing measured at all: every section is an honest zero.
        let none = RankingProfile::build(&case, &[], 5);
        assert!(none.per_query.is_empty());
        assert!(none.by_class.is_empty());
        assert_eq!(none.overall, LatencySummary::NOTHING_MEASURED);
        assert_eq!(none.report.avg_recall(), 0.0);
    }

    #[test]
    fn recall_at_wider_window_never_misses_what_the_narrow_one_found() {
        let case = judgment_set_v1();
        // Two noise rows ahead of every relevant id: a narrow window finds
        // nothing, a wide one finds everything (max |relevant| here is 5).
        let profiled: Vec<ProfiledQuery> = case
            .judgments
            .iter()
            .map(|judgment| {
                let mut ranked: Vec<String> = vec!["noise-a".into(), "noise-b".into()];
                ranked.extend(judgment.relevant.iter().map(|p| (*p).to_owned()));
                ProfiledQuery {
                    query: judgment.query.to_owned(),
                    ranked,
                    samples_us: vec![10],
                }
            })
            .collect();
        let profile = RankingProfile::build(&case, &profiled, 2);
        assert_eq!(
            profile.report.avg_recall(),
            0.0,
            "everything ranks past k=2"
        );
        assert_eq!(profile.per_query[0].eval.k, 2, "window recorded per row");
        assert_eq!(
            profile.recall_at(&case, &profiled, 2),
            0.0,
            "the same window must give the same answer"
        );
        assert_eq!(
            profile.recall_at(&case, &profiled, 1),
            0.0,
            "narrower still finds nothing"
        );
        assert_eq!(
            profile.recall_at(&case, &profiled, 10),
            1.0,
            "a wider window finds every relevant id (B.2 Recall@20 vs @50)"
        );
        assert_eq!(
            profile.recall_at(&case, &[], 10),
            0.0,
            "no measurements is zero recall, not a panic"
        );
    }

    #[test]
    fn ranking_profile_json_is_deterministic_and_escaped() {
        let case = judgment_set_v1();
        let profiled: Vec<ProfiledQuery> = case
            .judgments
            .iter()
            .map(|judgment| ProfiledQuery {
                query: judgment.query.to_owned(),
                ranked: judgment.relevant.iter().map(|p| (*p).to_owned()).collect(),
                samples_us: vec![5, 6],
            })
            .collect();
        let profile = RankingProfile::build(&case, &profiled, 5);
        let text = profile.to_json();
        assert_eq!(
            text,
            profile.to_json(),
            "same input must produce same bytes"
        );
        let value: serde_json::Value = serde_json::from_str(&text).expect("valid json");
        assert_eq!(value["schema"], "ranking-profile-v1");
        assert_eq!(value["k"], serde_json::json!(5));
        assert_eq!(
            value["queries"].as_array().map(Vec::len),
            Some(case.judgments.len())
        );
        assert_eq!(
            value["classes"].as_array().map(Vec::len),
            Some(JUDGMENT_CLASSES.len())
        );
        assert_eq!(
            value["overall"]["latency"]["samples"],
            serde_json::json!(case.judgments.len() * 2)
        );
        assert_eq!(
            value["queries"][0]["ranked"].as_array().map(Vec::len),
            Some(3)
        );
        // Hostile query text (quote, backslash, newline, CJK) must survive the
        // escaping unchanged — the document is an audit artifact.
        let nasty_query = "a\"b\\c\n北京";
        let nasty = EvalCase {
            corpus: vec![],
            judgments: vec![Judgment {
                query: nasty_query,
                class: CLASS_CJK_NAME,
                relevant: &["x.txt"],
            }],
        };
        let nasty_profiled = vec![ProfiledQuery {
            query: nasty_query.to_owned(),
            ranked: vec!["x.txt".into()],
            samples_us: vec![1, 2],
        }];
        let nasty_json = RankingProfile::build(&nasty, &nasty_profiled, 3).to_json();
        let parsed: serde_json::Value = serde_json::from_str(&nasty_json).expect("escaped json");
        assert_eq!(
            parsed["queries"][0]["query"],
            serde_json::json!(nasty_query)
        );
        assert_eq!(
            parsed["queries"][0]["class"],
            serde_json::json!(CLASS_CJK_NAME)
        );
        assert_eq!(parsed["queries"][0]["returned"], serde_json::json!(1));
        assert_eq!(parsed["k"], serde_json::json!(3));
    }
}
