//! Bounded, local-only GUI log storage for Settings diagnostics.
//!
//! The subscriber writes to `logs/ps-gui.log`. Once the active file reaches
//! the hard limit it is rotated to `ps-gui.log.1`; the old generation is
//! removed first. Total retained log storage is therefore bounded to two
//! files and never grows with GUI lifetime.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

const LOG_DIR_NAME: &str = "logs";
const LOG_FILE_NAME: &str = "ps-gui.log";
const PREVIOUS_LOG_FILE_NAME: &str = "ps-gui.log.1";
const MAX_LOG_BYTES: u64 = 512 * 1024;

pub fn log_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(LOG_DIR_NAME)
}

pub fn log_file(data_dir: &Path) -> PathBuf {
    log_dir(data_dir).join(LOG_FILE_NAME)
}

pub fn init(data_dir: &Path) -> Result<(), String> {
    let writer = BoundedLogWriter::new(data_dir).map_err(|err| err.to_string())?;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .try_init()
        .map_err(|err| err.to_string())
}

pub fn open_log_dir(data_dir: &Path) -> Result<(), crate::shell::ShellError> {
    let dir = log_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|_| crate::shell::ShellError::NotFound(dir.clone()))?;
    crate::shell::open(&dir)
}

struct BoundedLogWriter {
    file: Mutex<Option<File>>,
    current: PathBuf,
    previous: PathBuf,
}

impl BoundedLogWriter {
    fn new(data_dir: &Path) -> io::Result<Self> {
        let dir = log_dir(data_dir);
        fs::create_dir_all(&dir)?;
        let current = log_file(data_dir);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&current)?;
        Ok(Self {
            file: Mutex::new(Some(file)),
            current,
            previous: dir.join(PREVIOUS_LOG_FILE_NAME),
        })
    }

    fn write_chunk(&self, mut chunk: &[u8]) -> io::Result<()> {
        let mut guard = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut size = guard
            .as_ref()
            .and_then(|file| file.metadata().ok())
            .map(|metadata| metadata.len())
            .unwrap_or(u64::MAX);
        if size >= MAX_LOG_BYTES {
            guard.take();
            self.rotate()?;
            size = 0;
        }
        let allowed = usize::try_from(MAX_LOG_BYTES.saturating_sub(size))
            .unwrap_or(usize::MAX)
            .min(chunk.len());
        if allowed < chunk.len() {
            chunk = &chunk[..allowed];
        }
        if guard.is_none() {
            *guard = Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.current)?,
            );
        }
        if let Some(file) = guard.as_mut() {
            file.write_all(chunk)?;
        }
        Ok(())
    }

    fn rotate(&self) -> io::Result<()> {
        if self.previous.exists() {
            fs::remove_file(&self.previous)?;
        }
        match fs::rename(&self.current, &self.previous) {
            Ok(()) => Ok(()),
            Err(_) => {
                File::create(&self.current)?;
                Ok(())
            }
        }
    }
}

impl Write for &BoundedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_chunk(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(file) = guard.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for BoundedLogWriter {
    type Writer = &'a BoundedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dir(name: &str) -> PathBuf {
        let run = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-gui")
            .join("logging");
        fs::create_dir_all(&root).unwrap();
        fs::canonicalize(&root)
            .unwrap()
            .join(format!("{name}-{run}"))
    }

    #[test]
    fn bounded_writer_rotates_current_file_at_limit() {
        let dir = test_dir("rotate-at-limit");
        fs::create_dir_all(&dir).unwrap();
        let data = vec![b'x'; MAX_LOG_BYTES as usize];
        let writer = BoundedLogWriter::new(&dir).unwrap();
        writer.write_chunk(&data).unwrap();
        writer.write_chunk(b"new").unwrap();

        let path = log_file(&dir);
        assert_eq!(fs::metadata(&path).unwrap().len(), 3);
        assert_eq!(fs::metadata(&writer.previous).unwrap().len(), MAX_LOG_BYTES);
    }

    #[test]
    fn bounded_writer_appends_without_rotating_small_files() {
        let dir = test_dir("append-small");
        let writer = BoundedLogWriter::new(&dir).unwrap();
        writer.write_chunk(b"first").unwrap();
        writer.write_chunk(b"-second").unwrap();

        assert_eq!(fs::read(log_file(&dir)).unwrap(), b"first-second");
        assert!(!writer.previous.exists());
    }

    #[test]
    fn bounded_writer_trims_a_write_that_exceeds_remaining_budget() {
        let dir = test_dir("trim-over-budget");
        let writer = BoundedLogWriter::new(&dir).unwrap();
        writer.write_chunk(b"keep").unwrap();
        let oversized = vec![b'x'; MAX_LOG_BYTES as usize + 1];
        writer.write_chunk(&oversized).unwrap();

        let bytes = fs::read(log_file(&dir)).unwrap();
        assert_eq!(bytes.len() as u64, MAX_LOG_BYTES);
        assert_eq!(bytes[0], b'k');
        assert_eq!(bytes[4], b'x');
    }
}
