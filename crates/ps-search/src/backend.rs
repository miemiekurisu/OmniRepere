//! The frozen lexical SearchBackend surface (authority doc §20.1/§20.2).

use std::collections::HashMap;

use thiserror::Error;

use crate::{ObjectId, SegmentId};

/// Hard caps the contract enforces on every backend (resource bounds, doc §6).
pub const MAX_QUERY_LEN: usize = 4096;
pub const MAX_TOP_K: usize = 10_000;
pub const MAX_BATCH_OPS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LexicalField {
    Name,
    Path,
    Extension,
    Body,
    /// Hierarchical label (doc §71 Batch 4C): `chapter-2:初雪`, `scene-3`.
    /// Word-tokenized like Body; searched in the main clause.
    Section,
}

#[derive(Debug, Error)]
pub enum LexicalError {
    #[error("query too long: {0} > {MAX_QUERY_LEN}")]
    QueryTooLong(usize),
    #[error("top_k {0} exceeds MAX_TOP_K {MAX_TOP_K}")]
    TopKTooLarge(usize),
    #[error("batch of {0} ops exceeds MAX_BATCH_OPS {MAX_BATCH_OPS}")]
    BatchTooLarge(usize),
    #[error("lexical backend path not found: {0}")]
    NotFound(String),
    #[error("lexical backend data corrupted: {0}")]
    Corrupt(String),
    #[error("lexical backend version/schema mismatch: {0}")]
    VersionMismatch(String),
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

/// Field-weighted equality filter; all filters AND together.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldFilter {
    pub field: LexicalField,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct LexicalRequest {
    pub query: String,
    pub top_k: usize,
    /// Field boost map; unlisted fields default to boost 1.0.
    pub boosts: HashMap<LexicalField, f64>,
    pub filters: Vec<FieldFilter>,
}

#[derive(Debug, Clone)]
pub struct LexicalHit {
    pub object_id: ObjectId,
    /// Owning object for content-segment docs; identity for folding (§34).
    pub parent: Option<ObjectId>,
    pub score: f64,
    /// Fields whose text actually matched this hit.
    pub matched: Vec<LexicalField>,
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
#[derive(Debug, Clone)]
pub struct SearchStats {
    pub doc_count: u64,
    pub segment_count: u64,
    pub segments: Vec<SegmentId>,
    pub generation_id: u64,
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
