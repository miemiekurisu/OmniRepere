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
//! * A space is AND for CJK too, matching Everything and Listary: a query is
//!   split on whitespace first, then each whitespace-delimited term is
//!   matched with its own contiguous-character rule on the CJK plane. So
//!   "季度 报告" finds both the adjacent and the separated document, while
//!   the single word "季度报告" stays one contiguous phrase.
//! * Explicit syntax follows Everything: `|` is OR (binding tighter than the
//!   implicit space-AND), `-term` / `!term` excludes, and `"..."` pins a
//!   contiguous phrase. Listary v7 documents the same space-AND and `-` form.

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
            // OR-only operands: neither carries "annual".
            IndexOp::Upsert(doc(4, "budget.txt", "")),
            IndexOp::Upsert(doc(5, "report.txt", "")),
            // Cross-field AND: the two terms live in different fields.
            IndexOp::Upsert(doc(6, "annual summary.txt", "the report covers Q3")),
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

    // --- CJK: a space is AND, a single word stays contiguous --------------
    let split = "季度 报告";
    let contiguous = "季度报告";
    let split_ids = sorted(search(&backend, split, true));
    assert!(
        split_ids.contains(&10) && split_ids.contains(&11),
        "space-separated CJK concepts are an AND, got {split_ids:?}"
    );
    assert!(
        !split_ids.contains(&12),
        "an AND must drop the doc missing one CJK term, got {split_ids:?}"
    );
    assert_eq!(
        sorted(search(&backend, contiguous, true)),
        vec![10],
        "a single CJK word is one contiguous phrase, not a bag of characters"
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

    // --- explicit syntax: Everything-compatible --------------------------
    let or = sorted(search(&backend, "annual|budget", true));
    assert_eq!(
        or,
        vec![1, 2, 3, 4, 6],
        "`|` must union both operands, got {or:?}"
    );

    let excluded = sorted(search(&backend, "annual -budget", true));
    assert_eq!(
        excluded,
        vec![1, 2, 6],
        "`-term` must exclude the budget doc, got {excluded:?}"
    );
    assert_eq!(
        sorted(search(&backend, "annual !budget", true)),
        excluded,
        "`!term` is the second Everything negation spelling"
    );

    let phrase = sorted(search(&backend, "\"annual report\"", true));
    assert_eq!(
        phrase,
        vec![2],
        "quoted phrase requires adjacency, got {phrase:?}"
    );

    // A quoted single token is a one-term phrase. tantivy's
    // `PhraseQuery::new` asserts `terms.len() > 1`, so `"activity"` used to
    // panic the query worker and surface only as an 800 ms deadline expiry.
    // It must degrade to the plain word match instead.
    for word in ["annual", "report"] {
        let quoted = format!("\"{word}\"");
        assert_eq!(
            sorted(search(&backend, &quoted, true)),
            sorted(search(&backend, word, true)),
            "{quoted} must equal the bare single term"
        );
    }

    // A CJK run is one word token in the name/path word field, so a quoted
    // CJK phrase has to reach the substring n-gram field instead of dying on
    // a per-character phrase. `"季度报告"` must therefore behave like the
    // unquoted contiguous form: doc 10 only, never doc 11's separated text.
    assert_eq!(
        sorted(search(&backend, "\"季度报告\"", true)),
        vec![10],
        "a quoted CJK phrase must match the contiguous filename"
    );

    // A lone hanzi sits below MIN_NGRAM, and `ps_simple` keeps a CJK run as
    // one word token, so it used to be unreachable on the name/path plane.
    // It is now answered by word-field substring containment (tantivy
    // RegexQuery, memory `contains`), quoted or not: all three 季 names hit.
    assert_eq!(
        sorted(search(&backend, "\"季\"", true)),
        vec![10, 11, 12],
        "a single CJK character must match filenames containing it"
    );
    assert_eq!(
        sorted(search(&backend, "季", true)),
        vec![10, 11, 12],
        "the unquoted single hanzi must match the same docs as the quoted form"
    );

    // An empty quoted phrase has no term to match; the lexer rejects it
    // rather than compiling an empty PhraseQuery.
    assert!(
        backend.search(&request("\"\"", true)).is_err(),
        "an empty quoted phrase must be a syntax error"
    );

    // Everything: OR binds tighter than the implicit AND.
    // `budget|report annual` == (budget OR report) AND annual -> no doc 4.
    let precedence = sorted(search(&backend, "budget|report annual", true));
    assert!(
        precedence.contains(&1) && precedence.contains(&2) && precedence.contains(&3),
        "OR-then-AND must keep the annual docs, got {precedence:?}"
    );
    assert!(
        !precedence.contains(&4) && !precedence.contains(&5),
        "OR binds tighter than AND, so the bare operands must not survive, got {precedence:?}"
    );

    // Cross-field AND: name says annual, body says report.
    let cross = sorted(search(&backend, "annual report", true));
    assert!(
        cross.contains(&6),
        "a term may be satisfied by any field, got {cross:?}"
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
        "annual|budget",
        "annual -budget",
        "annual !budget",
        "\"annual report\"",
        "\"annual\"",
        "\"report\"",
        "budget|report annual",
        "annual|",
        "-annual",
        "季度 报告",
        "季度报告",
        "季度",
    ] {
        let left = memory.search(&request(query, true));
        let right = tantivy.search(&request(query, true));
        match (left, right) {
            (Ok(left), Ok(right)) => assert_eq!(
                sorted(left.hits.iter().map(|hit| hit.object_id.0).collect()),
                sorted(right.hits.iter().map(|hit| hit.object_id.0).collect()),
                "backends disagree on {query:?}"
            ),
            (Err(left), Err(right)) => assert_eq!(
                std::mem::discriminant(&left),
                std::mem::discriminant(&right),
                "backends disagree on the error kind for {query:?}: {left:?} vs {right:?}"
            ),
            (left, right) => {
                panic!("backends disagree on success for {query:?}: {left:?} / {right:?}")
            }
        }
    }
}
