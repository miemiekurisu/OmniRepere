//! Bounded cross-query file references and privacy-safe result exports.

use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Hard reference cap for the cross-query File Buffer. The buffer stores
/// identity/path references only; it never reads or caches file contents.
pub const FILE_BUFFER_MAX_ITEMS: usize = 64;
const MAX_EXPORT_BYTES: u64 = 1024 * 1024;
const MAX_NAME_ATTEMPTS: u32 = 999;
const TMP_SUFFIX: &str = ".tmp";
pub const MAX_TAGS_PER_ITEM: usize = 8;
pub const MAX_TAG_CHARS: usize = 24;
const MAX_STATE_BYTES: u64 = 128 * 1024;
const MAX_PERSISTED_NAME_CHARS: usize = 1024;
const MAX_PERSISTED_PATH_CHARS: usize = ps_ipc::messages::MAX_PATH_LEN;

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
            tags: Vec::new(),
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

    pub fn tag_all(&mut self, raw_tag: &str) -> Result<usize, FileBufferTagError> {
        if self.items.is_empty() {
            return Ok(0);
        }
        let tag = normalize_tag(raw_tag)?;
        let target_has_capacity = |item: &FileBufferItem| {
            item.tags.len() < MAX_TAGS_PER_ITEM || item.tags.iter().any(|existing| existing == &tag)
        };
        if !self.items.iter().all(target_has_capacity) {
            return Err(FileBufferTagError::TooManyTags);
        }
        let mut changed = 0usize;
        for item in &mut self.items {
            if !item.tags.iter().any(|existing| existing == &tag) {
                item.tags.push(tag.clone());
                changed = changed.saturating_add(1);
            }
        }
        Ok(changed)
    }

    pub fn remove_tag_all(&mut self, raw_tag: &str) -> Result<usize, FileBufferTagError> {
        let tag = normalize_tag(raw_tag)?;
        let mut changed = 0usize;
        for item in &mut self.items {
            let before = item.tags.len();
            item.tags.retain(|existing| existing != &tag);
            changed = changed.saturating_add((before != item.tags.len()) as usize);
        }
        Ok(changed)
    }

    pub fn tag_object(
        &mut self,
        object_id: u64,
        raw_tag: &str,
    ) -> Result<bool, FileBufferTagError> {
        let tag = normalize_tag(raw_tag)?;
        let Some(item) = self
            .items
            .iter_mut()
            .find(|item| item.object_id == object_id)
        else {
            return Ok(false);
        };
        if !item.tags.iter().any(|existing| existing == &tag)
            && item.tags.len() >= MAX_TAGS_PER_ITEM
        {
            return Err(FileBufferTagError::TooManyTags);
        }
        if item.tags.iter().any(|existing| existing == &tag) {
            return Ok(false);
        }
        item.tags.push(tag);
        Ok(true)
    }

    pub fn remove_tag_object(
        &mut self,
        object_id: u64,
        raw_tag: &str,
    ) -> Result<bool, FileBufferTagError> {
        let tag = normalize_tag(raw_tag)?;
        let Some(item) = self
            .items
            .iter_mut()
            .find(|item| item.object_id == object_id)
        else {
            return Ok(false);
        };
        let before = item.tags.len();
        item.tags.retain(|existing| existing != &tag);
        Ok(before != item.tags.len())
    }

    pub fn tags_for_object(&self, object_id: u64) -> Option<&[String]> {
        Some(
            self.items
                .iter()
                .find(|item| item.object_id == object_id)?
                .tags
                .as_slice(),
        )
    }

    pub fn clear_tags(&mut self) -> usize {
        let mut changed = 0usize;
        for item in &mut self.items {
            changed = changed.saturating_add(!item.tags.is_empty() as usize);
            item.tags.clear();
        }
        changed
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
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileBufferChange {
    Added,
    Removed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileBufferFull;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileBufferTagError {
    Empty,
    TooLong,
    TooManyTags,
}

impl core::fmt::Display for FileBufferTagError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Empty => write!(formatter, "标签不能为空"),
            Self::TooLong => write!(formatter, "标签最多 {MAX_TAG_CHARS} 个字符"),
            Self::TooManyTags => write!(formatter, "每项最多 {MAX_TAGS_PER_ITEM} 个标签"),
        }
    }
}

fn normalize_tag(raw_tag: &str) -> Result<String, FileBufferTagError> {
    let tag = raw_tag.trim();
    if tag.is_empty() {
        return Err(FileBufferTagError::Empty);
    }
    if tag.chars().count() > MAX_TAG_CHARS {
        return Err(FileBufferTagError::TooLong);
    }
    Ok(tag.to_owned())
}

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
    tags: &'a [String],
}

pub struct FileBufferStore;

#[derive(Debug, Serialize, Deserialize)]
struct PersistedFile {
    version: u32,
    items: Vec<PersistedItem>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedItem {
    object_id: u64,
    name: String,
    path: String,
    #[serde(default)]
    tags: Vec<String>,
}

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
                tags: &item.tags,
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

impl FileBufferStore {
    pub fn load(data_dir: &Path) -> (FileBuffer, Option<String>) {
        let path = data_dir.join("file-buffer").join("state.json");
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return (FileBuffer::default(), None);
            }
            Err(err) => {
                return (
                    FileBuffer::default(),
                    Some(format!("文件缓冲读取失败（{err}），已使用空缓冲")),
                );
            }
        };
        let mut bytes: Vec<u8> = Vec::new();
        if let Err(err) = file
            .by_ref()
            .take(MAX_STATE_BYTES + 1)
            .read_to_end(&mut bytes)
        {
            return (
                FileBuffer::default(),
                Some(format!("文件缓冲读取失败（{err}），已使用空缓冲")),
            );
        }
        if bytes.len() as u64 > MAX_STATE_BYTES {
            return (
                FileBuffer::default(),
                Some("文件缓冲状态过大，已使用空缓冲".to_owned()),
            );
        }
        let Ok(file) = serde_json::from_slice::<PersistedFile>(&bytes) else {
            return (
                FileBuffer::default(),
                Some("文件缓冲状态无法解析，已使用空缓冲".to_owned()),
            );
        };
        if file.version != 1 {
            return (
                FileBuffer::default(),
                Some("文件缓冲状态版本不支持，已使用空缓冲".to_owned()),
            );
        }
        (Self::from_persisted(file.items), None)
    }

    fn from_persisted(items: Vec<PersistedItem>) -> FileBuffer {
        let mut buffer = FileBuffer::default();
        let mut seen = std::collections::HashSet::new();
        for item in items {
            if buffer.len() >= FILE_BUFFER_MAX_ITEMS {
                break;
            }
            if item.object_id == 0 || item.path.trim().is_empty() || !seen.insert(item.object_id) {
                continue;
            }
            let name = trim_char_cap(&item.name, MAX_PERSISTED_NAME_CHARS);
            let path = item.path;
            if path.len() > MAX_PERSISTED_PATH_CHARS || path.contains('\0') {
                continue;
            }
            let mut tags = Vec::new();
            for raw_tag in item.tags {
                if let Ok(tag) = normalize_tag(&raw_tag)
                    && !tags.iter().any(|existing| existing == &tag)
                {
                    tags.push(tag);
                }
                if tags.len() == MAX_TAGS_PER_ITEM {
                    break;
                }
            }
            buffer.items.push_back(FileBufferItem {
                object_id: item.object_id,
                name,
                path,
                tags,
            });
        }
        buffer
    }

    pub fn save(data_dir: &Path, buffer: &FileBuffer) -> Result<(), String> {
        let directory = data_dir.join("file-buffer");
        fs::create_dir_all(&directory).map_err(|err| err.to_string())?;
        let file = PersistedFile {
            version: 1,
            items: buffer
                .items()
                .iter()
                .map(|item| PersistedItem {
                    object_id: item.object_id,
                    name: item.name.clone(),
                    path: item.path.clone(),
                    tags: item.tags.clone(),
                })
                .collect(),
        };
        let bytes =
            serde_json::to_vec(&file).map_err(|err| format!("文件缓冲序列化失败: {err}"))?;
        if bytes.len() as u64 > MAX_STATE_BYTES {
            return Err(format!("文件缓冲状态超过上限 {} 字节", MAX_STATE_BYTES));
        }
        let path = directory.join("state.json");
        let temporary = directory.join(format!("state.json{TMP_SUFFIX}"));
        fs::write(&temporary, bytes).map_err(|err| err.to_string())?;
        if let Err(err) = fs::rename(&temporary, &path) {
            let _ = fs::remove_file(&temporary);
            return Err(err.to_string());
        }
        Ok(())
    }
}

fn trim_char_cap(value: &str, max_chars: usize) -> String {
    value
        .char_indices()
        .nth(max_chars)
        .map_or(value, |(index, _)| &value[..index])
        .to_owned()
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

    fn persisted_item(object_id: u64) -> PersistedItem {
        PersistedItem {
            object_id,
            name: format!("file-{object_id}"),
            path: format!("D:/file-{object_id}"),
            tags: vec!["重点".to_owned(), "重点".to_owned(), "  ".to_owned()],
        }
    }

    #[test]
    fn state_saves_and_loads_tags() {
        let dir = tmp_dir("state-save-load");
        fs::create_dir_all(&dir).unwrap();
        let mut buffer = FileBuffer::default();
        buffer
            .toggle(1, "报告.pdf".to_owned(), "D:/docs/报告.pdf".to_owned())
            .unwrap();
        buffer.tag_all("重点").unwrap();
        FileBufferStore::save(&dir, &buffer).unwrap();
        let (restored, warning) = FileBufferStore::load(&dir);
        assert_eq!(restored, buffer);
        assert_eq!(warning, None);
        assert_eq!(restored.items[0].tags, vec!["重点".to_owned()]);
    }

    #[test]
    fn state_load_bounds_and_sanitizes_items() {
        let mut items = vec![persisted_item(0), persisted_item(1)];
        items[0].path = String::new();
        items[1].tags = vec![String::new()];
        items.push(persisted_item(1));
        items[2].tags = vec![String::new()];
        items.push(persisted_item(2));
        items[3].tags = vec!["  重点  ".to_owned()];
        let buffer = FileBufferStore::from_persisted(items);
        assert_eq!(buffer.len(), 2);
        assert_eq!(buffer.items[0].object_id, 1);
        assert!(buffer.items[0].tags.is_empty());
        assert_eq!(buffer.items[1].object_id, 2);
        assert_eq!(buffer.items[1].tags, vec!["重点".to_owned()]);
    }

    #[test]
    fn state_load_caps_persisted_capacity() {
        let items = (0..FILE_BUFFER_MAX_ITEMS as u64 + 1)
            .map(persisted_item)
            .collect();
        let buffer = FileBufferStore::from_persisted(items);
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
    }

    #[test]
    fn state_load_reports_corrupt_and_unknown_version() {
        let dir = tmp_dir("state-corrupt");
        let state_dir = dir.join("file-buffer");
        fs::create_dir_all(&state_dir).unwrap();
        fs::write(state_dir.join("state.json"), b"{not-json").unwrap();
        let (_, warning) = FileBufferStore::load(&dir);
        assert_eq!(
            warning,
            Some("文件缓冲状态无法解析，已使用空缓冲".to_owned())
        );
        fs::write(
            state_dir.join("state.json"),
            serde_json::to_vec(&PersistedFile {
                version: 0,
                items: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();
        let (_, warning) = FileBufferStore::load(&dir);
        assert_eq!(
            warning,
            Some("文件缓冲状态版本不支持，已使用空缓冲".to_owned())
        );
    }

    #[test]
    fn state_load_rejects_oversize_file() {
        let dir = tmp_dir("state-oversize");
        let state_dir = dir.join("file-buffer");
        fs::create_dir_all(&state_dir).unwrap();
        let bytes = vec![b' '; usize::try_from(MAX_STATE_BYTES).unwrap() + 1];
        fs::write(state_dir.join("state.json"), bytes).unwrap();
        let (buffer, warning) = FileBufferStore::load(&dir);
        assert!(buffer.is_empty());
        assert_eq!(warning, Some("文件缓冲状态过大，已使用空缓冲".to_owned()));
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
    fn tag_all_trims_adds_once_and_reports_unchanged_items() {
        let mut buffer = buffer();
        assert_eq!(buffer.tag_all("  重要  ").unwrap(), 2);
        assert!(
            buffer
                .items()
                .iter()
                .all(|item| item.tags == vec!["重要".to_owned()])
        );
        assert_eq!(buffer.tag_all("重要").unwrap(), 0);
    }

    #[test]
    fn tag_all_rejects_empty_and_overlong_tags() {
        let mut buffer = buffer();
        assert_eq!(
            buffer.tag_all("   ").unwrap_err(),
            FileBufferTagError::Empty
        );
        let boundary = "标".repeat(MAX_TAG_CHARS);
        assert_eq!(buffer.tag_all(&boundary).unwrap(), 2);
        let over = "标".repeat(MAX_TAG_CHARS + 1);
        assert_eq!(
            buffer.tag_all(&over).unwrap_err(),
            FileBufferTagError::TooLong
        );
    }

    #[test]
    fn single_object_tagging_is_bounded_and_reports_unchanged() {
        let mut buffer = FileBuffer::default();
        buffer.toggle(1, "a".into(), "D:/a".into()).unwrap();
        assert!(!buffer.tag_object(2, "work").unwrap());
        assert!(buffer.tag_object(1, "  work  ").unwrap());
        assert!(!buffer.tag_object(1, "work").unwrap());
        assert_eq!(buffer.tags_for_object(1), Some(&["work".to_owned()][..]));
        assert!(buffer.remove_tag_object(1, " work ").unwrap());
        assert!(!buffer.remove_tag_object(1, "work").unwrap());

        for index in 0..MAX_TAGS_PER_ITEM {
            buffer.tag_object(1, &index.to_string()).unwrap();
        }
        assert_eq!(
            buffer.tag_object(1, "one-too-many"),
            Err(FileBufferTagError::TooManyTags)
        );
    }

    #[test]
    fn tag_all_enforces_tag_count_without_partial_update() {
        let mut buffer = buffer();
        buffer.items[0].tags = (0..MAX_TAGS_PER_ITEM)
            .map(|index| format!("{index}"))
            .collect();
        buffer.items[1].tags = (0..MAX_TAGS_PER_ITEM - 1)
            .map(|index| format!("{index}"))
            .collect();
        assert_eq!(
            buffer.tag_all("new").unwrap_err(),
            FileBufferTagError::TooManyTags
        );
        assert_eq!(buffer.items[1].tags.len(), MAX_TAGS_PER_ITEM - 1);
        buffer.items[0].tags[0] = "new".to_owned();
        buffer.items[1].tags.push("new".to_owned());
        assert_eq!(buffer.tag_all("new").unwrap(), 0);
    }

    #[test]
    fn remove_tag_all_and_clear_tags_are_bounded_and_count_changes() {
        let mut buffer = buffer();
        buffer.tag_all("work").unwrap();
        assert_eq!(buffer.remove_tag_all("missing").unwrap(), 0);
        assert_eq!(buffer.remove_tag_all("  work  ").unwrap(), 2);
        assert!(buffer.items().iter().all(|item| item.tags.is_empty()));
        assert_eq!(buffer.remove_tag_all("work").unwrap(), 0);
        assert_eq!(buffer.clear_tags(), 0);
        buffer.tag_all("work").unwrap();
        assert_eq!(buffer.clear_tags(), 2);
        assert_eq!(buffer.clear_tags(), 0);
    }

    #[test]
    fn export_includes_bounded_tags() {
        let mut buffer = buffer();
        buffer.tag_all("工作").unwrap();
        buffer.items[0].tags.push("review".to_owned());
        let dir = tmp_dir("export-tags");
        let exported = FileBufferStore::export_at(&dir, &buffer, &fixed_timestamp()).unwrap();
        let text = fs::read_to_string(&exported.path).unwrap();
        assert!(text.contains(r#""tags":["工作","review"]"#));
        assert!(text.contains(r#""tags":["工作"]"#));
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
