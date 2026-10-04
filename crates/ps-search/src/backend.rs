//! The frozen lexical SearchBackend surface (authority doc §20.1/§20.2).

use std::collections::HashMap;
use std::path::Path;

use thiserror::Error;

use crate::{ObjectId, SegmentId};

/// Hard caps the contract enforces on every backend (resource bounds, doc §6).
pub const MAX_QUERY_LEN: usize = 4096;
pub const MAX_TOP_K: usize = 10_000;
/// Max ops per `apply_batch`. Raised 10k -> 40k (UAT 2026-09-21): ingest
/// chunks are clamped to this value and each batch forces a Tantivy commit,
/// so the old 10k cap kept segments tiny (~800 docs) and 92% of written
/// bytes never survived to the final index. A larger batch grows fewer,
/// larger segments and cuts commit-driven write amplification.
pub const MAX_BATCH_OPS: usize = 40_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LexicalField {
    Name,
    Path,
    Extension,
    Body,
    /// Hierarchical label (doc §71 Batch 4C): `chapter-2:初雪`, `scene-3`.
    /// Word-tokenized like Body; searched in the main clause.
    Section,
    /// OCR-derived text (photo OCR / scanned-PDF OCR, ADR-MODEL-002):
    /// indexed in its own field so evidence can label matches "OCR"
    /// (doc §11.2/§32) instead of the misleading generic "body".
    Ocr,
    /// Filter-only existence tags (`"1"`); never searched or scored.
    SourceOcr,
    SourceAsr,
    SourceImageSemantic,
}

#[derive(Debug, Error)]
pub enum LexicalError {
    #[error("query too long: {0} > {MAX_QUERY_LEN}")]
    QueryTooLong(usize),
    #[error("top_k {0} exceeds MAX_TOP_K {MAX_TOP_K}")]
    TopKTooLarge(usize),
    #[error("batch of {0} ops exceeds MAX_BATCH_OPS {MAX_BATCH_OPS}")]
    BatchTooLarge(usize),
    #[error(
        "filter expression has {0} nodes, exceeds MAX_FILTER_EXPR_NODES {MAX_FILTER_EXPR_NODES}"
    )]
    FilterExprTooLarge(usize),
    #[error("filter expression contains an empty ALL/ANY group")]
    EmptyFilterGroup,
    #[error("lexical backend path not found: {0}")]
    NotFound(String),
    #[error("lexical backend data corrupted: {0}")]
    Corrupt(String),
    #[error("lexical backend version/schema mismatch: {0}")]
    VersionMismatch(String),
    #[error("query cancelled before the channel started (doc §38.2)")]
    Cancelled,
    #[error("backend error: {0}")]
    Backend(String),
}

pub type LexicalResult<T> = std::result::Result<T, LexicalError>;

/// One searchable document snapshot: upsert replaces the whole doc.
///
/// `object_id` is the doc's own stable identity; for content-segment docs
/// `parent_object_id` records the owning file/business object so hits fold
/// back to it (doc §35.2). `None` means the doc is its own object.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchDoc {
    pub object_id: ObjectId,
    pub parent_object_id: Option<ObjectId>,
    pub fields: HashMap<LexicalField, String>,
}

impl SearchDoc {
    pub fn new(object_id: ObjectId, fields: HashMap<LexicalField, String>) -> Self {
        Self {
            object_id,
            parent_object_id: None,
            fields,
        }
    }
}

#[derive(Debug, Clone)]
pub enum IndexOp {
    /// Delete-then-add replaces the document atomically at read level.
    Upsert(SearchDoc),
    Delete(ObjectId),
}

/// Field-weighted equality filter; all filters AND together. `prefix`
/// switches the filter to directory-prefix semantics (doc §17.1 所在位置):
/// the value is normalized to a directory boundary before matching, so
/// `D:\Pictures\sub` matches every file below it but never the sibling
/// `D:\Pictures\sub2`.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldFilter {
    pub field: LexicalField,
    pub value: String,
    /// True = directory-prefix match instead of exact term equality.
    pub prefix: bool,
    /// True = retain docs that fail the predicate. Only prefix predicates
    /// support negation in the first boolean slice.
    pub negated: bool,
}

impl FieldFilter {
    /// Exact single-term equality (extension / raw field filters).
    pub fn exact(field: LexicalField, value: impl Into<String>) -> Self {
        Self {
            field,
            value: value.into(),
            prefix: false,
            negated: false,
        }
    }

    /// Directory-prefix semantics (doc §17.1).
    pub fn path_prefix(value: impl Into<String>) -> Self {
        Self {
            field: LexicalField::Path,
            value: value.into(),
            prefix: true,
            negated: false,
        }
    }

    /// Inverted directory-prefix semantics (doc §17.1).
    pub fn not_path_prefix(value: impl Into<String>) -> Self {
        Self {
            field: LexicalField::Path,
            value: value.into(),
            prefix: true,
            negated: true,
        }
    }
}

/// Canonical raw-path form for directory-prefix filtering (doc §17.1):
/// trailing separators trimmed, both separator styles folded to the
/// platform separator, and on Windows ASCII-lowercased so the term
/// dictionary stays case-insensitive like the filesystem. Filter
/// application appends the platform separator to enforce the directory
/// boundary (`sub` must not claim sibling `sub2`).
///
/// On Windows, verbatim `\\?\` prefixes (returned by `canonicalize`,
/// `GetFinalPathNameByHandle`, ...) are stripped so a user-typed prefix
/// and an index term produced from a cleaned display path compare equal;
/// `\\?\UNC\` maps back to the `\\server\share` form.
pub fn normalize_raw_path(path: &str) -> String {
    let stripped = {
        #[cfg(windows)]
        {
            if let Some(rest) = path.strip_prefix("\\\\?\\UNC\\") {
                format!("\\\\{rest}")
            } else if let Some(rest) = path.strip_prefix("\\\\?\\") {
                rest.to_owned()
            } else {
                path.to_owned()
            }
        }
        #[cfg(not(windows))]
        {
            path
        }
    };
    let normalized = ps_fs::lexical_normalize(Path::new(stripped.trim_end_matches(['/', '\\'])));
    let normalized_text = normalized.to_string_lossy();
    let trimmed = normalized_text.trim_end_matches(['/', '\\']);
    let sep = std::path::MAIN_SEPARATOR.to_string();
    let mut out = trimmed.replace(['/', '\\'], &sep);
    #[cfg(windows)]
    {
        out.make_ascii_lowercase();
    }
    out
}

#[derive(Debug, Clone)]
pub struct LexicalRequest {
    pub query: String,
    pub top_k: usize,
    /// Field boost map; unlisted fields default to boost 1.0.
    pub boosts: HashMap<LexicalField, f64>,
    /// Boolean filter expression for Advanced Builder. `filters` remains flat
    /// AND-compatible path; when both are present they are ANDed.
    pub filter_expr: Option<FilterExpr>,
    pub filters: Vec<FieldFilter>,
    /// A.5.3 (doc 附录 A.5.3): for all-ASCII multi-token queries, turn each
    /// field clause into AND-of-terms (every token must match) plus a
    /// phrase/proximity boost on the contiguous window. Off by default;
    /// eval-gated before promotion.
    pub and_terms: bool,
}

/// A.5.3 phrase/proximity boost folded into the AND-of-terms clause: a
/// contiguous-token match is boosted above the bare term-AND floor, giving
/// the precision ladder the binary phrase previously lacked. Single
/// tunable constant, shared by both backends (doc 附录 A.5.3).
pub(crate) const AND_TERMS_PHRASE_BOOST: f64 = 2.0;

/// A.5.4 combined-CJK-bigram precision bonus: a multi-character CJK query
/// that misses the contiguous phrase still ranks above a CJK doc sharing no
/// bigram, scaled by how many query bigrams the doc contains. Mirrored in both
/// backends (tantivy: bigram `Should` clauses; memory: proportional bonus) so
/// ranking direction agrees without changing match/no-match (doc 附录 A.5.4).
pub(crate) const CJK_BIGRAM_BONUS: f64 = 0.5;

/// §37.3 fuzzy fallback is keyboard-typo tolerance, so only ASCII word
/// tokens are eligible. `tokenize` emits one token per CJK character, and
/// edit distance 1 against a single character is satisfied by every other
/// character in the corpus (byte-level in tantivy, character-level in the
/// reference backend), so a CJK query that legitimately has no match would
/// otherwise resurrect the whole index through the fallback. CJK recall
/// lives in the A.5.4 unigram+bigram plane, not in fuzzy. One policy, both
/// backends (doc 附录 A.5.4).
pub(crate) fn fuzzy_eligible(token: &str) -> bool {
    token.is_ascii()
}

#[derive(Debug, Clone)]
pub struct LexicalHit {
    pub object_id: ObjectId,
    /// Owning object for content-segment docs; identity for folding (§34).
    pub parent: Option<ObjectId>,
    pub score: f64,
    /// Fields whose text actually matched this hit.
    pub matched: Vec<LexicalField>,
    /// The 4C section label of a content-segment doc (`page-17`,
    /// `chapter-2:初雪`) when the backing index stored one. `None` for
    /// object-plane hits and pre-stored-section indexes — the engine then
    /// simply omits the hit-page/§18.3 anchor line. Display only; identity
    /// stays `object_id`.
    pub section: Option<String>,
    /// Display projection from stored fields (engine best effort; identity
    /// is `object_id`, these strings are never used as identity, doc §34).
    pub name: String,
    pub path: String,
}

/// Result contract: `hits.len() <= top_k`, weakly descending by score.
#[derive(Debug, Clone)]
pub struct LexicalTopK {
    /// Query generation marker (§34.1); stale results are detectable.
    pub generation_id: u64,
    pub hits: Vec<LexicalHit>,
}

impl LexicalRequest {
    /// Validates the bounded-resource invariants every backend must uphold.
    pub fn validate(&self) -> LexicalResult<()> {
        if self.top_k > MAX_TOP_K {
            return Err(LexicalError::TopKTooLarge(self.top_k));
        }
        if self.query.len() > MAX_QUERY_LEN {
            return Err(LexicalError::QueryTooLong(self.query.len()));
        }
        if let Some(expression) = &self.filter_expr {
            expression.validate()?;
        }
        Ok(())
    }
}

/// Hard node ceiling for a persisted/searchable expression. 64 nodes keep
/// every backend walk, IPC payload, and GUI condition group strictly bounded.
pub const MAX_FILTER_EXPR_NODES: usize = 64;

/// Bounded Boolean AST over [`FieldFilter`]. `All` and `Any` require at
/// least one child; `Not` is not meant as a match-all root by itself, and
/// backends combine it with the lexical query before use.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterExpr {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Leaf(FieldFilter),
}

impl FilterExpr {
    pub fn leaf(filter: FieldFilter) -> Self {
        Self::Leaf(filter)
    }

    pub fn node_count(&self) -> usize {
        let mut nodes = 0usize;
        let mut pending = Vec::with_capacity(MAX_FILTER_EXPR_NODES);
        pending.push(std::slice::from_ref(self));
        while let Some(group) = pending.pop() {
            for expression in group {
                nodes = nodes.saturating_add(1);
                match expression {
                    Self::Leaf(_) => {}
                    Self::Not(child) => pending.push(std::slice::from_ref(child)),
                    Self::All(children) | Self::Any(children) => {
                        if !children.is_empty() {
                            pending.push(children);
                        }
                    }
                }
            }
            if pending.len() >= MAX_FILTER_EXPR_NODES {
                return usize::MAX;
            }
        }
        nodes
    }

    pub fn validate(&self) -> LexicalResult<()> {
        let mut nodes = 0usize;
        let mut pending = Vec::with_capacity(MAX_FILTER_EXPR_NODES);
        pending.push(std::slice::from_ref(self));
        while let Some(group) = pending.pop() {
            for expression in group {
                nodes = nodes
                    .checked_add(1)
                    .ok_or(LexicalError::FilterExprTooLarge(usize::MAX))?;
                if nodes > MAX_FILTER_EXPR_NODES {
                    return Err(LexicalError::FilterExprTooLarge(nodes));
                }
                match expression {
                    Self::Leaf(_) => {}
                    Self::Not(child) => pending.push(std::slice::from_ref(child)),
                    Self::All(children) | Self::Any(children) => {
                        if children.is_empty() {
                            return Err(LexicalError::EmptyFilterGroup);
                        }
                        pending.push(children);
                    }
                }
            }
            if pending.len() >= MAX_FILTER_EXPR_NODES {
                return Err(LexicalError::FilterExprTooLarge(MAX_FILTER_EXPR_NODES));
            }
        }
        Ok(())
    }
}

/// Opaque durable commit point returned by `apply_batch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitToken(u64);

impl CommitToken {
    pub fn new(value: u64) -> Self {
        Self(value)
    }
    #[must_use]
    pub fn value(&self) -> u64 {
        self.0
    }
}

/// Merge/compaction concurrency budget (caller-owned, doc §35).
#[derive(Debug, Clone, Copy)]
pub struct CompactBudget {
    pub max_merge_bytes: u64,
    pub max_cpu_ms: Option<u64>,
}

/// Mirror of engine state for the business layer; never engine-private types.
#[derive(Debug, Clone, Default)]
pub struct SearchStats {
    pub doc_count: u64,
    pub segment_count: u64,
    pub segments: Vec<SegmentId>,
    pub generation_id: u64,
    /// Cumulative merge telemetry (doc §38C.1): counted across every
    /// `compact()` merge this backend process has completed. Backends
    /// without a merge path (memory mirror, read-only mirror) report all
    /// zeros. Counters saturate at `u64::MAX` (see [`crate::merge_meter`]).
    pub merge_runs: u64,
    pub merge_input_segments: u64,
    pub merge_input_docs: u64,
    pub merge_output_docs: u64,
    pub merge_elapsed_ms: u64,
    pub merge_output_bytes: u64,
}

/// Contract surface every production or reference backend implements
/// (authority doc §20.1). Engine types never leak (§20.2 stable IDs).
pub trait SearchBackend: Send + Sync {
    /// Opens (or creates) a backend at `dir`. Single opener per directory;
    /// redb-style cross-process locking is each engine's responsibility.
    fn open(dir: &std::path::Path) -> LexicalResult<Self>
    where
        Self: Sized;

    /// Durably applies an atomic batch (all-or-nothing visibility).
    fn apply_batch(&self, ops: &[IndexOp]) -> LexicalResult<CommitToken>;

    /// Ordered Top-K lexical query; bounded by request caps.
    fn search(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK>;

    /// Bounded fuzzy fallback (doc §37.3): the ENGINE calls this ONLY when
    /// a normal search returned zero hits. Hard limits — edit distance,
    /// expanded terms, candidate Top-K, searched fields, deadline — are
    /// each backend's own bounded policy. Default degrades to normal search
    /// (a backend without a fuzzy policy must never broaden matches).
    fn search_fuzzy(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        self.search(request)
    }

    /// Single point lookup by stable id (display-projection backfill for
    /// non-lexical lanes such as the vector fusion). Bounded: one doc or
    /// `None`; segment docs return their stored fields + parent id.
    fn get(&self, object_id: ObjectId) -> LexicalResult<Option<SearchDoc>>;

    /// Re-loads committed state after external generation switch.
    fn reload(&self) -> LexicalResult<()>;

    /// Background-friendly compaction within the given budget.
    fn compact(&self, budget: CompactBudget) -> LexicalResult<()>;

    fn stats(&self) -> LexicalResult<SearchStats>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn normalize_raw_path_folds_separators_and_lowercases_on_windows() {
        let sep = std::path::MAIN_SEPARATOR;
        let expected = format!("d:{sep}pictures{sep}sub");
        assert_eq!(normalize_raw_path("D:/Pictures/sub/"), expected);
        assert_eq!(normalize_raw_path("D:\\Pictures\\sub\\"), expected);
        // Verbatim prefixes (canonicalize / GetFinalPathNameByHandle) are
        // stripped so they compare equal to cleaned display paths.
        assert_eq!(normalize_raw_path("\\\\?\\D:/Pictures/sub/"), expected);
        let unc = format!("\\\\server{sep}share");
        assert_eq!(normalize_raw_path("\\\\?\\UNC\\server\\share"), unc);
        // Empty and separator-only inputs stay safe (no panic, no absurd
        // growth): the caller guards meaningful prefixes upstream.
        assert_eq!(normalize_raw_path(""), "");
        assert_eq!(normalize_raw_path("/"), "");
    }

    #[test]
    fn normalize_raw_path_resolves_dot_segments_lexically() {
        let sep = std::path::MAIN_SEPARATOR;
        let expected = format!("d:{sep}pictures{sep}sub");
        assert_eq!(normalize_raw_path("D:/Pictures/other/../sub"), expected);
        assert_eq!(normalize_raw_path("D:/Pictures/./sub"), expected);
        assert_eq!(
            normalize_raw_path(&format!("D:/Pictures{sep}sub{sep}..")),
            format!("d:{sep}pictures")
        );
    }

    struct DefaultFuzzyBackend;

    impl SearchBackend for DefaultFuzzyBackend {
        fn open(_dir: &Path) -> LexicalResult<Self> {
            Ok(Self)
        }

        fn apply_batch(&self, ops: &[IndexOp]) -> LexicalResult<CommitToken> {
            Ok(CommitToken::new(ops.len() as u64))
        }

        fn search(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
            Ok(LexicalTopK {
                generation_id: 7,
                hits: vec![LexicalHit {
                    object_id: ObjectId(1),
                    parent: None,
                    score: 1.0,
                    matched: vec![LexicalField::Name],
                    section: None,
                    name: request.query.clone(),
                    path: "/default-fuzzy".into(),
                }],
            })
        }

        fn get(&self, _object_id: ObjectId) -> LexicalResult<Option<SearchDoc>> {
            Ok(None)
        }

        fn reload(&self) -> LexicalResult<()> {
            Ok(())
        }

        fn compact(&self, _budget: CompactBudget) -> LexicalResult<()> {
            Ok(())
        }

        fn stats(&self) -> LexicalResult<SearchStats> {
            Ok(SearchStats {
                doc_count: 1,
                ..SearchStats::default()
            })
        }
    }

    #[test]
    fn search_doc_new_has_no_parent_by_default() {
        let mut fields = HashMap::new();
        fields.insert(LexicalField::Name, "note".into());
        let doc = SearchDoc::new(ObjectId(9), fields.clone());

        assert_eq!(doc.object_id, ObjectId(9));
        assert_eq!(doc.parent_object_id, None);
        assert_eq!(doc.fields, fields);
    }

    #[test]
    fn commit_token_roundtrips_value() {
        let token = CommitToken::new(u64::MAX);
        assert_eq!(token.value(), u64::MAX);
    }

    #[test]
    fn request_validate_covers_top_k_and_query_boundaries() {
        let request = LexicalRequest {
            query: "x".repeat(MAX_QUERY_LEN),
            top_k: MAX_TOP_K,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
        };
        assert!(request.validate().is_ok());

        let too_long = LexicalRequest {
            query: "x".repeat(MAX_QUERY_LEN + 1),
            and_terms: false,
            ..request.clone()
        };
        assert!(
            matches!(
                too_long.validate(),
                Err(LexicalError::QueryTooLong(length)) if length == MAX_QUERY_LEN + 1
            ),
            "query length above MAX_QUERY_LEN must be rejected"
        );

        let too_many = LexicalRequest {
            top_k: MAX_TOP_K + 1,
            and_terms: false,
            ..request
        };
        assert!(
            matches!(
                too_many.validate(),
                Err(LexicalError::TopKTooLarge(top_k)) if top_k == MAX_TOP_K + 1
            ),
            "top_k above MAX_TOP_K must be rejected"
        );
    }

    #[test]
    fn lexical_error_display_is_user_facing() {
        assert_eq!(
            LexicalError::QueryTooLong(MAX_QUERY_LEN + 1).to_string(),
            format!("query too long: {} > {MAX_QUERY_LEN}", MAX_QUERY_LEN + 1)
        );
        assert_eq!(
            LexicalError::TopKTooLarge(MAX_TOP_K + 1).to_string(),
            format!("top_k {} exceeds MAX_TOP_K {MAX_TOP_K}", MAX_TOP_K + 1)
        );
        assert_eq!(
            LexicalError::BatchTooLarge(MAX_BATCH_OPS + 1).to_string(),
            format!(
                "batch of {} ops exceeds MAX_BATCH_OPS {MAX_BATCH_OPS}",
                MAX_BATCH_OPS + 1
            )
        );
        assert_eq!(
            LexicalError::NotFound("/missing".into()).to_string(),
            "lexical backend path not found: /missing"
        );
        assert_eq!(
            LexicalError::Corrupt("bad meta".into()).to_string(),
            "lexical backend data corrupted: bad meta"
        );
        assert_eq!(
            LexicalError::VersionMismatch("schema 2".into()).to_string(),
            "lexical backend version/schema mismatch: schema 2"
        );
        assert_eq!(
            LexicalError::Backend("poisoned".into()).to_string(),
            "backend error: poisoned"
        );
    }

    #[test]
    fn default_fuzzy_degrades_to_exact_search() {
        let request = LexicalRequest {
            query: "note".into(),
            top_k: 10,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
        };

        let exact = DefaultFuzzyBackend.search(&request).unwrap();
        let fuzzy = DefaultFuzzyBackend.search_fuzzy(&request).unwrap();
        assert_eq!(exact.generation_id, fuzzy.generation_id);
        assert_eq!(exact.hits.len(), 1);
        assert_eq!(fuzzy.hits[0].name, "note");
    }

    #[test]
    fn filter_expr_validation_rejects_empty_and_oversized_groups() {
        let empty = FilterExpr::Any(Vec::new());
        assert!(matches!(
            empty.validate(),
            Err(LexicalError::EmptyFilterGroup)
        ));

        let oversized = (0..MAX_FILTER_EXPR_NODES)
            .fold(FilterExpr::All(Vec::new()), |expression, _| {
                FilterExpr::All(vec![expression])
            });
        assert!(matches!(
            oversized.validate(),
            Err(LexicalError::FilterExprTooLarge(nodes)) if nodes > MAX_FILTER_EXPR_NODES
        ));

        let bounded = FilterExpr::All(vec![
            FilterExpr::Any(vec![FilterExpr::leaf(FieldFilter::exact(
                LexicalField::Extension,
                "jpg",
            ))]),
            FilterExpr::Not(Box::new(FilterExpr::leaf(FieldFilter::path_prefix(
                "D:/Archive",
            )))),
        ]);
        assert_eq!(bounded.node_count(), 5);
        assert!(bounded.validate().is_ok());
    }
}
