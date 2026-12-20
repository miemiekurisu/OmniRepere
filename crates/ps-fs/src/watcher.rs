//! File change awareness (authority doc §11/§14/§15).
//!
//! Every realtime watcher is a *hint*: correctness comes from reconciliation
//! scans. This module provides the uniform `ChangeSource` surface on top of
//! `notify` (inotify on Linux, ReadDirectoryChangesW on Windows, FSEvents on
//! macOS) plus a deterministic `Poll` mode for tests and watch-budget
//! fallback. Events are normalized into create/modify/remove with Linux
//! rename pairing folded to remove+create.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use notify::{PollWatcher, RecommendedWatcher, Watcher};

use crate::queue::BoundedQueue;

/// Linux inotify budget (doc §14.5): read without failing silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InotifyLimits {
    pub max_user_watches: u64,
    pub max_queued_events: u64,
}

#[cfg(target_os = "linux")]
pub fn inotify_limits() -> Option<InotifyLimits> {
    let read = |file: &str| -> Option<u64> {
        let text = std::fs::read_to_string(file).ok()?;
        let value: u64 = text.trim().parse().ok()?;
        Some(value)
    };
    Some(InotifyLimits {
        max_user_watches: read("/proc/sys/fs/inotify/max_user_watches")?,
        max_queued_events: read("/proc/sys/fs/inotify/max_queued_events")?,
    })
}

#[cfg(not(target_os = "linux"))]
pub fn inotify_limits() -> Option<InotifyLimits> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEventKind {
    /// Appears as a live file (create or rename-in or first modify observed).
    Create,
    /// Content/metadata touched; upserts are idempotent so Create-Modify
    /// collapsing is safe at the consumer.
    Modify,
    /// Gone from the tree (delete or rename-out).
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEvent {
    pub path: PathBuf,
    pub kind: WatchEventKind,
}

/// Watch implementation strategy. `Native` = notify's platform watcher;
/// `Poll` = directory polling, deterministic and dependency-free semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    Native,
    Poll,
    /// Poll interval for `Poll` mode. Local-fast storage: mtime collisions
    /// at second resolution are papered over by content hashing per scan.
    PollWith(Duration),
    /// Slow mounts (CIFS/SMB/NFS, 10⁵+ file trees): full-tree stats cost
    /// minutes, so content hashing per scan is network suicide — hash OFF.
    /// Same-wall-clock-second rewrites that second-resolution mtimes miss
    /// are the accepted trade-off; the indexer's periodic reconcile sweep
    /// is the corrective loop for them (doc §12 periodic convergence).
    PollSlow(Duration),
    /// USN journal polling (Windows NTFS, doc §12.1): the durable change
    /// log instead of a RDCW hint. Falls back to Native (with reconcile)
    /// wherever no journal is available.
    Journal,
    /// Journal poll interval (tests use short intervals).
    JournalWith(Duration),
}

/// Raw watch event from notify, normalized. `reconcile` covers any failure
/// mode that would silently drop events (watcher errors, queue overflow is
/// handled by the caller-side queue policy).
fn normalize_event(event: &notify::Event, out: &mut Vec<WatchEvent>) {
    use notify::event::*;
    match &event.kind {
        EventKind::Create(_) => {
            for path in &event.paths {
                out.push(WatchEvent {
                    path: path.clone(),
                    kind: WatchEventKind::Create,
                });
            }
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            for path in &event.paths {
                out.push(WatchEvent {
                    path: path.clone(),
                    kind: WatchEventKind::Remove,
                });
            }
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if event.paths.len() >= 2 => {
            out.push(WatchEvent {
                path: event.paths[0].clone(),
                kind: WatchEventKind::Remove,
            });
            out.push(WatchEvent {
                path: event.paths[1].clone(),
                kind: WatchEventKind::Create,
            });
        }
        EventKind::Modify(_) => {
            for path in &event.paths {
                out.push(WatchEvent {
                    path: path.clone(),
                    kind: WatchEventKind::Modify,
                });
            }
        }
        EventKind::Remove(_) => {
            for path in &event.paths {
                out.push(WatchEvent {
                    path: path.clone(),
                    kind: WatchEventKind::Remove,
                });
            }
        }
        // Access(atime etc.), Any and Other carry no index-relevant info.
        EventKind::Access(_) | EventKind::Any | EventKind::Other => {}
    }
}

/// True when a path below `root` is hidden by POSIX dot-name semantics or
/// (on Windows) by a hidden attribute on itself or any ancestor directory.
/// Keeping the scan and watcher filters aligned prevents hidden-file events
/// from resurrecting entries that the scanner intentionally skips.
pub fn hidden_below_root(root: &Path, path: &Path, include_hidden: bool) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    // AppleDouble sidecars are hard-hidden regardless of the hidden-file
    // opt-in: a watcher event must never resurrect `._*` after the scanner
    // refused it.
    if relative
        .components()
        .any(|c| crate::is_apple_double_name(c.as_os_str()))
    {
        return true;
    }
    let dot_hidden = relative.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.starts_with('.') && s != ".." && s != ".")
    });
    if dot_hidden && !include_hidden {
        return true;
    }
    #[cfg(windows)]
    {
        let mut ancestor = root.to_path_buf();
        for component in relative.components() {
            // `..`/`.` lexically escape or pin the root: probing the OS
            // attribute of an ancestor OUTSIDE the root (e.g. a drive root
            // that is itself Hidden+System) must not mark a below-root
            // child hidden, and any name after `..` is no longer below root.
            match component {
                std::path::Component::ParentDir | std::path::Component::CurDir => continue,
                _ => {}
            }
            ancestor.push(component.as_os_str());
            if !include_hidden && crate::hidden_attribute(&ancestor) {
                return true;
            }
        }
    }
    false
}

/// A running watcher: sink for normalized events plus failure signaling.
pub struct ChangeSource {
    queue: Arc<BoundedQueue<WatchEvent>>,
    reconcile_needed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    watcher_holder: Option<JoinHandle<()>>,
    /// Latest journal position (Journal backend only) for persistence by
    /// the daemon across restarts (doc §12.1 cursor durability).
    journal_cursor: Option<Arc<std::sync::Mutex<Option<crate::usn_journal::UsnCursor>>>>,
    /// Set when the backend reports a *fatal* watch error (share dropped,
    /// watch handle invalidated). The reconcile flag alone keeps the scan
    /// correct; this flag additionally tells the engine the watcher is dead
    /// and must be rebuilt: `notify` keeps the handle alive and reports
    /// nothing else once ReadDirectoryChangesW loses the share.
    watch_lost: Arc<AtomicBool>,
    /// Canonical root the reachability probe stats (see
    /// [`ChangeSource::spawn_reachability_probe`]).
    probe_root: PathBuf,
    /// Gate so at most one probe thread per source is in flight. A stalled
    /// network `stat` can hang for tens of seconds; without the gate every
    /// maintenance tick would queue another thread behind it.
    probe_in_flight: Arc<AtomicBool>,
}

impl ChangeSource {
    /// Starts watching `root` (recursive). Native mode falls back to polling
    /// when the OS watcher cannot be created (e.g. inotify watch budget) and
    /// raises the reconcile flag so the engine does not silently miss events.
    ///
    /// The watch is opened on the *canonicalized* root because backends
    /// deliver absolute event paths regardless of how the root was spelled
    /// (a relative `_x/probes` root still yields `/home/me/_x/probes/…`
    /// events on Linux inotify). Event paths are then re-anchored back to
    /// the caller's root form so consumers can filter with the same
    /// spelling they scan/index with.
    pub fn start(
        root: &Path,
        mode: WatchMode,
        queue_cap: usize,
    ) -> Result<(Self, &'static str), crate::FsError> {
        Self::start_resumable(root, mode, queue_cap, None)
    }

    /// Like [`ChangeSource::start`], but a persisted upstream cursor resumes
    /// a Journal-backed source across daemon restarts (doc §12.1). Non-journal
    /// modes ignore `saved_cursor` entirely, so callers that don't know the
    /// mode at runtime can always pass the last persisted cursor.
    pub fn start_resumable(
        root: &Path,
        mode: WatchMode,
        queue_cap: usize,
        saved_cursor: Option<crate::usn_journal::UsnCursor>,
    ) -> Result<(Self, &'static str), crate::FsError> {
        if matches!(mode, WatchMode::Journal | WatchMode::JournalWith(_)) {
            #[cfg(windows)]
            {
                let interval = match mode {
                    WatchMode::JournalWith(interval) => interval,
                    _ => Duration::from_secs(2),
                };
                match Self::start_journal(root, interval, queue_cap, saved_cursor) {
                    Ok(pair) => return Ok(pair),
                    // Pre-emission journal setup failure: fall back to the
                    // RDCW hint and force one reconcile so nothing that the
                    // journal might have reported is silently assumed seen.
                    Err(_) => {
                        let (source, _) = Self::start_notify(root, WatchMode::Native, queue_cap)?;
                        source.request_reconcile();
                        return Ok((source, "journal-fallback-native"));
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let _ = &saved_cursor;
                let (source, _) = Self::start_notify(root, WatchMode::Native, queue_cap)?;
                source.request_reconcile();
                return Ok((source, "journal-unsupported"));
            }
        }
        Self::start_notify(root, mode, queue_cap)
    }

    /// Journal-backed source (Windows NTFS): the USN journal is polled on
    /// `interval`, events bridged via a restartable cursor
    /// (`saved_cursor` resumes across daemon restarts, doc §12.1).
    #[cfg(windows)]
    pub fn start_journal(
        root: &Path,
        interval: Duration,
        queue_cap: usize,
        saved_cursor: Option<crate::usn_journal::UsnCursor>,
    ) -> Result<(Self, &'static str), crate::FsError> {
        use crate::journal_watch::{
            JournalConfig, JournalHandles, build_table, spawn_journal_thread,
        };
        if !crate::journal_watch::journal_supported(root) {
            return Err(crate::FsError::Io(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "no USN journal on this volume",
            )));
        }
        let watch_root = root.canonicalize().map_err(crate::FsError::Io)?;
        // Take the cursor BEFORE the (slow) whole-volume table build: any
        // change that lands during the build is then at or after this USN
        // and gets caught up on the first tick, instead of being skipped
        // past a cursor taken after the build.
        let saved_cursor = match saved_cursor {
            Some(cursor) => Some(cursor),
            None => crate::journal_watch::fresh_cursor_for(&watch_root),
        };
        let table = build_table(&watch_root).ok_or_else(|| {
            crate::FsError::Io(std::io::Error::other("journal table build failed"))
        })?;
        let queue = Arc::new(BoundedQueue::new(queue_cap));
        let reconcile = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let published = Arc::new(std::sync::Mutex::new(saved_cursor));
        // Journal polling reports failures as reconcile marks only; a lost
        // volume is detected by the scan, not by this flag.
        let watch_lost = Arc::new(AtomicBool::new(false));
        // Cloned before the canonical root moves into the journal thread.
        let probe_root = watch_root.clone();
        let holder = spawn_journal_thread(
            watch_root,
            root.to_path_buf(),
            table,
            JournalConfig {
                interval,
                queue_cap,
                saved_cursor,
            },
            JournalHandles {
                queue: Arc::clone(&queue),
                reconcile: Arc::clone(&reconcile),
                stop: Arc::clone(&stop),
                published: Arc::clone(&published),
            },
        )?;
        Ok((
            Self {
                queue,
                reconcile_needed: reconcile,
                stop,
                watcher_holder: Some(holder),
                journal_cursor: Some(published),
                watch_lost,
                probe_root,
                probe_in_flight: Arc::new(AtomicBool::new(false)),
            },
            "journal",
        ))
    }

    #[cfg(not(windows))]
    pub fn start_journal(
        _root: &Path,
        _interval: Duration,
        _queue_cap: usize,
        _saved_cursor: Option<crate::usn_journal::UsnCursor>,
    ) -> Result<(Self, &'static str), crate::FsError> {
        Err(crate::FsError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "USN journal is a Windows NTFS facility",
        )))
    }

    /// Latest published journal cursor (32-byte encoding) for the daemon
    /// to persist; `None` for non-journal backends.
    #[must_use]
    pub fn journal_cursor(&self) -> Option<[u8; crate::usn_journal::CURSOR_LEN]> {
        self.journal_cursor
            .as_ref()
            .and_then(|slot| slot.lock().ok())
            .and_then(|slot| slot.map(|cursor| cursor.encode()))
    }

    /// Cheap shared handle to the live published-cursor slot (Journal backend
    /// only). Lets a worker that does not own the [`ChangeSource`] (e.g. the
    /// engine index pump) persist the advancing cursor across daemon restarts
    /// (doc §12.1); `None` for every non-journal backend.
    #[must_use]
    pub fn journal_cursor_slot(
        &self,
    ) -> Option<Arc<std::sync::Mutex<Option<crate::usn_journal::UsnCursor>>>> {
        self.journal_cursor.as_ref().map(Arc::clone)
    }

    fn start_notify(
        root: &Path,
        mode: WatchMode,
        queue_cap: usize,
    ) -> Result<(Self, &'static str), crate::FsError> {
        let watch_root = root.canonicalize().map_err(crate::FsError::Io)?;
        let queue = Arc::new(BoundedQueue::new(queue_cap));
        let reconcile = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let watch_lost = Arc::new(AtomicBool::new(false));
        let probe_in_flight = Arc::new(AtomicBool::new(false));
        // Backend-normalized event paths are absolute regardless of how the
        // root was spelled (Linux inotify yields /home/…/root/… for a
        // relative `_x` root); re-anchor into the caller's spelling so
        // indexer filters (starts_with) and scan paths agree.
        let sink_factory = {
            let queue = Arc::clone(&queue);
            let reconcile = Arc::clone(&reconcile);
            let watch_lost = Arc::clone(&watch_lost);
            let anchor = root.to_path_buf();
            let watch_root = watch_root.clone();
            move || {
                let queue = Arc::clone(&queue);
                let reconcile = Arc::clone(&reconcile);
                let watch_lost = Arc::clone(&watch_lost);
                let anchor = anchor.clone();
                let watch_root = watch_root.clone();
                move |event: notify::Result<notify::Event>| {
                    // Classify before if let moves the result. A fatal error
                    // means the OS watch handle is dead even though this
                    // ChangeSource (and notify's watcher) are still Some.
                    let fatal = event.as_ref().err().is_some_and(is_fatal_watch_error);
                    if let Ok(event) = event {
                        let mut normalized = Vec::new();
                        normalize_event(&event, &mut normalized);
                        for item in normalized {
                            let Some(path) = item
                                .path
                                .strip_prefix(&watch_root)
                                .ok()
                                .map(|rel| anchor.join(rel))
                            else {
                                // events escaping the canonical root (bind
                                // remap, raced rename across roots) carry no
                                // anchor — force reconcile; the scan decides
                                reconcile.store(true, Ordering::SeqCst);
                                continue;
                            };
                            if queue
                                .push_timeout(
                                    WatchEvent {
                                        path,
                                        kind: item.kind,
                                    },
                                    Duration::from_millis(100),
                                )
                                .is_err()
                            {
                                // Queue full: the event is lost, so mark
                                // reconcile (doc §36 drop-then-reconcile).
                                // The pump comment already promises this
                                // "dropped events" propagation — without it
                                // an overflow storm (or a paused pump) would
                                // leak changes until the hourly cadence.
                                reconcile.store(true, Ordering::SeqCst);
                            }
                        }
                    } else {
                        // Errors reach the sink only for some backends and
                        // platforms. notify 8.2 Windows RDCW handler logs
                        // and calls `request.unwatch()` on an unknown error
                        // code WITHOUT delivering `Err`, so a dropped SMB
                        // share never arrives here; the reachability probe
                        // (`spawn_reachability_probe`) is the signal that
                        // actually fires. Where an error does arrive, a fatal
                        // one also means the handle must be rebuilt.
                        reconcile.store(true, Ordering::SeqCst);
                        if fatal {
                            watch_lost.store(true, Ordering::SeqCst);
                        }
                    }
                }
            }
        };

        let (mut watcher, backend_name): (Box<dyn Watcher + Send>, &'static str) = match mode {
            // Journal modes are dispatched in `start` before reaching
            // here; treated as native defensively so this match stays
            // total (a raw start_notify call never silently no-ops).
            WatchMode::Native | WatchMode::Journal | WatchMode::JournalWith(_) => {
                match native_watcher(sink_factory()) {
                    Ok(w) => (Box::new(w) as Box<dyn Watcher + Send>, "native"),
                    Err(_) => {
                        // budget/OS failure: degrade to poll and make it
                        // discoverable — reconcile flag + backend name.
                        reconcile.store(true, Ordering::SeqCst);
                        let compare = !matches!(mode, WatchMode::PollSlow(_));
                        match PollWatcher::new(
                            sink_factory(),
                            notify::Config::default()
                                .with_poll_interval(poll_interval(mode))
                                .with_compare_contents(compare),
                        ) {
                            Ok(w) => (Box::new(w), "native-failed-to-poll"),
                            Err(e) => return Err(crate::FsError::from(e)),
                        }
                    }
                }
            }
            WatchMode::Poll | WatchMode::PollWith(_) | WatchMode::PollSlow(_) => {
                let compare = !matches!(mode, WatchMode::PollSlow(_));
                match PollWatcher::new(
                    sink_factory(),
                    notify::Config::default()
                        .with_poll_interval(poll_interval(mode))
                        .with_compare_contents(compare),
                ) {
                    Ok(w) => (Box::new(w), "poll"),
                    Err(e) => return Err(crate::FsError::from(e)),
                }
            }
        };
        watcher
            .watch(&watch_root, notify::RecursiveMode::Recursive)
            .map_err(crate::FsError::from)?;
        let holder_stop = Arc::clone(&stop);
        let holder = std::thread::Builder::new()
            .name(format!("ps-watcher-{}", root.display()))
            .spawn(move || {
                // Lifetime holder: notify delivers events on its own
                // threads; dropping the watcher unregisters all watches.
                while !holder_stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                drop(watcher);
            })
            .map_err(crate::FsError::from)?;
        Ok((
            Self {
                queue,
                reconcile_needed: reconcile,
                stop,
                watcher_holder: Some(holder),
                journal_cursor: None,
                watch_lost,
                probe_root: watch_root.clone(),
                probe_in_flight,
            },
            backend_name,
        ))
    }

    pub fn queue(&self) -> &Arc<BoundedQueue<WatchEvent>> {
        &self.queue
    }

    /// Query and clear the one-shot reconcile request flag.
    pub fn take_reconcile_needed(&self) -> bool {
        self.reconcile_needed.swap(false, Ordering::SeqCst)
    }

    /// Clones the reconcile flag so a dedicated pump thread can watch for
    /// watcher-side failures (budget, OS errors) without touching `&self`.
    #[must_use]
    pub fn reconcile_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.reconcile_needed)
    }

    /// Sets the reconcile flag (used by tests and overflow handlers).
    pub fn request_reconcile(&self) {
        self.reconcile_needed.store(true, Ordering::SeqCst);
    }

    /// `true` once the backend reported a fatal watch error: the OS watch
    /// handle is dead even though this source still exists. The engine
    /// degrades such a root and rebuilds it on the attach backoff instead of
    /// believing the root is still watched (KI-2026-11-14-07).
    #[must_use]
    pub fn watch_lost(&self) -> bool {
        self.watch_lost.load(Ordering::SeqCst)
    }

    /// Marks the watch as lost. Idempotent; also used by tests and by callers
    /// that detect a dead handle outside the `notify` sink.
    pub fn mark_watch_lost(&self) {
        self.watch_lost.store(true, Ordering::SeqCst);
    }

    /// `true` when no probe is currently running for this source.
    #[cfg(test)]
    fn probe_slot_free(&self) -> bool {
        !self.probe_in_flight.load(Ordering::SeqCst)
    }

    /// Takes the single probe slot. `false` when a probe is already running.
    fn claim_probe_slot(&self) -> bool {
        !self.probe_in_flight.swap(true, Ordering::SeqCst)
    }

    /// Probes the watch root on a background thread and marks the watch
    /// lost when the root is no longer reachable (KI-2026-11-14-07).
    ///
    /// This is the only signal that works for a dropped SMB share: notify
    /// 8.2 Windows `ReadDirectoryChangesW` handler (windows.rs, the `_ =>`
    /// arm of the error-code match) logs and calls `request.unwatch()`
    /// without invoking the event handler, and an idle share produces no
    /// further events to react to. `std::fs::metadata` fails with
    /// ERROR_BAD_NETPATH / ERROR_NETNAME_DELETED once the share is gone,
    /// which is what the degraded-root path keys off.
    ///
    /// Cheap by construction: the caller throttles the cadence
    /// (`WATCH_PROBE_INTERVAL_MS` in ps-engine), only one probe runs per
    /// source, and the syscall happens off the caller thread so a hung
    /// network path never stalls the maintenance loop.
    ///
    /// Returns `true` when a probe was dispatched, `false` when one was
    /// already in flight or the thread could not be spawned.
    pub fn spawn_reachability_probe(&self) -> bool {
        if !self.claim_probe_slot() {
            return false;
        }
        let watch_lost = Arc::clone(&self.watch_lost);
        let in_flight = Arc::clone(&self.probe_in_flight);
        let root = self.probe_root.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("ps-watch-probe-{}", root.display()))
            .spawn(move || {
                if std::fs::metadata(&root).is_err() {
                    watch_lost.store(true, Ordering::SeqCst);
                }
                in_flight.store(false, Ordering::SeqCst);
            });
        if spawned.is_err() {
            self.probe_in_flight.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Stops the watcher and joins its holder thread.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.queue.close();
        if let Some(handle) = self.watcher_holder.take() {
            let _ = handle.join();
        }
    }
}

/// Classifies a `notify` watch error as fatal (the OS watch is gone and the
/// watcher must be rebuilt) or transient (the stream keeps delivering).
///
/// ReadDirectoryChangesW on a dropped SMB share reports
/// ERROR_BAD_NETPATH (53), ERROR_UNEXP_NET_ERR (59), ERROR_NETNAME_DELETED
/// (64), ERROR_DEVICE_NOT_CONNECTED (1167), ERROR_NETWORK_UNREACHABLE (1231)
/// and friends, which `notify` wraps in `ErrorKind::Io`. Without this
/// classification the sink only sets the reconcile flag, and because the
/// handle stays `Some`, the root never degrades and never re-attaches
/// (KI-2026-11-14-07).
fn is_fatal_watch_error(error: &notify::Error) -> bool {
    match &error.kind {
        notify::ErrorKind::PathNotFound | notify::ErrorKind::WatchNotFound => true,
        notify::ErrorKind::Io(io) => {
            use std::io::ErrorKind as Kind;
            let portable = matches!(
                io.kind(),
                Kind::NotFound
                    | Kind::NotConnected
                    | Kind::ConnectionAborted
                    | Kind::ConnectionReset
                    | Kind::BrokenPipe
            );
            #[cfg(windows)]
            {
                // 21 ERROR_NOT_READY, 53 ERROR_BAD_NETPATH,
                // 55 ERROR_DEV_NOT_EXIST, 59 ERROR_UNEXP_NET_ERR,
                // 64 ERROR_NETNAME_DELETED,
                // 1167 ERROR_DEVICE_NOT_CONNECTED,
                // 1231 ERROR_NETWORK_UNREACHABLE.
                matches!(
                    io.raw_os_error(),
                    Some(21 | 53 | 55 | 59 | 64 | 1167 | 1231)
                ) || portable
            }
            #[cfg(not(windows))]
            {
                portable
            }
        }
        notify::ErrorKind::Generic(_)
        | notify::ErrorKind::InvalidConfig(_)
        | notify::ErrorKind::MaxFilesWatch => false,
    }
}

fn native_watcher(
    sink: impl Fn(notify::Result<notify::Event>) + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
    notify::recommended_watcher(sink)
}

fn poll_interval(mode: WatchMode) -> Duration {
    match mode {
        WatchMode::PollWith(interval) | WatchMode::PollSlow(interval) => interval,
        _ => Duration::from_secs(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::BoundedQueue;
    use notify::EventKind;
    use notify::event::CreateKind;
    use notify::event::DataChange;
    use notify::event::ModifyKind;

    fn tmp_dir(name: &str) -> PathBuf {
        let run = format!(
            "{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-fs-watch")
            .join(run);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn normalize_kinds() {
        let mut out = Vec::new();
        normalize_event(
            &notify::Event::new(EventKind::Create(CreateKind::Any)).add_path(PathBuf::from("/a")),
            &mut out,
        );
        normalize_event(
            &notify::Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)))
                .add_path(PathBuf::from("/b")),
            &mut out,
        );
        normalize_event(
            &notify::Event::new(EventKind::Remove(notify::event::RemoveKind::Any))
                .add_path(PathBuf::from("/c")),
            &mut out,
        );
        normalize_event(
            &notify::Event::new(EventKind::Access(notify::event::AccessKind::Close(
                notify::event::AccessMode::Read,
            )))
            .add_path(PathBuf::from("/d")),
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                WatchEvent {
                    path: PathBuf::from("/a"),
                    kind: WatchEventKind::Create
                },
                WatchEvent {
                    path: PathBuf::from("/b"),
                    kind: WatchEventKind::Modify
                },
                WatchEvent {
                    path: PathBuf::from("/c"),
                    kind: WatchEventKind::Remove
                },
            ]
        );
    }

    #[test]
    fn rename_pair_becomes_remove_and_create() {
        let mut out = Vec::new();
        let mut event = notify::Event::new(EventKind::Modify(ModifyKind::Name(
            notify::event::RenameMode::Both,
        )));
        event.paths = vec![PathBuf::from("/old"), PathBuf::from("/new")];
        normalize_event(&event, &mut out);
        assert_eq!(
            out,
            vec![
                WatchEvent {
                    path: PathBuf::from("/old"),
                    kind: WatchEventKind::Remove
                },
                WatchEvent {
                    path: PathBuf::from("/new"),
                    kind: WatchEventKind::Create
                },
            ]
        );
    }

    #[test]
    fn rename_from_only_is_remove() {
        let mut out = Vec::new();
        normalize_event(
            &notify::Event::new(EventKind::Modify(ModifyKind::Name(
                notify::event::RenameMode::From,
            )))
            .add_path(PathBuf::from("/old")),
            &mut out,
        );
        assert_eq!(
            out[0].kind,
            WatchEventKind::Remove,
            "rename source must tombstone the old path"
        );
    }

    #[test]
    fn hidden_below_root_component_checks() {
        let root = PathBuf::from("/data");
        assert!(!hidden_below_root(&root, &root, false));
        assert!(!hidden_below_root(&root, &root.join("visible.txt"), false));
        assert!(hidden_below_root(
            &root,
            &root.join(".config").join("x"),
            false
        ));
        assert!(hidden_below_root(
            &root,
            &root.join("sub").join(".git").join("y"),
            false
        ));
        assert!(!hidden_below_root(
            &root,
            &root.join(".config").join("x"),
            true
        ));
        assert!(
            hidden_below_root(&root, &root.join("._sidecar.mp4"), true),
            "AppleDouble is hard-hidden even with include_hidden"
        );
        // parent-ish names don't hide
        assert!(!hidden_below_root(
            &root,
            &root.join("..").join("elsewhere"),
            false
        ));
    }

    #[test]
    fn push_overflow_requests_reconcile() {
        let queue = Arc::new(BoundedQueue::new(1));
        let reconcile = Arc::new(AtomicBool::new(false));
        let sink = normalize_event;
        let mut event = notify::Event::new(EventKind::Create(CreateKind::Any));
        event.paths = vec![PathBuf::from("/1"), PathBuf::from("/2")];
        let mut out = Vec::new();
        sink(&event, &mut out);
        // first push ok, second hits the cap+timeout → caller flags reconcile
        assert!(queue.push_timeout(out.remove(0), Duration::ZERO).is_ok());
        let overflow = out.pop().unwrap();
        match queue.push_timeout(overflow, Duration::ZERO) {
            Err(_) => reconcile.store(true, Ordering::SeqCst),
            Ok(_) => panic!("cap-1 queue must reject the second push"),
        }
        assert!(reconcile.load(Ordering::SeqCst));
    }

    #[test]
    fn poll_watcher_reports_file_changes() {
        let root = tmp_dir("poll");
        let (mut source, backend) = ChangeSource::start(&root, WatchMode::Poll, 64).unwrap();
        assert_eq!(backend, "poll");
        let file = root.join("note.txt");
        std::fs::write(&file, b"v1").unwrap();
        wait_for(&source, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|e| e.path == file && e.kind != WatchEventKind::Remove)
        });
        std::fs::remove_file(&file).unwrap();
        wait_for(&source, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|e| e.path == file && e.kind == WatchEventKind::Remove)
        });
        assert!(!source.take_reconcile_needed());
        source.stop();
        assert!(source.watcher_holder.is_none(), "stop joins the holder");
    }

    /// Regression: a *relative* root must still surface events under the
    /// caller's spelling. Backends return absolute paths even for relative
    /// roots (Linux inotify normalize), so without re-anchoring every
    /// event's `path` escapes `starts_with(root)` filters downstream and
    /// the engine silently drops the file until the cadence sweep.
    #[test]
    fn native_watcher_reanchors_relative_root_events() {
        let run = format!(
            "rel-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        let rel_root = PathBuf::from("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-fs-watch")
            .join(&run);
        std::fs::create_dir_all(&rel_root).unwrap();
        let (mut source, _) = ChangeSource::start(&rel_root, WatchMode::Native, 64).unwrap();
        let file = rel_root.join("note.txt");
        std::fs::write(&file, b"relative root trial body").unwrap();
        wait_for(&source, Duration::from_secs(8), |events| {
            events
                .iter()
                .any(|e| e.path == file && e.kind != WatchEventKind::Remove)
        });
        assert!(
            source
                .queue()
                .try_take_batch(64)
                .iter()
                .all(|e| e.path.starts_with(&rel_root)),
            "every event must be anchored at the caller's root spelling"
        );
        assert!(!source.take_reconcile_needed());
        source.stop();
    }

    fn wait_for(source: &ChangeSource, timeout: Duration, pred: impl Fn(&[WatchEvent]) -> bool) {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            let batch = source.queue().try_take_batch(64);
            if pred(&batch) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("watch event condition not met within {timeout:?}");
    }

    /// Same-size rewrite of an existing file must surface as a Modify event:
    /// content churn without layout or length changes is a realistic edit
    /// pattern (compilers, editors with atomic saves, log rotation). The
    /// rewrite runs immediately after the create event was observed, so both
    /// snapshots land in the SAME wall-clock second — this is exactly the
    /// blind spot of second-resolution metadata comparisons and the reason
    /// poll mode runs with compare_contents enabled.
    #[test]
    fn poll_watcher_reports_same_second_content_change() {
        let root = tmp_dir("poll-modify");
        let (mut source, _) =
            ChangeSource::start(&root, WatchMode::PollWith(Duration::from_millis(80)), 64).unwrap();
        let file = root.join("novel.txt");
        std::fs::write(&file, b"brandnew word").unwrap();
        wait_for(&source, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|e| e.path == file && e.kind != WatchEventKind::Remove)
        });
        // rewrite within the same second as the previous scan snapshot
        std::fs::write(&file, b"replaced text").unwrap();
        wait_for(&source, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|e| e.path == file && e.kind == WatchEventKind::Modify)
        });
        source.stop();
    }

    #[test]
    fn stop_is_idempotent_after_stopped() {
        let root = tmp_dir("stop");
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        source.stop();
        source.stop();
    }

    #[test]
    fn inotify_limits_are_platform_conditional_and_bounded() {
        if cfg!(target_os = "linux") {
            let limits = inotify_limits().expect("Linux exposes inotify limits");
            assert!(limits.max_user_watches > 0);
            assert!(limits.max_queued_events > 0);
        } else {
            assert_eq!(inotify_limits(), None);
        }
    }

    #[test]
    fn reconcile_flag_helpers_share_one_shot_state() {
        let root = tmp_dir("reconcile-flag");
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        let flag = source.reconcile_flag();
        assert!(!flag.load(Ordering::SeqCst));

        source.request_reconcile();
        assert!(flag.load(Ordering::SeqCst));
        assert!(source.take_reconcile_needed());
        assert!(!flag.load(Ordering::SeqCst));
        assert!(!source.take_reconcile_needed());
        source.stop();
    }

    #[test]
    fn normalize_event_ignores_metadata_only_and_incomplete_rename() {
        for kind in [EventKind::Any, EventKind::Other] {
            let mut out = Vec::new();
            normalize_event(
                &notify::Event::new(kind).add_path(PathBuf::from("/ignored")),
                &mut out,
            );
            assert!(out.is_empty(), "{kind:?} must be metadata-only");
        }

        let mut out = Vec::new();
        normalize_event(
            &notify::Event::new(EventKind::Modify(ModifyKind::Name(
                notify::event::RenameMode::Both,
            )))
            .add_path(PathBuf::from("/incomplete")),
            &mut out,
        );
        assert_eq!(out[0].kind, WatchEventKind::Modify);
    }
    #[test]
    fn watch_lost_starts_false_and_mark_is_idempotent() {
        let root = tmp_dir("watch-lost-flag");
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        assert!(!source.watch_lost());
        source.mark_watch_lost();
        assert!(source.watch_lost());
        source.mark_watch_lost();
        assert!(source.watch_lost());
        source.stop();
    }

    #[test]
    fn fatal_watch_errors_are_classified_as_lost() {
        for kind in [
            notify::ErrorKind::PathNotFound,
            notify::ErrorKind::WatchNotFound,
        ] {
            assert!(is_fatal_watch_error(&notify::Error::new(kind)));
        }
        for io_kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::NotConnected,
            std::io::ErrorKind::ConnectionAborted,
            std::io::ErrorKind::ConnectionReset,
            std::io::ErrorKind::BrokenPipe,
        ] {
            assert!(is_fatal_watch_error(&notify::Error::new(
                notify::ErrorKind::Io(std::io::Error::new(io_kind, "share dropped"))
            )));
        }
    }

    #[test]
    fn transient_watch_errors_keep_the_watcher_alive() {
        for kind in [
            notify::ErrorKind::Generic("opaque".to_owned()),
            notify::ErrorKind::InvalidConfig(notify::Config::default()),
            notify::ErrorKind::MaxFilesWatch,
        ] {
            assert!(!is_fatal_watch_error(&notify::Error::new(kind)));
        }
        assert!(!is_fatal_watch_error(&notify::Error::new(
            notify::ErrorKind::Io(std::io::Error::other("budget exhausted"))
        )));
    }

    fn wait_probe_idle(source: &ChangeSource, budget: Duration) -> bool {
        let deadline = std::time::Instant::now() + budget;
        while std::time::Instant::now() < deadline {
            if source.probe_slot_free() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn reachability_probe_keeps_a_live_root_watching() {
        let root = tmp_dir("probe-live");
        std::fs::write(root.join("a.txt"), b"x").unwrap();
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        assert!(source.spawn_reachability_probe());
        assert!(wait_probe_idle(&source, Duration::from_secs(5)));
        assert!(!source.watch_lost(), "a reachable root must not be lost");
        source.stop();
    }

    #[test]
    fn reachability_probe_marks_a_vanished_root_lost() {
        let root = tmp_dir("probe-gone");
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(source.spawn_reachability_probe());
        assert!(wait_probe_idle(&source, Duration::from_secs(5)));
        assert!(source.watch_lost(), "an unreachable root must degrade");
        source.stop();
    }

    #[test]
    fn probe_slot_admits_one_probe_at_a_time() {
        let root = tmp_dir("probe-slot");
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        assert!(source.claim_probe_slot());
        assert!(!source.claim_probe_slot(), "second claim must be refused");
        assert!(!source.spawn_reachability_probe());
        source.probe_in_flight.store(false, Ordering::SeqCst);
        assert!(source.probe_slot_free());
        assert!(source.spawn_reachability_probe());
        assert!(wait_probe_idle(&source, Duration::from_secs(5)));
        source.stop();
    }

    #[test]
    fn wait_probe_idle_reports_a_stuck_probe_slot() {
        let root = tmp_dir("probe-stuck");
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        assert!(source.claim_probe_slot());
        assert!(
            !wait_probe_idle(&source, Duration::from_millis(30)),
            "an in-flight probe must time out instead of spinning"
        );
        source.probe_in_flight.store(false, Ordering::SeqCst);
        assert!(wait_probe_idle(&source, Duration::from_secs(5)));
        source.stop();
    }

    #[test]
    fn probe_dispatches_again_after_the_previous_one_finishes() {
        let root = tmp_dir("probe-repeat");
        let (mut source, _) = ChangeSource::start(&root, WatchMode::Poll, 8).unwrap();
        for _ in 0..3 {
            assert!(source.spawn_reachability_probe());
            assert!(wait_probe_idle(&source, Duration::from_secs(5)));
        }
        assert!(!source.watch_lost());
        source.stop();
    }

    #[cfg(windows)]
    #[test]
    fn windows_share_errors_are_fatal_by_raw_code() {
        for code in [21, 53, 55, 59, 64, 1167, 1231] {
            let error = notify::Error::new(notify::ErrorKind::Io(
                std::io::Error::from_raw_os_error(code),
            ));
            assert!(is_fatal_watch_error(&error), "raw code {code}");
        }
        // ERROR_ACCESS_DENIED is a local permission failure, not a lost share.
        let denied =
            notify::Error::new(notify::ErrorKind::Io(std::io::Error::from_raw_os_error(5)));
        assert!(!is_fatal_watch_error(&denied));
    }
}
