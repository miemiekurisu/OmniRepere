//! Offline probe: open the COPIED live content-index tantivy dir and dump
//! what a 斑马/zebra query actually matches, including stored fields.
//! Diagnostic tool during the correctness pass — path comes from env.

use std::collections::HashMap;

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

#[test]
fn probe_live_content_index() {
    let dir = match std::env::var("PS_PROBE_CONTENT_DIR") {
        Ok(dir) => std::path::PathBuf::from(dir),
        Err(_) => {
            eprintln!("PS_PROBE_CONTENT_DIR not set; skipped");
            return;
        }
    };
    let backend = TantivyBackend::open(&dir).unwrap();
    eprintln!("doc_count = {:?}", backend.stats().unwrap().doc_count);

    for q in ["DSC00916", "斑", "马", "鹿", "0.87"] {
        let hits = backend.search(&request(q, 5)).unwrap();
        eprintln!("query [{q}]: {} hits", hits.hits.len());
        for hit in &hits.hits {
            eprintln!(
                "  obj={:?} score={:.4} name={:?} path={:?} parent={:?}",
                hit.object_id, hit.score, hit.name, hit.path, hit.parent
            );
        }
    }

    // Raw term walkover: which body tokens start with 斑?
    // (via a regex-free probe: search single CJK chars)
    for q in ["斑", "马", "鹿"] {
        let hits = backend.search(&request(q, 3)).unwrap();
        eprintln!("single char [{q}]: {} hits", hits.hits.len());
    }

    // Write-back slot check: the same backend path is what the daemon used.
    backend
        .apply_batch(&[IndexOp::Upsert(ps_search::backend::SearchDoc {
            object_id: ps_search::ObjectId(u64::MAX),
            parent_object_id: None,
            fields: [(LexicalField::Body, "zebra 斑马 0.87".into())]
                .into_iter()
                .collect(),
        })])
        .expect("probe write");
    let hits = backend.search(&request("斑马", 5)).unwrap();
    eprintln!(
        "after writing fresh concept doc: 斑马 hits = {} (first obj = {:?})",
        hits.hits.len(),
        hits.hits.first().map(|h| h.object_id)
    );
}
