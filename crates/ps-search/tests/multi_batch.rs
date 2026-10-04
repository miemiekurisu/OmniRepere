//! Batch 0E follow-up regression: sustained multi-batch upserts stay visible
//! across generations (Windows AV kill of writer threads previously caused
//! silent doc loss — see _tmp/audit/batch-0e-fix/).

use ps_search::backend::{IndexOp, LexicalField, SearchBackend, SearchDoc};
use ps_search::tantivy_backend::TantivyBackend;
use std::collections::HashMap;

const BATCHES: u64 = 8;
const CHUNK: u64 = 500;

/// Upstream Windows commit race (ADR-SEARCH-002) fails ~1/20 commits; retry
/// the batch bounded, mirroring the ingest-side warnandskip tolerance.
fn apply_tolerant(backend: &TantivyBackend, ops: &[IndexOp]) -> u64 {
    for _ in 0..3 {
        match backend.apply_batch(ops) {
            Ok(token) => return token.value(),
            Err(_) => continue,
        }
    }
    panic!("3 consecutive commit failures: upstream race persisted");
}

fn upsert(id: u64) -> IndexOp {
    let mut fields = HashMap::new();
    fields.insert(
        LexicalField::Name,
        format!("zn{b:02}{i:04}.txt", b = id / CHUNK, i = id % CHUNK),
    );
    fields.insert(LexicalField::Path, format!("e:\\replay\\{id}"));
    fields.insert(LexicalField::Extension, "txt".to_owned());
    fields.insert(LexicalField::Body, String::new());
    IndexOp::Upsert(SearchDoc {
        object_id: ps_search::ObjectId(id),
        parent_object_id: None,
        fields,
    })
}

#[test]
fn tantivy_ram_sustained_batches_all_searchable() {
    let backend = TantivyBackend::open_in_memory().expect("open ram");
    for b in 0..BATCHES {
        let ops: Vec<IndexOp> = ((b * CHUNK)..((b + 1) * CHUNK)).map(upsert).collect();
        let token = apply_tolerant(&backend, &ops);
        assert_eq!(token, b + 2);
    }
    let stats = backend.stats().expect("stats");
    assert_eq!(stats.doc_count, BATCHES * CHUNK);
    for probe in [0, CHUNK / 2, CHUNK, BATCHES * CHUNK - 2] {
        let name = format!("zn{b:02}{i:04}", b = probe / CHUNK, i = probe % CHUNK);
        let req = ps_search::backend::LexicalRequest {
            query: name.clone(),
            top_k: 5,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        };
        let res = backend.search(&req).expect("search");
        assert!(
            res.hits.iter().any(|h| h.name.starts_with(&name)),
            "doc {name} not searchable"
        );
    }
}

#[test]
fn tantivy_disk_sustained_batches_reopen_intact() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-search")
        .join("multi-batch")
        .join(format!(
            "{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .subsec_nanos()
        ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    {
        let backend = TantivyBackend::open(&dir).expect("open");
        for b in 0..BATCHES {
            let ops: Vec<IndexOp> = ((b * CHUNK)..((b + 1) * CHUNK)).map(upsert).collect();
            let _ = apply_tolerant(&backend, &ops);
        }
        let stats = backend.stats().expect("stats");
        assert_eq!(stats.doc_count, BATCHES * CHUNK);
    }
    let backend = TantivyBackend::open(&dir).expect("reopen");
    let stats = backend.stats().expect("stats");
    assert_eq!(stats.doc_count, BATCHES * CHUNK);
}
