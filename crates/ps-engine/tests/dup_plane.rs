//! Duplicate-plane publication end to end: the ingest process publishes, and a
//! separate read-only query plane (the shape `personal-queryd` runs) folds the
//! same pair into one result with `duplicates = 1`, expands the group, and
//! answers hover samples. This is the evidence v1.2 doc §13 / 验收场景 R needs,
//! and it runs against the real filesystem, real state store and real mirrors.

use ps_engine::dupplane;
use ps_engine::{Engine, service::IndexService};
use ps_ipc::{Request, Response};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn tmp_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let path = PathBuf::from("_tmp/tests/ps-engine/dup-plane")
        .join(format!("{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&path).expect("create integration tmp");
    path
}

fn poll<T>(label: &str, secs: u64, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "{label} did not converge within {secs}s"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn search(engine: &Engine, query: &str) -> Vec<ps_ipc::SearchHit> {
    match engine.handle(Request::Search {
        query: query.to_owned(),
        top_k: 10,
    }) {
        Response::SearchFound { hits, .. } => hits,
        other => panic!("search must answer, got {other:?}"),
    }
}

#[test]
fn published_plane_lets_a_query_mirror_fold_duplicates() {
    let data = tmp_path("engine");
    let corpus_a = tmp_path("corpus-a");
    let corpus_b = tmp_path("corpus-b");
    std::fs::write(corpus_a.join("gamma_shared.txt"), b"dup plane evidence").expect("write a");
    std::fs::write(corpus_b.join("delta_shared.txt"), b"dup plane evidence").expect("write b");

    let engine = Arc::new(Engine::open(&data).expect("engine opens"));
    for root in [&corpus_a, &corpus_b] {
        let ack = engine.handle(Request::AddRoot {
            root: root.to_string_lossy().into_owned(),
            label: root
                .file_name()
                .expect("root name")
                .to_string_lossy()
                .into_owned(),
        });
        assert!(matches!(ack, Response::Ack { .. }), "root failed: {ack:?}");
    }
    // Nothing is published yet: the plane only exists once the ingest side has
    // group rows to publish.
    assert!(
        dupplane::load_current(&data).is_none(),
        "a fresh data dir has no published plane"
    );

    let mut service = IndexService::start(Arc::clone(&engine));

    let folded = poll("ingest plane folds the pair", 60, || {
        search(&engine, "gamma_shared")
            .into_iter()
            .find(|hit| hit.duplicates == 1 && hit.group_token.is_some())
    });
    let token = folded.group_token.expect("fold carries token");

    // The maintenance loop publishes on its own clock; asserting on the plane
    // file (not on a hand-call) is what proves the wiring is live.
    // The service publishes on its own clock, and the first tick may land
    // before ingest has grouped anything, so wait for a snapshot that
    // actually carries the group rather than merely for a file.
    let snapshot = poll("duplicate plane published by the service", 60, || {
        dupplane::load_current(&data).filter(|plane| plane.group_count() >= 1)
    });
    assert!(
        snapshot.group_count() >= 1 && snapshot.meta_count() >= 2,
        "published plane must carry the group and its members: rev {} groups {} metas {}",
        snapshot.revision(),
        snapshot.group_count(),
        snapshot.meta_count()
    );
    assert!(
        snapshot
            .pointer(folded.object_id)
            .is_some_and(|pointer| pointer == token),
        "the reverse pointer for the folded row is published"
    );
    assert!(
        engine
            .publish_dup_plane()
            .expect("idempotent publish")
            .is_none(),
        "an unmoved group plane publishes nothing again"
    );

    // A second, independent query plane over the same data dir: this is the
    // process shape the GUI talks to, and its state plane is empty by design.
    let query = Engine::open_query_plane_with_wait(&data, Duration::from_secs(5))
        .expect("query plane opens");
    let mirrored = poll("query mirror folds duplicates", 30, || {
        search(&query, "gamma_shared")
            .into_iter()
            .find(|hit| hit.duplicates == 1 && hit.group_token.is_some())
    });
    assert_eq!(
        mirrored.group_token, folded.group_token,
        "both planes must agree on the group token"
    );
    assert!(
        !mirrored.duplicate_sample.is_empty(),
        "hover samples come from the published plane"
    );
    assert!(
        mirrored
            .duplicate_sample
            .iter()
            .any(|sample| sample.path.ends_with("delta_shared.txt")),
        "the other physical location is named: {:?}",
        mirrored.duplicate_sample
    );

    let Response::ContentGroupList { hits, .. } =
        query.handle(Request::ContentGroup { token, top_k: 10 })
    else {
        panic!("content group must answer");
    };
    assert_eq!(hits.len(), 2, "both locations expand: {hits:?}");

    let Response::RootList { roots } = query.handle(Request::ListRoots) else {
        panic!("roots must list from the query plane too");
    };
    let owner = roots
        .into_iter()
        .find(|root| mirrored.path.starts_with(&root.path))
        .expect("the folded row belongs to a registered root");
    let twins = match query.handle(Request::Duplicates {
        root_id: u64::try_from(owner.id).expect("root id fits"),
        object_id: mirrored.object_id,
        top_k: 10,
    }) {
        Response::DuplicateList { hits, .. } => hits,
        other => panic!("duplicates must answer, got {other:?}"),
    };
    assert_eq!(twins.len(), 1, "one twin of the folded row: {twins:?}");

    service.stop();
    engine.shutdown_indexers().expect("indexers stop");
}

#[test]
fn restart_republishes_the_plane_without_new_content() {
    // Regression: the group revision counter is per-process and restarts at 0,
    // so a reopened ingest plane used to read its own revision as "no data" and
    // never publish again. Acceptance scenario R then had no plane to mirror
    // even though the durable group rows were intact.
    let data = tmp_path("reopen");
    let corpus = tmp_path("reopen-corpus");
    std::fs::write(corpus.join("epsilon_one.txt"), b"restart evidence").expect("write one");
    std::fs::write(corpus.join("epsilon_two.txt"), b"restart evidence").expect("write two");

    {
        let engine = Arc::new(Engine::open(&data).expect("first engine opens"));
        let ack = engine.handle(Request::AddRoot {
            root: corpus.to_string_lossy().into_owned(),
            label: corpus
                .file_name()
                .expect("root name")
                .to_string_lossy()
                .into_owned(),
        });
        assert!(matches!(ack, Response::Ack { .. }), "root failed: {ack:?}");
        let mut service = IndexService::start(Arc::clone(&engine));
        poll("first process folds the pair", 60, || {
            search(&engine, "epsilon_one")
                .into_iter()
                .find(|hit| hit.duplicates == 1 && hit.group_token.is_some())
        });
        poll("first process publishes the plane", 60, || {
            dupplane::load_current(&data).filter(|plane| plane.group_count() >= 1)
        });
        service.stop();
        engine.shutdown_indexers().expect("indexers stop");
    }

    // Same data dir, brand new process state: nothing new was written and the
    // revision counter is back at 0, yet publication must still happen.
    let engine = Engine::open(&data).expect("second engine opens");
    let report = engine
        .publish_dup_plane()
        .expect("reopen publishes")
        .expect("a reopened ingest plane republishes the durable groups");
    assert!(
        report.groups >= 1 && report.metas >= 2,
        "the durable groups are republished: {report:?}"
    );
    let plane = dupplane::load_current(&data).expect("the reopened plane is readable");
    assert_eq!(
        plane.group_count(),
        report.groups,
        "the reader sees the snapshot that was just published"
    );
    assert!(
        plane.revision() > 0,
        "the reopened snapshot keeps the durable revision numbering: {}",
        plane.revision()
    );
    assert!(
        engine
            .publish_dup_plane()
            .expect("idempotent publish")
            .is_none(),
        "a second call for the same revision does nothing"
    );
}
