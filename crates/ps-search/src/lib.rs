//! SearchBackend contract crate (authority doc §19-§22, Batch 0D).
//!
//! Business layers only see the trait and its request/response types; engine
//! details (Tantivy/Xapian/Groonga) stay behind Batch 0E's bake-off. This
//! crate freezes the lexical surface: stable IDs, index ops, Top-K results,
//! commit tokens, generation directory layout and the TextStore interface.

pub mod backend;
pub mod coordinator;
pub mod deadline;
pub mod generation;
pub mod memory_backend;
pub mod merge_meter;
pub mod query_expr;
pub mod tantivy_backend;
pub mod textstore;
pub mod textstore_file;
pub mod thread_budget;

pub use backend::{
    CommitToken, CompactBudget, IndexOp, LexicalError, LexicalField, LexicalHit, LexicalRequest,
    LexicalResult, LexicalTopK, MAX_BATCH_OPS, MAX_QUERY_LEN, MAX_TOP_K, SearchBackend, SearchDoc,
    SearchStats,
};
pub use coordinator::{QueryCoordinator, QueryGovernor};
pub use generation::{GenerationKind, GenerationLayout};
pub use query_expr::{MAX_QUERY_NODES, ParsedQuery, QueryExpr, parse_query};
pub use tantivy_backend::TantivyBackend;
pub use textstore::{InMemoryTextStore, TextStore};
pub use textstore_file::FileTextStore;

/// Stable business-facing identity of a searchable file/object.
///
/// Engine-internal DocIds are segment-local and never cross this boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId(pub u64);

/// Stable identity of a content extraction (a file may hold several).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentId(pub u64);

/// Identity of one immutable engine segment (engine-vocabulary only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SegmentId(pub u64);

#[must_use]
pub fn object_id_key(value: ObjectId) -> [u8; 8] {
    value.0.to_be_bytes()
}

#[must_use]
pub fn content_id_key(value: ContentId) -> [u8; 8] {
    value.0.to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_key_preserves_order() {
        assert!(object_id_key(ObjectId(0)) < object_id_key(ObjectId(1)));
        assert!(object_id_key(ObjectId(9)) < object_id_key(ObjectId(10)));
        assert!(object_id_key(ObjectId(u64::MAX - 1)) < object_id_key(ObjectId(u64::MAX)));
        assert!(content_id_key(ContentId(0)) < content_id_key(ContentId(1)));
    }
}
