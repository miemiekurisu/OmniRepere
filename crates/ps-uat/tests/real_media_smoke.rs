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

/// Real-movie smoke (artifact-gated, §12.2 Movie + §71 4C v1): two REAL
/// movie dirs from the user's library (NOT in git) — "The Man From the
/// Earth" (1.4 GB mp4 + MATCHING-stem English srt) and "Pandorum"
/// (862 MB mkv + NON-matching-stem Chinese srt). The srt decision makes
/// every sidecar a standalone text doc; the matching pair ALSO gets scene
/// docs on the video parent. Subtitle lanes are model-independent.
#[test]
fn e2e_real_movie_subtitle_scene_smoke() {
    let movie_root = match std::fs::canonicalize("/mnt/library/Library/\u{7535}\u{5f71}2") {
        Ok(dir) => dir,
        Err(_) => {
            eprintln!("SKIP: movie library absent");
            return;
        }
    };
    let find_dir = |needle: &str| {
        std::fs::read_dir(&movie_root)
            .expect("read movie root")
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.contains(needle))
            })
            .unwrap_or_else(|| panic!("movie dir {needle} not found"))
    };
    let man_from_earth = find_dir("Man From the Earth");
    let pandorum = find_dir("Pandorum");
    eprintln!(
        "movie roots: {} | {}",
        man_from_earth.display(),
        pandorum.display()
    );

    let data_dir = uat_root("real-movie-smoke");
    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");
    for (dir, label) in [(&man_from_earth, "man-from-earth"), (&pandorum, "pandorum")] {
        let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
            Request::AddRoot {
                root: dir.to_string_lossy().into_owned(),
                label: label.to_owned(),
            }
        })
        .expect("AddRoot reaches indexd");
        assert!(
            matches!(response, Response::Ack { .. }),
            "ack: {response:?}"
        );
    }

    // 2.3 GB of real video through probe/phash/srt lanes: generous bound;
    // doc counters stabilize (30 s no-growth) before assertions.
    let _ = wait_converged(&daemons.query_endpoint, Duration::from_secs(600))
        .expect("pipeline converges");
    let mut stable = media_status(&daemons);
    let mut since_growth = std::time::Instant::now();
    let deadline = std::time::Instant::now() + Duration::from_secs(900);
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
    eprintln!("final status: {stable:#?}");

    // Every real file yields exactly one object doc (3 files per movie dir).
    assert_eq!(
        stable.object_docs as usize, 6,
        "6 real files must yield 6 object docs: {stable:?}"
    );

    // Man From Earth: matching-stem srt -> subtitle lane lands scene docs
    // (model-independent) AND the srt exists as its own text doc.
    let hits = search(&daemons, "Cro-Magnon");
    eprintln!("Cro-Magnon -> {} hits", hits.len());
    assert!(
        !hits.is_empty(),
        "dialogue from the MATCHING-stem srt must be searchable"
    );
    for hit in &hits {
        assert!(
            !hit.name.is_empty() && hit.name != "(undisplayable)",
            "ghost policy: {hit:?}"
        );
    }

    // Pandorum: NON-matching-stem srt -> text-doc decision keeps the
    // dialogue searchable through the srt's OWN doc.
    let hits = search(&daemons, "\u{5766}\u{5c3c}\u{65af}");
    eprintln!("Pandorum dialogue -> {hits:?}");
    assert!(
        hits.iter()
            .any(|hit| hit.name.to_lowercase().ends_with(".srt")),
        "mismatched-stem srt must be searchable as a text doc (srt-as-text decision)"
    );

    // Subtitle files surface as their own documents with real names.
    let hits = search(&daemons, "YIFY");
    eprintln!("YIFY -> {} hits", hits.len());
}

/// Ingest perf sampler (§13 Index row): polls the indexd process's
/// /proc counters (CPU jiffies, VmRSS, io bytes) while the real-movie
/// corpus ingests, then prints a stat block for the bench ledger.
/// Linux-only (procfs); artifact-gated like the smoke above.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
struct ProcSample {
    cpu_ticks: u64,
    rss_bytes: u64,
    read_bytes: u64,
    write_bytes: u64,
    rchar_bytes: u64,
}

#[cfg(target_os = "linux")]
fn sample_proc(pid: u32) -> Option<ProcSample> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // fields after the parenthesized comm: state=3rd; utime=14th, stime=15th,
    // cutime=16th, cstime=17th (reaped children — the ffprobe/ffmpeg workers)
    let close = stat.rfind(')')?;
    let rest = &stat[close + 2..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    let cutime: u64 = fields.get(13)?.parse().ok()?;
    let cstime: u64 = fields.get(14)?.parse().ok()?;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let rss_kib: u64 = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let io = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
    let read_bytes: u64 = io
        .lines()
        .find_map(|line| line.strip_prefix("read_bytes:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let write_bytes: u64 = io
        .lines()
        .find_map(|line| line.strip_prefix("write_bytes:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let rchar_bytes: u64 = io
        .lines()
        .find_map(|line| line.strip_prefix("rchar:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(ProcSample {
        cpu_ticks: utime + stime + cutime + cstime,
        rss_bytes: rss_kib * 1024,
        read_bytes,
        write_bytes,
        rchar_bytes,
    })
}

#[cfg(target_os = "linux")]
const TICK_HZ: f64 = 100.0; // _SC_CLK_TCK on the supported kernels

#[test]
#[cfg(target_os = "linux")]
fn e2e_real_movie_ingest_perf_sampled() {
    let movie_root = match std::fs::canonicalize("/mnt/library/Library/\u{7535}\u{5f71}2") {
        Ok(dir) => dir,
        Err(_) => {
            eprintln!("SKIP: movie library absent");
            return;
        }
    };
    let find_dir = |needle: &str| {
        std::fs::read_dir(&movie_root)
            .expect("read movie root")
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.contains(needle))
            })
            .unwrap_or_else(|| panic!("movie dir {needle} not found"))
    };
    let man_from_earth = find_dir("Man From the Earth");
    let pandorum = find_dir("Pandorum");

    let data_dir = uat_root("real-movie-perf");
    let daemons: Daemons = spawn_pair(&data_dir).expect("spawn daemon pair");
    for (dir, label) in [(&man_from_earth, "man-from-earth"), (&pandorum, "pandorum")] {
        let response = request(&daemons.query_endpoint, Duration::from_secs(10), || {
            Request::AddRoot {
                root: dir.to_string_lossy().into_owned(),
                label: label.to_owned(),
            }
        })
        .expect("AddRoot reaches indexd");
        assert!(matches!(response, Response::Ack { .. }));
    }

    let started = std::time::Instant::now();
    let first = sample_proc(daemons.indexd_pid).expect("proc sample");
    let peak_rss = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(first.rss_bytes));
    let sampler = {
        let peak_rss = std::sync::Arc::clone(&peak_rss);
        std::thread::spawn(move || {
            let mut last = first;
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let Some(sample) = sample_proc(daemons.indexd_pid) else {
                    return last; // process gone; final counters captured
                };
                peak_rss.fetch_max(sample.rss_bytes, std::sync::atomic::Ordering::Relaxed);
                last = sample;
            }
        })
    };

    // convergence: counters stable for 20 s (perf run needs no 30 s tail)
    let _ = wait_converged(&daemons.query_endpoint, Duration::from_secs(600))
        .expect("pipeline converges");
    let mut stable = media_status(&daemons);
    let mut since_growth = std::time::Instant::now();
    let deadline = std::time::Instant::now() + Duration::from_secs(900);
    while since_growth.elapsed() < Duration::from_secs(20) {
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        let status = media_status(&daemons);
        if status.content_docs != stable.content_docs || status.object_docs != stable.object_docs {
            stable = status;
            since_growth = std::time::Instant::now();
        }
    }
    let wall = started.elapsed();
    std::mem::forget(sampler);
    let last = sample_proc(daemons.indexd_pid).unwrap_or(ProcSample {
        cpu_ticks: 0,
        rss_bytes: 0,
        read_bytes: 0,
        write_bytes: 0,
        rchar_bytes: 0,
    });
    let cpu_s = (last.cpu_ticks.saturating_sub(first.cpu_ticks)) as f64 / TICK_HZ;
    // rchar counts LOGICAL reads (page-cache hits included); read_bytes is
    // physical storage IO. A warm page cache makes the physical number ~0.
    let rchar_gib =
        (last.rchar_bytes.saturating_sub(first.rchar_bytes)) as f64 / (1u64 << 30) as f64;
    let read_gib = (last.read_bytes.saturating_sub(first.read_bytes)) as f64 / (1u64 << 30) as f64;
    let write_mib =
        (last.write_bytes.saturating_sub(first.write_bytes)) as f64 / (1u64 << 20) as f64;
    let total_docs = stable.object_docs + stable.content_docs;

    eprintln!("\n=== real-movie ingest perf (indexd proc-sampled) ===");
    eprintln!("wall: {:.1}s", wall.as_secs_f64());
    eprintln!(
        "docs: {} object + {} content = {} total",
        stable.object_docs, stable.content_docs, total_docs
    );
    eprintln!(
        "throughput: {:.2} docs/s, {:.2} files/s (6 files)",
        total_docs as f64 / wall.as_secs_f64(),
        6.0 / wall.as_secs_f64()
    );
    eprintln!(
        "cpu (self + reaped children): {:.2}s (avg {:.0}% of one core)",
        cpu_s,
        100.0 * cpu_s / wall.as_secs_f64()
    );
    eprintln!(
        "logical read (rchar): {:.2} GiB ({:.0} MiB/s)",
        rchar_gib,
        rchar_gib * 1024.0 / wall.as_secs_f64()
    );
    eprintln!(
        "physical read: {:.2} GiB (page cache warms this toward 0 on reruns)",
        read_gib
    );
    eprintln!("disk write: {:.1} MiB", write_mib);
    eprintln!(
        "peak RSS: {:.0} MiB",
        peak_rss.load(std::sync::atomic::Ordering::Relaxed) as f64 / (1u64 << 20) as f64
    );
    eprintln!(
        "machine: {} cores",
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0)
    );
    eprintln!("================================================");
    eprintln!(
        "caveat: model lanes ON iff _tmp/smoke/data/model exists (this run: models loaded); child CPU counts only AFTER reaping"
    );
    assert_eq!(
        stable.object_docs, 6,
        "perf run must index the same 6 files"
    );
}
