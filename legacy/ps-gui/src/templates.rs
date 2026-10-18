//! templates - GUI-local persisted query structures (doc §56).
//!
//! A Template stores a query with bounded `{name}` placeholders, its filter
//! snapshot, and view. It is expanded against the LIVE search; the GUI does
//! not add a second query language. Hard bounds (AGENTS.md §1/§15/§26):
//! <= 64 templates, <= 256 name chars, <= 4096 query chars, <= 32 view-tag
//! chars, <= 16 placeholders, <= 64 placeholder chars, file <= 64 KiB.
//! Loading NEVER fails: corrupt/oversize/unknown-shaped data yields the
//! recoverable subset plus a one-line warning.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::filters::MetaFilter;
use crate::query_builder::Builder;
use ps_ipc::SearchFilterExpr;
use serde::{Deserialize, Serialize};

/// File name inside `data.data_dir` (never next to the executable).
pub const TEMPLATES_FILE: &str = "query-templates.toml";
/// Maximum accepted file size in bytes (OOM guard, AGENTS.md §26).
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Maximum number of persisted templates.
pub const MAX_TEMPLATES: usize = 64;
/// Maximum characters in a template name.
pub const MAX_NAME_CHARS: usize = 256;
/// Maximum characters in a template query (mirrors the query clamp).
pub const MAX_QUERY_CHARS: usize = 4_096;
/// Maximum characters in a view tag.
pub const MAX_VIEW_CHARS: usize = 32;
/// Maximum distinct placeholders in one template.
pub const MAX_PLACEHOLDERS: usize = 16;
/// Maximum characters in a placeholder name.
pub const MAX_PLACEHOLDER_CHARS: usize = 64;
/// Maximum expanded characters per user-provided placeholder value.
pub const MAX_VALUE_CHARS: usize = 256;

/// One persisted reusable query structure (doc §56).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchTemplate {
    pub name: String,
    pub query: String,
    pub view: String,
    /// Complete metadata-filter snapshot; `None` keeps old files valid.
    #[serde(default)]
    pub filter: Option<MetaFilter>,
    /// Type chip so a template restores the complete filter snapshot.
    #[serde(default)]
    pub type_filter: crate::filters::TypeFilter,
    /// Builder draft, allowing a template to remain editable after load.
    #[serde(default)]
    pub builder: Option<Builder>,
    /// Applied Boolean AST; validated and dropped when malformed/oversized.
    #[serde(default)]
    pub builder_expr: Option<SearchFilterExpr>,
    /// Wall-clock ms of creation/last update, for stable ordering.
    pub created_ms: i64,
}

/// One captured GUI search state for template persistence.
pub struct TemplateState {
    pub filter: Option<MetaFilter>,
    pub type_filter: crate::filters::TypeFilter,
    pub builder: Option<Builder>,
    pub builder_expr: Option<SearchFilterExpr>,
}

/// On-disk shape; kept separate so `TemplateStore` can enforce bounds while
/// serde stays a plain mirror.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct TemplatesFile {
    templates: Vec<SearchTemplate>,
}

/// Bounded, load-tolerant collection of query templates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplateStore {
    pub templates: Vec<SearchTemplate>,
}

impl TemplateStore {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(TEMPLATES_FILE)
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
                    Some(format!("查询模板读取失败（{err}），已使用空列表")),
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
                Some(format!("查询模板读取失败（{err}），已使用空列表")),
            );
        }
        let raw = match String::from_utf8(bytes) {
            Ok(raw) if raw.len() as u64 <= MAX_FILE_BYTES => raw,
            _ => {
                return (
                    Self::default(),
                    Some("查询模板文件无法识别，已使用空列表".to_owned()),
                );
            }
        };
        let file = match toml::from_str::<TemplatesFile>(&raw) {
            Ok(file) => file,
            Err(_) => {
                return (
                    Self::default(),
                    Some("查询模板文件无法解析，已使用空列表".to_owned()),
                );
            }
        };
        (Self::from_file(file), None)
    }

    /// Sanitizes raw on-disk items: bounds fields, rejects invalid templates,
    /// keeps the first of duplicate names, caps the list at
    /// [`MAX_TEMPLATES`], and preserves file order (stable display).
    fn from_file(file: TemplatesFile) -> Self {
        let mut seen = std::collections::HashSet::new();
        let mut templates = Vec::with_capacity(file.templates.len().min(MAX_TEMPLATES));
        for item in file.templates {
            let name = trim_cap(&item.name, MAX_NAME_CHARS);
            let query = trim_cap(&item.query, MAX_QUERY_CHARS);
            if name.is_empty()
                || query.is_empty()
                || !valid_placeholders(&query)
                || !seen.insert(name.clone())
            {
                continue;
            }
            if templates.len() >= MAX_TEMPLATES {
                break;
            }
            templates.push(SearchTemplate {
                name,
                query,
                view: trim_cap(&item.view, MAX_VIEW_CHARS),
                filter: item.filter.map(MetaFilter::bounded),
                type_filter: item.type_filter,
                builder: item.builder.as_ref().map(Builder::bounded),
                builder_expr: valid_builder_expr(item.builder_expr),
                created_ms: item.created_ms,
            });
        }
        Self { templates }
    }

    /// Adds or replaces a template. Returns an error message on invalid input
    /// (empty name/query, no/too many placeholders, store full with a NEW name).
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
            TemplateState {
                filter,
                type_filter: crate::filters::TypeFilter::default(),
                builder: None,
                builder_expr: None,
            },
            now_ms,
        )
    }

    /// Adds or replaces a template with the complete GUI search state.
    pub fn upsert_full(
        &mut self,
        name: &str,
        query: &str,
        view: &str,
        state: TemplateState,
        now_ms: i64,
    ) -> Result<(), String> {
        let name = name.trim();
        let query = query.trim();
        if name.is_empty() {
            return Err("请输入模板名称".to_owned());
        }
        if query.is_empty() {
            return Err("模板内容为空，无法保存".to_owned());
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("名称过长（最多 {MAX_NAME_CHARS} 字符）"));
        }
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err(format!("查询过长（最多 {MAX_QUERY_CHARS} 字符）"));
        }
        let placeholders = placeholders(query);
        if placeholders.is_empty() {
            return Err("模板至少需要一个 {占位符}".to_owned());
        }
        if placeholders.len() > MAX_PLACEHOLDERS {
            return Err(format!("占位符过多（最多 {MAX_PLACEHOLDERS} 个）"));
        }
        let name = name.to_owned();
        let exists = self.templates.iter().any(|template| template.name == name);
        if !exists && self.templates.len() >= MAX_TEMPLATES {
            return Err(format!("查询模板已达上限（{MAX_TEMPLATES} 条）"));
        }
        let entry = SearchTemplate {
            name: name.clone(),
            query: query.to_owned(),
            view: trim_cap(view, MAX_VIEW_CHARS).to_owned(),
            filter: state.filter.map(MetaFilter::bounded),
            type_filter: state.type_filter,
            builder: state.builder.as_ref().map(Builder::bounded),
            builder_expr: valid_builder_expr(state.builder_expr),
            created_ms: now_ms,
        };
        if let Some(slot) = self
            .templates
            .iter_mut()
            .find(|template| template.name == name)
        {
            *slot = entry;
        } else {
            self.templates.push(entry);
        }
        Ok(())
    }

    /// Removes by exact name; returns whether anything was removed.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.templates.len();
        self.templates.retain(|template| template.name != name);
        self.templates.len() != before
    }

    pub fn by_name(&self, name: &str) -> Option<&SearchTemplate> {
        self.templates.iter().find(|template| template.name == name)
    }

    /// Atomic bounded write (tmp + rename); mirrors `saved::SavedStore`.
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        let file = TemplatesFile {
            templates: self.templates.clone(),
        };
        let text = toml::to_string(&file).map_err(|e| format!("序列化失败: {e}"))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("查询模板文件超限（{MAX_FILE_BYTES} 字节）"));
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

/// Returns distinct placeholder names in first-seen order.
///
/// Malformed tokens are ignored so ordinary braces remain query text rather
/// than becoming an accidental expansion. Names are bounded; once the hard
/// cap is reached, an extra distinct name marks the whole template invalid.
pub fn placeholders(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = query.char_indices().peekable();
    while let Some((index, current)) = chars.next() {
        if current != '{' {
            continue;
        }
        let start = index + current.len_utf8();
        let mut end = None;
        let mut name = String::new();
        for (offset, ch) in query[start..].char_indices() {
            if ch == '}' {
                end = Some(start + offset);
                break;
            }
            if ch == '{' || name.chars().count() >= MAX_PLACEHOLDER_CHARS {
                break;
            }
            name.push(ch);
        }
        if end.is_some() {
            let name = name.trim();
            if !name.is_empty() && !out.iter().any(|existing| existing == name) {
                out.push(name.to_owned());
            }
        }
        // Advance the iterator through the token; non-token content is kept
        // unchanged. `end` is absent for malformed braces, so leave them.
        if let Some(token_end) = end {
            while let Some(&(next_index, _)) = chars.peek() {
                if next_index < token_end {
                    chars.next();
                } else {
                    break;
                }
            }
        }
    }
    out
}

/// Whether a template has legal, bounded placeholders.
fn valid_placeholders(query: &str) -> bool {
    let values = placeholders(query);
    !values.is_empty()
        && values.len() <= MAX_PLACEHOLDERS
        && values
            .iter()
            .all(|name| name.chars().count() <= MAX_PLACEHOLDER_CHARS)
}

/// UI-facing save gate: the query contains a legal, bounded template shape.
pub fn valid_template_count(query: &str) -> bool {
    valid_placeholders(query)
}

/// Replaces every occurrence of each named placeholder with its value.
/// Unknown or missing values expand to the empty string, making optional
/// fragments explicit rather than blocking execution.
pub fn fill_template(query: &str, values: &[(String, String)]) -> String {
    let replacements: std::collections::HashMap<&str, String> = values
        .iter()
        .take(MAX_PLACEHOLDERS)
        .map(|(name, value)| (name.as_str(), bounded_value(value)))
        .collect();
    let mut filled = String::with_capacity(query.len());
    let mut chars = query.char_indices().peekable();
    while let Some((index, current)) = chars.next() {
        if current != '{' {
            filled.push(current);
            continue;
        }
        let start = index + current.len_utf8();
        let Some(close) = query[start..].find('}') else {
            filled.push(current);
            continue;
        };
        let name = &query[start..start + close];
        if name.contains('{') {
            filled.push(current);
            continue;
        }
        match replacements.get(name.trim()) {
            Some(value) => filled.push_str(value),
            None => filled.push_str(&format!("{{{name}}}")),
        }
        while let Some(&(next_index, _)) = chars.peek() {
            if next_index <= start + close {
                chars.next();
            } else {
                break;
            }
        }
    }
    // Any unrecognized token is intentionally retained; it is ordinary query
    // text and the backend owns parsing/rejection.
    filled
}

/// Bounds a single expansion so 16 values cannot synthesize an unbounded query.
fn bounded_value(value: &str) -> String {
    value.trim().chars().take(MAX_VALUE_CHARS).collect()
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
            .join("templates")
            .join(run)
    }

    fn template_query() -> String {
        "path:{目录} kind:{类型} {备注}".to_owned()
    }

    #[test]
    fn missing_file_loads_empty_without_warning() {
        let (store, warning) = TemplateStore::load(&tmp_dir("missing"));
        assert!(store.templates.is_empty());
        assert!(warning.is_none());
    }

    #[test]
    fn roundtrip_preserves_template_and_filter() {
        let mut store = TemplateStore::default();
        store
            .upsert(
                "  工作  ",
                &template_query(),
                "details",
                Some(MetaFilter::default()),
                2,
            )
            .unwrap();
        assert_eq!(store.templates.len(), 1);
        assert_eq!(store.templates[0].name, "工作");
        let dir = tmp_dir("roundtrip");
        store.save(&dir).unwrap();
        let (loaded, warning) = TemplateStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(loaded, store);
    }

    #[test]
    fn full_state_roundtrips_type_filter_and_builder() {
        let mut builder = crate::query_builder::Builder::default();
        builder.ensure(
            crate::query_builder::Group::All,
            crate::query_builder::Field::Name,
        );
        builder.conditions[0].value = "报告".to_owned();
        let expression =
            ps_ipc::SearchFilterExpr::Leaf(ps_ipc::SearchFilter::PathPrefix("D:/Work".into()));
        let mut store = TemplateStore::default();
        store
            .upsert_full(
                "work",
                &template_query(),
                "gallery",
                TemplateState {
                    filter: None,
                    type_filter: crate::filters::TypeFilter::Documents,
                    builder: Some(builder.clone()),
                    builder_expr: Some(expression.clone()),
                },
                100,
            )
            .unwrap();
        let dir = tmp_dir("full-state-roundtrip");
        store.save(&dir).unwrap();
        let (loaded, warning) = TemplateStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(
            loaded.templates[0].type_filter,
            crate::filters::TypeFilter::Documents
        );
        assert_eq!(loaded.templates[0].builder.as_ref(), Some(&builder));
        assert_eq!(loaded.templates[0].builder_expr.as_ref(), Some(&expression));
    }

    #[test]
    fn invalid_template_builder_expressions_are_dropped() {
        let mut store = TemplateStore::default();
        store
            .upsert_full(
                "invalid",
                &template_query(),
                "list",
                TemplateState {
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
        let (loaded, warning) = TemplateStore::load(&dir);
        assert!(warning.is_none(), "{warning:?}");
        assert!(loaded.templates[0].builder_expr.is_none());
    }

    #[test]
    fn upsert_validates_name_query_and_placeholders() {
        let mut store = TemplateStore::default();
        assert_eq!(
            store.upsert(" ", "query", "list", None, 1),
            Err("请输入模板名称".to_owned())
        );
        assert_eq!(
            store.upsert("x", " ", "list", None, 1),
            Err("模板内容为空，无法保存".to_owned())
        );
        assert_eq!(
            store.upsert("x", "plain query", "list", None, 1),
            Err("模板至少需要一个 {占位符}".to_owned())
        );
        let query = (0..MAX_PLACEHOLDERS + 1)
            .map(|index| format!("{{{index}}}"))
            .collect::<String>();
        assert_eq!(
            store.upsert("x", &query, "list", None, 1),
            Err(format!("占位符过多（最多 {MAX_PLACEHOLDERS} 个）"))
        );
        assert!(store.templates.is_empty());
    }

    #[test]
    fn store_is_hard_capped_and_duplicate_names_replace() {
        let mut store = TemplateStore::default();
        for index in 0..MAX_TEMPLATES {
            store
                .upsert(
                    &format!("n{index}"),
                    &template_query(),
                    "list",
                    None,
                    i64::try_from(index).unwrap(),
                )
                .unwrap();
        }
        store
            .upsert("n0", &template_query(), "list", None, MAX_TEMPLATES as i64)
            .unwrap();
        store
            .upsert(
                "overflow",
                &template_query(),
                "list",
                None,
                MAX_TEMPLATES as i64,
            )
            .unwrap_err();
        assert_eq!(store.templates.len(), MAX_TEMPLATES);
        assert_eq!(store.templates[0].created_ms, MAX_TEMPLATES as i64);
    }

    #[test]
    fn placeholder_names_are_distinct_bounded_and_ordered() {
        let query = "{目录}/{类型}{{bad}{目录}{名}}{very-long}";
        let values = placeholders(query);
        assert_eq!(values, ["目录", "类型", "bad", "名", "very-long"]);
        let long = "名".repeat(MAX_PLACEHOLDER_CHARS + 1);
        assert!(!valid_placeholders(&format!("{{{long}}}")));
    }

    #[test]
    fn fill_template_expands_all_occurrences_and_leaves_unknown_tokens() {
        let values = vec![
            ("目录".to_owned(), "工作".to_owned()),
            ("类型".to_owned(), "".to_owned()),
        ];
        assert_eq!(
            fill_template("{目录}/{类型}/{目录}/{unknown}", &values),
            "工作//工作/{unknown}"
        );
        assert_eq!(fill_template("{目录}", &[]), "{目录}");
        assert_eq!(
            fill_template("{目录}{目录}", &[("目录".to_owned(), "{类型}x".to_owned())]),
            "{类型}x{类型}x"
        );
        let long = "A".repeat(MAX_VALUE_CHARS + 1);
        let bounded = fill_template("{值}", &[("值".to_owned(), long)]);
        assert_eq!(bounded.chars().count(), MAX_VALUE_CHARS);
    }

    #[test]
    fn corrupt_oversize_and_unknown_files_degrade_safely() {
        let dir = tmp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(TemplateStore::path(&dir), "templates = [").unwrap();
        let (store, warning) = TemplateStore::load(&dir);
        assert!(store.templates.is_empty());
        assert!(warning.is_some());

        let dir = tmp_dir("oversize");
        std::fs::create_dir_all(&dir).unwrap();
        let raw = format!(
            "[[templates]]\nname = \"n\"\nquery = \"{}\"\nview = \"list\"\ncreated_ms = 1\n",
            "{x}".repeat(40 * 1024)
        );
        std::fs::write(TemplateStore::path(&dir), raw).unwrap();
        let (store, warning) = TemplateStore::load(&dir);
        assert!(store.templates.is_empty());
        assert!(warning.is_some());

        let dir = tmp_dir("unknown");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(TemplateStore::path(&dir), "other = true\n").unwrap();
        let (store, warning) = TemplateStore::load(&dir);
        assert!(store.templates.is_empty());
        assert!(warning.is_some());
    }

    #[test]
    fn from_file_drops_empty_invalid_and_duplicate_items() {
        let mut file = TemplatesFile::default();
        file.templates.push(SearchTemplate {
            name: "  ".to_owned(),
            query: template_query(),
            view: "list".to_owned(),
            filter: None,
            type_filter: crate::filters::TypeFilter::default(),
            builder: None,
            builder_expr: None,
            created_ms: 1,
        });
        file.templates.push(SearchTemplate {
            name: "invalid".to_owned(),
            query: "plain".to_owned(),
            view: "list".to_owned(),
            filter: None,
            type_filter: crate::filters::TypeFilter::default(),
            builder: None,
            builder_expr: None,
            created_ms: 2,
        });
        file.templates.push(SearchTemplate {
            name: "n".to_owned(),
            query: template_query(),
            view: "list".to_owned(),
            filter: None,
            type_filter: crate::filters::TypeFilter::default(),
            builder: None,
            builder_expr: None,
            created_ms: 3,
        });
        file.templates.push(SearchTemplate {
            name: "n".to_owned(),
            query: "path:{second}".to_owned(),
            view: "list".to_owned(),
            filter: None,
            type_filter: crate::filters::TypeFilter::default(),
            builder: None,
            builder_expr: None,
            created_ms: 4,
        });
        let store = TemplateStore::from_file(file);
        assert_eq!(store.templates.len(), 1);
        assert_eq!(store.templates[0].query, template_query());
    }

    #[test]
    fn remove_targets_exact_name() {
        let mut store = TemplateStore::default();
        store
            .upsert("工作", &template_query(), "list", None, 1)
            .unwrap();
        store
            .upsert("照片", &template_query(), "list", None, 2)
            .unwrap();
        assert!(store.remove("照片"));
        assert!(!store.remove("photo"));
        assert_eq!(
            store.by_name("工作").map(|template| template.name.as_str()),
            Some("工作")
        );
    }

    #[test]
    fn save_writes_atomic_target_without_tmp_file() {
        let dir = tmp_dir("save");
        let mut store = TemplateStore::default();
        store
            .upsert("工作", &template_query(), "list", None, 1)
            .unwrap();
        store.save(&dir).unwrap();
        assert!(dir.join(TEMPLATES_FILE).exists());
        assert!(!dir.join("query-templates.toml.tmp").exists());
    }
}
