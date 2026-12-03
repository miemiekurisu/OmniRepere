//! Background artifact downloader for the model catalog.
//!
//! One daemon-owned worker thread performs every install. The GUI never sees a
//! directory: it sends catalog ids plus a source, and the worker resolves the
//! destination relative to the artifact root, resumes a `.part` file when one
//! exists, verifies size + SHA-256, and atomically replaces the final file.
//!
//! Design constraints (AGENTS.md section 1, 35-37):
//! - exactly one download thread, created once per ingest plane;
//! - the pending queue is a bounded `VecDeque` (never a channel of jobs);
//! - one file at a time, so two 800 MB transfers cannot share bandwidth;
//! - every retry is capped (3 attempts, 2/4/8 s backoff) and cancellable;
//! - the thread runs below-normal priority and holds no lock while doing
//!   network or disk I/O;
//! - cancellation keeps the partial file so the next start resumes.
//!
//! The transfer core works on a resolved `Job` so it can be tested against a
//! loopback HTTP server without touching the catalog or the network.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use ps_ipc::{DownloadSource, ModelDownloadRow, ModelDownloadState};
use sha2::{Digest, Sha256};

use ps_model::catalog::{self, ModelArtifact, SourceKind};

/// Hard cap on queued jobs. The catalog has 18 downloadable rows; a burst of
/// repeated "download" clicks must not grow the queue without bound.
pub(crate) const MAX_QUEUED_JOBS: usize = 64;
/// Retry attempts per artifact (first try included).
pub(crate) const MAX_ATTEMPTS: u32 = 3;
/// Production backoff base: 2 s, doubling per attempt (2/4/8 s).
pub(crate) const RETRY_BACKOFF: Duration = Duration::from_secs(2);
/// Read granularity: 256 KiB keeps lock cadence low while bounding memory.
const CHUNK_BYTES: usize = 256 * 1024;
/// Progress rows are refreshed at most once per MiB to avoid lock churn.
const PROGRESS_STEP: u64 = 1024 * 1024;
/// Disk headroom reserved on top of the remaining bytes: 10% + 512 MiB.
const DISK_HEADROOM_BYTES: u64 = 512 * 1024 * 1024;
/// Wire message cap from `ps_ipc`; engines must stay well below it.
const MESSAGE_CHARS: usize = 120;
/// How long an idle worker waits for work before re-checking `stop`.
const IDLE_WAIT: Duration = Duration::from_millis(250);
/// Cancellation granularity while sleeping in a retry backoff.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Tunables kept explicit so tests can shrink the backoff.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DownloadOptions {
    pub attempts: u32,
    pub backoff: Duration,
    /// Per-read socket timeout. It is not a total transfer budget: an 811 MB
    /// file on a slow link is legitimate as long as every read arrives.
    pub read_timeout: Duration,
    pub connect_timeout: Duration,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            attempts: MAX_ATTEMPTS,
            backoff: RETRY_BACKOFF,
            read_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(15),
        }
    }
}

/// One resolved transfer.
#[derive(Debug, Clone)]
struct Job {
    id: String,
    url: String,
    dest: PathBuf,
    size: u64,
    sha256: String,
}

/// Shared control block: pending jobs plus the cancellation set.
struct Control {
    queue: VecDeque<Job>,
    /// Ids the worker is currently transferring. `start` skips these so a
    /// double click cannot queue the same file twice.
    active: HashSet<String>,
    /// Ids a user cancelled. The worker checks this between chunks.
    cancelled: HashSet<String>,
    stopping: bool,
}

struct Inner {
    control: Mutex<Control>,
    wake: Condvar,
    rows: Mutex<BTreeMap<String, ModelDownloadRow>>,
    root: PathBuf,
    options: DownloadOptions,
}

/// Owns the worker thread. Dropping it stops the worker and joins it.
pub(crate) struct ModelDownloadHandle {
    inner: Arc<Inner>,
    stop: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl ModelDownloadHandle {
    /// Spawn the single download worker rooted at `root` (the shared artifact
    /// root; `dest_rel` values are joined onto it).
    pub(crate) fn spawn(root: PathBuf) -> Result<Self, String> {
        Self::spawn_with_options(root, DownloadOptions::default())
    }

    fn spawn_with_options(root: PathBuf, options: DownloadOptions) -> Result<Self, String> {
        Self::spawn_with(root, options, |inner, stop| {
            std::thread::Builder::new()
                .name("ps-model-download".to_owned())
                .spawn(move || {
                    ps_exec::governor::lower_thread_priority();
                    worker_loop(&inner, &stop);
                })
        })
    }

    /// Split from `spawn_with_options` so the thread-creation failure path is
    /// reachable from tests without depending on host resource exhaustion.
    fn spawn_with<F>(
        root: PathBuf,
        options: DownloadOptions,
        spawn_worker: F,
    ) -> Result<Self, String>
    where
        F: FnOnce(Arc<Inner>, Arc<AtomicBool>) -> std::io::Result<JoinHandle<()>>,
    {
        let inner = Arc::new(Inner {
            control: Mutex::new(Control {
                queue: VecDeque::new(),
                active: HashSet::new(),
                cancelled: HashSet::new(),
                stopping: false,
            }),
            wake: Condvar::new(),
            rows: Mutex::new(BTreeMap::new()),
            root,
            options,
        });
        let stop = Arc::new(AtomicBool::new(false));
        let join = spawn_worker(Arc::clone(&inner), Arc::clone(&stop))
            .map_err(|e| format!("无法启动模型下载线程: {e}"))?;
        Ok(Self {
            inner,
            stop,
            join: Mutex::new(Some(join)),
        })
    }

    /// Queue every id from one request. Ids already installed finish without a
    /// transfer; ids already queued or active are reported as accepted so a
    /// repeated click stays deterministic.
    pub(crate) fn start(&self, ids: &[String], source: &DownloadSource) -> Result<usize, String> {
        if ids.is_empty() {
            return Err("下载列表为空".to_owned());
        }
        let kind = SourceKind::parse(&source.kind)
            .ok_or_else(|| format!("未知下载源: {}", short(&source.kind)))?;
        let template = match kind {
            SourceKind::ModelScope => String::new(),
            SourceKind::HuggingFace => {
                let template = if source.mirror_template.trim().is_empty() {
                    catalog::DEFAULT_HF_TEMPLATE.to_owned()
                } else {
                    source.mirror_template.clone()
                };
                catalog::validate_template(&template).map_err(str::to_owned)?;
                template
            }
        };

        let mut jobs = Vec::with_capacity(ids.len());
        for id in ids {
            let artifact =
                catalog::artifact(id).ok_or_else(|| format!("未知模型文件: {}", short(id)))?;
            if !catalog::is_downloadable(id) {
                return Err(format!("{id} 随程序打包，无需下载"));
            }
            if !catalog::safe_dest_rel(artifact.dest_rel) {
                return Err(format!("{id} 的目标路径不安全"));
            }
            // Installed check is filesystem I/O and must not run under the
            // control lock (AGENTS.md section 35: no I/O while holding locks).
            if artifact_installed(&self.inner.root, artifact).is_some() {
                set_row(
                    &self.inner.rows,
                    ModelDownloadRow {
                        id: artifact.id.to_owned(),
                        state: ModelDownloadState::Done,
                        done: artifact.size,
                        total: artifact.size,
                        resume_bytes: 0,
                        message: short("已安装"),
                    },
                );
                continue;
            }
            let url = catalog::artifact_url(artifact, kind, &template)
                .ok_or_else(|| format!("{} 不支持所选下载源", artifact.display_name))?;
            jobs.push(Job {
                id: artifact.id.to_owned(),
                url,
                dest: self.inner.root.join(artifact.dest_rel),
                size: artifact.size,
                sha256: artifact.sha256.to_owned(),
            });
        }

        // Resume offsets are filesystem probes and must be resolved before the
        // control lock is taken (AGENTS.md section 35).
        let prepared: Vec<(u64, Job)> = jobs
            .into_iter()
            .map(|job| (part_len(&job.dest), job))
            .collect();
        let mut rows = Vec::with_capacity(prepared.len());
        let mut accepted = 0usize;
        let mut control = lock(&self.inner.control);
        if control.stopping {
            return Err("下载服务正在关闭".to_owned());
        }
        // Admit the whole request atomically: a queue-full error must not
        // leave a prefix of the batch enqueued and the rest silently dropped.
        let mut fresh: HashSet<String> = HashSet::new();
        for (_, job) in &prepared {
            if control.active.contains(&job.id)
                || control.queue.iter().any(|queued| queued.id == job.id)
            {
                accepted += 1;
                continue;
            }
            fresh.insert(job.id.clone());
        }
        if control
            .queue
            .len()
            .checked_add(fresh.len())
            .is_none_or(|len| len > MAX_QUEUED_JOBS)
        {
            return Err("下载队列已满，请稍后再试".to_owned());
        }
        let mut admitted: HashSet<String> = HashSet::new();
        for (resume, job) in prepared {
            if control.active.contains(&job.id)
                || control.queue.iter().any(|queued| queued.id == job.id)
            {
                continue;
            }
            if !admitted.insert(job.id.clone()) {
                // The same id appeared twice in one request; queue it once.
                continue;
            }
            control.cancelled.remove(&job.id);
            control.queue.push_back(job.clone());
            rows.push(ModelDownloadRow::queued(&job.id, job.size, resume));
            accepted += 1;
        }
        drop(control);
        for row in rows {
            set_row(&self.inner.rows, row);
        }
        self.inner.wake.notify_all();
        Ok(accepted)
    }

    /// Mark ids cancelled. A queued job is dropped immediately; an in-flight
    /// job stops between chunks and keeps its `.part` file.
    pub(crate) fn cancel(&self, ids: &[String]) -> Result<usize, String> {
        if ids.is_empty() {
            return Err("取消列表为空".to_owned());
        }
        let mut touched = 0usize;
        for id in ids {
            if catalog::artifact(id).is_none() {
                return Err(format!("未知模型文件: {}", short(id)));
            }
        }
        // Collect the queued jobs first: `part_len` is filesystem I/O and the
        // cancelled row must report durable bytes without holding the lock.
        let mut control = lock(&self.inner.control);
        let mut removed: Vec<(String, u64, PathBuf)> = Vec::new();
        for id in ids {
            let known =
                control.queue.iter().any(|job| &job.id == id) || control.active.contains(id);
            if !known {
                // Cancelling an already-finished row is a no-op: the GUI
                // polls status and may race a completion.
                continue;
            }
            control.cancelled.insert(id.clone());
            if let Some(pos) = control.queue.iter().position(|job| &job.id == id) {
                let job = control.queue.remove(pos).expect("position was just found");
                removed.push((id.clone(), job.size, job.dest));
            }
            touched += 1;
        }
        drop(control);
        for (id, total, dest) in removed {
            let resume = part_len(&dest);
            set_row(
                &self.inner.rows,
                ModelDownloadRow {
                    id,
                    state: ModelDownloadState::Cancelled,
                    done: resume,
                    total,
                    resume_bytes: resume,
                    message: short("已取消"),
                },
            );
        }
        self.inner.wake.notify_all();
        Ok(touched)
    }

    /// Snapshot every downloadable catalog artifact in catalog order. Rows not
    /// tracked by this process fall back to an on-disk install check.
    pub(crate) fn status(&self) -> Vec<ModelDownloadRow> {
        let snapshot = lock(&self.inner.rows).clone();
        catalog::ARTIFACTS
            .iter()
            .filter(|artifact| catalog::is_downloadable(artifact.id))
            .map(|artifact| {
                if let Some(row) = snapshot.get(artifact.id) {
                    return row.clone();
                }
                if artifact_installed(&self.inner.root, artifact).is_some() {
                    return ModelDownloadRow {
                        id: artifact.id.to_owned(),
                        state: ModelDownloadState::Done,
                        done: artifact.size,
                        total: artifact.size,
                        resume_bytes: 0,
                        message: short("已安装"),
                    };
                }
                let resume = part_len(&self.inner.root.join(artifact.dest_rel));
                // Not installed and not admitted to the queue: report a state
                // the panel can render as an action.  A `Queued` placeholder
                // here made a fresh install look like sixteen running jobs.
                ModelDownloadRow::missing(artifact.id, artifact.size, resume)
            })
            .collect()
    }

    /// Stop the worker and wait for it to exit. Idempotent.
    pub(crate) fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        {
            let mut control = lock(&self.inner.control);
            control.stopping = true;
            control.queue.clear();
        }
        self.inner.wake.notify_all();
        let handle = lock(&self.join).take();
        if let Some(handle) = handle
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }

    /// Test-only: build a handle whose worker never runs, so state-machine
    /// tests (validation, dedupe, queue bounds) cannot touch the network.
    #[cfg(test)]
    fn state_only(root: PathBuf) -> Self {
        let inner = Arc::new(Inner {
            control: Mutex::new(Control {
                queue: VecDeque::new(),
                active: HashSet::new(),
                cancelled: HashSet::new(),
                stopping: false,
            }),
            wake: Condvar::new(),
            rows: Mutex::new(BTreeMap::new()),
            root,
            options: DownloadOptions::default(),
        });
        Self {
            inner,
            stop: Arc::new(AtomicBool::new(false)),
            join: Mutex::new(None),
        }
    }

    /// Test-only: enqueue a resolved job against a loopback server.
    #[cfg(test)]
    fn enqueue_raw(&self, job: Job) {
        lock(&self.inner.control).queue.push_back(job);
        self.inner.wake.notify_all();
    }

    #[cfg(test)]
    fn row(&self, id: &str) -> Option<ModelDownloadRow> {
        lock(&self.inner.rows).get(id).cloned()
    }
}

impl Drop for ModelDownloadHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// One job's terminal state after retries.
enum Outcome {
    Done,
    Failed(String),
    Stopped,
}

/// What a single transfer attempt produced.
enum AttemptOutcome {
    Done,
    Cancelled,
    Failed { message: String, retryable: bool },
}

fn worker_loop(inner: &Arc<Inner>, stop: &AtomicBool) {
    loop {
        let job = {
            let mut control = lock(&inner.control);
            loop {
                if stop.load(Ordering::SeqCst) || control.stopping {
                    return;
                }
                if let Some(job) = control.queue.pop_front() {
                    control.active.insert(job.id.clone());
                    control.cancelled.remove(&job.id);
                    break Some(job);
                }
                let (guard, _) = inner
                    .wake
                    .wait_timeout(control, IDLE_WAIT)
                    .unwrap_or_else(|poison| poison.into_inner());
                control = guard;
            }
        };
        let Some(job) = job else {
            return;
        };
        let outcome = run_with_retries(inner, stop, &job);
        finish_job(inner, &job, outcome);
    }
}

/// Retry loop. Each retry is cancellable and the delay doubles, capped by
/// `DownloadOptions::attempts`.
fn run_with_retries(inner: &Arc<Inner>, stop: &AtomicBool, job: &Job) -> Outcome {
    let mut attempt = 0u32;
    loop {
        if stopping(inner, stop, &job.id) {
            return Outcome::Stopped;
        }
        attempt += 1;
        match attempt_transfer(inner, stop, job) {
            AttemptOutcome::Done => return Outcome::Done,
            AttemptOutcome::Cancelled => return Outcome::Stopped,
            AttemptOutcome::Failed { message, retryable } => {
                if !retryable || attempt >= inner.options.attempts {
                    return Outcome::Failed(message);
                }
                let delay = inner
                    .options
                    .backoff
                    .saturating_mul(1u32 << (attempt - 1).min(16));
                if !sleep_cancellable(inner, stop, &job.id, delay) {
                    return Outcome::Stopped;
                }
            }
        }
    }
}

fn finish_job(inner: &Arc<Inner>, job: &Job, outcome: Outcome) {
    let mut control = lock(&inner.control);
    control.active.remove(&job.id);
    let was_cancelled = control.cancelled.remove(&job.id);
    drop(control);
    let resume = part_len(&job.dest);
    match outcome {
        _ if was_cancelled => set_row(
            &inner.rows,
            ModelDownloadRow {
                id: job.id.clone(),
                state: ModelDownloadState::Cancelled,
                done: resume,
                total: job.size,
                resume_bytes: resume,
                message: short("已取消"),
            },
        ),
        Outcome::Done => set_row(
            &inner.rows,
            ModelDownloadRow {
                id: job.id.clone(),
                state: ModelDownloadState::Done,
                done: job.size,
                total: job.size,
                resume_bytes: 0,
                message: short("已校验"),
            },
        ),
        Outcome::Failed(message) => set_row(
            &inner.rows,
            ModelDownloadRow {
                id: job.id.clone(),
                state: ModelDownloadState::Failed,
                done: resume,
                total: job.size,
                resume_bytes: resume,
                message: short(&message),
            },
        ),
        Outcome::Stopped => set_row(
            &inner.rows,
            ModelDownloadRow {
                id: job.id.clone(),
                state: ModelDownloadState::Cancelled,
                done: resume,
                total: job.size,
                resume_bytes: resume,
                message: short("已暂停"),
            },
        ),
    }
}

/// Body of one attempt: resolve the resume offset, stream, verify, install.
fn attempt_transfer(inner: &Arc<Inner>, stop: &AtomicBool, job: &Job) -> AttemptOutcome {
    let Some(parent) = job.dest.parent() else {
        return AttemptOutcome::Failed {
            message: "目标路径没有父目录".to_owned(),
            retryable: false,
        };
    };
    if let Err(message) = fs::create_dir_all(parent) {
        return AttemptOutcome::Failed {
            message: format!("创建目录失败: {message}"),
            retryable: false,
        };
    }
    let part = part_path(&job.dest);
    let mut offset = part_len(&job.dest);
    if offset > job.size {
        // A stray oversized `.part` cannot be resumed; start over.
        if let Err(e) = fs::remove_file(&part)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return AttemptOutcome::Failed {
                message: format!("清理临时文件失败: {e}"),
                retryable: false,
            };
        }
        offset = 0;
    }
    let remaining = job.size.saturating_sub(offset);
    if !disk_room_ok(free_space(parent), remaining) {
        return AttemptOutcome::Failed {
            message: format!(
                "磁盘空间不足（还需约 {} MiB）",
                remaining
                    .saturating_add(remaining / 10)
                    .saturating_add(DISK_HEADROOM_BYTES)
                    / (1024 * 1024)
            ),
            retryable: false,
        };
    }
    if offset == job.size {
        // The previous run finished the body but stopped before the verify or
        // rename. Asking for `Range: bytes=size-` would normally produce 416;
        // verify the complete `.part` instead of re-downloading the file.
        set_row(
            &inner.rows,
            ModelDownloadRow {
                id: job.id.clone(),
                state: ModelDownloadState::Verifying,
                done: job.size,
                total: job.size,
                resume_bytes: offset,
                message: short("校验中"),
            },
        );
        return verify_and_install(inner, job, &part, offset);
    }
    set_row(
        &inner.rows,
        ModelDownloadRow {
            id: job.id.clone(),
            state: ModelDownloadState::Downloading,
            done: offset,
            total: job.size,
            resume_bytes: offset,
            message: short("连接下载源"),
        },
    );

    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(inner.options.connect_timeout))
            .timeout_recv_response(Some(inner.options.connect_timeout))
            .timeout_recv_body(Some(inner.options.read_timeout))
            .build(),
    );
    let mut request = agent
        .get(&job.url)
        .header("User-Agent", "OmniRepere model-downloader");
    if offset > 0 {
        request = request.header("Range", format!("bytes={offset}-"));
    }
    let mut response = match request.call() {
        Ok(response) => response,
        Err(error) => {
            return AttemptOutcome::Failed {
                message: short(&format!("网络错误: {error}")),
                retryable: true,
            };
        }
    };
    let status = response.status().as_u16();
    let mut append = true;
    match status {
        200 => {
            // The server ignored or did not need the range: restart the body.
            offset = 0;
            append = false;
            set_row(
                &inner.rows,
                ModelDownloadRow {
                    id: job.id.clone(),
                    state: ModelDownloadState::Downloading,
                    done: 0,
                    total: job.size,
                    resume_bytes: 0,
                    message: short("下载中"),
                },
            );
        }
        206 => {
            // A server that answers 206 from the wrong offset would silently
            // append a body at the wrong place. Trust only an explicit
            // Content-Range whose start equals our resume offset.
            let start = response
                .headers()
                .get("content-range")
                .and_then(|value| value.to_str().ok())
                .and_then(content_range_start);
            if start != Some(offset) {
                let _ = fs::remove_file(&part);
                return AttemptOutcome::Failed {
                    message: "服务器续传位置不一致，已重新开始".to_owned(),
                    retryable: true,
                };
            }
        }
        416 => {
            if offset > 0 {
                let _ = fs::remove_file(&part);
                return AttemptOutcome::Failed {
                    message: "续传位置失效，已重新开始".to_owned(),
                    retryable: true,
                };
            }
            return AttemptOutcome::Failed {
                message: "服务器拒绝范围请求".to_owned(),
                retryable: false,
            };
        }
        408 | 425 | 429 => {
            return AttemptOutcome::Failed {
                message: format!("服务器繁忙（HTTP {status}）"),
                retryable: true,
            };
        }
        code if code >= 500 => {
            return AttemptOutcome::Failed {
                message: format!("服务器错误（HTTP {code}）"),
                retryable: true,
            };
        }
        code => {
            return AttemptOutcome::Failed {
                message: format!("下载源不可用（HTTP {code}）"),
                retryable: false,
            };
        }
    }
    let mut file = match open_part(&part, append) {
        Ok(file) => file,
        Err(e) => {
            return AttemptOutcome::Failed {
                message: format!("打开临时文件失败: {e}"),
                retryable: false,
            };
        }
    };
    match stream_body(inner, stop, job, &mut response, &mut file, offset) {
        Ok(done) => {
            if done != job.size {
                return AttemptOutcome::Failed {
                    message: format!("传输中断（{done}/{} 字节）", job.size),
                    retryable: true,
                };
            }
        }
        Err(attempt) => return attempt,
    }
    if let Err(e) = file.flush() {
        return AttemptOutcome::Failed {
            message: format!("写入临时文件失败: {e}"),
            retryable: true,
        };
    }
    drop(file);

    verify_and_install(inner, job, &part, offset)
}

/// Verify a complete `.part` and atomically move it into place.
fn verify_and_install(inner: &Arc<Inner>, job: &Job, part: &Path, offset: u64) -> AttemptOutcome {
    set_row(
        &inner.rows,
        ModelDownloadRow {
            id: job.id.clone(),
            state: ModelDownloadState::Verifying,
            done: job.size,
            total: job.size,
            resume_bytes: offset,
            message: short("校验中"),
        },
    );
    match verify_sha256(part, &job.sha256) {
        Ok(true) => {}
        Ok(false) => {
            let _ = fs::remove_file(part);
            return AttemptOutcome::Failed {
                message: "SHA-256 校验失败".to_owned(),
                retryable: true,
            };
        }
        Err(message) => {
            let _ = fs::remove_file(part);
            return AttemptOutcome::Failed {
                message,
                retryable: true,
            };
        }
    }
    match fs::rename(part, &job.dest) {
        Ok(()) => AttemptOutcome::Done,
        Err(e) => AttemptOutcome::Failed {
            message: format!("安装模型文件失败: {e}"),
            retryable: false,
        },
    }
}

/// Extract the first byte offset from `Content-Range: bytes 5-9/10`.
fn content_range_start(value: &str) -> Option<u64> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (range, _total) = rest.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    start.trim().parse::<u64>().ok()
}

/// Stream the response body into the `.part` file. Returns the total bytes on
/// disk, or an attempt outcome when the transfer must stop.
fn stream_body(
    inner: &Arc<Inner>,
    stop: &AtomicBool,
    job: &Job,
    response: &mut ureq::http::Response<ureq::Body>,
    file: &mut File,
    offset: u64,
) -> Result<u64, AttemptOutcome> {
    let mut reader = response.body_mut().as_reader();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    let mut done = offset;
    let mut reported = done / PROGRESS_STEP;
    loop {
        if stopping(inner, stop, &job.id) {
            return Err(AttemptOutcome::Cancelled);
        }
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(AttemptOutcome::Failed {
                    message: short(&format!("读取响应失败: {e}")),
                    retryable: true,
                });
            }
        };
        if let Err(e) = file.write_all(&buffer[..read]) {
            return Err(AttemptOutcome::Failed {
                message: format!("写入临时文件失败: {e}"),
                retryable: true,
            });
        }
        done = done.saturating_add(read as u64);
        if done > job.size {
            return Err(AttemptOutcome::Failed {
                message: "服务器返回字节数超过预期".to_owned(),
                retryable: false,
            });
        }
        if done / PROGRESS_STEP > reported {
            reported = done / PROGRESS_STEP;
            set_row(
                &inner.rows,
                ModelDownloadRow {
                    id: job.id.clone(),
                    state: ModelDownloadState::Downloading,
                    done,
                    total: job.size,
                    resume_bytes: offset,
                    message: short(if offset > 0 {
                        "继续下载"
                    } else {
                        "下载中"
                    }),
                },
            );
        }
    }
    Ok(done)
}

fn open_part(part: &Path, append: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    if append {
        options.append(true);
    } else {
        options.truncate(true);
    }
    options.open(part)
}

/// `true` when the worker must abandon the current attempt.
fn stopping(inner: &Inner, stop: &AtomicBool, id: &str) -> bool {
    stop.load(Ordering::SeqCst) || lock(&inner.control).cancelled.contains(id)
}

fn sleep_cancellable(inner: &Inner, stop: &AtomicBool, id: &str, total: Duration) -> bool {
    let mut left = total;
    while !left.is_zero() {
        if stopping(inner, stop, id) {
            return false;
        }
        let slice = left.min(CANCEL_POLL);
        std::thread::sleep(slice);
        left = left.saturating_sub(slice);
    }
    !stopping(inner, stop, id)
}

/// `<dest>.part` beside the destination, so a rename is same-volume atomic.
fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

fn part_len(dest: &Path) -> u64 {
    fs::metadata(part_path(dest))
        .map(|meta| meta.len())
        .unwrap_or(0)
}

/// `Some(reason)` when a file satisfying this artifact already exists. A
/// same-named file with the wrong size is not installed: the GUI must be able
/// to replace a truncated or foreign file.
fn artifact_installed(root: &Path, artifact: &ModelArtifact) -> Option<&'static str> {
    let dest = root.join(artifact.dest_rel);
    if fs::metadata(&dest).is_ok_and(|meta| meta.is_file() && meta.len() == artifact.size) {
        return Some("已安装");
    }
    for alternate in artifact.alternate_rel {
        if fs::metadata(root.join(alternate)).is_ok_and(|meta| meta.is_file()) {
            return Some("已安装（旧文件名）");
        }
    }
    None
}

/// Pure disk decision, separated from the platform probe so it is testable
/// without depending on the host's free bytes.
fn disk_room_ok(free: Option<u64>, remaining: u64) -> bool {
    let Some(free) = free else {
        return true;
    };
    // A requirement that cannot be represented in u64 can never be satisfied;
    // saturating here would wrongly turn it into "free enough".
    let Some(need) = remaining
        .checked_add(remaining / 10)
        .and_then(|n| n.checked_add(DISK_HEADROOM_BYTES))
    else {
        return false;
    };
    free >= need
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free = 0u64;
    // SAFETY: `wide` is a live NUL-terminated UTF-16 path and `free` outlives
    // the call; the API only writes through the two pointers it is given, and
    // the null out-parameters are documented as optional.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 { None } else { Some(free) }
}

#[cfg(unix)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` is a plain C struct of integers, so an all-zero value
    // is a valid initial state and the call only fills it in.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a valid NUL-terminated C string and `stat` is a
    // properly aligned struct owned by this frame.
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    (stat.f_frsize as u64).checked_mul(stat.f_bavail as u64)
}

#[cfg(not(any(windows, unix)))]
fn free_space(_dir: &Path) -> Option<u64> {
    None
}

fn verify_sha256(path: &Path, expected: &str) -> Result<bool, String> {
    let mut file = File::open(path).map_err(|e| format!("打开临时文件失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("读取临时文件失败: {e}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let mut hex = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex.eq_ignore_ascii_case(expected))
}

fn set_row(rows: &Mutex<BTreeMap<String, ModelDownloadRow>>, row: ModelDownloadRow) {
    lock(rows).insert(row.id.clone(), row);
}

/// Truncate user-visible text to the wire budget on a character boundary.
fn short(text: &str) -> String {
    if text.chars().count() <= MESSAGE_CHARS {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(MESSAGE_CHARS - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::tmp_dir;
    use crate::timed_test;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// A loopback HTTP/1.1 server that answers a fixed number of requests and
    /// records each request line. Responses are written verbatim so a test can
    /// choose status, headers, length and body.
    struct MockServer {
        port: u16,
        seen: JoinHandle<Vec<String>>,
    }

    impl MockServer {
        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        fn finish(self) -> Vec<String> {
            self.seen.join().expect("mock server thread panicked")
        }
    }

    fn mock_server<F>(requests: usize, mut handler: F) -> MockServer
    where
        F: FnMut(usize, &str) -> Vec<u8> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let seen = std::thread::spawn(move || {
            let mut lines = Vec::with_capacity(requests);
            for index in 0..requests {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("read timeout");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request_line = String::new();
                reader.read_line(&mut request_line).expect("request line");
                let mut head = request_line.clone();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).expect("header line") == 0 {
                        break;
                    }
                    head.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let head = head.trim_end().to_owned();
                let reply = handler(index, &head);
                lines.push(head);
                stream.write_all(&reply).expect("write response");
                stream.flush().expect("flush response");
            }
            lines
        });
        MockServer { port, seen }
    }

    fn http_response(status: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn sha_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let mut hex = String::with_capacity(64);
        for byte in hasher.finalize() {
            let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{byte:02x}"));
        }
        hex
    }

    fn job(url: String, dest: PathBuf, body: &[u8]) -> Job {
        Job {
            id: "test_artifact".to_owned(),
            url,
            dest,
            size: body.len() as u64,
            sha256: sha_hex(body),
        }
    }

    fn inner_for(root: PathBuf) -> Arc<Inner> {
        Arc::new(Inner {
            control: Mutex::new(Control {
                queue: VecDeque::new(),
                active: HashSet::new(),
                cancelled: HashSet::new(),
                stopping: false,
            }),
            wake: Condvar::new(),
            rows: Mutex::new(BTreeMap::new()),
            root,
            options: DownloadOptions {
                attempts: 2,
                backoff: Duration::from_millis(10),
                read_timeout: Duration::from_secs(5),
                connect_timeout: Duration::from_secs(5),
            },
        })
    }

    fn ms_source() -> DownloadSource {
        DownloadSource::default()
    }

    fn hf_source(template: &str) -> DownloadSource {
        DownloadSource {
            kind: "hf".to_owned(),
            mirror_template: template.to_owned(),
        }
    }

    timed_test!(start_rejects_empty_ids, 30, {
        let root = tmp_dir("ps-engine", "dl-start-empty");
        let handle = ModelDownloadHandle::state_only(root);
        assert_eq!(
            handle.start(&[], &ms_source()),
            Err("下载列表为空".to_owned())
        );
    });

    timed_test!(start_rejects_unknown_source, 30, {
        let root = tmp_dir("ps-engine", "dl-start-bad-source");
        let handle = ModelDownloadHandle::state_only(root);
        let source = DownloadSource {
            kind: "ftp".to_owned(),
            mirror_template: String::new(),
        };
        let err = handle
            .start(&["bge_model".to_owned()], &source)
            .unwrap_err();
        assert!(err.contains("未知下载源"), "{err}");
    });

    timed_test!(start_rejects_unknown_and_bundled_ids, 30, {
        let root = tmp_dir("ps-engine", "dl-start-ids");
        let handle = ModelDownloadHandle::state_only(root);
        let unknown = handle
            .start(&["nope".to_owned()], &ms_source())
            .unwrap_err();
        assert!(unknown.contains("未知模型文件"), "{unknown}");
        let bundled = handle
            .start(&["llama_cpp".to_owned()], &ms_source())
            .unwrap_err();
        assert!(bundled.contains("随程序打包"), "{bundled}");
    });

    timed_test!(start_validates_hf_template, 30, {
        let root = tmp_dir("ps-engine", "dl-start-template");
        let handle = ModelDownloadHandle::state_only(root);
        let bad = handle
            .start(
                &["bge_model".to_owned()],
                &hf_source("https://mirror/{repo}"),
            )
            .unwrap_err();
        assert!(bad.contains("缺少占位符"), "{bad}");
        let ok = handle.start(
            &["bge_model".to_owned()],
            &hf_source("https://mirror/{repo}/{revision}/{path}"),
        );
        assert_eq!(ok, Ok(1));
    });

    timed_test!(start_queues_and_dedupes, 30, {
        let root = tmp_dir("ps-engine", "dl-start-queue");
        let handle = ModelDownloadHandle::state_only(root);
        let ids = vec!["bge_model".to_owned()];
        assert_eq!(handle.start(&ids, &ms_source()), Ok(1));
        let row = handle.row("bge_model").expect("queued row");
        assert_eq!(row.state, ModelDownloadState::Queued);
        assert_eq!(row.total, catalog::artifact("bge_model").unwrap().size);
        assert_eq!(handle.start(&ids, &ms_source()), Ok(1));
        assert_eq!(lock(&handle.inner.control).queue.len(), 1);
    });

    timed_test!(start_reports_installed_artifact, 30, {
        let root = tmp_dir("ps-engine", "dl-start-installed");
        let artifact = catalog::artifact("bge_model").unwrap();
        fs::create_dir_all(&root).unwrap();
        let dest = root.join(artifact.dest_rel);
        File::create(&dest).unwrap().set_len(artifact.size).unwrap();
        let handle = ModelDownloadHandle::state_only(root.clone());
        assert_eq!(handle.start(&[artifact.id.to_owned()], &ms_source()), Ok(0));
        assert_eq!(
            handle.row(artifact.id).unwrap().state,
            ModelDownloadState::Done
        );

        fs::remove_file(&dest).unwrap();
        let alternate = root.join(artifact.alternate_rel[0]);
        File::create(&alternate).unwrap();
        let handle = ModelDownloadHandle::state_only(root);
        assert_eq!(handle.start(&[artifact.id.to_owned()], &ms_source()), Ok(0));
        assert_eq!(
            handle.row(artifact.id).unwrap().state,
            ModelDownloadState::Done
        );
    });

    timed_test!(start_enforces_queue_bound, 30, {
        let root = tmp_dir("ps-engine", "dl-start-bound");
        let handle = ModelDownloadHandle::state_only(root.clone());
        for index in 0..MAX_QUEUED_JOBS {
            handle.enqueue_raw(Job {
                id: format!("raw{index}"),
                url: "http://127.0.0.1:9/x".to_owned(),
                dest: root.join(format!("raw{index}.bin")),
                size: 1,
                sha256: String::new(),
            });
        }
        let err = handle
            .start(&["bge_model".to_owned()], &ms_source())
            .unwrap_err();
        assert!(err.contains("队列已满"), "{err}");
        assert_eq!(lock(&handle.inner.control).queue.len(), MAX_QUEUED_JOBS);
    });

    timed_test!(start_rejects_stopping_and_clears_cancel_marker, 30, {
        let root = tmp_dir("ps-engine", "dl-start-stopping");
        let handle = ModelDownloadHandle::state_only(root.clone());
        lock(&handle.inner.control).stopping = true;
        let err = handle
            .start(&["bge_model".to_owned()], &ms_source())
            .unwrap_err();
        assert!(err.contains("正在关闭"), "{err}");
        lock(&handle.inner.control).stopping = false;
        lock(&handle.inner.control)
            .cancelled
            .insert("bge_model".to_owned());
        assert_eq!(handle.start(&["bge_model".to_owned()], &ms_source()), Ok(1));
        assert!(!lock(&handle.inner.control).cancelled.contains("bge_model"));
    });

    timed_test!(cancel_validates_and_removes_queued, 30, {
        let root = tmp_dir("ps-engine", "dl-cancel-queued");
        let handle = ModelDownloadHandle::state_only(root);
        assert_eq!(handle.cancel(&[]), Err("取消列表为空".to_owned()));
        let err = handle.cancel(&["missing".to_owned()]).unwrap_err();
        assert!(err.contains("未知模型文件"), "{err}");

        assert_eq!(handle.start(&["bge_model".to_owned()], &ms_source()), Ok(1));
        assert_eq!(handle.cancel(&["bge_model".to_owned()]), Ok(1));
        assert!(lock(&handle.inner.control).queue.is_empty());
        let row = handle.row("bge_model").unwrap();
        assert_eq!(row.state, ModelDownloadState::Cancelled);
        assert_eq!(row.done, 0);
        // A second cancel of a finished row is a race-safe no-op.
        assert_eq!(handle.cancel(&["bge_model".to_owned()]), Ok(0));
    });

    timed_test!(cancel_marks_active_and_finish_reports_it, 30, {
        let root = tmp_dir("ps-engine", "dl-cancel-active");
        let handle = ModelDownloadHandle::state_only(root.clone());
        lock(&handle.inner.control)
            .active
            .insert("bge_model".to_owned());
        assert_eq!(handle.cancel(&["bge_model".to_owned()]), Ok(1));
        assert!(lock(&handle.inner.control).cancelled.contains("bge_model"));
        let job = Job {
            id: "bge_model".to_owned(),
            url: String::new(),
            dest: root.join("bge.part"),
            size: 10,
            sha256: String::new(),
        };
        finish_job(&handle.inner, &job, Outcome::Stopped);
        let row = handle.row("bge_model").unwrap();
        assert_eq!(row.state, ModelDownloadState::Cancelled);
        assert_eq!(row.done, 0);
    });

    timed_test!(status_lists_catalog_order_and_disk_state, 30, {
        let root = tmp_dir("ps-engine", "dl-status");
        fs::create_dir_all(&root).unwrap();
        let installed = catalog::artifact("bge_tokenizer").unwrap();
        File::create(root.join(installed.dest_rel))
            .unwrap()
            .set_len(installed.size)
            .unwrap();
        let resumed = catalog::artifact("ocr_det").unwrap();
        let part = part_path(&root.join(resumed.dest_rel));
        fs::create_dir_all(part.parent().unwrap()).unwrap();
        File::create(&part).unwrap().set_len(1234).unwrap();

        let handle = ModelDownloadHandle::state_only(root);
        let rows = handle.status();
        let expected: Vec<&str> = catalog::ARTIFACTS
            .iter()
            .filter(|artifact| catalog::is_downloadable(artifact.id))
            .map(|artifact| artifact.id)
            .collect();
        let actual: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(actual, expected);
        let tokenizer = rows.iter().find(|row| row.id == installed.id).unwrap();
        assert_eq!(tokenizer.state, ModelDownloadState::Done);
        let detector = rows.iter().find(|row| row.id == resumed.id).unwrap();
        assert_eq!(detector.state, ModelDownloadState::Missing);
        assert_eq!(detector.done, 1234);
        assert_eq!(detector.resume_bytes, 1234);
        // No file and no `.part`: the row is missing, not queued, so a fresh
        // install cannot report in-flight downloads that nobody requested.
        let absent = rows.iter().find(|row| row.id == "bge_model").unwrap();
        assert_eq!(absent.state, ModelDownloadState::Missing);
        assert_eq!(absent.done, 0);
        assert_eq!(absent.resume_bytes, 0);
    });

    timed_test!(shutdown_stops_worker_and_is_idempotent, 30, {
        let root = tmp_dir("ps-engine", "dl-shutdown");
        let handle = ModelDownloadHandle::spawn(root).expect("spawn worker");
        handle.shutdown();
        handle.shutdown();
        let err = handle
            .start(&["bge_model".to_owned()], &ms_source())
            .unwrap_err();
        assert!(err.contains("正在关闭"), "{err}");
    });

    timed_test!(spawn_failure_is_reported, 30, {
        let root = tmp_dir("ps-engine", "dl-spawn-fail");
        let result = ModelDownloadHandle::spawn_with(root, DownloadOptions::default(), |_, _| {
            Err(std::io::Error::other("no threads"))
        });
        let err = result.err().expect("spawn must fail");
        assert!(err.contains("无法启动模型下载线程"), "{err}");
    });

    timed_test!(lock_recovers_from_poison, 30, {
        let root = tmp_dir("ps-engine", "dl-poison");
        let handle = ModelDownloadHandle::state_only(root);
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = handle.inner.rows.lock().unwrap();
            panic!("poison rows");
        }));
        assert!(poisoned.is_err());
        set_row(
            &handle.inner.rows,
            ModelDownloadRow::queued("bge_model", 1, 0),
        );
        assert!(handle.row("bge_model").is_some());
    });

    timed_test!(short_truncates_on_char_boundary, 30, {
        let exact = "字".repeat(MESSAGE_CHARS);
        assert_eq!(short(&exact), exact);
        let long = "字".repeat(MESSAGE_CHARS + 1);
        let cut = short(&long);
        assert_eq!(cut.chars().count(), MESSAGE_CHARS);
        assert!(cut.ends_with('…'));
        assert_eq!(short("已安装"), "已安装");
    });

    timed_test!(disk_room_decision_uses_headroom, 30, {
        assert!(disk_room_ok(None, u64::MAX));
        assert!(disk_room_ok(Some(DISK_HEADROOM_BYTES), 0));
        assert!(!disk_room_ok(Some(DISK_HEADROOM_BYTES - 1), 0));
        // 1000 bytes remaining needs 1000 + 100 + headroom.
        let need = 1000 + 100 + DISK_HEADROOM_BYTES;
        assert!(disk_room_ok(Some(need), 1000));
        assert!(!disk_room_ok(Some(need - 1), 1000));
        // Saturating arithmetic must not wrap at the extreme.
        assert!(!disk_room_ok(Some(u64::MAX), u64::MAX));
    });

    timed_test!(part_path_and_length, 30, {
        let root = tmp_dir("ps-engine", "dl-part");
        let dest = root.join("nested").join("model.gguf");
        assert_eq!(
            part_path(&dest),
            root.join("nested").join("model.gguf.part")
        );
        assert_eq!(part_len(&dest), 0);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        File::create(part_path(&dest)).unwrap().set_len(7).unwrap();
        assert_eq!(part_len(&dest), 7);
    });

    timed_test!(artifact_installed_checks_size_and_alternates, 30, {
        let root = tmp_dir("ps-engine", "dl-installed");
        fs::create_dir_all(&root).unwrap();
        let artifact = catalog::artifact("bge_model").unwrap();
        assert!(artifact_installed(&root, artifact).is_none());
        let dest = root.join(artifact.dest_rel);
        File::create(&dest)
            .unwrap()
            .set_len(artifact.size + 1)
            .unwrap();
        assert!(
            artifact_installed(&root, artifact).is_none(),
            "wrong size must not count"
        );
        File::create(&dest).unwrap().set_len(artifact.size).unwrap();
        assert_eq!(artifact_installed(&root, artifact), Some("已安装"));
        fs::remove_file(&dest).unwrap();
        File::create(root.join(artifact.alternate_rel[0])).unwrap();
        assert_eq!(
            artifact_installed(&root, artifact),
            Some("已安装（旧文件名）")
        );
    });

    timed_test!(free_space_probes_real_and_missing_paths, 30, {
        let root = tmp_dir("ps-engine", "dl-free-space");
        assert!(
            free_space(&root).is_some(),
            "existing dir must report bytes"
        );
        #[cfg(unix)]
        {
            assert!(free_space(&root.join("missing")).is_none());
        }
        #[cfg(windows)]
        {
            let mut probed = false;
            for letter in ['Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z'] {
                let drive = format!("{letter}:\\");
                if fs::metadata(&drive).is_err() {
                    assert!(free_space(Path::new(&drive)).is_none());
                    probed = true;
                    break;
                }
            }
            assert!(probed, "no absent drive letter available to probe");
        }
    });

    timed_test!(verify_sha256_matches_and_reports_missing_file, 30, {
        let root = tmp_dir("ps-engine", "dl-sha");
        let file = root.join("payload.bin");
        fs::write(&file, b"hello model").unwrap();
        let expected = sha_hex(b"hello model");
        assert_eq!(verify_sha256(&file, &expected), Ok(true));
        assert_eq!(verify_sha256(&file, &expected.to_uppercase()), Ok(true));
        assert_eq!(verify_sha256(&file, &sha_hex(b"other")), Ok(false));
        let err = verify_sha256(&root.join("absent.bin"), &expected).unwrap_err();
        assert!(err.contains("打开临时文件失败"), "{err}");
    });

    timed_test!(open_part_truncates_and_appends, 30, {
        let root = tmp_dir("ps-engine", "dl-open-part");
        let part = root.join("payload.part");
        {
            let mut file = open_part(&part, false).unwrap();
            file.write_all(b"abc").unwrap();
        }
        assert_eq!(fs::metadata(&part).unwrap().len(), 3);
        {
            let mut file = open_part(&part, true).unwrap();
            file.write_all(b"de").unwrap();
        }
        assert_eq!(fs::metadata(&part).unwrap().len(), 5);
        {
            let mut file = open_part(&part, false).unwrap();
            file.write_all(b"z").unwrap();
        }
        assert_eq!(fs::metadata(&part).unwrap().len(), 1);
    });

    fn http_206(body: &[u8], start: u64, total: u64) -> Vec<u8> {
        let end = start + body.len() as u64 - 1;
        let mut out = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    timed_test!(attempt_transfer_installs_verified_file, 30, {
        let body = b"model-bytes".to_vec();
        let server = mock_server(1, move |_, _| http_response("200 OK", &body));
        let root = tmp_dir("ps-engine", "dl-attempt-ok");
        let dest = root.join("nested").join("model.bin");
        let job = job(server.url("/model.bin"), dest.clone(), b"model-bytes");
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        assert!(matches!(
            attempt_transfer(&inner, &stop, &job),
            AttemptOutcome::Done
        ));
        assert_eq!(fs::read(&dest).unwrap(), b"model-bytes");
        assert!(!part_path(&dest).exists(), "part file must be renamed away");
        let seen = server.finish();
        assert!(
            seen[0].starts_with("GET /model.bin HTTP/1.1"),
            "{}",
            seen[0]
        );
        assert!(
            !seen[0].to_ascii_lowercase().contains("range:"),
            "{}",
            seen[0]
        );
        let row = lock(&inner.rows).get("test_artifact").cloned().unwrap();
        assert_eq!(row.state, ModelDownloadState::Verifying);
    });

    timed_test!(attempt_transfer_resumes_with_range, 30, {
        let body = b"0123456789".to_vec();
        let server = mock_server(1, |_, _| http_206(b"56789", 5, 10));
        let root = tmp_dir("ps-engine", "dl-attempt-resume");
        let dest = root.join("model.bin");
        fs::write(part_path(&dest), b"01234").unwrap();
        let job = job(server.url("/model.bin"), dest.clone(), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        assert!(matches!(
            attempt_transfer(&inner, &stop, &job),
            AttemptOutcome::Done
        ));
        assert_eq!(fs::read(&dest).unwrap(), body);
        let seen = server.finish();
        assert!(seen[0].contains("range: bytes=5-"), "{}", seen[0]);
    });

    timed_test!(attempt_transfer_restarts_when_range_is_ignored, 30, {
        let body = b"0123456789".to_vec();
        let served = body.clone();
        let server = mock_server(1, move |_, _| http_response("200 OK", &served));
        let root = tmp_dir("ps-engine", "dl-attempt-ignore-range");
        let dest = root.join("model.bin");
        fs::write(part_path(&dest), b"01234").unwrap();
        let job = job(server.url("/model.bin"), dest.clone(), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        assert!(matches!(
            attempt_transfer(&inner, &stop, &job),
            AttemptOutcome::Done
        ));
        assert_eq!(fs::read(&dest).unwrap(), body);
    });

    timed_test!(attempt_transfer_416_removes_part_or_fails, 30, {
        let root = tmp_dir("ps-engine", "dl-attempt-416");
        let dest = root.join("model.bin");
        fs::write(part_path(&dest), b"01234").unwrap();
        let server = mock_server(1, |_, _| http_response("416 Range Not Satisfiable", b""));
        let first = job(server.url("/model.bin"), dest.clone(), b"0123456789");
        let inner = inner_for(root.clone());
        let stop = AtomicBool::new(false);
        match attempt_transfer(&inner, &stop, &first) {
            AttemptOutcome::Failed { retryable, message } => {
                assert!(retryable);
                assert!(message.contains("续传位置失效"), "{message}");
            }
            _ => panic!("expected retryable failure"),
        }
        server.finish();
        assert!(!part_path(&dest).exists(), "stale part must be removed");

        let server = mock_server(1, |_, _| http_response("416 Range Not Satisfiable", b""));
        let second = job(
            server.url("/other.bin"),
            root.join("other.bin"),
            b"0123456789",
        );
        let inner = inner_for(root);
        match attempt_transfer(&inner, &stop, &second) {
            AttemptOutcome::Failed { retryable, message } => {
                assert!(!retryable);
                assert!(message.contains("拒绝范围请求"), "{message}");
            }
            _ => panic!("expected permanent failure"),
        }
        server.finish();
    });

    timed_test!(content_range_start_parses_only_explicit_ranges, 30, {
        assert_eq!(content_range_start("bytes 5-9/10"), Some(5));
        assert_eq!(content_range_start(" bytes 0-0/1 "), Some(0));
        assert_eq!(content_range_start("bytes */10"), None);
        assert_eq!(content_range_start("items 1-2/3"), None);
        assert_eq!(content_range_start("bytes x-9/10"), None);
        assert_eq!(content_range_start("bytes 5-9"), None);
    });

    timed_test!(attempt_transfer_complete_part_skips_network, 30, {
        let body = b"0123456789".to_vec();
        let server = mock_server(0, |_, _| Vec::new());
        let root = tmp_dir("ps-engine", "dl-complete-part");
        let dest = root.join("model.bin");
        fs::write(part_path(&dest), &body).unwrap();
        let job = job(server.url("/model.bin"), dest.clone(), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        assert!(matches!(
            attempt_transfer(&inner, &stop, &job),
            AttemptOutcome::Done
        ));
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert!(server.finish().is_empty(), "no request may be sent");
    });

    timed_test!(attempt_transfer_rejects_wrong_content_range, 30, {
        let body = b"0123456789".to_vec();
        let server = mock_server(1, |_, _| http_206(b"56789", 4, 10));
        let root = tmp_dir("ps-engine", "dl-bad-content-range");
        let dest = root.join("model.bin");
        fs::write(part_path(&dest), b"01234").unwrap();
        let job = job(server.url("/model.bin"), dest.clone(), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        match attempt_transfer(&inner, &stop, &job) {
            AttemptOutcome::Failed { retryable, message } => {
                assert!(retryable);
                assert!(message.contains("续传位置不一致"), "{message}");
            }
            _ => panic!("expected retryable failure"),
        }
        server.finish();
        assert!(!part_path(&dest).exists(), "corrupt part must be removed");
        assert!(!dest.exists());
    });

    timed_test!(run_with_retries_recovers_from_transient_status, 30, {
        let body = b"retry-body".to_vec();
        let served = body.clone();
        let server = mock_server(2, move |index, _| {
            if index == 0 {
                http_response("503 Service Unavailable", b"")
            } else {
                http_response("200 OK", &served)
            }
        });
        let root = tmp_dir("ps-engine", "dl-retry-ok");
        let dest = root.join("model.bin");
        let job = job(server.url("/model.bin"), dest.clone(), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        assert!(matches!(
            run_with_retries(&inner, &stop, &job),
            Outcome::Done
        ));
        assert_eq!(fs::read(dest).unwrap(), body);
        assert_eq!(server.finish().len(), 2);
    });

    timed_test!(run_with_retries_stops_at_attempt_cap, 30, {
        let server = mock_server(2, |_, _| http_response("503 Service Unavailable", b""));
        let root = tmp_dir("ps-engine", "dl-retry-cap");
        let body = b"never".to_vec();
        let job = job(server.url("/model.bin"), root.join("model.bin"), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        match run_with_retries(&inner, &stop, &job) {
            Outcome::Failed(message) => assert!(message.contains("HTTP 503"), "{message}"),
            _ => panic!("expected failure after the attempt cap"),
        }
        assert_eq!(server.finish().len(), 2);
    });

    timed_test!(run_with_retries_does_not_retry_permanent_status, 30, {
        let server = mock_server(1, |_, _| http_response("404 Not Found", b""));
        let root = tmp_dir("ps-engine", "dl-retry-404");
        let body = b"missing".to_vec();
        let job = job(server.url("/model.bin"), root.join("model.bin"), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        match run_with_retries(&inner, &stop, &job) {
            Outcome::Failed(message) => assert!(message.contains("HTTP 404"), "{message}"),
            _ => panic!("expected permanent failure"),
        }
        assert_eq!(server.finish().len(), 1);
    });

    timed_test!(run_with_retries_honours_cancel_during_backoff, 30, {
        let server = mock_server(0, |_, _| Vec::new());
        let root = tmp_dir("ps-engine", "dl-retry-cancel");
        let body = b"cancel".to_vec();
        let job = job(server.url("/model.bin"), root.join("model.bin"), &body);
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        lock(&inner.control).cancelled.insert(job.id.clone());
        assert!(matches!(
            run_with_retries(&inner, &stop, &job),
            Outcome::Stopped
        ));
        assert!(
            server.finish().is_empty(),
            "cancel must win before the request"
        );
    });

    timed_test!(attempt_transfer_reports_directory_creation_failure, 30, {
        let root = tmp_dir("ps-engine", "dl-dir-fail");
        let blocker = root.join("blocker");
        fs::write(&blocker, b"not a directory").unwrap();
        let dest = blocker.join("model.bin");
        let job = Job {
            id: "test_artifact".to_owned(),
            url: "http://127.0.0.1:9/model.bin".to_owned(),
            dest,
            size: 4,
            sha256: sha_hex(b"data"),
        };
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        match attempt_transfer(&inner, &stop, &job) {
            AttemptOutcome::Failed { retryable, message } => {
                assert!(!retryable);
                assert!(message.contains("创建目录失败"), "{message}");
            }
            _ => panic!("expected permanent failure"),
        }
    });

    timed_test!(attempt_transfer_rejects_oversized_body, 30, {
        let server = mock_server(1, |_, _| http_response("200 OK", b"0123456789"));
        let root = tmp_dir("ps-engine", "dl-oversized");
        let dest = root.join("model.bin");
        let mut job = job(server.url("/model.bin"), dest.clone(), b"0123456789");
        job.size = 4;
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        match attempt_transfer(&inner, &stop, &job) {
            AttemptOutcome::Failed { retryable, message } => {
                assert!(!retryable);
                assert!(message.contains("超过预期"), "{message}");
            }
            _ => panic!("expected permanent failure"),
        }
        server.finish();
        assert!(!dest.exists());
    });

    timed_test!(
        verify_and_install_rejects_bad_digest_and_partial_file,
        30,
        {
            let root = tmp_dir("ps-engine", "dl-verify-install");
            let dest = root.join("model.bin");
            let part = part_path(&dest);
            let job = Job {
                id: "test_artifact".to_owned(),
                url: String::new(),
                dest: dest.clone(),
                size: 5,
                sha256: sha_hex(b"other"),
            };
            let inner = inner_for(root);
            fs::write(&part, b"hello").unwrap();
            match verify_and_install(&inner, &job, &part, 5) {
                AttemptOutcome::Failed { retryable, message } => {
                    assert!(retryable);
                    assert!(message.contains("SHA-256"), "{message}");
                }
                _ => panic!("expected digest failure"),
            }
            assert!(!part.exists(), "failed part must be deleted");

            fs::write(&part, b"hello").unwrap();
            let job = Job {
                sha256: sha_hex(b"hello"),
                ..job
            };
            assert!(matches!(
                verify_and_install(&inner, &job, &part, 5),
                AttemptOutcome::Done
            ));
            assert_eq!(fs::read(&dest).unwrap(), b"hello");
        }
    );

    timed_test!(verify_and_install_reports_rename_failure, 30, {
        let root = tmp_dir("ps-engine", "dl-rename-fail");
        let dest = root.join("model.bin");
        fs::create_dir_all(&dest).unwrap();
        let part = part_path(&dest);
        fs::write(&part, b"hello").unwrap();
        let job = Job {
            id: "test_artifact".to_owned(),
            url: String::new(),
            dest: dest.clone(),
            size: 5,
            sha256: sha_hex(b"hello"),
        };
        let inner = inner_for(root);
        match verify_and_install(&inner, &job, &part, 5) {
            AttemptOutcome::Failed { retryable, message } => {
                assert!(!retryable);
                assert!(message.contains("安装模型文件失败"), "{message}");
            }
            _ => panic!("expected rename failure"),
        }
        assert!(dest.is_dir());
    });

    timed_test!(start_rejects_batch_without_partial_enqueue, 30, {
        let root = tmp_dir("ps-engine", "dl-batch-atomic");
        let handle = ModelDownloadHandle::state_only(root.clone());
        for index in 0..MAX_QUEUED_JOBS - 1 {
            handle.enqueue_raw(Job {
                id: format!("raw{index}"),
                url: "http://127.0.0.1:9/x".to_owned(),
                dest: root.join(format!("raw{index}.bin")),
                size: 1,
                sha256: String::new(),
            });
        }
        let ids = vec!["bge_model".to_owned(), "bge_tokenizer".to_owned()];
        let err = handle.start(&ids, &ms_source()).unwrap_err();
        assert!(err.contains("队列已满"), "{err}");
        assert_eq!(lock(&handle.inner.control).queue.len(), MAX_QUEUED_JOBS - 1);
        assert!(handle.row("bge_model").is_none());
        assert!(handle.row("bge_tokenizer").is_none());
    });

    timed_test!(start_dedupes_duplicate_ids_in_one_request, 30, {
        let root = tmp_dir("ps-engine", "dl-batch-dupe");
        let handle = ModelDownloadHandle::state_only(root);
        let ids = vec!["bge_model".to_owned(), "bge_model".to_owned()];
        assert_eq!(handle.start(&ids, &ms_source()), Ok(1));
        assert_eq!(lock(&handle.inner.control).queue.len(), 1);
    });

    timed_test!(stopping_and_sleep_are_cancellable, 30, {
        let root = tmp_dir("ps-engine", "dl-stop");
        let inner = inner_for(root);
        let stop = AtomicBool::new(false);
        assert!(!stopping(&inner, &stop, "a"));
        lock(&inner.control).cancelled.insert("a".to_owned());
        assert!(stopping(&inner, &stop, "a"));
        stop.store(true, Ordering::SeqCst);
        assert!(stopping(&inner, &stop, "b"));

        stop.store(false, Ordering::SeqCst);
        assert!(sleep_cancellable(&inner, &stop, "b", Duration::ZERO));
        assert!(sleep_cancellable(
            &inner,
            &stop,
            "b",
            Duration::from_millis(20)
        ));
        stop.store(true, Ordering::SeqCst);
        assert!(!sleep_cancellable(
            &inner,
            &stop,
            "b",
            Duration::from_millis(20)
        ));
        stop.store(false, Ordering::SeqCst);
        assert!(!sleep_cancellable(
            &inner,
            &stop,
            "a",
            Duration::from_millis(20)
        ));
    });
}
