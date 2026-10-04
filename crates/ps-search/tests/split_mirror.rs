//! Cross-process mirror semantics (ADR-EXEC-002 §2): a writer backend
//! commits, a read-only mirror opened on the SAME directory observes the
//! commit through its per-call `reader.reload()`. In-process simulation
//! of the searchd/indexd pair — Windows file-lock behavior rides along.

use std::path::Path;

use ps_search::{
    IndexOp, LexicalError, LexicalRequest, ObjectId, SearchBackend, SearchDoc, TantivyBackend,
};
use std::collections::HashMap;

fn tmp_dir(name: &str) -> std::path::PathBuf {
    // repo-root anchored (not `..`-relative, which lands under `crates/`).
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-search")
        .join(format!(
            "{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
    std::fs::create_dir_all(&dir).expect("tmp dir");
    dir
}

#[test]
fn writer_commit_visible_to_read_only_mirror() {
    let dir = tmp_dir("split-mirror");

    // ingest process: writer lives here
    let writer = TantivyBackend::open(&dir).expect("writer opens");
    let mut fields = HashMap::new();
    fields.insert(
        ps_search::LexicalField::Body,
        "斑马在草原上奔跑 elephant".to_owned(),
    );
    fields.insert(ps_search::LexicalField::Name, "DSC01003.JPG".to_owned());
    let doc = SearchDoc {
        object_id: ObjectId(0x7700_0000_0001),
        parent_object_id: None,
        fields,
    };
    writer
        .apply_batch(&[IndexOp::Upsert(doc)])
        .expect("commit one doc");

    // query process: no writer anywhere
    let mirror = TantivyBackend::open_read_only(&dir).expect("mirror opens read-only");
    let request = LexicalRequest {
        query: "斑马".to_owned(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    let topk = mirror.search(&request).expect("mirror search");
    assert!(
        topk.hits
            .iter()
            .any(|hit| hit.object_id.0 == 0x7700_0000_0001),
        "mirror must see the writer's commit after its own reload; got {:?}",
        topk.hits
    );

    // second commit from the ingest process appears at the NEXT mirror
    // query without any mirror-side mutation (dirty-read semantics)
    let mut fields2 = HashMap::new();
    fields2.insert(ps_search::LexicalField::Body, "长颈鹿 giraffe".to_owned());
    fields2.insert(ps_search::LexicalField::Name, "zoo.png".to_owned());
    let doc2 = SearchDoc {
        object_id: ObjectId(0x7700_0000_0002),
        parent_object_id: None,
        fields: fields2,
    };
    writer
        .apply_batch(&[IndexOp::Upsert(doc2)])
        .expect("commit2");
    let request2 = LexicalRequest {
        query: "giraffe".to_owned(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    let topk2 = mirror.search(&request2).expect("mirror search 2");
    assert!(
        topk2.hits.iter().any(|h| h.object_id.0 == 0x7700_0000_0002),
        "mirror picks up new commits transparently"
    );

    // mirror refuses writes by contract
    let res = mirror.apply_batch(&[IndexOp::Delete(ObjectId(1))]);
    assert!(res.is_err(), "read-only mirror rejects apply_batch");
}

/// Dirty-read fallback (ADR-EXEC-002 §2, real-media smoke finding): a
/// query plane pointed at a data dir whose mirrors the ingest process has
/// not created yet must open as an EMPTY backend, answer searches with
/// zero hits, and never write to the filesystem.
#[test]
fn read_only_or_empty_missing_dir_opens_empty_ram_mirror() {
    let root = tmp_dir("empty-fallback");
    let missing = root.join("object-index");
    assert!(!missing.exists(), "precondition: mirror dir absent");

    let backend = TantivyBackend::open_read_only_or_empty(&missing).expect("empty fallback");
    let request = LexicalRequest {
        query: "anything".to_owned(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    let topk = backend.search(&request).expect("search on empty mirror");
    assert_eq!(topk.hits.len(), 0, "no mirror dir => nothing indexed");

    // get() on the empty mirror must also behave (no panic, None result)
    assert_eq!(backend.get(ObjectId(1)).expect("get on empty mirror"), None);

    // query side must NOT have materialized the ingest-owned dirs
    assert!(
        !missing.exists(),
        "query plane must not create the ingest-owned mirror dir"
    );
    // ...and the parent tmp dir stays usable (no accidental writes)
    let leftovers: Vec<_> = std::fs::read_dir(&root).expect("root readable").collect();
    assert!(
        leftovers.is_empty(),
        "query side wrote files: {leftovers:?}"
    );
}

/// The empty fallback shares the ingest schema by construction; behavior
/// parity is what the coordinator can observe: a tokenized CJK query on
/// the ram mirror answers cleanly (no error) instead of failing on a
/// missing-field schema drift.
#[test]
fn empty_ram_mirror_answers_cjk_query_like_disk_mirror() {
    let dir = tmp_dir("behavior-parity");
    let ram = TantivyBackend::open_read_only_or_empty(&dir.join("absent-x")).expect("ram mirror");
    let disk = TantivyBackend::open(&dir).expect("disk mirror opens");
    let _ = disk; // presence proves the on-disk path still opens
    let request = LexicalRequest {
        query: "斑马".to_owned(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    let hits = ram.search(&request).expect("cjk query on ram mirror");
    assert_eq!(hits.hits.len(), 0, "empty mirror: no hits, no error");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Cross-process visibility end-to-end: empty fallback opened BEFORE the
/// writer exists, writer commits later, mirror REOPEN observes the commit
/// (the running ram reader cannot see a dir that appeared after open —
/// daemon restart is the documented pickup path).
#[test]
fn fallback_then_ingest_then_reopen_sees_commit() {
    let root = tmp_dir("fallback-then-commit");
    let mirror_dir = root.join("object-index");

    // queryd cold-starts first (fallback engages)
    let cold = TantivyBackend::open_read_only_or_empty(&mirror_dir).expect("cold fallback opens");
    let request = LexicalRequest {
        query: "斑马".to_owned(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    assert_eq!(
        cold.search(&request).expect("cold search").hits.len(),
        0,
        "cold plane: nothing indexed"
    );

    // ingest starts later: Engine::open creates its mirror dirs first,
    // then opens the writer (MmapDirectory requires an existing dir)
    std::fs::create_dir_all(&mirror_dir).expect("ingest creates mirror dir");
    let writer = TantivyBackend::open(&mirror_dir).expect("writer opens on fresh dir");
    let mut fields = HashMap::new();
    fields.insert(ps_search::LexicalField::Body, "斑马在草原上奔跑".to_owned());
    writer
        .apply_batch(&[IndexOp::Upsert(SearchDoc {
            object_id: ObjectId(0x7700_0000_0002),
            parent_object_id: None,
            fields,
        })])
        .expect("commit");

    // queryd restart picks up the now-existing mirror
    let warm = TantivyBackend::open_read_only(&mirror_dir).expect("warm mirror opens");
    let topk = warm.search(&request).expect("warm search");
    assert_eq!(topk.hits.len(), 1, "restart observes the ingest commit");
}

/// Warm path of the dirty-read fallback: when the mirror already exists,
/// open_read_only_or_empty must return the DISK backend (writer commits
/// after open become visible via per-call reload), not a ram snapshot.
#[test]
fn read_only_or_empty_existing_dir_sees_later_commit() {
    let dir = tmp_dir("warm-fallback");
    let writer = TantivyBackend::open(&dir).expect("writer opens");
    let mirror = TantivyBackend::open_read_only_or_empty(&dir).expect("warm mirror opens");
    let request = LexicalRequest {
        query: "zebra".to_owned(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    assert_eq!(mirror.search(&request).expect("first search").hits.len(), 0);
    let mut fields = HashMap::new();
    fields.insert(ps_search::LexicalField::Body, "zebra runs fast".to_owned());
    writer
        .apply_batch(&[IndexOp::Upsert(SearchDoc {
            object_id: ObjectId(0x7700_0000_0003),
            parent_object_id: None,
            fields,
        })])
        .expect("commit after mirror open");
    let topk = mirror.search(&request).expect("second search");
    assert_eq!(
        topk.hits.len(),
        1,
        "warm mirror must follow writer commits via per-call reload"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn read_only_or_empty_existing_empty_dir_opens_empty_ram_mirror() {
    let dir = tmp_dir("empty-existing-dir");
    assert!(dir.exists() && dir.is_dir());
    assert!(std::fs::read_dir(&dir).expect("empty dir").next().is_none());

    let backend = TantivyBackend::open_read_only_or_empty(&dir).expect("empty dir fallback");
    let request = LexicalRequest {
        query: "anything".to_owned(),
        top_k: 10,
        boosts: HashMap::new(),
        filter_expr: None,
        filters: Vec::new(),
        and_terms: false,
        ..Default::default()
    };
    assert_eq!(
        backend.search(&request).expect("empty search").hits.len(),
        0
    );
    assert!(
        std::fs::read_dir(&dir)
            .expect("dir still readable")
            .next()
            .is_none(),
        "the empty fallback must not materialize files in the query-owned path"
    );
}

#[test]
fn read_only_or_empty_corrupt_meta_is_not_hidden_as_empty() {
    let dir = tmp_dir("corrupt-meta");
    {
        let writer = TantivyBackend::open(&dir).expect("writer opens");
        let mut fields = HashMap::new();
        fields.insert(
            ps_search::LexicalField::Body,
            "must not disappear".to_owned(),
        );
        writer
            .apply_batch(&[IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(0x7700_0000_0004),
                parent_object_id: None,
                fields,
            })])
            .expect("commit creates meta");
    }

    std::fs::write(dir.join("meta.json"), vec![0xff, 0xff]).expect("corrupt meta");
    let result = TantivyBackend::open_read_only_or_empty(&dir);
    let Err(err) = result else {
        panic!("corruption must not become an empty result");
    };
    assert!(
        matches!(err, LexicalError::Corrupt(_)),
        "expected typed corruption, got {err:?}"
    );
}

#[test]
fn read_only_or_empty_schema_drift_is_not_hidden_as_empty() {
    let dir = tmp_dir("schema-drift");
    {
        let writer = TantivyBackend::open(&dir).expect("writer opens");
        let mut fields = HashMap::new();
        fields.insert(
            ps_search::LexicalField::Body,
            "schema drift sentinel".to_owned(),
        );
        writer
            .apply_batch(&[IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(0x7700_0000_0005),
                parent_object_id: None,
                fields,
            })])
            .expect("commit creates schema");
    }

    let meta_path = dir.join("meta.json");
    let meta = std::fs::read_to_string(&meta_path).expect("meta readable");
    assert!(meta.contains("object_id"), "unexpected meta shape: {meta}");
    std::fs::write(&meta_path, meta.replace("object_id", "legacy_object_id")).expect("drift meta");

    let result = TantivyBackend::open_read_only_or_empty(&dir);
    let Err(err) = result else {
        panic!("schema drift must not become an empty result");
    };
    assert!(
        matches!(err, LexicalError::VersionMismatch(_)),
        "expected typed version/schema mismatch, got {err:?}"
    );
}
