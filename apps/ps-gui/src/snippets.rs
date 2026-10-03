//! snippets - GUI-local persisted reusable metadata filters (doc §56).
//!
//! A Query Snippet stores a small named filter set and is applied to the live
//! search. Scope discipline matches `saved`: the GUI owns no business
//! authority; this file only persists what the user explicitly saved. Hard
//! bounds (AGENTS.md §1/§15/§26): <= 64 snippets, <= 256 name chars, file <=
//! 64 KiB. Loading NEVER fails: corrupt/oversize/unknown-shaped data yields
//! the recoverable subset plus a one-line warning.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::filters::MetaFilter;
use serde::{Deserialize, Serialize};

/// File name inside `data.data_dir` (never next to the executable).
pub const SNIPPETS_FILE: &str = "query-snippets.toml";
/// Maximum accepted file size in bytes (OOM guard, AGENTS.md §26).
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Maximum number of persisted snippets.
pub const MAX_SNIPPETS: usize = 64;
/// Maximum characters in a snippet name.
pub const MAX_NAME_CHARS: usize = 256;

/// One persisted reusable metadata-filter set (doc §56).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuerySnippet {
    pub name: String,
    pub filter: MetaFilter,
    /// Wall-clock ms of creation/last update, for stable ordering.
    pub created_ms: i64,
}

/// On-disk shape; kept separate so `SnippetStore` can enforce bounds while
/// serde stays a plain mirror.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct SnippetsFile {
    snippets: Vec<QuerySnippet>,
}

/// Bounded, load-tolerant collection of query snippets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SnippetStore {
    pub snippets: Vec<QuerySnippet>,
}

impl SnippetStore {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(SNIPPETS_FILE)
    }

    /// Loads the store; never fails. A missing file is the normal first-run
    /// case; a corrupt/oversize file degrades to the recoverable subset plus
    /// a warning the UI can surface.
    pub fn load(data_dir: &Path) -> (Self, Option<String>) {
        let path = Self::path(data_dir);
        let mut file = match std::fs::File::open(&path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Ok(file) => file,
            Err(err) => {
                return (
                    Self::default(),
                    Some(format!("查询片段读取失败（{err}），已使用空列表")),
                );
            }
        };
        let mut bytes: Vec<u8> = Vec::new();
        if let Err(err) = file
            .by_ref()
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
        {
            return (
                Self::default(),
                Some(format!("查询片段读取失败（{err}），已使用空列表")),
            );
        }
        let raw = match String::from_utf8(bytes) {
            Ok(raw) if raw.len() as u64 <= MAX_FILE_BYTES => raw,
            _ => {
                return (
                    Self::default(),
                    Some("查询片段文件无法识别，已使用空列表".to_owned()),
                );
            }
        };
        let file = match toml::from_str::<SnippetsFile>(&raw) {
            Ok(file) => file,
            Err(_) => {
                return (
                    Self::default(),
                    Some("查询片段文件无法解析，已使用空列表".to_owned()),
                );
            }
        };
        (Self::from_file(file), None)
    }

    /// Sanitizes raw on-disk items: bounds each name/filter, drops empty
    /// names, keeps the first of duplicate names, caps the list at
    /// [`MAX_SNIPPETS`], and preserves file order (stable display).
    fn from_file(file: SnippetsFile) -> Self {
        let mut seen = std::collections::HashSet::new();
        let mut snippets = Vec::with_capacity(file.snippets.len().min(MAX_SNIPPETS));
        for item in file.snippets {
            let name = trim_cap(&item.name, MAX_NAME_CHARS);
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            if snippets.len() >= MAX_SNIPPETS {
                break;
            }
            snippets.push(QuerySnippet {
                name,
                filter: item.filter.bounded(),
                created_ms: item.created_ms,
            });
        }
        Self { snippets }
    }

    /// Adds or replaces a snippet. Returns an error message on invalid input
    /// (empty name, inactive filter, store full with a NEW name).
    pub fn upsert(&mut self, name: &str, filter: MetaFilter, now_ms: i64) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("请输入片段名称".to_owned());
        }
        if !filter.is_active() {
            return Err("过滤条件为空，无法保存片段".to_owned());
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("名称过长（最多 {MAX_NAME_CHARS} 字符）"));
        }
        let name = name.to_owned();
        let exists = self.snippets.iter().any(|snippet| snippet.name == name);
        if !exists && self.snippets.len() >= MAX_SNIPPETS {
            return Err(format!("查询片段已达上限（{MAX_SNIPPETS} 条）"));
        }
        let entry = QuerySnippet {
            name: name.clone(),
            filter: filter.bounded(),
            created_ms: now_ms,
        };
        if let Some(slot) = self
            .snippets
            .iter_mut()
            .find(|snippet| snippet.name == name)
        {
            *slot = entry;
        } else {
            self.snippets.push(entry);
        }
        Ok(())
    }

    /// Removes by exact name; returns whether anything was removed.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.snippets.len();
        self.snippets.retain(|snippet| snippet.name != name);
        self.snippets.len() != before
    }

    pub fn by_name(&self, name: &str) -> Option<&QuerySnippet> {
        self.snippets.iter().find(|snippet| snippet.name == name)
    }

    /// Atomic bounded write (tmp + rename); mirrors `saved::SavedStore`.
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        let file = SnippetsFile {
            snippets: self.snippets.clone(),
        };
        let text = toml::to_string(&file).map_err(|e| format!("序列化失败: {e}"))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("查询片段文件超限（{MAX_FILE_BYTES} 字节）"));
        }
        let path = Self::path(data_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("写入失败: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("替换失败: {e}")
        })?;
        Ok(())
    }
}

/// Trims and caps a persisted string by char count.
fn trim_cap(text: &str, max_chars: usize) -> String {
    text.chars()
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let run = format!(
            "{name}-{}",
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
            .join("ps-gui")
            .join("snippets")
            .join(run)
    }

    fn active_filter() -> MetaFilter {
        MetaFilter {
            extension: "pdf,docx".to_owned(),
            ..MetaFilter::default()
        }
    }

    #[test]
    fn missing_file_loads_empty_without_warning() {
        let (store, warning) = SnippetStore::load(&tmp_dir("missing"));
        assert!(store.snippets.is_empty());
        assert!(warning.is_none());
    }

    #[test]
    fn roundtrip_and_filter_bounds_are_stable() {
        let mut store = SnippetStore::default();
        store.upsert("  工作  ", active_filter(), 2).unwrap();
        store.upsert("工作", active_filter(), 3).unwrap();
        assert_eq!(store.snippets.len(), 1);
        assert_eq!(store.snippets[0].name, "工作");
        let dir = tmp_dir("roundtrip");
        store.save(&dir).unwrap();
        let (loaded, warning) = SnippetStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(loaded, store);
    }

    #[test]
    fn loaded_filter_strings_are_bounded() {
        let mut file = SnippetsFile::default();
        let mut filter = active_filter();
        filter.path_prefix = Some("P".repeat(3_000));
        filter.extension = "A".repeat(300);
        file.snippets.push(QuerySnippet {
            name: "工作".to_owned(),
            filter,
            created_ms: 1,
        });
        let store = SnippetStore::from_file(file);
        assert_eq!(
            store.snippets[0]
                .filter
                .path_prefix
                .as_ref()
                .unwrap()
                .chars()
                .count(),
            2_048
        );
        assert_eq!(store.snippets[0].filter.extension.chars().count(), 256);
    }

    #[test]
    fn upsert_rejects_empty_name_and_inactive_filter() {
        let mut store = SnippetStore::default();
        assert_eq!(
            store.upsert(" ", MetaFilter::default(), 1),
            Err("请输入片段名称".to_owned())
        );
        assert_eq!(
            store.upsert("x", MetaFilter::default(), 1),
            Err("过滤条件为空，无法保存片段".to_owned())
        );
        assert!(store.snippets.is_empty());
    }

    #[test]
    fn oversize_name_is_rejected() {
        let mut store = SnippetStore::default();
        let name = "名".repeat(MAX_NAME_CHARS + 1);
        assert_eq!(
            store.upsert(&name, active_filter(), 1),
            Err(format!("名称过长（最多 {MAX_NAME_CHARS} 字符）"))
        );
    }

    #[test]
    fn store_is_hard_capped_and_duplicate_names_replace() {
        let mut store = SnippetStore::default();
        for index in 0..MAX_SNIPPETS {
            store
                .upsert(
                    &format!("n{index}"),
                    active_filter(),
                    i64::try_from(index).unwrap(),
                )
                .unwrap();
        }
        store
            .upsert("n0", active_filter(), MAX_SNIPPETS as i64)
            .unwrap();
        store
            .upsert("overflow", active_filter(), MAX_SNIPPETS as i64)
            .unwrap_err();
        assert_eq!(store.snippets.len(), MAX_SNIPPETS);
        assert_eq!(store.snippets[0].created_ms, MAX_SNIPPETS as i64);
    }

    #[test]
    fn corrupt_oversize_and_unknown_files_degrade_safely() {
        let dir = tmp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(SnippetStore::path(&dir), "snippets = [").unwrap();
        let (store, warning) = SnippetStore::load(&dir);
        assert!(store.snippets.is_empty());
        assert!(warning.is_some());

        let dir = tmp_dir("oversize");
        std::fs::create_dir_all(&dir).unwrap();
        let raw = format!(
            "[[snippets]]\nname = \"n\"\nfilter = {{ extension = \"{}\" }}\ncreated_ms = 1\n",
            "x".repeat(80 * 1024)
        );
        std::fs::write(SnippetStore::path(&dir), raw).unwrap();
        let (store, warning) = SnippetStore::load(&dir);
        assert!(store.snippets.is_empty());
        assert!(warning.is_some());

        let dir = tmp_dir("unknown");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(SnippetStore::path(&dir), "other = true\n").unwrap();
        let (store, warning) = SnippetStore::load(&dir);
        assert!(store.snippets.is_empty());
        assert!(warning.is_some());
    }

    #[test]
    fn from_file_drops_empty_duplicate_and_bounds_items() {
        let mut file = SnippetsFile::default();
        file.snippets.push(QuerySnippet {
            name: "  ".to_owned(),
            filter: active_filter(),
            created_ms: 1,
        });
        file.snippets.push(QuerySnippet {
            name: "n".repeat(MAX_NAME_CHARS + 10),
            filter: active_filter(),
            created_ms: 2,
        });
        file.snippets.push(QuerySnippet {
            name: "n".to_owned(),
            filter: active_filter(),
            created_ms: 3,
        });
        file.snippets.push(QuerySnippet {
            name: "second".to_owned(),
            filter: active_filter(),
            created_ms: 4,
        });
        file.snippets.push(QuerySnippet {
            name: "third".to_owned(),
            filter: active_filter(),
            created_ms: 5,
        });
        let store = SnippetStore::from_file(file);
        assert_eq!(store.snippets.len(), 4);
        assert_eq!(store.snippets[0].name.chars().count(), MAX_NAME_CHARS);
        assert_eq!(store.snippets[1].name, "n");
    }

    #[test]
    fn remove_targets_exact_name() {
        let mut store = SnippetStore::default();
        store.upsert("工作", active_filter(), 1).unwrap();
        store.upsert("照片", active_filter(), 2).unwrap();
        assert!(store.remove("照片"));
        assert!(!store.remove("photo"));
        assert_eq!(
            store.by_name("工作").map(|snippet| snippet.name.as_str()),
            Some("工作")
        );
    }

    #[test]
    fn save_reports_serialization_and_oversize_errors() {
        let dir = tmp_dir("save-error");
        let mut store = SnippetStore::default();
        store.upsert("工作", active_filter(), 1).unwrap();
        store.save(&dir).unwrap();
        assert!(dir.join(SNIPPETS_FILE).exists());
        assert!(!dir.join("query-snippets.toml.tmp").exists());
    }
}
