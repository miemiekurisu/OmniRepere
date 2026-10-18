//! saved - GUI-local persisted Saved Searches (doc §56).
//!
//! A Saved Search stores one complete query (+ view tag) and is re-executed
//! against the LIVE index when opened. Scope discipline matches `settings`:
//! the GUI owns no business authority; this file only persists what the user
//! asked to keep. Hard bounds (AGENTS.md §1/§15/§26): <= 64 searches, <= 256
//! name chars, <= 4096 query chars, <= 32 view-tag chars, file <= 64 KiB.
//! Loading NEVER fails: corrupt/oversize/unknown-shaped data yields the
//! recoverable subset plus a one-line warning.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::filters::MetaFilter;
use crate::query_builder::Builder;
use ps_ipc::SearchFilterExpr;
use serde::{Deserialize, Serialize};

/// File name inside `data.data_dir` (never next to the executable).
pub const SAVED_FILE: &str = "saved-searches.toml";
/// Maximum accepted file size in bytes (OOM guard, AGENTS.md §26).
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Maximum number of persisted saved searches.
pub const MAX_SAVED: usize = 64;
/// Maximum characters in a saved-search name.
pub const MAX_NAME_CHARS: usize = 256;
/// Maximum characters in a saved query (mirrors the query clamp).
pub const MAX_QUERY_CHARS: usize = 4_096;
/// Maximum characters in a view tag.
pub const MAX_VIEW_CHARS: usize = 32;

/// One persisted saved search (doc §56): name + full query + view tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
    pub view: String,
    /// Complete metadata-filter snapshot (doc §56); `None` keeps old files valid.
    #[serde(default)]
    pub filter: Option<MetaFilter>,
    /// Type chip so a saved search restores the complete filter snapshot.
    #[serde(default)]
    pub type_filter: crate::filters::TypeFilter,
    /// Builder draft, allowing a saved search to remain editable after load.
    #[serde(default)]
    pub builder: Option<Builder>,
    /// Applied Boolean AST; validated and dropped when malformed/oversized.
    #[serde(default)]
    pub builder_expr: Option<ps_ipc::SearchFilterExpr>,
    /// Wall-clock ms of creation/last update, for stable ordering.
    pub created_ms: i64,
}

/// One captured GUI search state, grouped to keep the persistence API small.
pub struct SavedState {
    pub filter: Option<MetaFilter>,
    pub type_filter: crate::filters::TypeFilter,
    pub builder: Option<Builder>,
    pub builder_expr: Option<SearchFilterExpr>,
}

/// On-disk shape; kept separate so `SavedStore` can enforce bounds while
/// serde stays a plain mirror.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct SavedFile {
    searches: Vec<SavedSearch>,
}

/// Bounded, load-tolerant collection of saved searches.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedStore {
    pub searches: Vec<SavedSearch>,
}

impl SavedStore {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(SAVED_FILE)
    }

    /// Loads the store; never fails. A missing file is the normal first-run
    /// case; a corrupt/oversize file degrades to the recoverable subset (or
    /// defaults) plus a warning the UI can surface.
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
                    Some(format!("已保存搜索读取失败（{err}），已使用空列表")),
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
                Some(format!("已保存搜索读取失败（{err}），已使用空列表")),
            );
        }
        let raw = match String::from_utf8(bytes) {
            Ok(raw) if raw.len() as u64 <= MAX_FILE_BYTES => raw,
            _ => {
                return (
                    Self::default(),
                    Some("已保存搜索文件无法识别，已使用空列表".to_owned()),
                );
            }
        };
        let file = match toml::from_str::<SavedFile>(&raw) {
            Ok(file) => file,
            Err(_) => {
                return (
                    Self::default(),
                    Some("已保存搜索文件无法解析，已使用空列表".to_owned()),
                );
            }
        };
        (Self::from_file(file), None)
    }

    /// Sanitizes raw on-disk items: bounds each field, drops empty names,
    /// keeps the first of duplicate names, caps the list at [`MAX_SAVED`],
    /// and preserves file order (stable display).
    fn from_file(file: SavedFile) -> Self {
        let mut seen = std::collections::HashSet::new();
        let mut searches = Vec::with_capacity(file.searches.len().min(MAX_SAVED));
        for item in file.searches {
            let name = trim_cap(&item.name, MAX_NAME_CHARS);
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            if searches.len() >= MAX_SAVED {
                break;
            }
            searches.push(SavedSearch {
                name,
                query: trim_cap(&item.query, MAX_QUERY_CHARS),
                view: trim_cap(&item.view, MAX_VIEW_CHARS),
                filter: item.filter.map(MetaFilter::bounded),
                type_filter: item.type_filter,
                builder: item.builder.as_ref().map(Builder::bounded),
                builder_expr: valid_builder_expr(item.builder_expr),
                created_ms: item.created_ms,
            });
        }
        Self { searches }
    }

    /// Adds or replaces a search. Returns an error message on invalid input
    /// (empty name, empty query, store full with a NEW name).
    #[cfg(test)]
    pub fn upsert(
        &mut self,
        name: &str,
        query: &str,
        view: &str,
        filter: Option<MetaFilter>,
        now_ms: i64,
    ) -> Result<(), String> {
        self.upsert_full(
            name,
            query,
            view,
            SavedState {
                filter,
                type_filter: crate::filters::TypeFilter::default(),
                builder: None,
                builder_expr: None,
            },
            now_ms,
        )
    }

    /// Full variant used by the GUI when it captures Builder and Boolean AST.
    pub fn upsert_full(
        &mut self,
        name: &str,
        query: &str,
        view: &str,
        state: SavedState,
        now_ms: i64,
    ) -> Result<(), String> {
        let name = name.trim();
        let query = query.trim();
        if name.is_empty() {
            return Err("请输入搜索名称".to_owned());
        }
        if query.is_empty() {
            return Err("搜索内容为空，无法保存".to_owned());
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("名称过长（最多 {MAX_NAME_CHARS} 字符）"));
        }
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err(format!("查询过长（最多 {MAX_QUERY_CHARS} 字符）"));
        }
        let name = name.to_owned();
        let exists = self.searches.iter().any(|s| s.name == name);
        if !exists && self.searches.len() >= MAX_SAVED {
            return Err(format!("已保存搜索已达上限（{MAX_SAVED} 条）"));
        }
        let entry = SavedSearch {
            name: name.clone(),
            query: query.to_owned(),
            view: trim_cap(view, MAX_VIEW_CHARS).to_owned(),
            filter: state.filter.map(MetaFilter::bounded),
            type_filter: state.type_filter,
            builder: state.builder.as_ref().map(Builder::bounded),
            builder_expr: valid_builder_expr(state.builder_expr),
            created_ms: now_ms,
        };
        if let Some(slot) = self.searches.iter_mut().find(|s| s.name == name) {
            *slot = entry;
        } else {
            self.searches.push(entry);
        }
        Ok(())
    }

    /// Removes by exact name; returns whether anything was removed.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.searches.len();
        self.searches.retain(|s| s.name != name);
        self.searches.len() != before
    }

    pub fn by_name(&self, name: &str) -> Option<&SavedSearch> {
        self.searches.iter().find(|s| s.name == name)
    }

    /// Atomic bounded write (tmp + rename); mirrors `settings::GuiSettings`.
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        let file = SavedFile {
            searches: self.searches.clone(),
        };
        let text = toml::to_string(&file).map_err(|e| format!("序列化失败: {e}"))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("已保存搜索文件超限（{MAX_FILE_BYTES} 字节）"));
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

/// Keeps only a bounded, protocol-valid Boolean AST. Corrupt persisted data
/// is a recoverable input error, not a fatal load failure.
fn valid_builder_expr(expression: Option<SearchFilterExpr>) -> Option<SearchFilterExpr> {
    expression.filter(|expression| expression.validate().is_ok())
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
            .join("ps-gui-saved")
            .join(run)
    }

    #[test]
    fn upsert_roundtrips_through_disk() {
        let dir = tmp_dir("roundtrip");
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = SavedStore::default();
        store
            .upsert("宠物险报告", "宠物险 欺诈 报告", "list", None, 100)
            .unwrap();
        store
            .upsert("简历", "简历 陈诚", "list", None, 200)
            .unwrap();
        store.save(&dir).unwrap();
        let (loaded, warning) = SavedStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(loaded, store);
        assert_eq!(loaded.by_name("简历").unwrap().query, "简历 陈诚");
        // Overwrite keeps a single entry and bumps the timestamp.
        store
            .upsert("简历", "简历 最新", "list", None, 300)
            .unwrap();
        assert_eq!(store.searches.len(), 2);
        assert_eq!(store.by_name("简历").unwrap().created_ms, 300);
        // Remove works.
        assert!(store.remove("简历"));
        assert!(!store.remove("简历"));
        assert_eq!(store.searches.len(), 1);
    }

    #[test]
    fn upsert_rejects_empty_or_oversized_input() {
        let mut store = SavedStore::default();
        assert!(store.upsert("", "q", "list", None, 1).is_err());
        assert!(store.upsert("名字", "   ", "list", None, 1).is_err());
        let long_name = "a".repeat(MAX_NAME_CHARS + 1);
        assert!(store.upsert(&long_name, "q", "list", None, 1).is_err());
        let long_query = "q".repeat(MAX_QUERY_CHARS + 1);
        assert!(store.upsert("名字", &long_query, "list", None, 1).is_err());
        assert!(store.searches.is_empty());
        // Full store rejects a NEW name but allows an update.
        for i in 0..MAX_SAVED {
            store
                .upsert(&format!("s{i}"), "q", "list", None, i as i64)
                .unwrap();
        }
        assert!(store.upsert("new", "q", "list", None, 1).is_err());
        assert!(store.upsert("s0", "q2", "list", None, 1).is_ok());
        assert_eq!(store.by_name("s0").unwrap().query, "q2");
    }

    #[test]
    fn load_degrades_corrupt_and_oversize_files() {
        let dir = tmp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(SavedStore::path(&dir), "not toml {{{").unwrap();
        let (store, warning) = SavedStore::load(&dir);
        assert!(store.searches.is_empty());
        assert!(warning.is_some(), "corrupt file warns");
        // Oversize file is bounded and degrades.
        let mut store = SavedStore::default();
        for i in 0..MAX_SAVED {
            store
                .upsert(
                    &format!("s{i}"),
                    &format!("query {i}"),
                    "list",
                    None,
                    i as i64,
                )
                .unwrap();
        }
        store.save(&dir).unwrap();
        // A giant non-UTF8 blob must not OOM or panic.
        std::fs::write(
            SavedStore::path(&dir),
            vec![0xff; (MAX_FILE_BYTES + 4096) as usize],
        )
        .unwrap();
        let (store, warning) = SavedStore::load(&dir);
        assert!(store.searches.is_empty());
        assert!(warning.is_some());
        // Missing file is first-run defaults with no warning.
        let empty = tmp_dir("missing");
        std::fs::create_dir_all(&empty).unwrap();
        let (store, warning) = SavedStore::load(&empty);
        assert!(store.searches.is_empty());
        assert!(warning.is_none());
    }

    #[test]
    fn from_file_dedupes_names_caps_fields_and_list() {
        let mut items = Vec::new();
        for i in 0..(MAX_SAVED + 8) {
            items.push(SavedSearch {
                name: format!("dup{i}"),
                query: "q".repeat(i),
                view: "v".repeat(i % 3),
                filter: None,
                type_filter: crate::filters::TypeFilter::default(),
                builder: None,
                builder_expr: None,
                created_ms: i as i64,
            });
        }
        // Duplicate names keep the first.
        items[0].name = "same".into();
        items[5].name = "same".into();
        let file = SavedFile { searches: items };
        let store = SavedStore::from_file(file);
        assert_eq!(store.searches.len(), MAX_SAVED, "list capped");
        assert_eq!(
            store.searches.iter().filter(|s| s.name == "same").count(),
            1
        );
        // Per-field caps apply.
        let mut items = vec![SavedSearch {
            name: format!("n{}", "x".repeat(MAX_NAME_CHARS + 5)),
            query: format!("q{}", "y".repeat(MAX_QUERY_CHARS + 5)),
            view: format!("v{}", "z".repeat(MAX_VIEW_CHARS + 5)),
            filter: None,
            type_filter: crate::filters::TypeFilter::default(),
            builder: None,
            builder_expr: None,
            created_ms: 1,
        }];
        items.push(SavedSearch {
            name: "   ".into(),
            query: "q".into(),
            view: "list".into(),
            filter: None,
            type_filter: crate::filters::TypeFilter::default(),
            builder: None,
            builder_expr: None,
            created_ms: 2,
        });
        let store = SavedStore::from_file(SavedFile { searches: items });
        assert_eq!(store.searches.len(), 1);
        assert!(store.searches[0].name.chars().count() <= MAX_NAME_CHARS);
        assert!(store.searches[0].query.chars().count() <= MAX_QUERY_CHARS);
        assert!(store.searches[0].view.chars().count() <= MAX_VIEW_CHARS);
    }

    #[test]
    fn saved_filter_roundtrips_and_is_bounded() {
        let filter = crate::filters::MetaFilter {
            path_prefix: Some("P".repeat(2_100)),
            extension: "p,d,f".repeat(100),
            ..Default::default()
        };
        let mut store = SavedStore::default();
        store
            .upsert_full(
                "filtered",
                "query",
                "details",
                SavedState {
                    filter: Some(filter),
                    type_filter: crate::filters::TypeFilter::default(),
                    builder: None,
                    builder_expr: None,
                },
                100,
            )
            .unwrap();
        let saved = store.by_name("filtered").unwrap();
        assert_eq!(
            saved
                .filter
                .as_ref()
                .unwrap()
                .path_prefix
                .as_deref()
                .unwrap()
                .len(),
            2_048
        );
        assert_eq!(saved.filter.as_ref().unwrap().extension.len(), 256);
        let dir = tmp_dir("filter-roundtrip");
        store.save(&dir).unwrap();
        let (loaded, warning) = SavedStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(loaded, store);
    }

    #[test]
    fn saved_builder_state_roundtrips_and_legacy_defaults() {
        let builder = Builder {
            conditions: vec![crate::query_builder::Condition::new(
                crate::query_builder::Group::Any,
                crate::query_builder::Field::Path,
            )],
            errors: Vec::new(),
        };
        let expression =
            ps_ipc::SearchFilterExpr::Leaf(ps_ipc::SearchFilter::PathPrefix("D:/Work".into()));
        let mut store = SavedStore::default();
        store
            .upsert_full(
                "work",
                "report",
                "gallery",
                SavedState {
                    filter: None,
                    type_filter: crate::filters::TypeFilter::Documents,
                    builder: Some(builder.clone()),
                    builder_expr: Some(expression.clone()),
                },
                100,
            )
            .unwrap();
        let dir = tmp_dir("builder-roundtrip");
        store.save(&dir).unwrap();
        let (loaded, warning) = SavedStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(
            loaded.searches[0].type_filter,
            crate::filters::TypeFilter::Documents
        );
        assert_eq!(loaded.searches[0].builder.as_ref(), Some(&builder));
        assert_eq!(loaded.searches[0].builder_expr.as_ref(), Some(&expression));
    }

    #[test]
    fn invalid_saved_builder_expressions_are_dropped() {
        let mut store = SavedStore::default();
        store
            .upsert_full(
                "invalid",
                "q",
                "list",
                SavedState {
                    filter: None,
                    type_filter: crate::filters::TypeFilter::default(),
                    builder: None,
                    builder_expr: Some(ps_ipc::SearchFilterExpr::All(vec![])),
                },
                100,
            )
            .unwrap();
        let dir = tmp_dir("invalid-builder-expression");
        store.save(&dir).unwrap();
        let (loaded, warning) = SavedStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert!(loaded.searches[0].builder_expr.is_none());
    }

    #[test]
    fn old_saved_files_load_without_filters() {
        let dir = tmp_dir("legacy");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            SavedStore::path(&dir),
            "[[searches]]\nname = \"old\"\nquery = \"q\"\nview = \"list\"\ncreated_ms = 1\n",
        )
        .unwrap();
        let (loaded, warning) = SavedStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert!(loaded.by_name("old").unwrap().filter.is_none());
    }
}
