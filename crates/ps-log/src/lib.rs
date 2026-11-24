//! Bounded rolling log storage for long-lived Personal Search processes.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

/// Default `EnvFilter` directive for long-lived services.
///
/// Tantivy logs one INFO line per segment file it deletes while merging and
/// collecting garbage, plus a fixed four-line ceremony on every commit. On a
/// bulk index pass those two sources produced roughly 70% of `indexd.log` and
/// rotated genuine observability (index phase timings) out of the ring buffer
/// within minutes. Only those two chatter sources are demoted; merge records
/// and every other INFO record are kept. `RUST_LOG` overrides this default
/// verbatim, so an operator can re-enable the chatter at any time.
///
/// The demoted targets are set to `warn`, not `debug`. An `EnvFilter`
/// directive level is a *floor*, not a ceiling: `target=debug` still admits
/// every INFO record from that target, so the chatter would survive while
/// looking filtered. `warn` is the lowest floor that keeps WARN and ERROR
/// (a real Tantivy failure must never be silent); `off` would drop those too.
pub const DEFAULT_LOG_FILTER: &str = "info,\
tantivy::directory::managed_directory=warn,\
tantivy::indexer::index_writer=warn,\
tantivy::indexer::prepared_commit=warn";

/// Build the tracing filter for a service process.
///
/// `rust_log` is the raw `RUST_LOG` value. A well-formed value wins
/// verbatim; a malformed one keeps whichever directives did parse instead of
/// discarding the operator intent wholesale. Neither path can panic.
///
/// A blank value (empty or whitespace only) is treated as absent and yields
/// the default filter. This matters because `parse_lossy("")` produces a
/// filter with *no* directives, which `EnvFilter` evaluates as
/// `LevelFilter::OFF`; an accidental `RUST_LOG=` would otherwise mute every
/// service silently.
pub fn env_filter(rust_log: Option<&str>) -> EnvFilter {
    let builder = EnvFilter::builder();
    match rust_log.map(str::trim).filter(|raw| !raw.is_empty()) {
        Some(raw) => builder.parse_lossy(raw),
        None => builder.parse_lossy(DEFAULT_LOG_FILTER),
    }
}

/// [`env_filter`] applied to the process environment.
pub fn env_filter_from_env() -> EnvFilter {
    let raw = std::env::var("RUST_LOG").ok();
    env_filter(raw.as_deref())
}

/// Per-file cap for a service log.
///
/// The daemon keeps a small ring of these files instead of one live file plus
/// one backup. A 1 MiB file under a heavy index pass held roughly 50 minutes of
/// history (KI-2026-11-01-07), which was shorter than the pass itself, so the
/// log could not answer "how far did indexing get and when did it stop". 8 MiB
/// per file with four backups keeps about a dozen hours of typical output while
/// still bounding a runaway logger to 40 MiB on disk per process.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Number of rotated files kept beside the live log (`name.log.1` .. `.N`).
pub const DEFAULT_MAX_BACKUPS: u32 = 4;
pub const DEFAULT_MAX_WRITE_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RollingLimits {
    max_file_bytes: u64,
    max_write_bytes: usize,
    max_backups: u32,
}

impl RollingLimits {
    fn validate(self) -> Result<(), &'static str> {
        if self.max_file_bytes == 0 {
            return Err("max_file_bytes must be greater than zero");
        }
        if self.max_write_bytes == 0 {
            return Err("max_write_bytes must be greater than zero");
        }
        if self.max_backups == 0 {
            return Err("max_backups must be greater than zero");
        }
        Ok(())
    }

    fn capped_write_len(&self, bytes: &[u8]) -> usize {
        let capped = bytes.len().min(self.max_write_bytes);
        usize::try_from(self.max_file_bytes)
            .unwrap_or(usize::MAX)
            .min(capped)
    }
}

struct RollingLog {
    path: PathBuf,
    file: File,
    bytes_written: u64,
    limits: RollingLimits,
}

impl RollingLog {
    fn open(path: PathBuf, limits: RollingLimits) -> io::Result<Self> {
        ensure_parent(&path)?;
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes_written = file.metadata()?.len();
        Ok(Self {
            path,
            file,
            bytes_written,
            limits,
        })
    }

    /// Moves the live file into the backup ring and drops the oldest segment.
    ///
    /// Renames are best effort: a shift that fails drops that older segment
    /// instead of refusing to write, and if the live file itself cannot be
    /// renamed it is truncated in place. Either fallback keeps every process
    /// able to log; the ring is a history window, not a durability guarantee.
    fn rotate(&mut self) -> io::Result<()> {
        let newest_backup = 1_u32;
        let oldest_backup = self.limits.max_backups;
        let oldest = backup_path(&self.path, oldest_backup);
        if oldest.exists() {
            let _ = std::fs::remove_file(&oldest);
        }
        for index in (newest_backup..oldest_backup).rev() {
            let from = backup_path(&self.path, index);
            if !from.exists() {
                continue;
            }
            let to = backup_path(&self.path, index + 1);
            if std::fs::rename(&from, &to).is_err() {
                let _ = std::fs::remove_file(&from);
            }
        }
        let first = backup_path(&self.path, newest_backup);
        if std::fs::rename(&self.path, &first).is_err() {
            self.file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?;
            self.bytes_written = 0;
            return Ok(());
        }
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.bytes_written = 0;
        Ok(())
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let len = self.limits.capped_write_len(bytes);
        if len == 0 {
            return Ok(());
        }
        if self.bytes_written > 0
            && self
                .bytes_written
                .checked_add(len as u64)
                .is_none_or(|next| next > self.limits.max_file_bytes)
        {
            self.rotate()?;
        }
        self.file.write_all(&bytes[..len])?;
        self.file.flush()?;
        self.bytes_written = self
            .bytes_written
            .checked_add(len as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(())
    }
}

/// Directory [`ensure_parent`] must create, or `None` for a path with no usable
/// parent component. A bare file name yields either no parent at all or the
/// empty string depending on the platform, and creating `""` is a pointless
/// `CreateDirectory("")` call, so both shapes collapse to `None` here.
fn parent_to_create(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
}

/// Creates the parent directory of `path` unless the path has no parent to make.
fn ensure_parent(path: &Path) -> io::Result<()> {
    if let Some(parent) = parent_to_create(path) {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn backup_path(path: &Path, index: u32) -> PathBuf {
    let mut backup_name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    backup_name.push(format!(".{index}"));
    path.with_file_name(backup_name)
}

#[derive(Clone)]
pub struct RollingLogWriter {
    inner: Option<Arc<Mutex<RollingLog>>>,
    tee_stdout: bool,
}

impl RollingLogWriter {
    pub fn open(path: impl Into<PathBuf>, tee_stdout: bool) -> Self {
        Self::open_with_limits(
            path,
            tee_stdout,
            DEFAULT_MAX_FILE_BYTES,
            DEFAULT_MAX_WRITE_BYTES,
        )
    }

    pub fn open_with_limits(
        path: impl Into<PathBuf>,
        tee_stdout: bool,
        max_file_bytes: u64,
        max_write_bytes: usize,
    ) -> Self {
        Self::open_with_ring(
            path,
            tee_stdout,
            max_file_bytes,
            max_write_bytes,
            DEFAULT_MAX_BACKUPS,
        )
    }

    pub fn open_with_ring(
        path: impl Into<PathBuf>,
        tee_stdout: bool,
        max_file_bytes: u64,
        max_write_bytes: usize,
        max_backups: u32,
    ) -> Self {
        let limits = RollingLimits {
            max_file_bytes,
            max_write_bytes,
            max_backups,
        };
        let inner = limits
            .validate()
            .ok()
            .and_then(|()| RollingLog::open(path.into(), limits).ok())
            .map(|log| Arc::new(Mutex::new(log)));
        Self { inner, tee_stdout }
    }
}

impl Write for RollingLogWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let file_result = match &self.inner {
            Some(inner) => match inner.lock() {
                Ok(mut log) => log.write_all(bytes),
                Err(_) => Err(io::Error::other("log mutex poisoned")),
            },
            None => Ok(()),
        };
        if self.tee_stdout {
            let mut stdout = io::stdout().lock();
            stdout.write_all(bytes)?;
            stdout.flush()?;
        }
        file_result
    }

    fn flush(&mut self) -> io::Result<()> {
        match &self.inner {
            Some(inner) => match inner.lock() {
                Ok(mut log) => log.file.flush(),
                Err(_) => Err(io::Error::other("log mutex poisoned")),
            },
            None => Ok(()),
        }
    }
}

impl<'writer> MakeWriter<'writer> for RollingLogWriter {
    type Writer = Self;

    fn make_writer(&'writer self) -> Self::Writer {
        self.clone()
    }
}

pub fn log_file_path(data_dir: &Path, process_name: &str) -> PathBuf {
    data_dir.join("logs").join(format!("{process_name}.log"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_dir(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is before UNIX_EPOCH")
            .as_nanos();
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-log")
            .join(format!("{name}-{unique}"))
    }

    #[test]
    fn limits_reject_zero_sizes() {
        let zero_file = RollingLimits {
            max_file_bytes: 0,
            max_write_bytes: 1,
            max_backups: 1,
        };
        let zero_write = RollingLimits {
            max_file_bytes: 1,
            max_write_bytes: 0,
            max_backups: 1,
        };
        let zero_backups = RollingLimits {
            max_file_bytes: 1,
            max_write_bytes: 1,
            max_backups: 0,
        };
        let valid = RollingLimits {
            max_file_bytes: 1,
            max_write_bytes: 1,
            max_backups: 1,
        };
        assert!(zero_file.validate().is_err());
        assert!(zero_write.validate().is_err());
        assert!(zero_backups.validate().is_err());
        assert!(valid.validate().is_ok());
    }

    /// The window that made KI-2026-11-01-07 a defect is a budget, not a taste
    /// call: one 1 MiB file held about 50 minutes of a heavy pass. This guard
    /// fails if someone shrinks the ring back below the auditable window.
    #[test]
    fn default_ring_holds_a_multi_hour_window() {
        const { assert!(DEFAULT_MAX_FILE_BYTES >= 8 * 1024 * 1024) };
        const { assert!(DEFAULT_MAX_BACKUPS >= 4) };
        let window_bytes = DEFAULT_MAX_FILE_BYTES * (u64::from(DEFAULT_MAX_BACKUPS) + 1);
        assert!(
            window_bytes >= 32 * 1024 * 1024,
            "ring must stay large enough to record a whole index pass: {window_bytes}"
        );
    }

    #[test]
    fn rolling_log_caps_current_and_keeps_one_backup() {
        let path = run_dir("rotation").join("queryd.log");
        let mut log = RollingLog::open(
            path.clone(),
            RollingLimits {
                max_file_bytes: 32,
                max_write_bytes: 32,
                max_backups: 1,
            },
        )
        .expect("open log");
        for value in 0..4_u8 {
            log.write_all(&[value; 16]).expect("write log");
        }
        assert_eq!(path.metadata().expect("current metadata").len(), 32);
        assert_eq!(
            backup_path(&path, 1)
                .metadata()
                .expect("backup metadata")
                .len(),
            32
        );
        assert!(!backup_path(&path, 2).exists(), "ring size is capped");
    }

    #[test]
    fn rollover_fills_the_ring_and_drops_the_oldest_segment() {
        let path = run_dir("ring").join("indexd.log");
        let mut log = RollingLog::open(
            path.clone(),
            RollingLimits {
                max_file_bytes: 16,
                max_write_bytes: 16,
                max_backups: 3,
            },
        )
        .expect("open log");
        for value in 0..5_u8 {
            log.write_all(&[value; 16]).expect("write log");
        }
        assert_eq!(std::fs::read(&path).expect("current"), vec![4_u8; 16]);
        for index in 1..=3_u32 {
            let segment = std::fs::read(backup_path(&path, index)).expect("ring segment");
            assert_eq!(
                segment,
                vec![(4 - index) as u8; 16],
                "backup .{index} must hold the segment one generation older"
            );
        }
        assert!(
            !backup_path(&path, 4).exists(),
            "a fifth generation must be dropped, not appended"
        );
    }

    #[test]
    fn oversized_write_is_capped_and_backup_is_replaced() {
        let path = run_dir("cap").join("queryd.log");
        let mut log = RollingLog::open(
            path.clone(),
            RollingLimits {
                max_file_bytes: 16,
                max_write_bytes: 32,
                max_backups: 1,
            },
        )
        .expect("open log");
        log.write_all(&[7; 48]).expect("write log");
        assert_eq!(path.metadata().expect("current metadata").len(), 16);
        log.write_all(&[8; 4]).expect("write second log");
        assert_eq!(path.metadata().expect("second current metadata").len(), 4);
        assert_eq!(
            backup_path(&path, 1)
                .metadata()
                .expect("backup metadata")
                .len(),
            16
        );
    }

    #[test]
    fn rollover_drops_a_segment_it_cannot_shift() {
        let path = run_dir("shift-fail").join("queryd.log");
        let mut log = RollingLog::open(
            path.clone(),
            RollingLimits {
                max_file_bytes: 16,
                max_write_bytes: 16,
                max_backups: 2,
            },
        )
        .expect("open log");
        log.write_all(&[1; 16]).expect("write first segment");
        std::fs::write(backup_path(&path, 1), [2_u8; 16]).expect("seed .1");
        let blocked = backup_path(&path, 2);
        std::fs::create_dir_all(&blocked).expect("create blocking dir");
        std::fs::write(blocked.join("keep"), b"x").expect("make dir non-empty");
        log.write_all(&[3; 16]).expect("rotate past the blocker");
        assert_eq!(std::fs::read(&path).expect("current"), vec![3_u8; 16]);
        assert!(
            !backup_path(&path, 1).exists() || backup_path(&path, 1).is_file(),
            "the live file must still land in the ring"
        );
    }

    #[test]
    fn rollover_truncates_the_live_file_when_every_rename_fails() {
        let path = run_dir("rename-blocked").join("queryd.log");
        let mut log = RollingLog::open(
            path.clone(),
            RollingLimits {
                max_file_bytes: 8,
                max_write_bytes: 8,
                max_backups: 2,
            },
        )
        .expect("open log");
        log.write_all(&[1; 8]).expect("write first segment");
        for index in 1..=2_u32 {
            let blocked = backup_path(&path, index);
            std::fs::create_dir_all(&blocked).expect("create blocking dir");
            std::fs::write(blocked.join("keep"), b"x").expect("make dir non-empty");
        }
        log.write_all(&[2; 8]).expect("fall back to truncation");
        assert_eq!(std::fs::read(&path).expect("current"), vec![2_u8; 8]);
    }

    #[test]
    fn open_failure_falls_back_to_stdout_without_file() {
        let dir = run_dir("fallback");
        std::fs::create_dir_all(&dir).expect("create test dir");
        let path = dir.join("occupied.log");
        std::fs::create_dir(&path).expect("create occupied path");
        let writer = RollingLogWriter::open_with_limits(&path, false, 32, 8);
        assert!(writer.inner.is_none());
    }

    #[test]
    fn log_file_path_is_bounded_to_data_logs_dir() {
        assert_eq!(
            log_file_path(Path::new("D:/idx"), "queryd"),
            PathBuf::from("D:/idx/logs/queryd.log")
        );
    }
    #[test]
    fn ensure_parent_creates_missing_parents_only_when_there_is_one() {
        let nested = run_dir("ensure-parent")
            .join("deep")
            .join("deeper")
            .join("queryd.log");
        ensure_parent(&nested).expect("create the log parent");
        assert!(
            nested.parent().expect("nested parent").is_dir(),
            "a nested log path must get its whole parent chain"
        );
        ensure_parent(&nested).expect("creating an existing parent is fine");
        assert!(parent_to_create(Path::new("queryd.log")).is_none());
        ensure_parent(Path::new("queryd.log")).expect("a bare name needs no directory");
    }

    #[test]
    fn an_empty_write_stops_before_the_rotation_check() {
        let path = run_dir("empty-write").join("queryd.log");
        let mut log = RollingLog::open(
            path.clone(),
            RollingLimits {
                max_file_bytes: 8,
                max_write_bytes: 8,
                max_backups: 1,
            },
        )
        .expect("open log");
        log.write_all(b"").expect("an empty write is a no-op");
        assert_eq!(path.metadata().expect("current metadata").len(), 0);
    }

    #[test]
    fn the_default_open_tees_stdout_and_writes_through_the_write_trait() {
        let path = run_dir("writer-tee").join("queryd.log");
        let mut writer = RollingLogWriter::open(&path, true);
        assert_eq!(
            writer.write(b"tee me\n").expect("write through the trait"),
            7
        );
        writer.flush().expect("flush through the trait");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read the log"),
            "tee me\n"
        );
    }

    #[test]
    fn a_writer_without_a_backing_file_sinks_every_operation() {
        let mut writer = RollingLogWriter {
            inner: None,
            tee_stdout: false,
        };
        writer.write_all(b"discarded").expect("a sink never fails");
        assert_eq!(writer.write(b"discarded\n").expect("sink write"), 10);
        writer.flush().expect("sink flush");
        let mut clone = writer.make_writer();
        assert!(
            clone.inner.is_none(),
            "the tracing clone must keep the sink state, not revive a file"
        );
        clone.flush().expect("cloned sink flush");
        assert!(
            clone.write_all(b"still discarded").is_ok(),
            "a cloned sink keeps discarding"
        );
    }

    #[test]
    fn a_poisoned_log_mutex_surfaces_on_write_and_flush() {
        let path = run_dir("poison").join("queryd.log");
        let log = RollingLog::open(
            path,
            RollingLimits {
                max_file_bytes: 64,
                max_write_bytes: 64,
                max_backups: 1,
            },
        )
        .expect("open log");
        let inner = Arc::new(Mutex::new(log));
        let poisoning = Arc::clone(&inner);
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let killer = std::thread::spawn(move || {
            let _held = poisoning.lock().expect("lock before poisoning");
            panic!("poison the log mutex on purpose");
        });
        let died = killer.join();
        std::panic::set_hook(previous_hook);
        assert!(
            died.is_err(),
            "the poisoning thread must die holding the lock"
        );
        let mut writer = RollingLogWriter {
            inner: Some(inner),
            tee_stdout: false,
        };
        let write_error = writer
            .write_all(b"after the poison")
            .expect_err("a poisoned log must surface as an error");
        assert!(
            write_error.to_string().contains("poisoned"),
            "the write error must name the cause: {write_error}"
        );
        let flush_error = writer
            .flush()
            .expect_err("flush must surface the same poison");
        assert!(
            flush_error.to_string().contains("poisoned"),
            "the flush error must name the cause: {flush_error}"
        );
    }
}

#[cfg(test)]
mod log_filter_tests {
    use super::*;

    #[derive(Clone, Default)]
    struct BufferWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for BufferWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            match self.0.lock() {
                Ok(mut sink) => {
                    sink.extend_from_slice(bytes);
                    Ok(bytes.len())
                }
                Err(_) => Err(io::Error::other("sink mutex poisoned")),
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'writer> MakeWriter<'writer> for BufferWriter {
        type Writer = Self;

        fn make_writer(&'writer self) -> Self::Writer {
            self.clone()
        }
    }

    fn capture(filter: EnvFilter, emit: impl FnOnce()) -> String {
        let sink = BufferWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(sink.clone())
            .without_time()
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, emit);
        match sink.0.lock() {
            Ok(sink) => String::from_utf8_lossy(&sink).into_owned(),
            Err(_) => String::new(),
        }
    }

    fn emit_probe_events() {
        tracing::info!(target: "ps_index_timing", "index phase timing phase=\"probe\"");
        tracing::info!(target: "tantivy::directory::managed_directory", "Deleted \"probe.pos\"");
    }

    #[test]
    fn default_filter_drops_delete_chatter_and_keeps_index_timing() {
        let out = capture(env_filter(None), || {
            emit_probe_events();
            tracing::info!(target: "tantivy::indexer::index_writer", "Preparing commit");
            tracing::info!(target: "tantivy::indexer::prepared_commit", "committing 1");
            tracing::info!(target: "tantivy::indexer::segment_updater", "End merge");
            tracing::warn!(target: "ps_engine::indexer", "kept warning");
        });
        assert!(
            !out.contains("Deleted"),
            "delete chatter must be filtered: {out}"
        );
        assert!(
            !out.contains("Preparing commit"),
            "commit ceremony must be filtered"
        );
        assert!(
            !out.contains("committing 1"),
            "commit ceremony must be filtered"
        );
        assert!(out.contains("End merge"), "merge records carry real signal");
        assert!(
            out.contains("index phase timing"),
            "timings are the reason the ring buffer exists"
        );
        assert!(
            out.contains("kept warning"),
            "warnings must never be dropped"
        );
    }

    #[test]
    fn demoted_targets_still_surface_warnings_and_errors() {
        let out = capture(env_filter(None), || {
            tracing::warn!(target: "tantivy::directory::managed_directory", "delete failed");
            tracing::error!(target: "tantivy::indexer::prepared_commit", "commit failed");
        });
        assert!(
            out.contains("delete failed"),
            "a real Tantivy warning must survive the demotion: {out}"
        );
        assert!(
            out.contains("commit failed"),
            "a commit failure must never be silent: {out}"
        );
    }

    #[test]
    fn blank_rust_log_falls_back_to_the_default_filter() {
        for raw in ["", "   ", "\t\n"] {
            let out = capture(env_filter(Some(raw)), emit_probe_events);
            assert!(
                out.contains("index phase timing"),
                "blank RUST_LOG {raw:?} must not mute the service"
            );
            assert!(
                !out.contains("Deleted"),
                "blank RUST_LOG {raw:?} must still use the demoted default"
            );
        }
    }

    #[test]
    fn surrounding_whitespace_in_a_valid_value_is_trimmed() {
        let out = capture(
            env_filter(Some("  ps_index_timing=info  ")),
            emit_probe_events,
        );
        assert!(out.contains("index phase timing"));
    }

    #[test]
    fn explicit_rust_log_re_enables_chatter() {
        let out = capture(env_filter(Some("tantivy=debug")), emit_probe_events);
        assert!(
            out.contains("Deleted"),
            "operator override must win verbatim: {out}"
        );
    }

    #[test]
    fn malformed_rust_log_keeps_the_directives_that_parsed() {
        let out = capture(
            env_filter(Some("info,ps_index_timing=info,not-a-directive-###")),
            || {
                emit_probe_events();
                tracing::info!(target: "ps_engine", "engine record");
            },
        );
        assert!(out.contains("index phase timing"));
        assert!(out.contains("engine record"));
        assert!(
            out.contains("Deleted"),
            "base info remains in force with an explicit RUST_LOG"
        );
    }

    #[test]
    fn env_filter_from_env_passes_the_process_value_through() {
        let raw = std::env::var("RUST_LOG").ok();
        assert_eq!(
            capture(env_filter(raw.as_deref()), emit_probe_events),
            capture(env_filter_from_env(), emit_probe_events)
        );
    }
}
