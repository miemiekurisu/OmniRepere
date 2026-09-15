//! Cross-process mirror semantics (ADR-EXEC-002 §2): a writer backend
//! commits, a read-only mirror opened on the SAME directory observes the
//! commit through its per-call `reader.reload()`. In-process simulation
//! of the searchd/indexd pair — Windows file-lock behavior rides along.

use std::path::Path;

use ps_search::{IndexOp, LexicalRequest, ObjectId, SearchBackend, SearchDoc, TantivyBackend};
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
        filters: Vec::new(),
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
        filters: Vec::new(),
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
