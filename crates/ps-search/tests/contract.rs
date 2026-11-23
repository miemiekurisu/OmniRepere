//! Shared SearchBackend contract tests (AGENTS.md §19). Every backend runs
//! the same suite: the in-memory reference definition and the Tantivy 0.26
//! candidate must agree on semantics (match/no-match, Top-K discipline,
//! filters, boosts ordering).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ps_search::ObjectId;
use ps_search::backend::{
    FieldFilter, IndexOp, LexicalError, LexicalField, LexicalRequest, MAX_BATCH_OPS, MAX_TOP_K,
    SearchBackend, SearchDoc,
};
use ps_search::memory_backend::MemoryBackend;
use ps_search::tantivy_backend::TantivyBackend;

fn unique_test_dir(name: &str) -> PathBuf {
    let run = format!(
        "{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    );
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-search")
        .join(run);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn doc(id: u64, fields: &[(LexicalField, String)]) -> SearchDoc {
    SearchDoc {
        object_id: ObjectId(id),
        parent_object_id: None,
        fields: fields.iter().cloned().collect(),
    }
}

fn request(query: &str, top_k: usize) -> LexicalRequest {
    LexicalRequest {
        query: query.to_string(),
        top_k,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    }
}

// ---------- generic suite (run for every backend) ----------

fn empty_index_yields_no_hits<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-empty")).unwrap();
    let result = backend.search(&request("anything", 10)).unwrap();
    assert!(result.hits.is_empty());
    assert_eq!(backend.stats().unwrap().doc_count, 0);
}

fn one_doc_exact_name_and_body_and_path<B: SearchBackend>(
    open: fn(&Path) -> Result<B, LexicalError>,
) {
    let backend = open(&unique_test_dir("s-one")).unwrap();
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            1,
            &[
                (LexicalField::Name, "meeting_notes.txt".into()),
                (LexicalField::Path, "D:/docs/work".into()),
                (LexicalField::Body, "quarterly planning details".into()),
            ],
        ))])
        .unwrap();
    for q in ["meeting", "notes", "quarterly", "docs work"] {
        let result = backend.search(&request(q, 10)).unwrap();
        assert_eq!(result.hits.len(), 1, "query {q} must hit");
        assert_eq!(result.hits[0].object_id, ObjectId(1));
    }
    let miss = backend.search(&request("finance", 10)).unwrap();
    assert!(miss.hits.is_empty());
}

fn many_docs_topk_cap_and_ordering<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-many")).unwrap();
    let mut ops = Vec::new();
    for i in 0..500u64 {
        ops.push(IndexOp::Upsert(doc(
            i,
            &[
                (LexicalField::Name, format!("invoice_{i}.pdf")),
                (LexicalField::Body, "total amount".into()),
            ],
        )));
    }
    backend.apply_batch(&ops).unwrap();
    assert_eq!(backend.stats().unwrap().doc_count, 500);
    for k in [1usize, 10, 100, MAX_TOP_K] {
        let result = backend.search(&request("invoice", k)).unwrap();
        assert!(result.hits.len() <= k);
    }
    let result = backend.search(&request("amount", 50)).unwrap();
    assert_eq!(result.hits.len(), 50);
    for pair in result.hits.windows(2) {
        assert!(
            pair[0].score >= pair[1].score,
            "scores not weakly descending"
        );
    }
    assert!(backend.search(&request("invoice", MAX_TOP_K + 1)).is_err());
    assert!(
        backend
            .search(&request("invoice", 0))
            .unwrap()
            .hits
            .is_empty()
    );
}

fn prefix_matches<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-prefix")).unwrap();
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            3,
            &[(LexicalField::Name, "presentation.pptx".into())],
        ))])
        .unwrap();
    for q in ["pres", "pre"] {
        let result = backend.search(&request(q, 10)).unwrap();
        assert_eq!(result.hits.len(), 1, "prefix {q} must hit");
    }
    // A.5.4 min_gram 1->2: a single character is no longer on the substring
    // flank, so `p` must miss on BOTH backends (was a hit at min_gram 1).
    assert_eq!(
        backend.search(&request("p", 10)).unwrap().hits.len(),
        0,
        "single-char prefix must miss (A.5.4 min_gram 1->2)"
    );
}

/// A.5.4 contract: the combined CJK bigram lifts the contiguous-name doc
/// above a same-character-set-but-different-order doc, while BOTH are still
/// recalled by the per-char unigram phrase (zero recall regression).
fn cjk_bigram_precision<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-cjkbigram")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(40, &[(LexicalField::Body, "北京大学图书馆".into())])),
            IndexOp::Upsert(doc(41, &[(LexicalField::Body, "大学北京城市风光".into())])),
        ])
        .unwrap();
    let result = backend.search(&request("北京大学", 10)).unwrap();
    let ids: Vec<_> = result.hits.iter().map(|h| h.object_id).collect();
    // unigram phrase recall: only the contiguous doc contains 北京大学.
    assert!(
        ids.contains(&ObjectId(40)),
        "contiguous must be recalled: {ids:?}"
    );
    assert!(
        !ids.contains(&ObjectId(41)),
        "non-contiguous (大学北京) must NOT match the 北京大学 phrase: {ids:?}"
    );
    // Single-char CJK on the body plane: per-char unigrams still recall the
    // char (the bigram bonus never affects match/no-match). The name/path
    // plane for a lone hanzi is pinned by `single_cjk_name_substring`.
    let single = backend.search(&request("图", 10)).unwrap();
    assert!(single.hits.iter().any(|h| h.object_id == ObjectId(40)));
}

/// ADR-SEARCH-001 addendum: a lone hanzi is a legal query. `ps_simple` keeps
/// a CJK run as ONE word token and the substring flank starts at
/// `MIN_NGRAM == 2`, so before this rule `猫` could not reach `猫狗合影.jpg` at all.
/// Name/Path answer it by substring containment (tantivy: `RegexQuery(".*X.*")`
/// over the word field; memory: `contains`). The ASCII floor is untouched:
/// a lone `c` must still miss `cat.jpg`.
fn single_cjk_name_substring<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-singlecjk")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(60, &[(LexicalField::Name, "猫狗合影.jpg".into())])),
            IndexOp::Upsert(doc(61, &[(LexicalField::Name, "小狗散步.mp4".into())])),
            IndexOp::Upsert(doc(62, &[(LexicalField::Name, "全家福.jpg".into())])),
            // Hanzi only in the path: the path plane must match it too.
            IndexOp::Upsert(doc(
                64,
                &[
                    (LexicalField::Name, "IMG_0001.jpg".into()),
                    (LexicalField::Path, "D:/宠物/猫/IMG_0001.jpg".into()),
                ],
            )),
            // Body-only hit: the per-char unigram plane must keep working.
            IndexOp::Upsert(doc(65, &[(LexicalField::Body, "这里有猫".into())])),
            // ASCII control: a lone `c` must stay below the substring floor.
            IndexOp::Upsert(doc(66, &[(LexicalField::Name, "cat.jpg".into())])),
        ])
        .unwrap();

    fn ids<B: SearchBackend>(backend: &B, query: &str) -> Vec<u64> {
        let mut ids: Vec<u64> = backend
            .search(&request(query, 10))
            .unwrap_or_else(|error| panic!("search of {query:?} failed: {error:?}"))
            .hits
            .iter()
            .map(|hit| hit.object_id.0)
            .collect();
        ids.sort_unstable();
        ids
    }

    assert_eq!(
        ids(&backend, "猫"),
        vec![60, 64, 65],
        "one hanzi reaches name, path and body"
    );
    assert_eq!(
        ids(&backend, "狗"),
        vec![60, 61],
        "one hanzi matches every file name containing it"
    );
    assert_eq!(
        ids(&backend, "猫狗"),
        vec![60],
        "a two-hanzi substring keeps its existing semantics"
    );
    assert_eq!(
        ids(&backend, "c"),
        Vec::<u64>::new(),
        "a lone ASCII character must stay below the ngram floor"
    );
}

fn phrase_requires_contiguous_text<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-phrase")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                10,
                &[(LexicalField::Body, "attack the dark tower".into())],
            )),
            IndexOp::Upsert(doc(11, &[(LexicalField::Body, "dark tower attack".into())])),
        ])
        .unwrap();
    let result = backend.search(&request("attack the dark", 10)).unwrap();
    let ids: Vec<_> = result.hits.iter().map(|h| h.object_id).collect();
    assert!(ids.contains(&ObjectId(10)));
    assert!(!ids.contains(&ObjectId(11)));
}

/// A.5.3 contract: with `and_terms` set, every token must be present
/// (AND-of-terms recall) and the contiguous phrase must outrank the
/// non-contiguous match (proximity ladder). Both backends must agree.
fn and_terms_recall_and_phrase_ladder<B: SearchBackend>(
    open: fn(&Path) -> Result<B, LexicalError>,
) {
    let backend = open(&unique_test_dir("s-andterms")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                1,
                &[(LexicalField::Name, "annual quarterly report.txt".into())],
            )),
            IndexOp::Upsert(doc(2, &[(LexicalField::Name, "annual report.txt".into())])),
            // decoy: has one token but not both — must stay out
            IndexOp::Upsert(doc(3, &[(LexicalField::Name, "annual budget.txt".into())])),
            // body-only evidence, non-contiguous
            IndexOp::Upsert(doc(
                4,
                &[
                    (LexicalField::Name, "doc4.txt".into()),
                    (LexicalField::Body, "annual figures report planning".into()),
                ],
            )),
        ])
        .unwrap();
    let mut req = request("annual report", 10);
    req.and_terms = true;
    let hits = backend.search(&req).unwrap().hits;
    let names: Vec<u64> = hits.iter().map(|h| h.object_id.0).collect();
    // recall: annual quarterly report (id 1) and doc4 (id 4, body AND) join
    assert!(
        names.contains(&1) && names.contains(&4),
        "AND-of-terms must recall non-contiguous matches, got {names:?}"
    );
    // decoy missing "report" stays out
    assert!(
        !names.contains(&3),
        "AND must reject partial-token docs, got {names:?}"
    );
    // precision ladder: contiguous phrase (id 2) ranks above non-contiguous (id 1)
    let rank2 = names.iter().position(|n| *n == 2).unwrap();
    let rank1 = names.iter().position(|n| *n == 1).unwrap();
    assert!(rank2 < rank1, "phrase must outrank AND-only, got {names:?}");
}

/// A.5.3 is configurable rather than a frozen magic constant: zero removes the
/// phrase ladder, while a larger value strengthens it. Recall is intentionally
/// unchanged so only ranking policy moves.
fn and_terms_phrase_boost_is_configurable<B: SearchBackend>(
    open: fn(&Path) -> Result<B, LexicalError>,
) {
    let backend = open(&unique_test_dir("s-andterms-knob")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                1,
                &[(LexicalField::Name, "annual quarterly report.txt".into())],
            )),
            IndexOp::Upsert(doc(2, &[(LexicalField::Name, "annual report.txt".into())])),
        ])
        .unwrap();
    let mut req = request("annual report", 10);
    req.and_terms = true;
    req.and_terms_phrase_boost = 0.0;
    let hits = backend.search(&req).unwrap().hits;
    assert_eq!(hits.len(), 2, "knobs must not change AND recall");
    let score = |id: u64| {
        hits.iter()
            .find(|hit| hit.object_id.0 == id)
            .map(|hit| hit.score)
            .unwrap()
    };
    let low_ladder = score(2) - score(1);

    req.and_terms_phrase_boost = 10.0;
    let hits = backend.search(&req).unwrap().hits;
    let names: Vec<u64> = hits.iter().map(|h| h.object_id.0).collect();
    assert!(
        names.iter().position(|id| *id == 2) < names.iter().position(|id| *id == 1),
        "higher phrase boost must restore the ladder: {names:?}"
    );
    let score = |id: u64| {
        hits.iter()
            .find(|hit| hit.object_id.0 == id)
            .map(|hit| hit.score)
            .unwrap()
    };
    assert!(
        score(2) - score(1) > low_ladder + f64::EPSILON,
        "phrase boost must increase the contiguous/non-contiguous score gap"
    );
}

/// A.5.3 must not drop the launcher substring flank when it switches to AND.
/// `IMG_2016` tokenizes to `img` + `2016`; the second needle never appears as
/// a word token in `IMG_20160918_171609842.jpg`, so the clause has to keep the
/// word-OR-ngram shape. Widening each clause must not widen the conjunction:
/// a sibling name without the `2016` needle stays out.
fn and_terms_keeps_name_substring_flank<B: SearchBackend>(
    open: fn(&Path) -> Result<B, LexicalError>,
) {
    let backend = open(&unique_test_dir("s-andterms-substr")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                1,
                &[(LexicalField::Name, "IMG_20160918_171609842.jpg".into())],
            )),
            IndexOp::Upsert(doc(
                2,
                &[(
                    LexicalField::Name,
                    "IMG_20160918_171609842_edited.jpg".into(),
                )],
            )),
            // decoy: shares `img` and the timestamp shape but no `2016`
            IndexOp::Upsert(doc(
                3,
                &[(LexicalField::Name, "IMG_20170918_171609842.jpg".into())],
            )),
        ])
        .unwrap();
    let mut req = request("IMG_2016", 10);
    req.and_terms = true;
    let hits = backend.search(&req).unwrap().hits;
    let ids: Vec<u64> = hits.iter().map(|h| h.object_id.0).collect();
    assert!(
        ids.contains(&1) && ids.contains(&2),
        "split needle must hit through the name substring flank, got {ids:?}"
    );
    assert!(
        !ids.contains(&3),
        "AND must still reject a doc missing one token, got {ids:?}"
    );
}

/// A.5.4 is configurable rather than a frozen magic constant. The required
/// unigram phrase still fixes recall; a matching query bigram can move the
/// matching doc above one whose bigram evidence is smaller.
fn cjk_bigram_bonus_is_configurable<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-cjkbigram-knob")).unwrap();
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            40,
            &[(LexicalField::Body, "北京大学图书馆".into())],
        ))])
        .unwrap();
    let mut req = request("大学图书馆", 10);
    req.cjk_bigram_bonus = 0.0;
    let zero = backend.search(&req).unwrap();
    assert_eq!(zero.hits.len(), 1, "required phrase must still recall");
    req.cjk_bigram_bonus = 10.0;
    let high = backend.search(&req).unwrap();
    assert_eq!(high.hits.len(), 1);
    assert_eq!(zero.hits[0].object_id, high.hits[0].object_id);
    assert!(
        high.hits[0].score > zero.hits[0].score + f64::EPSILON,
        "higher bigram bonus must increase score: {} -> {}",
        zero.hits[0].score,
        high.hits[0].score
    );
}

fn chinese_terms_hit<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-chinese")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(20, &[(LexicalField::Name, "摩托车比赛.txt".into())])),
            IndexOp::Upsert(doc(
                21,
                &[(LexicalField::Body, " стандартный текст".into())],
            )),
        ])
        .unwrap();
    let result = backend.search(&request("摩托", 10)).unwrap();
    let ids: Vec<_> = result.hits.iter().map(|h| h.object_id).collect();
    assert!(ids.contains(&ObjectId(20)));
    let cyrillic = backend.search(&request("стандартный", 10)).unwrap();
    assert!(cyrillic.hits.iter().any(|h| h.object_id == ObjectId(21)));
}

fn field_boost_orders_results<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-boost")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                30,
                &[
                    (LexicalField::Name, "report".into()),
                    (LexicalField::Body, "annual report report text".into()),
                ],
            )),
            IndexOp::Upsert(doc(
                31,
                &[
                    (LexicalField::Name, "unrelated".into()),
                    (LexicalField::Body, "report".into()),
                ],
            )),
        ])
        .unwrap();
    let mut boosts = HashMap::new();
    boosts.insert(LexicalField::Name, 5.0f64);
    let req = LexicalRequest {
        query: "report".into(),
        top_k: 10,
        boosts,
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    let result = backend.search(&req).unwrap();
    assert_eq!(result.hits.len(), 2);
    assert_eq!(result.hits[0].object_id, ObjectId(30));
    assert_eq!(result.hits[1].object_id, ObjectId(31));
}

fn filters_cut_candidates<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-filter")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                40,
                &[
                    (LexicalField::Name, "photo.jpg".into()),
                    (LexicalField::Extension, "jpg".into()),
                ],
            )),
            IndexOp::Upsert(doc(
                41,
                &[
                    (LexicalField::Name, "photo.png".into()),
                    (LexicalField::Extension, "png".into()),
                ],
            )),
        ])
        .unwrap();
    let req = LexicalRequest {
        query: "photo".into(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: vec![FieldFilter::exact(LexicalField::Extension, "png")],
        and_terms: false,
        ..Default::default()
    };
    let result = backend.search(&req).unwrap();
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].object_id, ObjectId(41));
}

/// Filter-list algebra, contract-tested on every backend (AGENTS 19): exact
/// predicates on the SAME field OR, predicates on DIFFERENT fields AND. This is
/// the semantic a type filter tab needs (one tab = a set of extensions), and the
/// regression that made a multi-extension tab answer with nothing but the rows
/// vector recall happened to carry.
fn filter_algebra_same_field_or_cross_field_and<B: SearchBackend>(
    open: fn(&Path) -> Result<B, LexicalError>,
) {
    let backend = open(&unique_test_dir("s-filter-algebra")).unwrap();
    let row = |id: u64, name: &str, extension: &str, path: &str| {
        IndexOp::Upsert(doc(
            id,
            &[
                (LexicalField::Name, name.into()),
                (LexicalField::Extension, extension.into()),
                (LexicalField::Path, path.into()),
            ],
        ))
    };
    backend
        .apply_batch(&[
            row(40, "shot.jpg", "jpg", "D:/lib/shot.jpg"),
            row(41, "shot.png", "png", "D:/lib/shot.png"),
            row(42, "shot.txt", "txt", "D:/lib/shot.txt"),
            row(43, "shot.jpg", "jpg", "D:/elsewhere/shot.jpg"),
        ])
        .unwrap();
    let ids = |backend: &B, filters: Vec<FieldFilter>| -> Vec<u64> {
        let mut found: Vec<u64> = backend
            .search(&LexicalRequest {
                query: "shot".into(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters,
                and_terms: false,
                ..Default::default()
            })
            .unwrap()
            .hits
            .into_iter()
            .map(|hit| hit.object_id.0)
            .collect();
        found.sort_unstable();
        found
    };
    let jpg = || FieldFilter::exact(LexicalField::Extension, "jpg");
    let png = || FieldFilter::exact(LexicalField::Extension, "png");
    let lib = || FieldFilter::path_prefix("D:/lib");
    // No filter: the whole library is in reach.
    assert_eq!(ids(&backend, Vec::new()), vec![40u64, 41, 42, 43]);
    // One value per field is unchanged by the grouping.
    assert_eq!(ids(&backend, vec![jpg()]), vec![40, 43]);
    // Same field, several values: the union, not the empty intersection.
    assert_eq!(ids(&backend, vec![jpg(), png()]), vec![40, 41, 43]);
    // A repeated value does not duplicate a row.
    assert_eq!(ids(&backend, vec![jpg(), jpg(), png()]), vec![40, 41, 43]);
    // Different fields still AND: the extension group is restricted by
    // the directory, which is exactly a type tab inside one root.
    assert_eq!(ids(&backend, vec![jpg(), png(), lib()]), vec![40, 41]);
    // Order of the filter list must not change the answer.
    assert_eq!(ids(&backend, vec![lib(), png(), jpg()]), vec![40, 41]);
}

/// doc §17.1 directory-prefix filter: nested files match, sibling
/// directories do not, and the match is case-insensitive on Windows.
fn directory_prefix_filter_contract<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-prefix")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                70,
                &[
                    (LexicalField::Name, "deep.txt".into()),
                    (
                        LexicalField::Path,
                        "D:/Pictures/上海野生动物园/2026/1.jpg".into(),
                    ),
                ],
            )),
            IndexOp::Upsert(doc(
                71,
                &[
                    (LexicalField::Name, "sibling.txt".into()),
                    (
                        LexicalField::Path,
                        "D:/Pictures/上海野生动物园2/1.jpg".into(),
                    ),
                ],
            )),
            IndexOp::Upsert(doc(
                72,
                &[
                    (LexicalField::Name, "other.txt".into()),
                    (LexicalField::Path, "E:/Elsewhere/a.jpg".into()),
                ],
            )),
        ])
        .unwrap();
    let base = LexicalRequest {
        query: "1.jpg".into(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: vec![FieldFilter::path_prefix("D:/Pictures/上海野生动物园")],
        and_terms: false,
        ..Default::default()
    };
    let result = backend.search(&base).unwrap();
    assert_eq!(
        result.hits.len(),
        1,
        "only the nested doc survives: {result:?}"
    );
    assert_eq!(result.hits[0].object_id, ObjectId(70));
    // A prefix that is also a string prefix of a sibling must not claim it.
    let root_photo = LexicalRequest {
        filters: vec![FieldFilter::path_prefix("D:/Pictures")],
        ..base.clone()
    };
    let result = backend.search(&root_photo).unwrap();
    assert_eq!(
        result.hits.len(),
        2,
        "Pictures + Pictures2 are distinct: {result:?}"
    );
    // Windows path comparison is case-insensitive (doc §26).
    #[cfg(windows)]
    {
        let mixed_case = LexicalRequest {
            filters: vec![FieldFilter::path_prefix("d:/PICTURES/上海野生动物园")],
            ..base.clone()
        };
        let result = backend.search(&mixed_case).unwrap();
        assert_eq!(result.hits.len(), 1);
    }
}

fn update_delete_reinsert_roundtrip<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-udr")).unwrap();
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            50,
            &[(LexicalField::Name, "old_name.txt".into())],
        ))])
        .unwrap();
    assert_eq!(
        backend.search(&request("old_name", 10)).unwrap().hits.len(),
        1
    );
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            50,
            &[(LexicalField::Name, "new_name.txt".into())],
        ))])
        .unwrap();
    let after = backend.search(&request("old_name", 10)).unwrap();
    assert_eq!(after.hits.len(), 0, "upsert replaces content");
    backend
        .apply_batch(&[IndexOp::Delete(ObjectId(50))])
        .unwrap();
    assert_eq!(
        backend.search(&request("new_name", 10)).unwrap().hits.len(),
        0
    );
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            50,
            &[(LexicalField::Name, "back.txt".into())],
        ))])
        .unwrap();
    let back = backend.search(&request("back", 10)).unwrap();
    assert_eq!(back.hits.len(), 1);
    backend
        .apply_batch(&[IndexOp::Delete(ObjectId(99_999))])
        .unwrap();
}

fn point_get_returns_stored_fields_and_missing_is_none<B: SearchBackend>(
    open: fn(&Path) -> Result<B, LexicalError>,
) {
    let backend = open(&unique_test_dir("s-get")).unwrap();
    let mut fields = HashMap::new();
    fields.insert(LexicalField::Name, "point_get.txt".into());
    fields.insert(LexicalField::Path, "/tmp/point_get".into());
    fields.insert(LexicalField::Extension, "txt".into());
    backend
        .apply_batch(&[IndexOp::Upsert(SearchDoc {
            object_id: ObjectId(71),
            parent_object_id: Some(ObjectId(70)),
            fields,
        })])
        .unwrap();

    let got = backend
        .get(ObjectId(71))
        .unwrap()
        .expect("indexed object must be point-gettable");
    assert_eq!(got.object_id, ObjectId(71));
    assert_eq!(got.parent_object_id, Some(ObjectId(70)));
    assert_eq!(
        got.fields.get(&LexicalField::Name).map(String::as_str),
        Some("point_get.txt")
    );
    assert_eq!(
        got.fields.get(&LexicalField::Path).map(String::as_str),
        Some("/tmp/point_get")
    );
    assert_eq!(
        got.fields.get(&LexicalField::Extension).map(String::as_str),
        Some("txt")
    );

    assert!(backend.get(ObjectId(999_999)).unwrap().is_none());
    backend
        .apply_batch(&[IndexOp::Delete(ObjectId(71))])
        .unwrap();
    assert!(backend.get(ObjectId(71)).unwrap().is_none());
}

fn batch_too_large_rejected<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-batch")).unwrap();
    let ops = vec![IndexOp::Delete(ObjectId(1)); MAX_BATCH_OPS + 1];
    assert!(matches!(
        backend.apply_batch(&ops),
        Err(LexicalError::BatchTooLarge(_))
    ));
}

fn query_caps_upheld<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-caps")).unwrap();
    let huge = "a".repeat(4097);
    assert!(matches!(
        backend.search(&request(&huge, 10)),
        Err(LexicalError::QueryTooLong(4097))
    ));
    let ok = "a".repeat(4096);
    assert!(backend.search(&request(&ok, 10)).is_ok());
}

fn empty_query_matches_nothing<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-emptyq")).unwrap();
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            60,
            &[(LexicalField::Name, "whatever.txt".into())],
        ))])
        .unwrap();
    assert!(backend.search(&request("", 10)).unwrap().hits.is_empty());
}

/// Mixed-case file names must match lowercase (and same-case) substring
/// queries: query-side tokenize() lowercases, so the ngram flank must be
/// case-folded at index time too (real-corpus regression: name "…TV26.mp4"
/// was invisible to "tv26" before the ngram LowerCaser fix).
fn mixed_case_name_substring_matches<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-case")).unwrap();
    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            7,
            &[(LexicalField::Name, "梅雪热播TV26.mp4".into())],
        ))])
        .unwrap();
    for q in ["tv26", "TV26", "tv2"] {
        let result = backend.search(&request(q, 10)).unwrap();
        assert_eq!(result.hits.len(), 1, "case-insensitive {q} must hit");
        assert_eq!(result.hits[0].object_id.0, 7);
    }
    // A.5.4 min_gram 1->2: single-char `T` is no longer on the substring
    // flank, so it must miss on both backends (case folding still proven by
    // the >=2-char queries above).
    assert_eq!(
        backend.search(&request("T", 10)).unwrap().hits.len(),
        0,
        "single-char substring must miss (A.5.4 min_gram 1->2)"
    );
    // non-substring must still stay out
    assert!(backend.search(&request("tv7", 10)).unwrap().hits.is_empty());
}

fn common_and_rare_terms<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-terms")).unwrap();
    let mut ops = Vec::new();
    for i in 0..100u64 {
        ops.push(IndexOp::Upsert(doc(
            100 + i,
            &[(
                LexicalField::Body,
                format!("shared token special_token_{i}"),
            )],
        )));
    }
    backend.apply_batch(&ops).unwrap();
    assert_eq!(
        backend
            .search(&request("shared", 10_000))
            .unwrap()
            .hits
            .len(),
        100
    );
    let rare = backend.search(&request("special_token_77", 10)).unwrap();
    assert_eq!(rare.hits.len(), 1);
    assert_eq!(rare.hits[0].object_id, ObjectId(177));
}

/// 4C (doc §71 "Book → Chapter"): a chapter label is a searchable field —
/// both the body and the section participate in the main clause.
fn section_field_searchable<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-section")).unwrap();
    backend
        .apply_batch(&[
            // two SEGMENT docs of one book object; the segment docs carry
            // the identity + the chapter label
            IndexOp::Upsert(doc(
                1,
                &[
                    (LexicalField::Name, "novel.epub".into()),
                    (LexicalField::Body, "击败恶魔的少年踏上了旅途".into()),
                ],
            )),
            IndexOp::Upsert(doc(
                2,
                &[
                    (LexicalField::Name, "novel.epub".into()),
                    (LexicalField::Body, "少年在山洞里睡着了".into()),
                    (LexicalField::Section, "chapter-2:初雪".into()),
                ],
            )),
        ])
        .unwrap();
    // section tokens hit through their own field
    let by_section = backend.search(&request("初雪", 10)).unwrap();
    assert_eq!(by_section.hits.len(), 1);
    assert_eq!(by_section.hits[0].object_id, ObjectId(2));
    // body tokens still match the same doc
    let by_body = backend.search(&request("山洞", 10)).unwrap();
    assert_eq!(by_body.hits.len(), 1);
    assert_eq!(by_body.hits[0].object_id, ObjectId(2));
    // chapter title inside the label does NOT leak into section-plain docs
    let none = backend.search(&request("不存在章节", 10)).unwrap();
    assert!(none.hits.is_empty());
}

#[test]
fn tantivy_delete_all_documents_clears_existing_docs_and_allows_reinsert() {
    let backend = TantivyBackend::open_in_memory().unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                101,
                &[
                    (LexicalField::Name, "delete_all_alpha.txt".into()),
                    (LexicalField::Body, "alpha body".into()),
                ],
            )),
            IndexOp::Upsert(doc(
                102,
                &[
                    (LexicalField::Name, "delete_all_beta.txt".into()),
                    (LexicalField::Body, "beta body".into()),
                ],
            )),
        ])
        .unwrap();
    assert_eq!(backend.stats().unwrap().doc_count, 2);
    assert_eq!(
        backend
            .search(&request("delete_all", 10))
            .unwrap()
            .hits
            .len(),
        2
    );

    backend.delete_all_documents().unwrap();

    assert_eq!(backend.stats().unwrap().doc_count, 0);
    assert!(
        backend
            .search(&request("delete_all", 10))
            .unwrap()
            .hits
            .is_empty()
    );
    assert!(backend.get(ObjectId(101)).unwrap().is_none());
    assert!(backend.get(ObjectId(102)).unwrap().is_none());

    backend
        .apply_batch(&[IndexOp::Upsert(doc(
            103,
            &[
                (LexicalField::Name, "delete_all_gamma.txt".into()),
                (LexicalField::Body, "gamma body".into()),
            ],
        ))])
        .unwrap();
    let after = backend.search(&request("delete_all", 10)).unwrap();
    assert_eq!(after.hits.len(), 1);
    assert_eq!(after.hits[0].object_id, ObjectId(103));
}

#[test]
fn tantivy_read_only_backend_serves_reads_and_rejects_writes_compact_delete_all() {
    let dir = unique_test_dir("s-reader-gaps");
    {
        let writer = TantivyBackend::open(&dir).unwrap();
        writer
            .apply_batch(&[IndexOp::Upsert(doc(
                91,
                &[
                    (LexicalField::Name, "read_only_reader.txt".into()),
                    (LexicalField::Body, "mirror body".into()),
                ],
            ))])
            .unwrap();
    }

    let reader = TantivyBackend::open_read_only(&dir).unwrap();
    assert_eq!(
        reader.search(&request("read_only", 10)).unwrap().hits.len(),
        1
    );
    assert!(reader.get(ObjectId(91)).unwrap().is_some());
    reader.reload().unwrap();

    let write_err = reader
        .apply_batch(&[IndexOp::Delete(ObjectId(91))])
        .expect_err("read-only backend must reject writes");
    assert!(matches!(write_err, LexicalError::Backend(message)
        if message.contains("read-only backend cannot apply writes")));

    let delete_all_err = reader
        .delete_all_documents()
        .expect_err("read-only backend must reject delete-all");
    assert!(matches!(delete_all_err, LexicalError::Backend(message)
            if message.contains("cannot delete all")));

    let compact_err = reader
        .compact(ps_search::backend::CompactBudget {
            max_merge_bytes: 1,
            max_cpu_ms: Some(1),
        })
        .expect_err("read-only backend must reject non-zero compaction");
    assert!(matches!(compact_err, LexicalError::Backend(message)
            if message.contains("cannot compact")));

    reader
        .compact(ps_search::backend::CompactBudget {
            max_merge_bytes: 0,
            max_cpu_ms: None,
        })
        .unwrap();
}

#[test]
fn tantivy_empty_open_variants_answer_queries_and_reject_writes() {
    let empty = TantivyBackend::open_empty_in_memory().unwrap();
    assert_eq!(empty.stats().unwrap().doc_count, 0);
    assert!(empty.search(&request("empty", 10)).unwrap().hits.is_empty());
    assert!(empty.get(ObjectId(123)).unwrap().is_none());
    assert!(matches!(
        empty.apply_batch(&[IndexOp::Delete(ObjectId(1))]),
        Err(LexicalError::Backend(message))
            if message.contains("read-only backend cannot apply writes")
    ));

    let fallback_dir = unique_test_dir("s-empty-mirror-gaps").join("absent");
    let fallback = TantivyBackend::open_read_only_or_empty(&fallback_dir).unwrap();
    assert_eq!(fallback.stats().unwrap().doc_count, 0);
    assert!(
        fallback
            .search(&request("empty", 10))
            .unwrap()
            .hits
            .is_empty()
    );
    assert!(matches!(
        fallback.delete_all_documents(),
        Err(LexicalError::Backend(message)) if message.contains("cannot delete all")
    ));
}

/// 4C schema evolution guard (post-4C installation open): an index built
/// WITHOUT the `section` field must be rejected with a typed message,
/// never silently field-shifted (misaligned writes would corrupt both planes).
#[test]
fn tantivy_pre_section_schema_open_is_rejected_typed() {
    use tantivy::schema::{IndexRecordOption, SchemaBuilder, TextFieldIndexing, TextOptions};
    let dir = unique_test_dir("s-oldschema");
    // an OLD manifold: the pre-4C eight-field schema WITHOUT `section`
    let old = {
        let mut builder = SchemaBuilder::default();
        let word = TextFieldIndexing::default()
            .set_tokenizer("ps_simple")
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        let opts = TextOptions::default().set_indexing_options(word);
        for name in ["name", "path", "extension", "body"] {
            builder.add_text_field(name, opts.clone());
        }
        builder.build()
    };
    let index = tantivy::Index::create(
        tantivy::directory::MmapDirectory::open(&dir).unwrap(),
        old,
        tantivy::IndexSettings::default(),
    )
    .unwrap();
    let mut writer: tantivy::IndexWriter<tantivy::TantivyDocument> =
        index.writer(16_000_000).unwrap();
    writer.commit().unwrap();
    drop(writer);
    let Err(err) = TantivyBackend::open(&dir) else {
        panic!("pre-section index must be rejected");
    };
    // tantivy 0.26 validates schema mismatch itself ("An index exists but
    // the schema does not match."); our `ensure_schema_matches` is the
    // belt-and-suspenders for return-misalignment tantivy's own check
    // doesn't cover. Either path must refuse with actionable wording.
    let message = err.to_string();
    assert!(
        message.contains("schema"),
        "rejection must mention the schema: {message}"
    );
}

fn search_fields_allowlist_restricts_matching<B: SearchBackend>(
    open: fn(&Path) -> Result<B, LexicalError>,
) {
    let backend = open(&unique_test_dir("s-fields")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(
                1,
                &[
                    (LexicalField::Name, "alpha_one.txt".into()),
                    (LexicalField::Path, "D:/alpha_dir".into()),
                    (LexicalField::Body, "gamma".into()),
                ],
            )),
            IndexOp::Upsert(doc(
                2,
                &[
                    (LexicalField::Name, "beta_two.txt".into()),
                    (LexicalField::Path, "D:/beta_dir".into()),
                    (LexicalField::Body, "alpha".into()),
                ],
            )),
        ])
        .unwrap();
    let ids = |fields: Option<Vec<LexicalField>>| {
        let mut req = request("alpha", 10);
        req.search_fields = fields;
        let mut got: Vec<u64> = backend
            .search(&req)
            .unwrap()
            .hits
            .iter()
            .map(|hit| hit.object_id.0)
            .collect();
        got.sort_unstable();
        got
    };
    // None is the default set: name, path and body all searchable.
    assert_eq!(ids(None), vec![1, 2]);
    // The allowlist picks every field mode: name-only, path-only, body-only.
    assert_eq!(ids(Some(vec![LexicalField::Name])), vec![1]);
    assert_eq!(ids(Some(vec![LexicalField::Path])), vec![1]);
    assert_eq!(ids(Some(vec![LexicalField::Body])), vec![2]);
    // An empty allowlist searches nothing; duplicates collapse.
    assert!(ids(Some(Vec::new())).is_empty());
    assert_eq!(
        ids(Some(vec![LexicalField::Body, LexicalField::Body])),
        vec![2]
    );
    // Filter-only Source* tags are never searchable fields.
    assert!(ids(Some(vec![LexicalField::SourceImageSemantic])).is_empty());
    assert!(ids(Some(vec![LexicalField::SourceOcr])).is_empty());
    assert!(ids(Some(vec![LexicalField::SourceAsr])).is_empty());
}
/// Folding must be symmetric: query and index sides both pass through
/// `ps-text::fold` (lowercase, full-width, diacritics, traditional Chinese),
/// so any of those spellings has to reach the same document on both backends.
fn fold_equivalence<B: SearchBackend>(open: fn(&Path) -> Result<B, LexicalError>) {
    let backend = open(&unique_test_dir("s-fold")).unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(doc(50, &[(LexicalField::Name, "繁體電腦學說.txt".into())])),
            IndexOp::Upsert(doc(
                51,
                &[(LexicalField::Body, "ＡＢＣ１２３ 全形資料".into())],
            )),
            IndexOp::Upsert(doc(
                52,
                &[(LexicalField::Name, "Café_Über_Straße.txt".into())],
            )),
            IndexOp::Upsert(doc(53, &[(LexicalField::Body, "cafe\u{301} naive".into())])),
            IndexOp::Upsert(doc(54, &[(LexicalField::Name, "ひらがな曲.txt".into())])),
            IndexOp::Upsert(doc(55, &[(LexicalField::Body, "한글 문서".into())])),
            IndexOp::Upsert(doc(56, &[(LexicalField::Name, "🙂rocket.txt".into())])),
            IndexOp::Upsert(doc(
                57,
                &[(LexicalField::Body, "plain english text".into())],
            )),
            IndexOp::Upsert(doc(58, &[(LexicalField::Name, "简体电脑学说.txt".into())])),
            IndexOp::Upsert(doc(
                59,
                &[(LexicalField::Name, "一二三四五六七八九十.txt".into())],
            )),
            IndexOp::Upsert(doc(60, &[(LexicalField::Path, "D:/繁體資料夾".into())])),
        ])
        .unwrap();

    let ids = |query: &str| {
        let mut got: Vec<u64> = backend
            .search(&request(query, 20))
            .unwrap()
            .hits
            .iter()
            .map(|hit| hit.object_id.0)
            .collect();
        got.sort_unstable();
        got
    };
    let name_only = |query: &str| {
        let mut req = request(query, 20);
        req.search_fields = Some(vec![LexicalField::Name]);
        let mut got: Vec<u64> = backend
            .search(&req)
            .unwrap()
            .hits
            .iter()
            .map(|hit| hit.object_id.0)
            .collect();
        got.sort_unstable();
        got
    };

    // F-O2: traditional document, simplified query, and the reverse.
    assert!(
        ids("电脑").contains(&50),
        "simplified query misses traditional name"
    );
    assert!(
        ids("電腦").contains(&58),
        "traditional query misses simplified name"
    );
    // Full-width document reached by half-width queries in both spellings.
    assert!(ids("ABC123").contains(&51));
    assert!(ids("ａｂｃ１２３").contains(&51));
    assert!(
        ids("全形资料").contains(&51),
        "traditional query misses folded body"
    );
    // F-N1: diacritics, ligatures and NFD input collapse onto one form.
    assert!(ids("cafe").contains(&52));
    assert!(ids("CAFÉ").contains(&52));
    assert!(ids("uber").contains(&52));
    assert!(ids("strasse").contains(&52));
    assert!(ids("café").contains(&53));
    assert!(ids("cafe\u{301}").contains(&53));
    // Kana and hangul are identity folds and stay searchable.
    assert!(ids("ひらがな").contains(&54));
    assert!(ids("한글").contains(&55));
    // Four-byte characters are safe query terms: no panic, no stray hit.
    assert!(
        !ids("🙂").contains(&57),
        "emoji query must not match sibling rows"
    );
    assert!(!ids("🙂").contains(&51));
    assert!(!ids("🚀").contains(&57));
    // MIN_NGRAM - 1: a lone ASCII character stays below the Name/Path ngram
    // floor. The legacy body path still treats it as a token prefix
    // (`cafe` starts with `c`), which is long-standing semantics shared by
    // both backends' legacy matcher; pin only that unrelated bodies stay out.
    assert!(
        !ids("c").contains(&57),
        "lone ASCII char recalled an unrelated body"
    );
    // F-M1 boundary: a contiguous CJK Name substring recalls at 7, 8, 9 and
    // 10 characters. 7 and 8 are in the ngram dictionary; 9 and 10 go
    // through the word-field regex fallback on both backends. A needle above
    // the boundary that is not present must still miss.
    assert_eq!(name_only("一二三四五六七"), vec![59]);
    assert_eq!(name_only("一二三四五六七八"), vec![59]);
    assert_eq!(name_only("一二三四五六七八九"), vec![59]);
    assert_eq!(name_only("一二三四五六七八九十"), vec![59]);
    assert!(name_only("一二三四五六七八一").is_empty());
    // Path fields fold exactly like names.
    assert!(ids("繁体资料夹").contains(&60));
}

// ---------- per-backend wrappers (contract macro result) ----------

macro_rules! contract_suite {
    ($backend:ty, $prefix:ident) => {
        mod $prefix {
            use super::*;

            #[test]
            fn empty_index_yields_no_hits() {
                super::empty_index_yields_no_hits::<$backend>(<$backend>::open);
            }

            #[test]
            fn one_doc_exact_name_and_body_and_path() {
                super::one_doc_exact_name_and_body_and_path::<$backend>(<$backend>::open);
            }

            #[test]
            fn many_docs_topk_cap_and_ordering() {
                super::many_docs_topk_cap_and_ordering::<$backend>(<$backend>::open);
            }

            #[test]
            fn prefix_matches() {
                super::prefix_matches::<$backend>(<$backend>::open);
            }

            #[test]
            fn mixed_case_name_substring_matches() {
                super::mixed_case_name_substring_matches::<$backend>(<$backend>::open);
            }

            #[test]
            fn phrase_requires_contiguous_text() {
                super::phrase_requires_contiguous_text::<$backend>(<$backend>::open);
            }

            #[test]
            fn and_terms_recall_and_phrase_ladder() {
                super::and_terms_recall_and_phrase_ladder::<$backend>(<$backend>::open);
            }

            #[test]
            fn and_terms_phrase_boost_is_configurable() {
                super::and_terms_phrase_boost_is_configurable::<$backend>(<$backend>::open);
            }

            #[test]
            fn and_terms_keeps_name_substring_flank() {
                super::and_terms_keeps_name_substring_flank::<$backend>(<$backend>::open);
            }

            #[test]
            fn chinese_terms_hit() {
                super::chinese_terms_hit::<$backend>(<$backend>::open);
            }

            #[test]
            fn fold_equivalence() {
                super::fold_equivalence::<$backend>(<$backend>::open);
            }

            #[test]
            fn cjk_bigram_precision() {
                super::cjk_bigram_precision::<$backend>(<$backend>::open);
            }

            #[test]
            fn single_cjk_name_substring() {
                super::single_cjk_name_substring::<$backend>(<$backend>::open);
            }

            #[test]
            fn cjk_bigram_bonus_is_configurable() {
                super::cjk_bigram_bonus_is_configurable::<$backend>(<$backend>::open);
            }

            #[test]
            fn field_boost_orders_results() {
                super::field_boost_orders_results::<$backend>(<$backend>::open);
            }

            #[test]
            fn filters_cut_candidates() {
                super::filters_cut_candidates::<$backend>(<$backend>::open);
            }

            #[test]
            fn filter_algebra_same_field_or_cross_field_and() {
                super::filter_algebra_same_field_or_cross_field_and::<$backend>(<$backend>::open);
            }

            #[test]
            fn directory_prefix_filter_contract() {
                super::directory_prefix_filter_contract::<$backend>(<$backend>::open);
            }

            #[test]
            fn update_delete_reinsert_roundtrip() {
                super::update_delete_reinsert_roundtrip::<$backend>(<$backend>::open);
            }

            #[test]
            fn point_get_returns_stored_fields_and_missing_is_none() {
                super::point_get_returns_stored_fields_and_missing_is_none::<$backend>(
                    <$backend>::open,
                );
            }

            #[test]
            fn batch_too_large_rejected() {
                super::batch_too_large_rejected::<$backend>(<$backend>::open);
            }

            #[test]
            fn query_caps_upheld() {
                super::query_caps_upheld::<$backend>(<$backend>::open);
            }

            #[test]
            fn empty_query_matches_nothing() {
                super::empty_query_matches_nothing::<$backend>(<$backend>::open);
            }

            #[test]
            fn common_and_rare_terms() {
                super::common_and_rare_terms::<$backend>(<$backend>::open);
            }

            #[test]
            fn section_field_searchable() {
                super::section_field_searchable::<$backend>(<$backend>::open);
            }

            #[test]
            fn search_fields_allowlist_restricts_matching() {
                super::search_fields_allowlist_restricts_matching::<$backend>(<$backend>::open);
            }
        }
    };
}

contract_suite!(MemoryBackend, memory_backend_contract);
contract_suite!(TantivyBackend, tantivy_backend_contract);

#[test]
fn tantivy_compact_applies_budget_and_preserves_docs() {
    let backend = TantivyBackend::open_in_memory().unwrap();
    for id in 0..10u64 {
        backend
            .apply_batch(&[IndexOp::Upsert(doc(
                id,
                &[(LexicalField::Name, format!("budgeted_merge_{id}.txt"))],
            ))])
            .unwrap();
    }
    let before = backend.stats().unwrap().segment_count;
    backend
        .compact(ps_search::backend::CompactBudget {
            max_merge_bytes: 64 * 1024 * 1024,
            max_cpu_ms: Some(1000),
        })
        .unwrap();
    let after = backend.stats().unwrap().segment_count;
    assert!(
        after <= before,
        "segment count grew after compact: {before}->{after}"
    );
    assert_eq!(backend.stats().unwrap().doc_count, 10);
    assert_eq!(
        backend.search(&request("budgeted", 20)).unwrap().hits.len(),
        10
    );
    backend
        .compact(ps_search::backend::CompactBudget {
            max_merge_bytes: 0,
            max_cpu_ms: None,
        })
        .unwrap();
}
