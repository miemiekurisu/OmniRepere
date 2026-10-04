//! CJK body-query semantics probe (temp during correctness pass): the L1
//! concept lane indexes segments as `en zh score` (e.g. `zebra 斑马 0.87`)
//! into the Body field; a single CJK term like 斑马 must match them.

use std::collections::HashMap;

use ps_search::ObjectId;
use ps_search::backend::{IndexOp, LexicalField, LexicalRequest, SearchBackend};
use ps_search::tantivy_backend::TantivyBackend;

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

fn concept_backend() -> TantivyBackend {
    let backend = TantivyBackend::open_in_memory().unwrap();
    backend
        .apply_batch(&[
            IndexOp::Upsert(ps_search::backend::SearchDoc {
                object_id: ObjectId(1),
                parent_object_id: None,
                fields: [
                    (LexicalField::Name, "DSC00916.JPG".into()),
                    (LexicalField::Body, "zebra 斑马 0.87".into()),
                ]
                .into_iter()
                .collect(),
            }),
            IndexOp::Upsert(ps_search::backend::SearchDoc {
                object_id: ObjectId(2),
                parent_object_id: None,
                fields: [
                    (LexicalField::Name, "DSC01003.JPG".into()),
                    (LexicalField::Body, "giraffe 长颈鹿 0.62".into()),
                ]
                .into_iter()
                .collect(),
            }),
        ])
        .unwrap();
    backend
}

#[test]
fn body_single_cjk_term_matches_concept_segment() {
    let backend = concept_backend();
    let hits = backend.search(&request("斑马", 10)).unwrap();
    assert_eq!(hits.hits.len(), 1, "斑马 must match the zebra concept body");
    assert_eq!(hits.hits[0].object_id, ObjectId(1));

    let hits = backend.search(&request("长颈鹿", 10)).unwrap();
    assert_eq!(
        hits.hits.len(),
        1,
        "长颈鹿 must match the giraffe concept body"
    );
    assert_eq!(hits.hits[0].object_id, ObjectId(2));
}

#[test]
fn body_multi_token_cjk_matches_concept_segment() {
    let backend = concept_backend();
    let hits = backend.search(&request("斑马 0.87", 10)).unwrap();
    assert!(
        hits.hits.iter().any(|h| h.object_id == ObjectId(1)),
        "multi-token CJK query must still reach the concept body"
    );
}

#[test]
fn body_ascii_single_still_works() {
    let backend = concept_backend();
    let hits = backend.search(&request("zebra", 10)).unwrap();
    assert_eq!(hits.hits.len(), 1);
    assert_eq!(hits.hits[0].object_id, ObjectId(1));
}
