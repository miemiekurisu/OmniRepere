//! §37.3 bounded fuzzy fallback: per-backend contract that a near miss is
//! recalled on the second pass while far terms still miss. Both production
//! (tantivy) and reference (memory) backends must share the envelope.

use std::collections::HashMap;

use ps_search::backend::{FieldFilter, LexicalField, LexicalRequest, SearchBackend, SearchDoc};
use ps_search::memory_backend::MemoryBackend;
use ps_search::tantivy_backend::TantivyBackend;
use ps_search::{IndexOp, ObjectId};

fn request(query: &str, top_k: usize) -> LexicalRequest {
    LexicalRequest {
        query: query.into(),
        top_k,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    }
}

fn catalog_doc() -> IndexOp {
    let mut fields = HashMap::new();
    fields.insert(LexicalField::Name, "personal-search-engine.png".to_string());
    fields.insert(
        LexicalField::Path,
        "/photos/engine/personal-search-engine.png".to_string(),
    );
    fields.insert(LexicalField::Extension, "png".to_string());
    IndexOp::Upsert(SearchDoc::new(ObjectId(1), fields))
}

fn document_doc() -> IndexOp {
    let mut fields = HashMap::new();
    fields.insert(LexicalField::Name, "摩托车 飙车 电影".to_string());
    fields.insert(LexicalField::Path, "/media/摩托车.jpg".to_string());
    fields.insert(LexicalField::Extension, "jpg".to_string());
    IndexOp::Upsert(SearchDoc::new(ObjectId(2), fields))
}

fn add<B: SearchBackend>(backend: &B, ops: &[IndexOp]) {
    backend.apply_batch(ops).expect("index ops");
    backend
        .compact(ps_search::backend::CompactBudget {
            max_merge_bytes: u64::MAX,
            max_cpu_ms: None,
        })
        .expect("compact noop");
}

fn assert_fuzzy_envelope<B: SearchBackend>(backend: &B) {
    add(backend, &[catalog_doc(), document_doc()]);
    // Normal: misspelled token recalls nothing…
    assert!(
        backend
            .search(&request("personal-search-engin", 10))
            .expect("normal search")
            .hits
            .is_empty(),
        "typo must not leak through the normal path"
    );
    // …but the ONE bounded fuzzy pass recalls the near miss.
    let fuzzy = backend
        .search_fuzzy(&request("personal-search-engin", 10))
        .expect("fuzzy");
    let ids: Vec<u64> = fuzzy.hits.iter().map(|hit| hit.object_id.0).collect();
    assert_eq!(ids, [1], "distance-1 near miss recovered: {ids:?}");
    // Long tokens may stretch to distance 2.
    let two = backend
        .search_fuzzy(&request("personal-search-enginx", 10))
        .expect("fuzzy d2");
    assert!(
        two.hits.iter().any(|hit| hit.object_id.0 == 1),
        "long-token distance-2 envelope holds: {:?}",
        two.hits
            .iter()
            .map(|hit| hit.name.clone() + hit.path.as_str())
            .collect::<Vec<_>>()
    );
    // An unrelated token still finds nothing.
    let far = backend
        .search_fuzzy(&request("zzzzzzzzzzzz", 10))
        .expect("fuzzy far");
    assert!(far.hits.is_empty(), "far queries stay empty: {far:?}");
    // Hard filters still rule the fallback (jpg != png).
    let filtered = LexicalRequest {
        filters: vec![FieldFilter::exact(LexicalField::Extension, "jpg")],
        and_terms: false,
        ..request("personal-search-engin", 10)
    };
    let ruled = backend.search_fuzzy(&filtered).expect("filtered fuzzy");
    assert!(
        !ruled.hits.iter().any(|hit| hit.object_id.0 == 1),
        "filters must bound the fallback: {ruled:?}"
    );

    // A.5.4 regression: a single CJK character sits ONE edit away from every
    // other character, so an ASCII-shaped fuzzy envelope applied to Chinese
    // tokens resurrected the whole index for any missed query. Fuzzy is typo
    // tolerance for keyboard input; CJK recall lives in the A.5.4 plane.
    let cjk_miss = backend
        .search_fuzzy(&request("恐龙火锅", 10))
        .expect("fuzzy cjk miss");
    assert!(
        cjk_miss.hits.is_empty(),
        "CJK fuzzy must not resurrect the index: {:?}",
        cjk_miss
            .hits
            .iter()
            .map(|hit| hit.name.clone())
            .collect::<Vec<_>>()
    );
    // Normal-path CJK recall is untouched: the unigram+bigram plane owns it.
    let cjk_hit = backend.search(&request("摩托车", 10)).expect("normal cjk");
    assert!(
        cjk_hit.hits.iter().any(|hit| hit.object_id.0 == 2),
        "CJK normal-path recall stays intact: {:?}",
        cjk_hit
            .hits
            .iter()
            .map(|hit| hit.name.clone())
            .collect::<Vec<_>>()
    );
    // Mixed query keeps the ASCII typo envelope; CJK characters add nothing
    // (no Chinese typo tolerance through fuzzy — known limitation).
    let mixed = backend
        .search_fuzzy(&request("个人searchr", 10))
        .expect("fuzzy mixed");
    let mixed_ids: Vec<u64> = mixed.hits.iter().map(|hit| hit.object_id.0).collect();
    assert_eq!(
        mixed_ids,
        [1],
        "ASCII typo survives the CJK guard: {mixed_ids:?}"
    );
}

#[test]
fn memory_backend_fuzzy_fallback_envelope() {
    assert_fuzzy_envelope(&MemoryBackend::open(std::path::Path::new("_tmp")).unwrap());
}

#[test]
fn tantivy_backend_fuzzy_fallback_envelope() {
    let backend = TantivyBackend::open_in_memory().unwrap();
    assert_fuzzy_envelope(&backend);
}

fn and_terms_doc(id: u64, name: &str) -> IndexOp {
    let mut fields = HashMap::new();
    fields.insert(LexicalField::Name, name.to_string());
    fields.insert(LexicalField::Path, format!("/media/{name}"));
    fields.insert(LexicalField::Extension, "srt".to_string());
    IndexOp::Upsert(SearchDoc::new(ObjectId(id), fields))
}

fn and_request(query: &str, and_terms: bool) -> LexicalRequest {
    LexicalRequest {
        and_terms,
        ..request(query, 10)
    }
}

fn sorted_ids(hits: &ps_search::backend::LexicalTopK) -> Vec<u64> {
    let mut ids: Vec<u64> = hits.hits.iter().map(|hit| hit.object_id.0).collect();
    ids.sort_unstable();
    ids
}

/// A.5.3 × §37.3: the bounded fuzzy fallback must keep the AND-of-terms
/// contract instead of degrading to OR, otherwise one surviving token
/// resurrects a query whose other token matches nothing.
fn assert_and_terms_fuzzy_envelope<B: SearchBackend>(backend: &B) {
    add(
        backend,
        &[
            and_terms_doc(10, "paranormal.srt"),
            and_terms_doc(11, "paranormal activity.srt"),
        ],
    );

    // AND + one dead token: nothing may survive.
    let dead = backend
        .search_fuzzy(&and_request("paranormal zzznonexistent", true))
        .expect("and fuzzy dead token");
    assert!(
        dead.hits.is_empty(),
        "AND fuzzy must not resurrect a single-token match: {:?}",
        sorted_ids(&dead)
    );

    // AND + per-token typo: the conjunction still recalls.
    let typo = backend
        .search_fuzzy(&and_request("paranormal activty", true))
        .expect("and fuzzy typo");
    assert_eq!(
        sorted_ids(&typo),
        [11],
        "AND fuzzy keeps the per-token typo envelope"
    );

    // OR (flag off) is untouched: the single surviving token recalls.
    let union = backend
        .search_fuzzy(&and_request("paranormal zzznonexistent", false))
        .expect("or fuzzy");
    assert_eq!(
        sorted_ids(&union),
        [10, 11],
        "OR fuzzy keeps single-token recall"
    );

    // Explicit syntax is exact: the typo fallback must never resurrect an
    // excluded term or invent an OR branch.
    for query in [
        "paranormal -activity",
        "paranormal !activity",
        "paranormal|zzznonexistnt",
    ] {
        let exact = backend
            .search_fuzzy(&and_request(query, true))
            .expect("explicit fuzzy");
        assert!(
            exact.hits.is_empty(),
            "explicit syntax must skip fuzzy entirely for {query:?}: {:?}",
            sorted_ids(&exact)
        );
    }
    let quoted = backend
        .search_fuzzy(&and_request("\"paranormal activty\"", false))
        .expect("quoted fuzzy");
    assert!(
        quoted.hits.is_empty(),
        "a quoted phrase must not be typo-expanded: {:?}",
        sorted_ids(&quoted)
    );

    // Only one fuzzy-eligible token next to CJK tokens: the mixed query still
    // carries an AND requirement the fuzzy envelope cannot express, so the
    // fallback must stay empty rather than match the ASCII token alone.
    let single = backend
        .search_fuzzy(&and_request("paranormal 恐龙", true))
        .expect("and fuzzy single eligible token");
    assert!(
        single.hits.is_empty(),
        "a mixed multiword query must not drop its CJK term: {:?}",
        sorted_ids(&single)
    );

    // Hard filters still rule the fallback under AND.
    let filtered = LexicalRequest {
        filters: vec![FieldFilter::exact(LexicalField::Extension, "mp3")],
        ..and_request("paranormal activty", true)
    };
    let ruled = backend.search_fuzzy(&filtered).expect("filtered and fuzzy");
    assert!(
        ruled.hits.is_empty(),
        "filters must bound the AND fallback: {:?}",
        sorted_ids(&ruled)
    );
}

#[test]
fn memory_backend_and_terms_fuzzy_envelope() {
    assert_and_terms_fuzzy_envelope(&MemoryBackend::open(std::path::Path::new("_tmp")).unwrap());
}

#[test]
fn tantivy_backend_and_terms_fuzzy_envelope() {
    assert_and_terms_fuzzy_envelope(&TantivyBackend::open_in_memory().unwrap());
}
