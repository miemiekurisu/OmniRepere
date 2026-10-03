//! Bounded cross-query file references and privacy-safe result exports.

use chrono::Local;
use serde::Serialize;
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Hard reference cap for the cross-query File Buffer. The buffer stores
/// identity/path references only; it never reads or caches file contents.
pub const FILE_BUFFER_MAX_ITEMS: usize = 64;
const MAX_EXPORT_BYTES: u64 = 1024 * 1024;
const MAX_NAME_ATTEMPTS: u32 = 999;
const TMP_SUFFIX: &str = ".tmp";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileBuffer {
    items: VecDeque<FileBufferItem>,
}

impl FileBuffer {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &VecDeque<FileBufferItem> {
        &self.items
    }

    pub fn toggle(
        &mut self,
        object_id: u64,
        name: String,
        path: String,
    ) -> Result<FileBufferChange, FileBufferFull> {
        if self.remove(object_id) {
            return Ok(FileBufferChange::Removed);
        }
        if self.items.len() >= FILE_BUFFER_MAX_ITEMS {
            return Err(FileBufferFull);
        }
        self.items.push_back(FileBufferItem {
            object_id,
            name,
            path,
        });
        Ok(FileBufferChange::Added)
    }

    pub fn remove(&mut self, object_id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.object_id != object_id);
        before != self.items.len()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn paths(&self) -> Vec<&str> {
        self.items.iter().map(|item| item.path.as_str()).collect()
    }

    pub fn names(&self) -> Vec<&str> {
        self.items.iter().map(|item| item.name.as_str()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileBufferItem {
    pub object_id: u64,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileBufferChange {
    Added,
    Removed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileBufferFull;

impl core::fmt::Display for FileBufferFull {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "文件缓冲已满（最多 {FILE_BUFFER_MAX_ITEMS} 项）")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedFileBuffer {
    pub path: PathBuf,
    pub bytes: usize,
}

#[derive(Debug)]
pub enum FileBufferExportError {
    Io(String),
    NameConflict,
    TooLarge(u64),
}

impl core::fmt::Display for FileBufferExportError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Io(message) => write!(formatter, "I/O 错误: {message}"),
            Self::NameConflict => write!(formatter, "导出文件名冲突过多，请稍后重试"),
            Self::TooLarge(limit) => write!(formatter, "导出文件超过大小上限 {limit} 字节"),
        }
    }
}

#[derive(Debug, Serialize)]
struct ExportItem<'a> {
    object_id: u64,
    name: &'a str,
    path: &'a str,
}

pub struct FileBufferStore;

impl FileBufferStore {
    pub fn export(
        data_dir: &Path,
        buffer: &FileBuffer,
    ) -> Result<ExportedFileBuffer, FileBufferExportError> {
        Self::export_at(data_dir, buffer, &Local::now())
    }

    fn export_at(
        data_dir: &Path,
        buffer: &FileBuffer,
        timestamp: &chrono::DateTime<Local>,
    ) -> Result<ExportedFileBuffer, FileBufferExportError> {
        let export_dir = data_dir.join("file-buffer");
        fs::create_dir_all(&export_dir)
            .map_err(|err| FileBufferExportError::Io(err.to_string()))?;
        let mut text = String::new();
        for item in buffer.items() {
            let line = serde_json::to_string(&ExportItem {
                object_id: item.object_id,
                name: &item.name,
                path: &item.path,
            })
            .map_err(|err| FileBufferExportError::Io(err.to_string()))?;
            text.push_str(&line);
            text.push('\n');
        }
        if text.len() as u64 > MAX_EXPORT_BYTES {
            return Err(FileBufferExportError::TooLarge(MAX_EXPORT_BYTES));
        }

        let base_stem = timestamped_stem(timestamp);
        for suffix in 0..=MAX_NAME_ATTEMPTS {
            let path = if suffix == 0 {
                export_dir.join(format!("{base_stem}.jsonl"))
            } else {
                export_dir.join(format!("{base_stem}-{suffix}.jsonl"))
            };
            if path.exists() {
                continue;
            }
            let temporary_path = path.with_extension(format!("jsonl{TMP_SUFFIX}"));
            match fs::write(&temporary_path, &text) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(FileBufferExportError::Io(err.to_string())),
            }
            let published = match fs::hard_link(&temporary_path, &path) {
                Ok(()) => true,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    let _ = fs::remove_file(&temporary_path);
                    continue;
                }
                Err(_) => {
                    if let Err(err) = fs::rename(&temporary_path, &path) {
                        let _ = fs::remove_file(&temporary_path);
                        return Err(FileBufferExportError::Io(err.to_string()));
                    }
                    true
                }
            };
            if published && let Err(err) = fs::remove_file(&temporary_path) {
                return Err(FileBufferExportError::Io(err.to_string()));
            }
            return Ok(ExportedFileBuffer {
                bytes: text.len(),
                path,
            });
        }
        Err(FileBufferExportError::NameConflict)
    }
}

fn timestamped_stem(timestamp: &chrono::DateTime<Local>) -> String {
    format!("ps-file-buffer-{}", timestamp.format("%Y%m%d-%H%M%S"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn buffer() -> FileBuffer {
        let mut buffer = FileBuffer::default();
        buffer
            .toggle(1, "报告.pdf".to_owned(), "D:/docs/报告.pdf".to_owned())
            .unwrap();
        buffer
            .toggle(
                2,
                "quote\"tab\t\n.pdf".to_owned(),
                "D:/docs/quote.pdf".to_owned(),
            )
            .unwrap();
        buffer
    }

    fn fixed_timestamp() -> chrono::DateTime<Local> {
        Local.with_ymd_and_hms(2026, 10, 3, 9, 30, 0).unwrap()
    }

    fn tmp_dir(test_name: &str) -> PathBuf {
        let run = format!(
            "{test_name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-gui-file-buffer")
            .join(run)
    }

    #[test]
    fn buffer_toggles_and_respects_hard_capacity() {
        let mut buffer = FileBuffer::default();
        assert_eq!(
            buffer
                .toggle(1, "one".to_owned(), "D:/one".to_owned())
                .unwrap(),
            FileBufferChange::Added
        );
        assert_eq!(
            buffer
                .toggle(1, "one".to_owned(), "D:/one".to_owned())
                .unwrap(),
            FileBufferChange::Removed
        );
        for id in 0..FILE_BUFFER_MAX_ITEMS as u64 {
            buffer
                .toggle(id, id.to_string(), format!("D:/{id}"))
                .unwrap();
        }
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
        assert_eq!(
            buffer
                .toggle(999, "full".to_owned(), "D:/full".to_owned())
                .err(),
            Some(FileBufferFull)
        );
    }

    #[test]
    fn export_writes_one_json_object_per_item() {
        let dir = tmp_dir("export");
        let exported = FileBufferStore::export_at(&dir, &buffer(), &fixed_timestamp()).unwrap();
        assert!(exported.path.starts_with(dir.join("file-buffer")));
        assert_eq!(
            exported.path.file_name().unwrap(),
            "ps-file-buffer-20261003-093000.jsonl"
        );
        let text = fs::read_to_string(&exported.path).unwrap();
        let mut lines = text.lines();
        let first = lines.next().unwrap();
        assert!(first.contains("报告.pdf"));
        assert!(lines.next().unwrap().contains("quote\\\"tab\\t\\n.pdf"));
        assert_eq!(exported.bytes, text.len());
        assert!(!path_with_tmp_suffix(&exported.path).exists());
    }

    #[test]
    fn export_empty_buffer_writes_empty_file() {
        let dir = tmp_dir("empty");
        let exported =
            FileBufferStore::export_at(&dir, &FileBuffer::default(), &fixed_timestamp()).unwrap();
        assert!(exported.path.starts_with(dir.join("file-buffer")));
        assert_eq!(exported.bytes, 0);
        assert_eq!(fs::read(&exported.path).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn export_reuses_timestamp_when_name_is_taken() {
        let dir = tmp_dir("name-conflict");
        fs::create_dir_all(dir.join("file-buffer")).unwrap();
        fs::write(
            dir.join("file-buffer")
                .join("ps-file-buffer-20261003-093000.jsonl"),
            "old",
        )
        .unwrap();
        let exported = FileBufferStore::export_at(&dir, &buffer(), &fixed_timestamp()).unwrap();
        assert_eq!(
            exported.path.file_name().unwrap(),
            "ps-file-buffer-20261003-093000-1.jsonl"
        );
    }

    #[test]
    fn export_rejects_oversized_content_before_writing() {
        let mut buffer = buffer();
        buffer.items[0].name = "x".repeat(MAX_EXPORT_BYTES as usize + 1);
        let dir = tmp_dir("oversize");
        let result = FileBufferStore::export_at(&dir, &buffer, &fixed_timestamp());
        assert!(
            matches!(result, Err(FileBufferExportError::TooLarge(limit)) if limit == MAX_EXPORT_BYTES)
        );
        assert!(
            !dir.join("file-buffer")
                .join("ps-file-buffer-20261003-093000.jsonl")
                .exists()
        );
    }

    fn path_with_tmp_suffix(path: &Path) -> PathBuf {
        path.with_extension("jsonl.tmp")
    }
}
