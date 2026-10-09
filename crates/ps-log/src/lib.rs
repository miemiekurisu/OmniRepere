//! Bounded rolling log storage for long-lived Personal Search processes.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;

pub const DEFAULT_MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_MAX_WRITE_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RollingLimits {
    max_file_bytes: u64,
    max_write_bytes: usize,
}

impl RollingLimits {
    fn validate(self) -> Result<(), &'static str> {
        if self.max_file_bytes == 0 {
            return Err("max_file_bytes must be greater than zero");
        }
        if self.max_write_bytes == 0 {
            return Err("max_write_bytes must be greater than zero");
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
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes_written = file.metadata()?.len();
        Ok(Self {
            path,
            file,
            bytes_written,
            limits,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        let backup = backup_path(&self.path);
        if backup.exists() {
            std::fs::remove_file(&backup)?;
        }
        if std::fs::rename(&self.path, &backup).is_err() {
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

fn backup_path(path: &Path) -> PathBuf {
    let mut backup_name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    backup_name.push(".1");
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
        let limits = RollingLimits {
            max_file_bytes,
            max_write_bytes,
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
        };
        let zero_write = RollingLimits {
            max_file_bytes: 1,
            max_write_bytes: 0,
        };
        let valid = RollingLimits {
            max_file_bytes: 1,
            max_write_bytes: 1,
        };
        assert!(zero_file.validate().is_err());
        assert!(zero_write.validate().is_err());
        assert!(valid.validate().is_ok());
    }

    #[test]
    fn rolling_log_caps_current_and_keeps_one_backup() {
        let path = run_dir("rotation").join("queryd.log");
        let mut log = RollingLog::open(
            path.clone(),
            RollingLimits {
                max_file_bytes: 32,
                max_write_bytes: 32,
            },
        )
        .expect("open log");
        for value in 0..4_u8 {
            log.write_all(&[value; 16]).expect("write log");
        }
        assert_eq!(path.metadata().expect("current metadata").len(), 32);
        assert_eq!(
            backup_path(&path)
                .metadata()
                .expect("backup metadata")
                .len(),
            32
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
            },
        )
        .expect("open log");
        log.write_all(&[7; 48]).expect("write log");
        assert_eq!(path.metadata().expect("current metadata").len(), 16);
        log.write_all(&[8; 4]).expect("write second log");
        assert_eq!(path.metadata().expect("second current metadata").len(), 4);
        assert_eq!(
            backup_path(&path)
                .metadata()
                .expect("backup metadata")
                .len(),
            16
        );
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
}
