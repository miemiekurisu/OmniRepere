use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use crate::settings::TerminalPref;
use crate::shell::{self, ShellError};

/// Hard cap for queued Shell operations. The UI only submits one action per
/// user gesture, so this is generous while still bounded (AGENTS.md §36).
const MAX_INFLIGHT: usize = 4;

/// One OS shell operation, intentionally small and self-contained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellJob {
    Open {
        path: PathBuf,
        name: String,
        secs: Option<u32>,
    },
    Reveal {
        path: PathBuf,
        name: String,
    },
    Terminal {
        path: PathBuf,
        pref: TerminalPref,
    },
}

impl ShellJob {
    #[cfg(test)]
    pub fn label(&self) -> String {
        match self {
            Self::Open { name, .. } => name.clone(),
            Self::Reveal { name, .. } => name.clone(),
            Self::Terminal { path, .. } => path.display().to_string(),
        }
    }
}

/// The UI-visible result. `ShellError` is intentionally flattened here: the
/// worker thread owns the error, while the UI needs only a human-safe line.
#[derive(Debug)]
pub struct ShellOutcome {
    pub job: ShellJob,
    pub result: Result<(), String>,
}

/// A dedicated long-lived worker for shell calls. Windows Shell APIs may
/// activate COM handlers and block; they must not run on the egui event loop.
pub struct ShellOps {
    job_tx: mpsc::SyncSender<ShellJob>,
    result_rx: mpsc::Receiver<ShellOutcome>,
    pending: Arc<AtomicUsize>,
}

impl ShellOps {
    pub fn new() -> Result<Self, ShellError> {
        let (job_tx, job_rx) = mpsc::sync_channel(MAX_INFLIGHT);
        let (result_tx, result_rx) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new()
            .name("ps-gui-shell-ops".to_owned())
            .spawn(move || {
                #[cfg(windows)]
                let owned_com = initialize_com();
                while let Ok(job) = job_rx.recv() {
                    let result = run_job(&job).map_err(|err| err.to_string());
                    if result_tx.send(ShellOutcome { job, result }).is_err() {
                        break;
                    }
                }
                #[cfg(windows)]
                if owned_com {
                    uninitialize_com();
                }
            })
            .map_err(|err| ShellError::Terminal(err.to_string()))?;
        Ok(Self {
            job_tx,
            result_rx,
            pending,
        })
    }

    /// Returns `false` when the bounded Shell queue is full or the worker
    /// has exited; neither case is silently dropped.
    pub fn submit(&self, job: ShellJob) -> bool {
        if self.job_tx.send(job).is_ok() {
            self.pending.fetch_add(1, Ordering::AcqRel);
            true
        } else {
            false
        }
    }

    pub fn drain(&mut self) -> Vec<ShellOutcome> {
        let outcomes: Vec<ShellOutcome> = self.result_rx.try_iter().collect();
        let completed = outcomes.len();
        self.pending.fetch_sub(completed, Ordering::AcqRel);
        outcomes
    }

    /// Used only to schedule one wake when a shell result has not yet landed.
    pub fn is_idle(&self) -> bool {
        self.pending.load(Ordering::Acquire) == 0
    }
}

fn run_job(job: &ShellJob) -> Result<(), ShellError> {
    match job {
        ShellJob::Open { path, secs, .. } => shell::open_at(path, *secs),
        ShellJob::Reveal { path, .. } => shell::resolve(path).and_then(|spec| shell::reveal(&spec)),
        ShellJob::Terminal { path, pref } => shell::open_terminal_here(path, pref),
    }
}

#[cfg(windows)]
fn initialize_com() -> bool {
    use windows_sys::Win32::System::Com;
    // SAFETY: null reserved pointer; S_OK means this call initialized COM and
    // must be paired with CoUninitialize. S_FALSE or RPC_E_CHANGED_MODE means
    // the thread already has a valid apartment for Shell calls.
    let hr = unsafe { Com::CoInitializeEx(std::ptr::null(), Com::COINIT_APARTMENTTHREADED as u32) };
    hr == 0
}

#[cfg(windows)]
fn uninitialize_com() {
    use windows_sys::Win32::System::Com;
    // SAFETY: only called when this worker initialized COM with S_OK above.
    unsafe { Com::CoUninitialize() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_job_label_uses_friendly_target() {
        let job = ShellJob::Open {
            path: PathBuf::from("C:\\video.mp4"),
            name: "video.mp4".to_owned(),
            secs: None,
        };
        assert_eq!(job.label(), "video.mp4");
    }

    #[test]
    fn shell_job_label_terminal_uses_path() {
        let job = ShellJob::Terminal {
            path: PathBuf::from("C:\\folder"),
            pref: TerminalPref::SystemDefault,
        };
        assert_eq!(job.label(), "C:\\folder");
    }
}
