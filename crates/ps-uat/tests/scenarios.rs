//! Real-process UAT scenarios (ADR-EXEC-002). Each scenario runs the
//! ACTUAL release daemons under kill-on-close ownership (Windows Job
//! Object / POSIX process-group leader, see ps-uat tree_kill!) and
//! asserts over real IPC — no mocks, no shell orchestration, no polling
//! scripts. Process-tree lifetime belongs to the wrapper + nextest, so
//! a passing or failing run can never leave an orphan daemon behind.

#![allow(clippy::doc_markdown)]

use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::time::Duration;

use ps_ipc::{Connection, Request, Response};
use ps_uat::{
    Daemons, assert_stream_contract, request, request_stream, spawn_indexd, spawn_pair,
    spawn_pair_l2, wait_converged, wait_docs,
};

static DIR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FIXTURE_ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn uat_root(name: &str) -> PathBuf {
    // same counter-vs-clock rationale as the endpoint ids in ps-uat; the
    // pid keeps runs of SEPARATE processes apart, and create (never
    // create_dir_all) guarantees a scenario can never inherit a stale
    // data dir's engine-state (a reused root trips the path UNIQUE).
    let run = DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/e2e")
        .join(format!("{name}-{}-{run}", std::process::id()));
    std::fs::create_dir_all(dir.parent().expect("e2e parent")).expect("create e2e parent");
    std::fs::create_dir(&dir).expect("create fresh e2e dir");
    dir
}

/// Deterministic 2-file fixture; AGENTS §15 data lives under _tmp and is
/// regenerable. The corpus is generated on first use so the scenarios run on
/// a clean clone: two fixed-name, fixed-content text files give exactly
/// 2 object docs + 2 content docs, and the 斑马 text is searchable by the
/// lexical lane (the old binary photo corpus could not be reproduced here).
fn fixture_photo_dir() -> PathBuf {
    FIXTURE_ROOT
        .get_or_init(|| {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/smoke/corpus-two");
            // A previous interrupted run can leave the directory behind empty.
            // Generation is idempotent and always rewrites the deterministic
            // fixture, so a clean run and a resumed run describe the same corpus.
            std::fs::create_dir_all(&dir).expect("create fixture root");
            for (name, body) in [
                (
                    "zebra-grass.txt",
                    "斑马在草地上吃草。\nThe zebra is grazing on the grass.\n",
                ),
                (
                    "train-platform.txt",
                    "火车进站，站台上人很多。\nThe train arrives at the platform.\n",
                ),
            ] {
                std::fs::write(dir.join(name), body).expect("write fixture file");
            }
            std::fs::canonicalize(&dir).expect("fixture root canonicalizes")
        })
        .clone()
}

/// Terminate one process by PID, hard, without touching the rest of the
/// process tree (indexd and queryd are siblings, not parent/child). Uses the
/// Win32 API directly: taskkill.exe is an external binary that policy or
/// antivirus can block, and its "not found" exit code is ambiguous for a
/// process that already exited between the ping and the kill.
#[cfg(windows)]
fn kill_by_pid(pid: u32) {
    // SAFETY: OpenProcess only reads the PID table; PROCESS_TERMINATE is the
    //         least access that TerminateProcess accepts. A null handle means
    //         the target is already gone (ERROR_INVALID_PARAMETER), which for
    //         a kill is the same outcome as success.
    let handle = unsafe {
        windows_sys::Win32::System::Threading::OpenProcess(
            windows_sys::Win32::System::Threading::PROCESS_TERMINATE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was opened with PROCESS_TERMINATE above and is still
    //         valid here; TerminateProcess never invalidates the handle.
    let ok = unsafe { windows_sys::Win32::System::Threading::TerminateProcess(handle, 1) };
    // SAFETY: CloseHandle matches the OpenProcess call above.
    unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
    assert!(ok != 0, "TerminateProcess failed for pid {pid}");
}

/// POSIX sibling kill (deliberately NOT killpg — the scenarios exercise
/// killing ONE daemon while its sibling keeps serving; the wrapper's
/// group-kill still owns the rest at Drop).
#[cfg(unix)]
fn kill_by_pid(pid: u32) {
    let status = Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("/bin/kill present");
    assert!(status.success(), "kill -9 failed for pid {pid}");
}

/// Scenario 1 (boot + pipeline): fresh data dir, spawn pair, register the
/// 2-photo root, wait for convergence, assert the 斑马 photo is retrievable
/// with a real display name (no ghosts, no placeholders).
#[test]
fn e2e_boot_two_shots_search() {
    let data_dir = uat_root("boot-two-shots");
    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");
    assert_ne!(
        daemons.indexd_pid, daemons.queryd_pid,
        "two distinct processes"
    );

    let root_abs = fixture_photo_dir();
    let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: root_abs.to_string_lossy().into_owned(),
            label: "two-shots".to_owned(),
        }
    })
    .expect("AddRoot reaches indexd via the queryd forward");
    assert!(
        matches!(response, Response::Ack { .. }),
        "AddRoot ack, got {response:?}"
    );

    // Full pipeline: reconcile + hash + decode + OCR + embed, bounded 90s.
    wait_converged(&daemons.query_endpoint, Duration::from_secs(90)).expect("pipeline converges");
    let status = wait_docs(&daemons.query_endpoint, 4, Duration::from_secs(120))
        .expect("content pipeline (OCR/embed) lands all docs");
    assert_eq!(
        status.object_docs + status.content_docs,
        4,
        "two files → 2 object + 2 content docs"
    );

    let response = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::Search {
            query: "斑马".to_owned(),
            top_k: 10,
        }
    })
    .expect("search responds");
    let Response::SearchFound { hits, .. } = response else {
        panic!("search must return SearchFound, got {response:?}");
    };
    assert!(
        !hits.is_empty(),
        "斑马 must hit the fixture corpus: hits={hits:?}"
    );
    assert!(
        hits.iter()
            .all(|hit| !hit.name.is_empty() && hit.name != "(undisplayable)"),
        "every hit must display a real name (ghost policy): hits={hits:?}"
    );
}

/// Scenario 1b (§7A.3/§38D.1, ADR-IPC-WIRE-002): the real queryd answers
/// a StreamSearch with the bounded Start→Lexical→Fused burst under one
/// shared generation; stable keys survive lexical→fused (fusion may
/// reorder/append, never invent ids).
#[test]
fn e2e_stream_search_three_frame_burst() {
    let data_dir = uat_root("stream-burst");
    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");
    let root_abs = fixture_photo_dir();
    let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: root_abs.to_string_lossy().into_owned(),
            label: "stream-burst".to_owned(),
        }
    })
    .expect("AddRoot");
    assert!(matches!(response, Response::Ack { .. }), "{response:?}");
    wait_converged(&daemons.query_endpoint, Duration::from_secs(90)).expect("pipeline converges");
    let _ = wait_docs(&daemons.query_endpoint, 4, Duration::from_secs(120))
        .expect("pipeline lands all docs");

    let batches = request_stream(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::StreamSearch {
            query: "斑马".to_owned(),
            top_k: 10,
        }
    })
    .expect("stream burst");
    assert_stream_contract(&batches, 1);

    // lexical first batch is a prefix of the semantic planes' stable keys
    let lexical_ids: std::collections::BTreeSet<u64> = match &batches[1] {
        Response::StreamBatch { hits, .. } => hits.iter().map(|h| h.object_id).collect(),
        other => panic!("{other:?}"),
    };
    let fused_ids: std::collections::BTreeSet<u64> = match &batches[2] {
        Response::StreamBatch { hits, .. } => hits.iter().map(|h| h.object_id).collect(),
        other => panic!("{other:?}"),
    };
    assert!(
        !lexical_ids.is_disjoint(&fused_ids),
        "fused must include lexical evidence: {lexical_ids:?} vs {fused_ids:?}"
    );
    // single-frame search on the same state must equal the fused batch
    let single = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::Search {
            query: "斑马".to_owned(),
            top_k: 10,
        }
    })
    .expect("search");
    let Response::SearchFound {
        hits: single_hits, ..
    } = single
    else {
        panic!("{single:?}");
    };
    match &batches[2] {
        Response::StreamBatch { hits: fused, .. } => assert_eq!(
            fused.iter().map(|h| h.object_id).collect::<Vec<u64>>(),
            single_hits
                .iter()
                .map(|h| h.object_id)
                .collect::<Vec<u64>>(),
            "Fused batch must match the single-frame final ranking"
        ),
        other => panic!("{other:?}"),
    }
}

/// Scenario 2 (query invariant): kill the ingest process — the query lane
/// must stay up and keep answering reads (dirty-read semantics §2).
#[test]
fn e2e_indexd_down_query_lane_alive() {
    let data_dir = uat_root("indexd-down");
    let daemons = spawn_pair(&data_dir).expect("spawn pair");
    ps_uat::bounded_ping(&daemons.query_endpoint, Duration::from_secs(5))
        .expect("healthy before kill");

    kill_by_pid(daemons.indexd_pid);

    ps_uat::bounded_ping(&daemons.query_endpoint, Duration::from_secs(10))
        .expect("queryd must survive its ingest sibling's death");
    let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::Search {
            query: "anything".to_owned(),
            top_k: 5,
        }
    })
    .expect("search still answers with indexd down");
    assert!(matches!(response, Response::SearchFound { .. }));
}

/// Scenario 3 (recovery): restart the ingest process; identities are
/// content-stable, the search result set survives unchanged.
#[test]
fn e2e_indexd_restart_recovery() {
    let data_dir = uat_root("restart-recovery");
    let daemons = spawn_pair(&data_dir).expect("spawn pair");

    let root_abs = fixture_photo_dir();
    let add = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: root_abs.to_string_lossy().into_owned(),
            label: "recovery".to_owned(),
        }
    })
    .expect("AddRoot ok");
    assert!(
        matches!(add, Response::Ack { .. }),
        "AddRoot ack, got {add:?}"
    );
    wait_converged(&daemons.query_endpoint, Duration::from_secs(90)).expect("first pass converges");
    wait_docs(&daemons.query_endpoint, 4, Duration::from_secs(120))
        .expect("content pipeline lands all docs before restart");

    let before = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::Search {
            query: "斑马".to_owned(),
            top_k: 10,
        }
    })
    .expect("search before kill");
    let Response::SearchFound {
        hits: before_hits, ..
    } = before
    else {
        panic!("search before restart failed");
    };
    assert!(!before_hits.is_empty(), "fixture corpus yields hits");

    // Ingest dies; the query lane survives on its own process.
    kill_by_pid(daemons.indexd_pid);
    ps_uat::bounded_ping(&daemons.query_endpoint, Duration::from_secs(10))
        .expect("queryd survives indexd kill");

    // Restart a fresh indexd (its own Job Object) on the SAME pair-scoped
    // endpoint, converge again.
    let mut restarted = spawn_indexd(&data_dir, &daemons.indexd_endpoint).expect("indexd restart");

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut up = false;
    while std::time::Instant::now() < deadline {
        if Connection::connect(&daemons.indexd_endpoint).is_ok() {
            up = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(up, "restarted ingest endpoint must accept connections");
    wait_converged(&daemons.query_endpoint, Duration::from_secs(90))
        .expect("restarted pipeline converges");

    let after = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::Search {
            query: "斑马".to_owned(),
            top_k: 10,
        }
    })
    .expect("search after restart");
    let Response::SearchFound {
        hits: after_hits, ..
    } = after
    else {
        panic!("search after restart failed");
    };
    assert_eq!(
        before_hits.len(),
        after_hits.len(),
        "identities content-stable across restart; before={before_hits:?} after={after_hits:?}"
    );

    // Explicit tree termination: Job Object start_kill → TerminateJobObject.
    // (process-wrap 10 does NOT set KILL_ON_JOB_CLOSE implicitly anymore,
    // so the scenario owns its cleanup explicitly. Audited 2026-09-13.)
    restarted
        .start_kill()
        .expect("terminate restarted indexd tree");
    let _ = restarted.wait();
}

/// Scenario 5 (L2 DeepVision lanes, ADR-MODEL-005 §70A): artifact-gated
/// real pipeline — opt in by setting `PS_UAT_L2_DIR` to the vlm-lamacpp
/// artifact dir (nextest env). The whole pair runs with `PS_L2=1`, the
/// ingest lane produces one VLM caption content-doc per photo (the
/// no-L2 baseline lands 2 content docs over this 2-fixture corpus), and
/// searching the caption corpus still answers with real display names.
#[test]
fn e2e_l2_caption_pipeline() {
    let Some(l2_dir) = std::env::var_os("PS_UAT_L2_DIR").filter(|d| !d.is_empty()) else {
        eprintln!("skip: PS_UAT_L2_DIR not set (vlm artifacts unavailable)");
        return;
    };
    let dir = std::path::PathBuf::from(&l2_dir);
    let server_exes = [
        dir.join("llama-server.exe"),
        dir.join("bin").join("llama-server.exe"),
        dir.join("llama-server"),
        dir.join("bin").join("llama-server"),
    ];
    if !server_exes.iter().any(|p| p.is_file()) {
        eprintln!("skip: llama-server binary absent in PS_UAT_L2_DIR");
        return;
    }
    let data_dir = uat_root("l2-caption");
    let daemons = spawn_pair_l2(&data_dir).expect("spawn pair with L2 env");
    assert_ne!(
        daemons.indexd_pid, daemons.queryd_pid,
        "two distinct processes"
    );

    let root_abs = fixture_photo_dir();
    let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: root_abs.to_string_lossy().into_owned(),
            label: "l2-caption".to_owned(),
        }
    })
    .expect("AddRoot reaches indexd via the queryd forward");
    assert!(
        matches!(response, Response::Ack { .. }),
        "AddRoot ack, got {response:?}"
    );

    // Full pipeline incl. the L2 describe per photo: bounded but generous
    // (cold llama-server start + 2 captions inside 90s+120s windows).
    wait_converged(&daemons.query_endpoint, Duration::from_secs(90)).expect("pipeline converges");
    let status = wait_docs(&daemons.query_endpoint, 4, Duration::from_secs(180))
        .expect("pipeline (OCR + BGE + VLM) lands all docs");
    assert_eq!(status.object_docs, 2, "two photos → two object docs");
    assert!(
        status.content_docs >= 4,
        "the no-L2 baseline is 2 content docs; L2 adds one caption doc per photo: {status:?}"
    );

    let response = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::Search {
            query: "斑马".to_owned(),
            top_k: 10,
        }
    })
    .expect("search responds");
    let Response::SearchFound { hits, .. } = response else {
        panic!("search must return SearchFound, got {response:?}");
    };
    assert!(!hits.is_empty(), "斑马 must hit: hits={hits:?}");
    assert!(
        hits.iter()
            .all(|hit| !hit.name.is_empty() && hit.name != "(undisplayable)"),
        "every hit must display a real name (ghost policy): hits={hits:?}"
    );
}

/// Scenario hypothesis-check: the harness cleanup provably terminates the
/// whole tree (no orphaned daemons outlive the guard).
#[test]
fn e2e_guard_drop_kills_daemon_tree() {
    let data_dir = uat_root("guard-drop");
    let daemons = spawn_pair(&data_dir).expect("spawn pair");
    ps_uat::bounded_ping(&daemons.query_endpoint, Duration::from_secs(5)).expect("pair healthy");
    let resolved_query_endpoint = daemons.query_endpoint.clone();
    drop(daemons);
    // engines die on Drop; queries must now fail to connect
    let still_querying = ps_uat::endpoint_alive(&resolved_query_endpoint);
    assert!(!still_querying, "queryd tree must not outlive the guard");
}

/// Batch 4C-v1 scenario: the directory-aggregation family is reachable from
/// a real client through the real query plane over real IPC. Rows must be
/// genuine folders of the fixture corpus, ordered by strongest evidence,
/// hard-capped by `top_k`, and derived from the SAME fused ranking the
/// plain Search returns (no second index, no second truth).
#[test]
fn e2e_hierarchy_dirs_aggregate_over_real_ipc() {
    let data_dir = uat_root("hierarchy-dirs");
    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");
    let root_abs = fixture_photo_dir();
    let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: root_abs.to_string_lossy().into_owned(),
            label: "two-shots".to_owned(),
        }
    })
    .expect("AddRoot reaches indexd via the queryd forward");
    assert!(
        matches!(response, Response::Ack { .. }),
        "AddRoot ack, got {response:?}"
    );
    wait_converged(&daemons.query_endpoint, Duration::from_secs(90)).expect("pipeline converges");

    // Reference ranking: the directory rows must be exactly the parent
    // buckets of these hits (same planes, same fusion, same generation).
    let search = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::Search {
            query: "斑马".to_owned(),
            top_k: 10,
        }
    })
    .expect("search responds");
    let Response::SearchFound { hits, .. } = search else {
        panic!("search must return SearchFound, got {search:?}");
    };
    assert!(!hits.is_empty(), "斑马 must hit the fixture corpus");
    let parent_of = |path: &str| -> String {
        std::path::Path::new(path)
            .parent()
            .map_or_else(String::new, |parent| parent.to_string_lossy().into_owned())
    };
    let expected: std::collections::HashSet<String> =
        hits.iter().map(|hit| parent_of(&hit.path)).collect();

    let response = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::HierarchyDirs {
            query: "斑马".to_owned(),
            top_k: 5,
        }
    })
    .expect("hierarchy dirs responds");
    let Response::HierarchyDirList {
        generation,
        query,
        dirs,
    } = response
    else {
        panic!("hierarchy dir list expected, got {response:?}");
    };
    assert_eq!(query, "斑马", "the wire echoes the queried text");
    assert!(
        generation > 0,
        "the query plane must report a live generation"
    );
    assert!(!dirs.is_empty(), "rows must aggregate: {dirs:?}");
    assert!(dirs.len() <= 5, "top_k is a hard row cap: {dirs:?}");
    assert!(
        dirs.windows(2)
            .all(|pair| pair[0].max_score >= pair[1].max_score),
        "rows arrive strongest-evidence first: {dirs:?}"
    );
    for dir in &dirs {
        assert!(
            expected.contains(&dir.path),
            "row {:?} is not a parent of the same ranking: {expected:?}",
            dir.path
        );
        assert!(dir.hits >= 1, "an empty row cannot exist: {dir:?}");
        let on_disk = std::path::Path::new(&dir.path);
        assert!(
            on_disk.is_dir(),
            "rows must be real directories, not placeholders: {:?}",
            dir.path
        );
    }
    // The leading row is the folder that holds the single strongest hit.
    assert_eq!(
        dirs[0].path,
        parent_of(&hits[0].path),
        "strongest evidence decides the leading folder"
    );

    // Boundary: top_k = 1 keeps exactly the leading folder (still a typed
    // list, never an error); the floor violation surfaces as Error.
    let capped = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::HierarchyDirs {
            query: "斑马".to_owned(),
            top_k: 1,
        }
    })
    .expect("capped hierarchy dirs responds");
    let Response::HierarchyDirList { dirs, .. } = capped else {
        panic!("hierarchy dir list expected, got {capped:?}");
    };
    assert_eq!(dirs.len(), 1, "one row when the cap is one: {dirs:?}");

    let rejected = request(&daemons.query_endpoint, Duration::from_secs(20), || {
        Request::HierarchyDirs {
            query: "斑马".to_owned(),
            top_k: 0,
        }
    })
    .expect("invalid request still answers");
    assert!(
        matches!(rejected, Response::Error { .. }),
        "top_k = 0 must be rejected, got {rejected:?}"
    );
}
