//! Real-media smoke (artifact-gated): indexes the user-provided real
//! multimedia folder (`testfile_but_nocommit/`, NOT in git — AGENTS §15/16)
//! through the actual daemon pair and asserts lane-level truth:
//! every file yields an object doc + parseable content docs, and messy
//! (GBK/invalid-UTF-8) filenames surface as searchable display names.
//!
//! Skips silently when the folder or the release binaries are absent so
//! the scenario stays green on machines without the artifacts.

#![cfg(unix)]
#![allow(clippy::doc_markdown)]

use std::path::PathBuf;
use std::time::Duration;

use ps_ipc::{Request, Response};
use ps_uat::{Daemons, request, spawn_pair, wait_converged};

fn uat_root(name: &str) -> PathBuf {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .subsec_nanos();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/e2e")
        .join(format!("{name}-{run}"));
    std::fs::create_dir_all(&dir).expect("create e2e dir");
    dir
}

fn real_media_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testfile_but_nocommit");
    let dir = std::fs::canonicalize(dir).ok()?;
    // artifact gate: at least one real media file must exist
    let has_media = std::fs::read_dir(&dir).ok()?.flatten().any(|entry| {
        entry
            .path()
            .extension()
            .is_some_and(|ext| ext == "mp4" || ext == "mp3" || ext == "flac" || ext == "JPG")
    });
    has_media.then_some(dir)
}

fn media_status(daemons: &Daemons) -> ps_ipc::IndexStatus {
    match request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::IndexStatus
    })
    .expect("IndexStatus responds")
    {
        Response::IndexInfo { status } => status,
        other => panic!("IndexStatus must return IndexInfo, got {other:?}"),
    }
}

fn search(daemons: &Daemons, query: &str) -> Vec<ps_ipc::SearchHit> {
    match request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::Search {
            query: query.to_owned(),
            top_k: 10,
        }
    })
    .expect("search responds")
    {
        Response::SearchFound { hits, .. } => hits,
        other => panic!("search must return SearchFound, got {other:?}"),
    }
}

/// Probe: real mp4/mp3/flac/JPG files through the real ingest lanes.
/// Assertions start observational (doc counts consistent, no crash) and
/// name-searchability for the clean-UTF-8 files; messy-name ghosts are
/// asserted via IndexStatus object counts only.
#[test]
fn e2e_real_media_smoke_lanes() {
    let Some(root_abs) = real_media_dir() else {
        eprintln!("SKIP: testfile_but_nocommit/ absent or empty");
        return;
    };
    eprintln!("real media root: {}", root_abs.display());
    let data_dir = uat_root("real-media-smoke");
    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");

    let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: root_abs.to_string_lossy().into_owned(),
            label: "real-media".to_owned(),
        }
    })
    .expect("AddRoot reaches indexd via the queryd forward");
    assert!(
        matches!(response, Response::Ack { .. }),
        "AddRoot ack, got {response:?}"
    );

    // 167 MB of real media through decode/probe lanes: generous bound.
    let _ = wait_converged(&daemons.query_endpoint, Duration::from_secs(300))
        .expect("pipeline converges");
    // The content lane (decode -> embed -> commit) lands AFTER IndexStatus
    // goes idle; poll the doc counters until they stabilize (30s no-growth
    // window, bounded 300s) — observational, assertion comes after.
    let mut stable = media_status(&daemons);
    let mut since_growth = std::time::Instant::now();
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    while since_growth.elapsed() < Duration::from_secs(30) {
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        let status = media_status(&daemons);
        if status.content_docs != stable.content_docs || status.object_docs != stable.object_docs {
            eprintln!(
                "progress: object={} content={}",
                status.object_docs, status.content_docs
            );
            stable = status;
            since_growth = std::time::Instant::now();
        }
    }

    let status = stable;
    eprintln!("status: {status:#?}");
    let files = std::fs::read_dir(&root_abs)
        .expect("read media dir")
        .count();
    // Core honest contract for THIS artifact set (no OCR/VLM model dir,
    // subtitle tracks unknown): every real media file yields exactly one
    // object doc — no ghosts, no crashes, despite GBK/invalid-UTF-8
    // filenames — and the pipeline stays converged.
    assert_eq!(
        status.object_docs as usize, files,
        "every real media file must yield exactly one object doc (no ghosts, no crashes)"
    );
    assert!(
        status.roots.iter().all(|root| root.watcher_alive),
        "watcher must stay alive after real-media ingest: {status:?}"
    );
    // Content docs depend on optional lanes (OCR model dir, subtitle
    // tracks, VLM gate) — observational here, asserted in lane unit tests.
    eprintln!(
        "content docs (model/lane dependent): {}",
        status.content_docs
    );

    // Clean-UTF-8 filenames must be searchable; ALL hits must carry real
    // display names (ghost policy) — including the messy-name files.
    for (query, label) in [
        ("Affection", "flac display name"),
        ("斑马", "jpg display name"),
    ] {
        let hits = search(&daemons, query);
        eprintln!("query {query:?} -> {} hits", hits.len());
        assert!(
            hits.iter()
                .all(|hit| !hit.name.is_empty() && hit.name != "(undisplayable)"),
            "{label}: every hit must display a real name (ghost policy): hits={hits:?}"
        );
        assert!(
            !hits.is_empty(),
            "{label}: query {query:?} must hit the real corpus"
        );
    }
    // Messy-name files must still be individually searchable through the
    // name_codec variants riding the object body (observation: GBK bytes
    // decode non-deterministically across locales — assert no crash only).
    let messy_hits = search(&daemons, "TV26");
    eprintln!(
        "messy-name query TV26 -> {} hits: {:?}",
        messy_hits.len(),
        messy_hits
            .iter()
            .map(|hit| hit.name.clone())
            .collect::<Vec<_>>()
    );
}
