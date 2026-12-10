//! Regression guard for a tempting but unsafe index-size optimisation.
//!
//! Content-segment documents copy the owning file's Name/Path so a query term
//! may be satisfied by the file name while another term is satisfied by the
//! segment body.  Multi-token AND is compiled per document (`QueryExpr::And`
//! becomes `Occur::Must` children), so dropping the copied n-grams from every
//! segment but the first makes the two terms land on different documents and
//! silently loses the parent file.
//!
//! Keep this corpus small and deterministic: it is the counter-example that
//! blocks "one n-gram copy per parent" and "remove content name_n/path_n"
//! without a parent-level conjunction redesign.

use std::collections::HashMap;
use std::path::PathBuf;

use ps_search::ObjectId;
use ps_search::backend::{IndexOp, LexicalField, LexicalRequest, SearchBackend, SearchDoc};
use ps_search::tantivy_backend::TantivyBackend;

fn unique_test_dir(name: &str) -> PathBuf {
    let run = format!(
        "{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is before the unix epoch")
            .subsec_nanos()
    );
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-search")
        .join(run);
    std::fs::create_dir_all(&dir).expect("create _tmp test dir");
    dir
}

fn segment(id: u64, parent: u64, body: &str) -> SearchDoc {
    let mut fields = HashMap::new();
    // Deliberately one long word token: `annual` and `nnua` are only reachable
    // through the n-gram flank, never through the word field.
    fields.insert(LexicalField::Name, "annualsummary.txt".to_string());
    fields.insert(LexicalField::Path, "D:/docs/annualsummary.txt".to_string());
    fields.insert(LexicalField::Extension, "txt".to_string());
    fields.insert(LexicalField::Body, body.to_string());
    SearchDoc {
        object_id: ObjectId(id),
        parent_object_id: Some(ObjectId(parent)),
        fields,
    }
}

fn request(query: &str) -> LexicalRequest {
    LexicalRequest {
        query: query.to_string(),
        top_k: 10,
        and_terms: true,
        ..Default::default()
    }
}

fn search(backend: &TantivyBackend, query: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = backend
        .search(&request(query))
        .unwrap_or_else(|error| panic!("search of {query:?} failed: {error:?}"))
        .hits
        .iter()
        .map(|hit| hit.object_id.0)
        .collect();
    ids.sort_unstable();
    ids
}

#[test]
fn content_segment_name_ngram_is_required_for_cross_field_and() {
    let backend = TantivyBackend::open(&unique_test_dir("content-segment-cross-field-and"))
        .expect("open backend");
    backend
        .apply_batch(&[
            // Segment 0 owns the file name but its body lacks "report".
            IndexOp::Upsert(segment(1, 100, "Q3 numbers only")),
            // Segment 1 owns "report"; only the copied name n-gram can satisfy
            // "annual" in the same document.
            IndexOp::Upsert(segment(2, 100, "the report covers Q3")),
        ])
        .expect("content batch");

    // The single-term shape proves both segments carry the full name n-gram.
    assert_eq!(search(&backend, "annual"), vec![1, 2]);
    assert_eq!(search(&backend, "report"), vec![2]);

    // Cross-field AND: "annual" from Name and "report" from Body must meet on
    // segment 1. If a future change keeps the n-gram only on segment 0, this
    // becomes empty and the owning file disappears from the content plane.
    assert_eq!(
        search(&backend, "annual report"),
        vec![2],
        "the body-report segment must still satisfy the name term"
    );

    // "nnua" is a pure substring (the word token is `annualsummary`), so this
    // pins the n-gram flank itself rather than a whole-token fallback.
    assert_eq!(
        search(&backend, "nnua report"),
        vec![2],
        "a name substring must combine with a body term on the same segment"
    );
}
