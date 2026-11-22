use std::time::{Duration, Instant};

use anyhow::Context;
use clap::{Parser, Subcommand};

use ps_ipc::Request;

#[derive(Parser)]
#[command(name = "ps-bench", about = "Personal Search benchmark harness")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Sequential IPC roundtrip latency.
    Ipc {
        /// Warmup requests before measurement.
        #[arg(long, default_value_t = 100)]
        warmup: u64,
        /// Measured sequential IPC roundtrips.
        #[arg(long, default_value_t = 1000)]
        rounds: u64,
    },
    /// EngineState backend bake-off (ADR-STATE-001 evidence).
    State {
        #[arg(long, value_enum, default_value_t = BackendKind::Redb)]
        backend: BackendKind,
        #[arg(long, default_value_t = 1_000_000)]
        records: u64,
        #[arg(long, default_value_t = 24)]
        value_len: usize,
        /// Internal: child process that writes half the corpus then dies with
        /// no cleanup (kill -9 / crash semantics for recovery verification).
        #[arg(long, default_value_t = false)]
        child_crash: bool,
    },
    /// Real-filesystem ingest: register roots, run the IndexService, sample
    /// throughput + CPU/RSS/IO until all roots converge. PollWith watching
    /// (mandatory for CIFS/NFS where inotify is unreliable).
    Ingest {
        /// Comma-separated root paths to index recursively.
        #[arg(long, value_delimiter = ',')]
        roots: Vec<String>,
        /// Engine state/index data directory.
        #[arg(long)]
        data_dir: std::path::PathBuf,
        /// Poll interval seconds for PollWith watching.
        #[arg(long, default_value_t = 10)]
        poll_interval_secs: u64,
        /// Network/slow mount watching (no per-scan content hashing).
        #[arg(long, default_value_t = false)]
        slow_mount: bool,
        /// Sampling period seconds.
        #[arg(long, default_value_t = 10)]
        sample_secs: u64,
        /// Convergence cap seconds; report runs anyway.
        #[arg(long, default_value_t = 86_400)]
        converge_secs: u64,
        /// Optional additional scan of one root path (bounded walk report).
        #[arg(long)]
        walk_probe: Option<String>,
    },
    /// Compatibility sampling: walk roots and run the real extractor on a
    /// strided sample per interesting extension; report ok/err/truncated.
    ParseCheck {
        /// Comma-separated root paths to walk.
        #[arg(long, value_delimiter = ',')]
        roots: Vec<String>,
        /// Sample size per extension bucket.
        #[arg(long, default_value_t = 30)]
        per_ext: usize,
        /// Cap of listed candidates per extension bucket.
        #[arg(long, default_value_t = 4000)]
        bucket_cap: usize,
    },
    /// Recall probe: open an existing engine data dir and run queries,
    /// printing hits (object_id, kind, name, path). Read-only.
    Search {
        /// Engine data directory (must already contain an indexed state).
        #[arg(long)]
        data_dir: std::path::PathBuf,
        /// Queries, semicolon-separated (CJK-safe).
        #[arg(long, value_delimiter = ';')]
        queries: Vec<String>,
        #[arg(long, default_value_t = 10)]
        top_k: usize,
        /// Open the read-only query mirror instead of the writer engine, so a
        /// live ingest daemon can keep the index open while this probe runs.
        #[arg(long)]
        query_plane: bool,
        /// Rows printed per query (the response itself keeps `--top-k` rows).
        #[arg(long, default_value_t = 10)]
        show: usize,
    },
    /// Retrieval-quality evaluation (doc 附录 B.2 step 2): score the
    /// ps-eval judgment set against an already-indexed data dir. Prints
    /// P@k / Recall@k / MRR / nDCG per query and per judgment class, plus
    /// query latency percentiles; `--json` writes the ranking-profile-v1
    /// document (B.2 step 4). Read-only.
    QueryEval {
        /// Engine data directory (must already contain an indexed state).
        #[arg(long)]
        data_dir: std::path::PathBuf,
        /// Primary scoring window (1..=IPC Top-K ceiling); defaults to 20.
        #[arg(long, default_value_t = 20)]
        k: usize,
        /// Rows fetched per query and the second Recall window
        /// (Recall@depth). Must be >= --k; defaults to 50.
        #[arg(long, default_value_t = 50)]
        depth: usize,
        /// Untimed queries per judgment before measurement.
        #[arg(long, default_value_t = 3)]
        warmup: usize,
        /// Timed repetitions per judgment (1..=IPC Top-K ceiling).
        #[arg(long, default_value_t = 10)]
        repeats: usize,
        /// Write the ranking-profile-v1 JSON document here.
        #[arg(long)]
        json: Option<std::path::PathBuf>,
    },
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum BackendKind {
    Redb,
    Journal,
}

impl From<BackendKind> for ps_engine_state::StateBackend {
    fn from(kind: BackendKind) -> Self {
        match kind {
            BackendKind::Redb => ps_engine_state::StateBackend::Redb,
            BackendKind::Journal => ps_engine_state::StateBackend::Journal,
        }
    }
}

/// Streaming families reply with a bounded burst; bench answers StreamSearch
/// like every unsupported family (single typed Error frame).
fn handler(request: Request, _request_id: u64) -> Vec<ps_ipc::Response> {
    vec![handler_single(request)]
}

fn handler_single(request: Request) -> ps_ipc::Response {
    match request {
        Request::StreamSearch { .. } | Request::StreamSearchFilteredOptions { .. } => {
            ps_ipc::Response::Error {
                message: String::from("unsupported for bench"),
            }
        }
        Request::Ping { client_version } => ps_ipc::Response::Pong {
            server_version: format!("bench::{client_version}"),
            protocol_major: ps_ipc::PROTOCOL_MAJOR,
            protocol_minor: ps_ipc::PROTOCOL_MINOR,
        },
        Request::Status => ps_ipc::Response::Status {
            server_version: "bench".into(),
            uptime_ms: 0,
        },
        Request::Capabilities => ps_ipc::Response::CapabilitiesList {
            capabilities: vec![String::from("bench")],
        },
        Request::Search { .. }
        | Request::SearchPage { .. }
        | Request::SearchPageOptions { .. }
        | Request::CancelSearch { .. } => ps_ipc::Response::Error {
            message: String::from("unsupported for bench"),
        },
        Request::ScanRoot { .. }
        | Request::PutNote { .. }
        | Request::UpdateNote { .. }
        | Request::DeleteNote { .. }
        | Request::PutFileNote { .. }
        | Request::GetFileNote { .. }
        | Request::DeleteFileNote { .. }
        | Request::PutFileFavorite { .. }
        | Request::GetFileFavorite { .. }
        | Request::PutFileTag { .. }
        | Request::DeleteFileTag { .. }
        | Request::GetFileTags { .. }
        | Request::ListCollections
        | Request::GetFileCollections { .. }
        | Request::AddFileToCollection { .. }
        | Request::RemoveFileFromCollection { .. }
        | Request::CreateCollection { .. }
        | Request::PutSmartCollection { .. }
        | Request::ListSmartCollections
        | Request::DeleteSmartCollection { .. }
        | Request::ListCollectionFiles { .. }
        | Request::PutBookmark { .. }
        | Request::DeleteBookmark { .. }
        | Request::PutCollection { .. }
        | Request::DeleteCollection { .. }
        | Request::PutSchedule { .. }
        | Request::ListSchedule
        | Request::DeleteSchedule { .. }
        | Request::PutSetting { .. }
        | Request::GetSetting { .. }
        | Request::DeleteSetting { .. }
        | Request::AddRoot { .. }
        | Request::ListRoots
        | Request::RemoveRoot { .. }
        | Request::SetRoot { .. }
        | Request::IndexControl { .. }
        | Request::Duplicates { .. }
        | Request::SimilarTo { .. }
        | Request::TimeNeighbors { .. }
        | Request::PhotoSimilar { .. }
        | Request::VideoSimilar { .. }
        | Request::StreamSearchOptions { .. }
        | Request::PhotoDupes { .. }
        | Request::PhotoPreview { .. }
        | Request::PhotoMetadataSearch { .. }
        | Request::SearchFiltered { .. }
        | Request::SearchFilteredOptions { .. }
        | Request::SearchFilteredExpr { .. }
        | Request::BackupBusiness { .. }
        | Request::RestoreBusiness { .. }
        | Request::ContentGroup { .. }
        | Request::ClearPreviewCache
        | Request::ClearNotes
        | Request::ClearBookmarks
        | Request::ModelStatus
        | Request::HierarchyDirs { .. }
        | Request::ObjectStatus { .. }
        | Request::ReanalyzeObject { .. }
        | Request::DocumentPreview { .. }
        | Request::CancelDocumentPreview { .. }
        | Request::ReanalyzeStatusQuery { .. }
        | Request::ParseFailures { .. }
        | Request::ModelDownloadStart { .. }
        | Request::ModelDownloadCancel { .. }
        | Request::ModelDownloadStatus
        | Request::IndexStatus => ps_ipc::Response::Error {
            message: String::from("unsupported for bench"),
        },
        Request::Shutdown => ps_ipc::Response::Bye,
    }
}

#[cfg(windows)]
fn process_rss_bytes() -> Option<u64> {
    // SAFETY: GetProcessMemoryInfo only reads the pseudo-handle of the current
    // process and writes into our own zeroed buffer with the correct size.
    unsafe {
        use windows_sys::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, cb);
        if ok != 0 {
            Some(pmc.WorkingSetSize as u64)
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
fn process_rss_bytes() -> Option<u64> {
    read_proc_status_vmrss()
}

#[cfg(target_os = "linux")]
fn read_proc_status_vmrss() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            // e.g. "    1234 kB"
            let value: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(value * 1024);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn read_proc_status_vmrss() -> Option<u64> {
    unsafe extern "C" {
        /// libkernel: the caller's own task port (mach_task_self() macro).
        static mach_task_self_: libc::mach_port_t;
    }
    let mut info = core::mem::MaybeUninit::<libc::mach_task_basic_info>::zeroed();
    let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
    // SAFETY: mach_task_self_ is this process's own task port;
    // MACH_TASK_BASIC_INFO with MACH_TASK_BASIC_INFO_COUNT writes exactly
    // the mach_task_basic_info struct; KERN_SUCCESS is checked before
    // assume_init, and the zeroed init keeps the error path safe.
    let kr = unsafe {
        libc::task_info(
            mach_task_self_,
            libc::MACH_TASK_BASIC_INFO,
            info.as_mut_ptr() as *mut libc::integer_t,
            &mut count,
        )
    };
    if kr != libc::KERN_SUCCESS {
        return None;
    }
    // SAFETY: KERN_SUCCESS with the matching flavor/count contract means
    // resident_size was written by the kernel.
    Some(unsafe { info.assume_init() }.resident_size)
}

#[cfg(all(not(windows), not(target_os = "linux"), not(target_os = "macos")))]
fn read_proc_status_vmrss() -> Option<u64> {
    None
}

fn percentile(sorted: &[u128], pct: f64) -> u128 {
    debug_assert!(!sorted.is_empty());
    let idx = ((pct / 100.0) * ((sorted.len() - 1) as f64)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn run_ipc(warmup: u64, rounds: u64) -> anyhow::Result<()> {
    let endpoint = format!(
        "ps-bench-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .context("system clock before epoch")?
            .subsec_nanos()
    );

    let join = std::thread::spawn({
        let endpoint = endpoint.clone();
        move || {
            let listener = ps_ipc::server::bind_checked(&endpoint).context("bind ipc listener")?;
            loop {
                match ps_ipc::server::accept_one(&listener) {
                    Ok(stream) => {
                        let _ = ps_ipc::server::handle_stream(stream, &handler);
                    }
                    Err(e) => return Err::<(), _>(anyhow::anyhow!("accept failed: {e}")),
                }
            }
        }
    });
    let mut conn = None;
    for attempt in 0..50 {
        match ps_ipc::Connection::connect(&endpoint) {
            Ok(c) => {
                conn = Some(c);
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10 + attempt)),
        }
    }
    let mut conn = conn.context("could not connect to in-process bench server")?;

    for _ in 0..warmup {
        conn.request(Request::Ping {
            client_version: "bench-warm".into(),
        })?;
    }

    let mut durations_us: Vec<u128> = Vec::with_capacity(usize::try_from(rounds)?);
    for _ in 0..rounds {
        let start = Instant::now();
        conn.request(Request::Ping {
            client_version: "bench".into(),
        })?;
        durations_us.push(start.elapsed().as_nanos() / 1_000);
    }

    durations_us.sort_unstable();
    let mean: u128 = durations_us.iter().sum::<u128>() / durations_us.len() as u128;
    println!(
        "ipc-roundtrip rounds={} min={}us p50={}us p95={}us p99={}us p99.9={}us max={}us mean={}us",
        rounds,
        durations_us[0],
        percentile(&durations_us, 50.0),
        percentile(&durations_us, 95.0),
        percentile(&durations_us, 99.0),
        percentile(&durations_us, 99.9),
        durations_us[durations_us.len() - 1],
        mean,
    );
    println!(
        "process rss_bytes={} threads_hint=server+client",
        process_rss_bytes().unwrap_or(0)
    );
    drop(conn);
    std::mem::forget(join);
    Ok(())
}

fn deterministic_value(n: u64, value_len: usize) -> Vec<u8> {
    let mut value = vec![0u8; value_len];
    let mut seed = n ^ 0xFFFF_FFFF_0000_0000;
    for byte in value.iter_mut() {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *byte = (seed >> 33) as u8;
    }
    value
}

fn dir_size_bytes(dir: &std::path::Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                total += dir_size_bytes(&entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

fn state_key(n: u64) -> Vec<u8> {
    ps_engine_state::u64_key(n).to_vec()
}

fn run_state_child_crash(
    backend: ps_engine_state::StateBackend,
    records: u64,
    value_len: usize,
) -> anyhow::Result<()> {
    let dir = state_dir(backend_name(backend))?;
    let store = ps_engine_state::open_state_store(backend, &dir)?;
    let batch: Vec<(Vec<u8>, Vec<u8>)> = (0..records / 2)
        .map(|n| (state_key(n), deterministic_value(n, value_len)))
        .collect();
    let started = Instant::now();
    for chunk in batch.chunks(10_000) {
        store.put_batch(chunk)?;
    }
    eprintln!(
        "[child] wrote {} records in {:?}; exiting without any close path",
        batch.len(),
        started.elapsed()
    );
    // exit(3): no destructors run — comparable to kill -9 for user-space
    // buffer state; committed records must still be on disk.
    std::process::exit(3);
}

fn state_dir(backend_name: &str) -> anyhow::Result<std::path::PathBuf> {
    // Stable per-backend path (no PID): parent and crash child must resolve
    // the identical directory. Callers clean it between stages.
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("bench")
        .join("state")
        .join(backend_name)
        .join("run");
    Ok(dir)
}

fn reset_state_dir(dir: &std::path::Path) -> anyhow::Result<()> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    Ok(())
}

fn backend_name(backend: ps_engine_state::StateBackend) -> &'static str {
    match backend {
        ps_engine_state::StateBackend::Redb => "redb",
        ps_engine_state::StateBackend::Journal => "journal",
    }
}

const BATCH: usize = 10_000;
const READ_SAMPLE: u64 = 100_000;
const SCAN_CHUNK: usize = 65_536;

fn run_state(
    backend: ps_engine_state::StateBackend,
    records: u64,
    value_len: usize,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        records >= 2,
        "records must be >= 2 for crash-recovery stage"
    );
    anyhow::ensure!(value_len >= 1, "value-len must be >= 1");
    // Stage 0 — crash child: writes half the corpus, dies with no cleanup.
    let exe = std::env::current_exe()?;
    let dir = state_dir(backend_name(backend))?;
    reset_state_dir(&dir)?;
    let child = std::process::Command::new(exe)
        .args([
            "state",
            "--backend",
            backend_name(backend),
            "--records",
            &records.to_string(),
            "--value-len",
            &value_len.to_string(),
            "--child-crash",
        ])
        .status()?;
    anyhow::ensure!(
        child.code() == Some(3),
        "crash child exited unexpectedly: {child}"
    );
    // Stage 1 — recovery verification after the abrupt child death.
    let store = ps_engine_state::open_state_store(backend, &dir)?;
    let recovered = store.entry_count()?;
    let must = records / 2;
    anyhow::ensure!(
        recovered == must,
        "recovered {recovered} entries, expected {must}"
    );
    for probe in [0u64, must / 2, must - 1] {
        let got = store.get(&state_key(probe))?;
        anyhow::ensure!(
            got.as_deref() == Some(deterministic_value(probe, value_len).as_slice()),
            "recovery content mismatch at {probe}"
        );
    }
    println!(
        "state backend={} phase=crash-recovery recovered={} expected={} rss_bytes={}",
        backend,
        recovered,
        must,
        process_rss_bytes().unwrap_or(0)
    );
    drop(store);

    // Stage 2 — fresh full write benchmark in the same backend runs dir.
    reset_state_dir(&dir)?;
    let store = ps_engine_state::open_state_store(backend, &dir)?;
    let write_started = Instant::now();
    let batch_size = u64::try_from(BATCH)?;
    for chunk_start in (0..records).step_by(BATCH) {
        let chunk_end = (chunk_start + batch_size).min(records);
        let chunk: Vec<(Vec<u8>, Vec<u8>)> = (chunk_start..chunk_end)
            .map(|n| (state_key(n), deterministic_value(n, value_len)))
            .collect();
        store.put_batch(&chunk)?;
    }
    let write_elapsed = write_started.elapsed();
    let write_secs = write_elapsed.as_secs_f64();
    let rss_after_write = process_rss_bytes().unwrap_or(0);
    let disk_bytes = dir_size_bytes(&dir);
    println!(
        "state backend={} phase=write records={} secs={:.3} docs_per_s={:.0} rss_bytes={} disk_bytes={}",
        backend,
        records,
        write_secs,
        records as f64 / write_secs,
        rss_after_write,
        disk_bytes
    );

    // Stage 3 — restart (open+load) latency.
    drop(store);
    let restart_started = Instant::now();
    let store = ps_engine_state::open_state_store(backend, &dir)?;
    let restart_ms = restart_started.elapsed().as_millis();
    let count = store.entry_count()?;
    let rss_after_restart = process_rss_bytes().unwrap_or(0);
    println!(
        "state backend={} phase=startup ms={} entries={} rss_bytes={}",
        backend, restart_ms, count, rss_after_restart,
    );

    // Stage 4 — point-read latencies on a uniform sample.
    let mut durations_ns: Vec<u128> = Vec::with_capacity(usize::try_from(READ_SAMPLE)?);
    let mut mismatch = 0u64;
    for i in 0..READ_SAMPLE {
        let key = (i.wrapping_mul(2_654_435_761)).min(records - 1);
        let key_bytes = state_key(key % records);
        let expected = deterministic_value(key % records, value_len);
        let started = Instant::now();
        let got = store.get(&key_bytes)?;
        durations_ns.push(started.elapsed().as_nanos());
        if got.as_deref() != Some(expected.as_slice()) {
            mismatch += 1;
        }
    }
    durations_ns.sort_unstable();
    let mean: u128 = durations_ns.iter().sum::<u128>() / durations_ns.len() as u128;
    println!(
        "state backend={} phase=point-read n={} min={}ns p50={}ns p95={}ns p99={}ns max={}ns mean={}ns mismatches={}",
        backend,
        durations_ns.len(),
        durations_ns[0],
        percentile(&durations_ns, 50.0),
        percentile(&durations_ns, 95.0),
        percentile(&durations_ns, 99.0),
        durations_ns[durations_ns.len() - 1],
        mean,
        mismatch
    );

    // Stage 5 — full ordered scan throughput.
    let scanned_started = Instant::now();
    let mut scanned = 0u64;
    let mut cursor = 0u64;
    loop {
        let end = cursor + u64::try_from(SCAN_CHUNK)?;
        let rows = store.scan_range(&state_key(cursor), &state_key(end), SCAN_CHUNK)?;
        let rows_len = rows.len();
        if rows_len == 0 {
            break;
        }
        scanned += rows_len as u64;
        cursor = end;
        if cursor > records * 2 {
            break;
        }
    }
    let scan_secs = scanned_started.elapsed().as_secs_f64();
    println!(
        "state backend={} phase=range-scan rows={} secs={:.3} rows_per_s={:.0}",
        backend,
        scanned,
        scan_secs,
        scanned as f64 / scan_secs
    );
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    match args.command {
        Command::Ipc { warmup, rounds } => run_ipc(warmup, rounds),
        Command::State {
            backend,
            records,
            value_len,
            child_crash,
        } => {
            let backend = ps_engine_state::StateBackend::from(backend);
            if child_crash {
                run_state_child_crash(backend, records, value_len)
            } else {
                run_state(backend, records, value_len)
            }
        }
        Command::Ingest {
            roots,
            data_dir,
            poll_interval_secs,
            slow_mount,
            sample_secs,
            converge_secs,
            walk_probe,
        } => run_ingest(
            &roots,
            &data_dir,
            poll_interval_secs,
            slow_mount,
            sample_secs,
            converge_secs,
            walk_probe.as_deref(),
        ),
        Command::ParseCheck {
            roots,
            per_ext,
            bucket_cap,
        } => run_parse_check(&roots, per_ext, bucket_cap),
        Command::Search {
            data_dir,
            queries,
            top_k,
            query_plane,
            show,
        } => run_search(&data_dir, &queries, top_k, query_plane, show),
        Command::QueryEval {
            data_dir,
            k,
            depth,
            warmup,
            repeats,
            json,
        } => run_query_eval(&data_dir, k, depth, warmup, repeats, json.as_deref()),
    }
}

// ---------------------------------------------------------------------------
// Search scenario: recall probe over an existing indexed data dir
// ---------------------------------------------------------------------------

fn run_search(
    data_dir: &std::path::Path,
    queries: &[String],
    top_k: usize,
    query_plane: bool,
    show: usize,
) -> anyhow::Result<()> {
    let engine = if query_plane {
        ps_engine::Engine::open_query_plane_with_wait(data_dir, std::time::Duration::ZERO)
            .map_err(|e| anyhow::anyhow!("query-plane open: {e}"))?
    } else {
        ps_engine::Engine::open(data_dir).map_err(|e| anyhow::anyhow!("engine open: {e}"))?
    };
    for query in queries {
        let started = std::time::Instant::now();
        let response = engine.handle(ps_ipc::Request::Search {
            query: query.clone(),
            top_k,
        });
        match response {
            ps_ipc::Response::SearchFound { hits, evidence, .. } => {
                println!(
                    "search query={query:?} hits={} ms={:.1}",
                    hits.len(),
                    started.elapsed().as_secs_f64() * 1000.0
                );
                for (index, hit) in hits.iter().enumerate().take(show) {
                    println!(
                        "  hit object_id={} kind={} score={:.4} name={:?} path={:?}",
                        hit.object_id, hit.kind, hit.score, hit.name, hit.path
                    );
                    if let Some(Some(ev)) = evidence.get(index) {
                        println!(
                            "      evidence kind={} extra={} snippet={:?}",
                            ev.kind, ev.extra_matches, ev.snippet
                        );
                    }
                }
            }
            ps_ipc::Response::Error { message } => {
                println!("search query={query:?} error={message}")
            }
            other => println!("search query={query:?} unexpected={other:?}"),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// QueryEval scenario: retrieval quality over the judgment set (B.2 step 2/4)
// ---------------------------------------------------------------------------

/// Judgment identity is the fixture basename on both sides of the wire —
/// `ps-eval` stores basenames in `Judgment::relevant`, and the A.5.5 UAT
/// gate matches the same way (crates/ps-uat/tests/eval_scenarios.rs). One
/// helper so the two can never drift apart silently.
fn ranked_basenames(hits: &[ps_ipc::SearchHit]) -> Vec<String> {
    hits.iter()
        .map(|hit| {
            std::path::Path::new(&hit.path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

fn run_query_eval(
    data_dir: &std::path::Path,
    k: usize,
    depth: usize,
    warmup: usize,
    repeats: usize,
    json: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    // Every knob is validated BEFORE it reaches a `with_capacity`, so a
    // hostile flag cannot steer an allocation (AGENTS §26).
    let ceiling = ps_ipc::MAX_TOP_K;
    anyhow::ensure!(
        (1..=ceiling).contains(&k),
        "--k must be 1..={ceiling}, got {k}"
    );
    anyhow::ensure!(
        (k..=ceiling).contains(&depth),
        "--depth must be --k..={ceiling}, got {depth} (k={k})"
    );
    anyhow::ensure!(
        (1..=ceiling).contains(&repeats),
        "--repeats must be 1..={ceiling}, got {repeats}"
    );
    anyhow::ensure!(
        warmup <= ceiling,
        "--warmup must be 0..={ceiling}, got {warmup}"
    );

    let engine =
        ps_engine::Engine::open(data_dir).map_err(|e| anyhow::anyhow!("engine open: {e}"))?;
    let case = ps_eval::judgment_set_v1();
    let mut profiled: Vec<ps_eval::ProfiledQuery> = Vec::with_capacity(case.judgments.len());

    for judgment in &case.judgments {
        let request = || ps_ipc::Request::Search {
            query: judgment.query.to_owned(),
            top_k: depth,
        };
        for _ in 0..warmup {
            // Warmup answers are discarded on purpose: they exist to load
            // the reader/caches, not to enter the sample.
            let _ = engine.handle(request());
        }
        let mut samples_us: Vec<u128> = Vec::with_capacity(repeats);
        let mut ranked: Vec<String> = Vec::new();
        for round in 0..repeats {
            let started = Instant::now();
            let response = engine.handle(request());
            samples_us.push(started.elapsed().as_micros());
            match response {
                ps_ipc::Response::SearchFound { hits, .. } => {
                    let ids = ranked_basenames(&hits);
                    if round == 0 {
                        ranked = ids;
                    } else {
                        // Averaging metrics over two index snapshots would
                        // be meaningless, so refuse instead of blending.
                        anyhow::ensure!(
                            ids == ranked,
                            "ranking for {:?} moved between repetitions \
                             ({ranked:?} != {ids:?}); wait for the index to \
                             converge before measuring",
                            judgment.query
                        );
                    }
                }
                ps_ipc::Response::Error { message } => {
                    anyhow::bail!("query {:?} rejected: {message}", judgment.query)
                }
                other => anyhow::bail!("query {:?} unexpected response {other:?}", judgment.query),
            }
        }
        profiled.push(ps_eval::ProfiledQuery {
            query: judgment.query.to_owned(),
            ranked,
            samples_us,
        });
    }

    let profile = ps_eval::RankingProfile::build(&case, &profiled, k);
    let recall_wide = profile.recall_at(&case, &profiled, depth);
    // Borrowed, not moved: `profile` is still needed for the per-query rows
    // and the JSON serialisation below.
    let overall = &profile.report;
    let latency = profile.overall;

    println!(
        "query-eval judgments={} k={k} depth={depth} warmup={warmup} repeats={repeats}",
        case.judgments.len()
    );
    for row in &profile.per_query {
        println!(
            "  query={:?} class={:<14} returned={:<3} P@k={:.3} R@k={:.3} MRR={:.3} nDCG={:.3} p50={:.3}ms p95={:.3}ms p99={:.3}ms",
            row.eval.query,
            row.eval.class,
            row.eval.ranked.len(),
            row.eval.precision,
            row.eval.recall,
            row.eval.mrr,
            row.eval.ndcg,
            row.latency.p50_us as f64 / 1000.0,
            row.latency.p95_us as f64 / 1000.0,
            row.latency.p99_us as f64 / 1000.0,
        );
    }
    println!("  class profile:");
    for class in &profile.by_class {
        println!(
            "    {:<14} queries={:<2} P@k={:.3} R@k={:.3} MRR={:.3} nDCG={:.3}",
            class.class, class.queries, class.precision, class.recall, class.mrr, class.ndcg
        );
    }
    println!(
        "  overall P@{k}={:.3} R@{k}={:.3} R@{depth}={:.3} MRR={:.3} nDCG={:.3}",
        overall.avg_precision(),
        overall.avg_recall(),
        recall_wide,
        overall.avg_mrr(),
        overall.avg_ndcg()
    );
    println!(
        "  latency n={} min={min_us}us p50={}us p95={}us p99={}us max={max_us}us mean={}us",
        latency.samples,
        latency.p50_us,
        latency.p95_us,
        latency.p99_us,
        latency.mean_us,
        min_us = latency.min_us,
        max_us = latency.max_us,
    );

    if let Some(path) = json {
        std::fs::write(path, profile.to_json())
            .with_context(|| format!("write ranking profile {}", path.display()))?;
        println!("  ranking-profile-v1 written {}", path.display());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// ParseCheck scenario: real-extractor compatibility sampling
// ---------------------------------------------------------------------------

/// Extensions the parse check actively extracts. Everything else is
/// object-only by design (report-only).
const PARSE_CHECK_EXTS: [&str; 8] = ["docx", "pptx", "xlsx", "txt", "md", "log", "htm", "html"];

struct BucketListing {
    paths: Vec<String>,
    dropped: usize,
}

struct ListingVisitor<'a> {
    total: &'a mut u64,
    buckets: &'a mut std::collections::HashMap<&'static str, BucketListing>,
    object_only: &'a mut std::collections::HashMap<String, u64>,
    bucket_cap: usize,
}

impl ps_fs::ScanVisitor for ListingVisitor<'_> {
    fn visit(&mut self, file: &ps_fs::ScannedFile) -> bool {
        *self.total += 1;
        let name = file.path.file_name().map_or_else(String::new, |n| {
            std::path::Path::new(n).to_string_lossy().into_owned()
        });
        let ext = name
            .rsplit('.')
            .next()
            .filter(|e| e.len() != name.len())
            .map_or(String::from("(noext)"), |e| e.to_ascii_lowercase());
        match PARSE_CHECK_EXTS.iter().find(|ex| **ex == ext) {
            Some(ext) => {
                let bucket = self.buckets.get_mut(ext).expect("bucket exists");
                if bucket.paths.len() < self.bucket_cap {
                    bucket
                        .paths
                        .push(file.path.clone().to_string_lossy().into_owned());
                } else {
                    bucket.dropped += 1;
                }
            }
            None => {
                *self.object_only.entry(ext).or_default() += 1;
            }
        }
        true
    }
}

fn run_parse_check(roots: &[String], per_ext: usize, bucket_cap: usize) -> anyhow::Result<()> {
    let mut buckets: std::collections::HashMap<&'static str, BucketListing> = PARSE_CHECK_EXTS
        .iter()
        .map(|&ext| {
            (
                ext,
                BucketListing {
                    paths: Vec::new(),
                    dropped: 0,
                },
            )
        })
        .collect();
    let mut object_only: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    let mut total = 0u64;

    for root in roots {
        let limits = ps_fs::ScanLimits::default();
        let mut visitor = ListingVisitor {
            total: &mut total,
            buckets: &mut buckets,
            object_only: &mut object_only,
            bucket_cap,
        };
        let _ = ps_fs::scan_tree(std::path::Path::new(root), &limits, &mut visitor)
            .map_err(|e| eprintln!("scan {root} error: {e}"));
    }
    println!("parsecheck phase=files total={total}");

    for ext in PARSE_CHECK_EXTS {
        let candidates = buckets[ext].paths.len();
        if candidates == 0 {
            println!("parsecheck phase=ext ext={ext} sampled=0 (bucket empty)");
            continue;
        }
        let stride = (candidates / per_ext).max(1);
        let mut ok = 0usize;
        let mut err = 0usize;
        let mut truncated = 0usize;
        let mut chars_sum = 0u64;
        let mut errors: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let limits = ps_engine::ContentLimits {
            max_file_bytes: 25 * 1024 * 1024,
            chunk_chars: 512,
        };
        let mut sampled = 0usize;
        for path in (0..candidates).step_by(stride).take(per_ext) {
            let path = &buckets[ext].paths[path];
            match ps_engine::content::extract(std::path::Path::new(path), ext, &limits) {
                Ok(result) => {
                    ok += 1;
                    truncated += usize::from(result.truncated);
                    chars_sum += result.segments.iter().map(String::len).sum::<usize>() as u64;
                }
                Err(e) => {
                    err += 1;
                    let key = e.to_string().split(": ").next().unwrap_or("?").to_owned();
                    *errors.entry(key).or_default() += 1;
                }
            }
            sampled += 1;
        }
        let avg_chars = if ok > 0 { chars_sum / ok as u64 } else { 0 };
        let mut error_lines = String::new();
        for (key, count) in errors {
            error_lines.push_str(&format!(" {key}x{count}"));
        }
        println!(
            "parsecheck phase=ext ext={ext} listed={} dropped_bucket={} sampled={sampled} ok={ok} err={err} truncated={truncated} avg_chars={avg_chars}{error_lines}",
            candidates, buckets[ext].dropped
        );
    }
    let mut object_lines = String::new();
    for (ext, count) in &object_only {
        object_lines.push_str(&format!(" {ext}x{count}"));
    }
    println!("parsecheck phase=object-only{object_lines}");
    Ok(())
}

// ---------------------------------------------------------------------------
// Ingest scenario: real-filesystem speed/stability/correctness probe
// ---------------------------------------------------------------------------

fn tracing_subscriber_init() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn proc_stat_cpu_secs() -> anyhow::Result<f64> {
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    // fields after the second: utime=14 stime=15 (1-indexed, field 3 is state)
    let after_comm = stat.rsplit(')').next().unwrap_or("");
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // after ")" rsplit leaves " state ..." so utime is field index 12, stime 13
    let utime: f64 = fields
        .get(12)
        .copied()
        .unwrap_or("0")
        .parse()
        .unwrap_or(0.0);
    let stime: f64 = fields
        .get(13)
        .copied()
        .unwrap_or("0")
        .parse()
        .unwrap_or(0.0);
    Ok((utime + stime) / 100.0)
}

fn proc_rss_bytes() -> anyhow::Result<u64> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest
                .split_whitespace()
                .next()
                .unwrap_or("0")
                .parse()
                .unwrap_or(0);
            return Ok(kb * 1024);
        }
    }
    Ok(0)
}

fn proc_io_bytes() -> anyhow::Result<(u64, u64)> {
    let io = std::fs::read_to_string("/proc/self/io")?;
    let mut read = 0;
    let mut write = 0;
    for line in io.lines() {
        if let Some(rest) = line.strip_prefix("read_bytes:") {
            read = rest.trim().parse().unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("write_bytes:") {
            write = rest.trim().parse().unwrap_or(0);
        }
    }
    Ok((read, write))
}

fn run_ingest(
    roots: &[String],
    data_dir: &std::path::Path,
    poll_interval_secs: u64,
    slow_mount: bool,
    sample_secs: u64,
    converge_secs: u64,
    walk_probe: Option<&str>,
) -> anyhow::Result<()> {
    for path in roots {
        let meta =
            std::fs::metadata(path).with_context(|| format!("root path unreadable: {path}"))?;
        anyhow::ensure!(meta.is_dir(), "root is not a directory: {path}");
    }
    std::fs::create_dir_all(data_dir).context("create data_dir")?;
    // ingest measures cold-start throughput; an existing engine state at
    // data_dir would silently resume a previous run
    std::fs::remove_dir_all(data_dir).context("reset data_dir")?;
    std::fs::create_dir_all(data_dir).context("recreate data_dir")?;

    let engine = std::sync::Arc::new(
        ps_engine::Engine::open(data_dir).map_err(|e| anyhow::anyhow!("engine open: {e}"))?,
    );
    tracing_subscriber_init();
    let mut service = ps_engine::IndexService::start_with(
        std::sync::Arc::clone(&engine),
        ps_engine::IndexServiceConfig {
            tick: std::time::Duration::from_millis(200),
            watch: if slow_mount {
                ps_fs::WatchMode::PollSlow(std::time::Duration::from_secs(poll_interval_secs))
            } else {
                ps_fs::WatchMode::PollWith(std::time::Duration::from_secs(poll_interval_secs))
            },
            queue_cap: 65_536,
            root_workers: ps_engine::service::ROOT_WORKERS_DEFAULT,
            indexer: ps_engine::indexer::IndexerConfig::default(),
        },
    );

    let started = std::time::Instant::now();
    for path in roots {
        match engine.handle(ps_ipc::Request::AddRoot {
            root: path.clone(),
            label: String::from("ingest"),
        }) {
            ps_ipc::Response::Ack { .. } => {
                println!("ingest phase=add-root path={path}");
            }
            ps_ipc::Response::Error { message } => {
                anyhow::bail!("add root {path}: {message}");
            }
            other => anyhow::bail!("unexpected add-root response: {other:?}"),
        }
    }
    println!(
        "ingest phase=start roots={} poll={}s",
        roots.len(),
        poll_interval_secs
    );

    let deadline = started + std::time::Duration::from_secs(converge_secs);
    let mut sample_no: u64 = 0;
    let mut last_total: Option<u64> = None;
    let mut stable_ticks: u32 = 0;
    let mut peak_rss: u64 = 0;
    let mut converged_at: Option<std::time::Duration> = None;
    loop {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(sample_secs));
        let status = match engine.handle(ps_ipc::Request::IndexStatus) {
            ps_ipc::Response::IndexInfo { status } => status,
            other => anyhow::bail!("unexpected status response: {other:?}"),
        };
        let total_files: u64 = status.roots.iter().map(|root| root.indexed_files).sum();
        let elapsed = started.elapsed().as_secs_f64();
        let rss = proc_rss_bytes().unwrap_or(0);
        peak_rss = peak_rss.max(rss);
        let cpu = proc_stat_cpu_secs().unwrap_or(0.0);
        let (ior, iow) = proc_io_bytes().unwrap_or((0, 0));
        println!(
            "ingest phase=sample t={:.0}s files={} object_docs={} content_docs={} pending={} heavy={} heavy_in_flight={} heavy_saturated={} heavy_enabled={} rss={rss} cpu_s={cpu:.1} io_r={ior} io_w={iow} rate={}f/s",
            elapsed,
            total_files,
            status.object_docs,
            status.content_docs,
            status.pending_changes,
            status.heavy_pending,
            status.heavy_in_flight,
            status.heavy_pending_saturated,
            status.heavy_enabled,
            if elapsed > 0.0 {
                total_files as f64 / elapsed
            } else {
                0.0
            },
        );
        for root in &status.roots {
            println!(
                "ingest phase=root id={} files={} needs_reconcile={} watcher={}",
                root.id, root.indexed_files, root.needs_reconcile, root.watcher_alive
            );
        }
        let settled = !status.paused
            && status.pending_changes == 0
            && status.heavy_pending == 0
            && status.heavy_in_flight == 0
            && !status.heavy_pending_saturated
            && status
                .roots
                .iter()
                .all(|root| root.enabled && !root.needs_reconcile);
        stable_ticks = if settled && last_total == Some(total_files) {
            stable_ticks + 1
        } else {
            0
        };
        last_total = Some(total_files);
        if stable_ticks >= 2 {
            converged_at = Some(started.elapsed());
            break;
        }
        sample_no += 1;
    }
    let _ = sample_no;

    let final_status = match engine.handle(ps_ipc::Request::IndexStatus) {
        ps_ipc::Response::IndexInfo { status } => status,
        other => anyhow::bail!("unexpected status response: {other:?}"),
    };
    let total_files: u64 = final_status
        .roots
        .iter()
        .map(|root| root.indexed_files)
        .sum();
    let elapsed = started.elapsed().as_secs_f64();
    let cpu = proc_stat_cpu_secs().unwrap_or(0.0);
    let (ior, iow) = proc_io_bytes().unwrap_or((0, 0));
    println!(
        "ingest phase=final converged={} elapsed_s={:.1} files={} object_docs={} content_docs={} pending={} heavy={} heavy_in_flight={} heavy_saturated={} heavy_enabled={} rate={}f/s cpu_s={cpu:.1} cpu_per_1k_files={:.2} rss_final={} rss_peak={} io_r={ior} io_w={iow}",
        converged_at.is_some(),
        elapsed,
        total_files,
        final_status.object_docs,
        final_status.content_docs,
        final_status.pending_changes,
        final_status.heavy_pending,
        final_status.heavy_in_flight,
        final_status.heavy_pending_saturated,
        final_status.heavy_enabled,
        if elapsed > 0.0 {
            total_files as f64 / elapsed
        } else {
            0.0
        },
        if total_files > 0 {
            cpu * 1000.0 / total_files as f64
        } else {
            0.0
        },
        proc_rss_bytes().unwrap_or(0),
        peak_rss,
    );

    // Recall probe: every root path proves the object plane holds the
    // exact root string via its own id key; full-document recall is
    // covered by a separate parse-check scenario.
    if let Some(probe) = walk_probe {
        let started = std::time::Instant::now();
        let response = engine.handle(ps_ipc::Request::ScanRoot { root: probe.into() });
        match response {
            ps_ipc::Response::ScanDone { files, .. } => println!(
                "ingest phase=walk-probe path={probe} count={files} ms={:.0}",
                started.elapsed().as_millis()
            ),
            ps_ipc::Response::Error { message } => {
                println!("ingest phase=walk-probe path={probe} error={message}");
            }
            _ => {}
        }
    }

    service.stop();
    let _ = engine.handle(ps_ipc::Request::Shutdown);
    Ok(())
}
