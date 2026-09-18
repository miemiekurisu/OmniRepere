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
    let path = PathBuf::from("_tmp/tests/ps-engine/content-identity")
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

#[test]
fn duplicate_files_fold_to_one_result_and_token_expands_cross_root_group() {
    let data = tmp_path("engine");
    let corpus_a = tmp_path("corpus-a");
    let corpus_b = tmp_path("corpus-b");
    std::fs::write(corpus_a.join("alpha_shared.txt"), b"batch two f").expect("write alpha");
    std::fs::write(corpus_b.join("beta_shared.txt"), b"batch two f").expect("write beta");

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
        assert!(
            matches!(ack, Response::Ack { .. }),
            "root registration failed: {ack:?}"
        );
    }

    let mut service = IndexService::start(Arc::clone(&engine));
    let folded = poll("duplicate search folds across roots", 60, || {
        let Response::SearchFound { hits, .. } = engine.handle(Request::Search {
            query: "shared".into(),
            top_k: 10,
        }) else {
            panic!("search must answer");
        };
        (hits.len() == 1 && hits[0].duplicates == 1 && hits[0].group_token.is_some())
            .then_some(hits)
    });
    let token = folded[0].group_token.expect("fold row carries group token");

    let group = poll("full content group expands across roots", 30, || {
        let Response::ContentGroupList {
            token: response_token,
            hits,
            ..
        } = engine.handle(Request::ContentGroup { token, top_k: 10 })
        else {
            panic!("content group must answer");
        };
        assert_eq!(response_token, token);
        (hits.len() == 2).then_some(hits)
    });
    service.stop();

    let paths: Vec<_> = group
        .iter()
        .map(|hit| hit.path.clone())
        .filter(|path| path.ends_with("alpha_shared.txt") || path.ends_with("beta_shared.txt"))
        .collect();
    assert_eq!(
        paths.len(),
        2,
        "both roots appear in the expanded group: {paths:?}"
    );
}
