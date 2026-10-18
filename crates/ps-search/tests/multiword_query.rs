//! Space-separated multi-word retrieval contract (AGENTS.md 12.1 / 12.2).
//!
//! Two *different* semantics are pinned here on purpose, because the GUI probe
//! (`_tmp/scripts/GuiQueryProbe.ps1`) asserts exactly these shapes through the
//! live search box:
//!
//! * ASCII terms with `and_terms` — the shape `ps-engine` actually sends — are
//!   term-level AND plus a contiguous-phrase boost (doc v1.4 A.5.3): term order
//!   is irrelevant, every term is required, so one unknown term collapses the
//!   result set to nothing.
//! * CJK terms follow ADR-SEARCH-001 loose substring plus the A.5.4 bigram
//!   bonus, where the separator is *invisible* (`tokens.concat()` on Name/Path,
//!   the per-char phrase on Body).  So "季度 报告" equals "季度报告" and does
//!   NOT become an AND of 季度 and 报告.  Term-level AND for CJK is still
//!   eval-gated behind A.5.5, therefore this file documents the boundary
//!   instead of quietly pretending it is already AND.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ps_search::ObjectId;
use ps_search::backend::{
    IndexOp, LexicalError, LexicalField, LexicalRequest, SearchBackend, SearchDoc,
};
use ps_search::memory_backend::MemoryBackend;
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

fn doc(id: u64, name: &str, body: &str) -> SearchDoc {
    let mut fields = HashMap::new();
    fields.insert(LexicalField::Name, name.to_string());
    if !body.is_empty() {
        fields.insert(LexicalField::Body, body.to_string());
    }
    SearchDoc {
        object_id: ObjectId(id),
        parent_object_id: None,
        fields,
    }
}

fn request(query: &str, and_terms: bool) -> LexicalRequest {
    LexicalRequest {
        query: query.to_string(),
        top_k: 10,
        and_terms,
        ..Default::default()
    }
}

/// Upstream Windows commit race (ADR-SEARCH-002) fails about one commit in
/// twenty; retry bounded, mirroring the ingest-side warn-and-skip tolerance.
fn apply_tolerant<B: SearchBackend>(backend: &B, ops: &[IndexOp]) {
    for attempt in 0..3u8 {
        match backend.apply_batch(ops) {
            Ok(_) => return,
            Err(error) => assert!(attempt < 2, "apply_batch failed: {error:?}"),
        }
    }
}

fn corpus<B: SearchBackend>(backend: &B) {
    apply_tolerant(
        backend,
        &[
            IndexOp::Upsert(doc(1, "annual quarterly report.txt", "")),
            IndexOp::Upsert(doc(2, "annual report.txt", "")),
            // AND decoy: carries one term only, so it must stay out.
            IndexOp::Upsert(doc(3, "annual budget.txt", "")),
            // CJK: the two concepts adjacent ...
            IndexOp::Upsert(doc(10, "季度报告总结.docx", "")),
            // ... versus the same two concepts separated by other characters.
            IndexOp::Upsert(doc(11, "季度总结与报告.docx", "")),
            IndexOp::Upsert(doc(12, "季度计划.docx", "")),
        ],
    );
}

fn search<B: SearchBackend>(backend: &B, query: &str, and_terms: bool) -> Vec<u64> {
    backend
        .search(&request(query, and_terms))
        .unwrap_or_else(|error| panic!("search of {query:?} failed: {error:?}"))
        .hits
        .iter()
        .map(|hit| hit.object_id.0)
        .collect()
}

fn seeded<T: SearchBackend>(open: fn(&Path) -> Result<T, LexicalError>) -> T {
    let backend = open(&unique_test_dir("s-multiword")).expect("open backend");
    corpus(&backend);
    backend
}

fn sorted(mut ids: Vec<u64>) -> Vec<u64> {
    ids.sort_unstable();
    ids
}

/// The single contract body, run once per backend so the reference definition
/// and the production Tantivy candidate cannot drift apart.
fn verify_backend<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = seeded(open);

    // Separators alone are the zero-term case, on both query modes, and must
    // return nothing rather than "all docs" or an error.
    assert!(search(&backend, "   ", true).is_empty());
    assert!(search(&backend, " \t ", false).is_empty());

    // --- ASCII: A.5.3 term-level AND -------------------------------------
    let and = search(&backend, "annual report", true);
    assert!(
        and.contains(&1) && and.contains(&2),
        "AND must recall non-contiguous matches, got {and:?}"
    );
    assert!(
        !and.contains(&3),
        "AND must drop docs missing a term, got {and:?}"
    );
    assert!(
        and.first() == Some(&2),
        "contiguous phrase must outrank scattered terms, got {and:?}"
    );

    // AND-of-terms is order-insensitive: swapping terms may reorder, never
    // change, the candidate set.
    assert_eq!(
        sorted(and.clone()),
        sorted(search(&backend, "report annual", true)),
        "term order must not change the AND candidate set"
    );

    // One unknown term is decisive: this is what separates AND from OR and is
    // the same check the GUI probe runs against the live window.
    assert!(
        !search(&backend, "annual", true).is_empty(),
        "anchor term must be indexed for the exclusion check to mean anything"
    );
    assert!(
        search(&backend, "annual zqxvbnmq", true).is_empty(),
        "an unknown second term must not fall back to OR"
    );

    // Adding a term may only shrink the set.
    let anchor = sorted(search(&backend, "annual", true));
    for id in &and {
        assert!(
            anchor.contains(id),
            "AND set must stay inside the single-term set, {id} not in {anchor:?}"
        );
    }

    // --- CJK: ADR-SEARCH-001, the separator is invisible ------------------
    let split = "季度 报告";
    let contiguous = "季度报告";
    let split_ids = search(&backend, split, true);
    assert_eq!(
        sorted(split_ids.clone()),
        sorted(search(&backend, contiguous, true)),
        "CJK term-level AND is ASCII-only, so a space must be invisible"
    );
    assert!(
        split_ids.contains(&10),
        "adjacent CJK concepts must match, got {split_ids:?}"
    );

    let anchor_cjk = sorted(search(&backend, "季度", true));
    assert!(
        anchor_cjk.contains(&10) && anchor_cjk.contains(&11) && anchor_cjk.contains(&12),
        "the single CJK term must see every doc containing it, got {anchor_cjk:?}"
    );
    for id in &split_ids {
        assert!(
            anchor_cjk.contains(id),
            "a longer CJK query may only shrink below its first term, {id} not in {anchor_cjk:?}"
        );
    }

    // Documents the open gap: doc 11 holds 季度 and 报告 but not adjacent, so a
    // space-split CJK query does NOT find it.  When A.5.5 evaluation gates term
    // level AND for CJK, this assertion is the one to flip deliberately.
    assert!(
        !split_ids.contains(&11),
        "CJK term-level AND would change documented recall; update A.5.3 evidence first, got {split_ids:?}"
    );
}

#[test]
fn memory_backend_space_separated_multiword() {
    verify_backend(MemoryBackend::open);
}

#[test]
fn tantivy_backend_space_separated_multiword() {
    verify_backend(TantivyBackend::open);
}

#[test]
fn reference_and_production_backends_agree_on_space_separated_multiword() {
    let memory = seeded(MemoryBackend::open);
    let tantivy = seeded(TantivyBackend::open);
    for query in [
        "annual report",
        "report annual",
        "annual",
        "annual zqxvbnmq",
        "   ",
        "季度 报告",
        "季度报告",
        "季度",
    ] {
        let left = sorted(search(&memory, query, true));
        let right = sorted(search(&tantivy, query, true));
        assert_eq!(left, right, "backends disagree on {query:?}");
    }
}
