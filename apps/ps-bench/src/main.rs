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

fn handler(request: Request) -> ps_ipc::Response {
    match request {
        Request::Ping { client_version } => ps_ipc::Response::Pong {
            server_version: format!("bench::{client_version}"),
            protocol_major: ps_ipc::PROTOCOL_MAJOR,
            protocol_minor: ps_ipc::PROTOCOL_MINOR,
        },
        Request::Status => ps_ipc::Response::Status {
            server_version: "bench".into(),
            uptime_ms: 0,
        },
        Request::Search { .. } => ps_ipc::Response::Error {
            message: String::from("unsupported for bench"),
        },
        Request::ScanRoot { .. } | Request::PutNote { .. } => ps_ipc::Response::Error {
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
            let value: u64 = rest.trim().split_whitespace().next()?.parse().ok()?;
            return Some(value * 1024);
        }
    }
    None
}

#[cfg(all(not(windows), not(target_os = "linux")))]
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
    }
}
