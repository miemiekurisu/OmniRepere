//! Bounded Full Search sessions and pinned-session persistence (doc §54).
//!
//! Sessions hold lightweight query state only; results, thumbnails, decoders
//! and preview textures stay with the active result machinery. Persistence is
//! deliberately restricted to pinned sessions: a restored tab must represent
//! a line of inquiry the user explicitly asked to keep.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::filters::{MetaFilter, TimePreset, TypeFilter};
use crate::query::SortMode;
use crate::query_builder;

/// Hard session cap; inactive sessions hold lightweight query state only.
pub const SEARCH_SESSION_MAX: usize = 8;
/// File name inside `data.data_dir` (never next to the executable).
const SESSIONS_FILE: &str = "search-sessions.toml";
/// Maximum accepted file size in bytes (OOM guard).
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Maximum persisted query characters, mirroring the query clamp.
const MAX_QUERY_CHARS: usize = 4_096;
/// Maximum characters in a bounded GUI filter draft.
const MAX_FILTER_DRAFT_CHARS: usize = 32;
/// Maximum characters in a directory-prefix filter.
const MAX_PATH_CHARS: usize = 4_096;
/// Maximum characters in a comma-separated extension list.
const MAX_EXTENSION_CHARS: usize = 256;
/// Maximum persisted display name for a Find Similar pivot.
const MAX_SIMILAR_NAME_CHARS: usize = 256;
/// Maximum persisted object-kind tag for a Find Similar pivot.
const MAX_SIMILAR_KIND_CHARS: usize = 32;

/// A Full Search session captures enough lightweight state to restore one
/// line of inquiry. Results, thumbnails, decoders and preview textures are
/// intentionally not copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSession {
    pub id: u64,
    pub pinned: bool,
    pub query: String,
    pub type_filter: TypeFilter,
    pub meta_filter: MetaFilter,
    pub filter_time_start: String,
    pub filter_time_end: String,
    pub filter_size_min_mb: String,
    pub filter_size_max_mb: String,
    /// Assisted Builder draft (doc §55); errors are never persisted.
    pub builder: query_builder::Builder,
    pub builder_name_applied: Option<String>,
    /// Applied Boolean expression for this live session. Persisted sessions
    /// restore it only after protocol validation, so a stale expression is
    /// dropped instead of silently changing search semantics.
    pub builder_expr_applied: Option<ps_ipc::SearchFilterExpr>,
    pub sort_mode: SortMode,
    pub gallery: bool,
    pub details: bool,
    pub timeline: bool,
    pub selected_id: Option<u64>,
    pub similar_pivot: Option<SimilarPivot>,
}

impl Default for SearchSession {
    fn default() -> Self {
        Self {
            id: 1,
            pinned: false,
            query: String::new(),
            type_filter: TypeFilter::All,
            meta_filter: MetaFilter::default(),
            filter_time_start: String::new(),
            filter_time_end: String::new(),
            filter_size_min_mb: String::new(),
            filter_size_max_mb: String::new(),
            builder: query_builder::Builder::default(),
            builder_name_applied: None,
            builder_expr_applied: None,
            sort_mode: SortMode::Relevance,
            gallery: false,
            details: false,
            timeline: false,
            selected_id: None,
            similar_pivot: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSessions {
    pub next_id: u64,
    pub active_index: usize,
    pub tabs: Vec<SearchSession>,
}

impl Default for SearchSessions {
    fn default() -> Self {
        Self {
            next_id: 1,
            active_index: 0,
            tabs: vec![SearchSession::default()],
        }
    }
}

impl SearchSessions {
    pub fn active_index(&self) -> usize {
        self.active_index
    }

    pub fn active(&self) -> &SearchSession {
        &self.tabs[self.active_index]
    }

    pub fn active_mut(&mut self) -> &mut SearchSession {
        &mut self.tabs[self.active_index]
    }

    pub fn labels(&self) -> Vec<String> {
        self.tabs
            .iter()
            .map(|session| {
                let mut label = if session.query.trim().is_empty() {
                    session
                        .similar_pivot
                        .as_ref()
                        .map(|pivot| format!("相似 · {}", pivot.name))
                        .unwrap_or_else(|| format!("Session {}", session.id))
                } else {
                    session.query.trim().chars().take(16).collect::<String>()
                };
                if label.is_empty() {
                    label = format!("Session {}", session.id);
                }
                if session.pinned {
                    label.insert(0, '★');
                }
                label
            })
            .collect()
    }

    pub fn can_create(&self) -> bool {
        self.tabs.len() < SEARCH_SESSION_MAX
    }

    pub fn create(&mut self) -> Result<(), SearchSessionsFull> {
        if !self.can_create() {
            return Err(SearchSessionsFull);
        }
        let id = self.next_id.checked_add(1).ok_or(SearchSessionsFull)?;
        self.next_id = id;
        self.tabs.push(SearchSession {
            id,
            ..SearchSession::default()
        });
        self.active_index = self.tabs.len().saturating_sub(1);
        Ok(())
    }

    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active_index = index;
        }
    }

    pub fn close_active(&mut self) -> bool {
        if self.tabs.len() == 1 {
            return false;
        }
        self.tabs.remove(self.active_index);
        if self.active_index >= self.tabs.len() {
            self.active_index = self.tabs.len().saturating_sub(1);
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchSessionsFull;

impl core::fmt::Display for SearchSessionsFull {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "搜索会话已满（最多 {SEARCH_SESSION_MAX} 个）")
    }
}

/// The only Find-Similar state stored with a session: enough identity to
/// request fresh relation results again. Result rows are intentionally not
/// persisted and never become session authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimilarPivot {
    pub object_id: u64,
    pub name: String,
    pub kind: String,
    pub path: String,
}

impl SimilarPivot {
    pub fn new(object_id: u64, name: String, kind: String, path: String) -> Self {
        Self {
            object_id,
            name: trim_cap(&name, MAX_SIMILAR_NAME_CHARS),
            kind: trim_cap(&kind, MAX_SIMILAR_KIND_CHARS),
            path: trim_cap(&path, MAX_PATH_CHARS),
        }
    }

    fn is_valid(&self) -> bool {
        self.object_id != 0 && !self.kind.trim().is_empty() && !self.path.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PersistedSession {
    id: u64,
    pinned: bool,
    query: String,
    type_filter: String,
    meta: PersistedMetaFilter,
    filter_time_start: String,
    filter_time_end: String,
    filter_size_min_mb: String,
    filter_size_max_mb: String,
    #[serde(default)]
    builder: Option<query_builder::Builder>,
    #[serde(default)]
    builder_name_applied: Option<String>,
    #[serde(default)]
    builder_expr_applied: Option<ps_ipc::SearchFilterExpr>,
    sort_mode: String,
    gallery: bool,
    #[serde(default)]
    details: bool,
    #[serde(default)]
    timeline: bool,
    selected_id: Option<u64>,
    #[serde(default)]
    similar: Option<SimilarPivot>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct PersistedMetaFilter {
    time: String,
    time_start_ms: Option<i64>,
    time_end_ms: Option<i64>,
    root_id: Option<u64>,
    path_prefix: Option<String>,
    #[serde(default)]
    path_exclude: Option<String>,
    extension: String,
    size_min: Option<u64>,
    size_max: Option<u64>,
    #[serde(default)]
    has_duplicates: bool,
    #[serde(default)]
    has_notes: bool,
    #[serde(default)]
    in_any_collection: bool,
    #[serde(default)]
    has_ocr: bool,
    #[serde(default)]
    has_asr: bool,
    #[serde(default)]
    has_image_semantic: bool,
    include_files: bool,
    include_notes: bool,
    include_bookmarks: bool,
    include_collections: bool,
    include_schedules: bool,
    include_settings: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct PersistedFile {
    version: u32,
    next_id: u64,
    active_index: usize,
    sessions: Vec<PersistedSession>,
}

/// Bounded, load-tolerant pinned-session store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchSessionStore;

impl SearchSessionStore {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(SESSIONS_FILE)
    }

    pub fn load(data_dir: &Path) -> (SearchSessions, Option<String>) {
        let path = Self::path(data_dir);
        let mut file = match std::fs::File::open(&path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (SearchSessions::default(), None);
            }
            Ok(file) => file,
            Err(err) => {
                return (
                    SearchSessions::default(),
                    Some(format!("搜索会话读取失败（{err}），已使用默认会话")),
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
                SearchSessions::default(),
                Some(format!("搜索会话读取失败（{err}），已使用默认会话")),
            );
        }
        let raw = match String::from_utf8(bytes) {
            Ok(raw) if raw.len() as u64 <= MAX_FILE_BYTES => raw,
            _ => {
                return (
                    SearchSessions::default(),
                    Some("搜索会话文件无法识别，已使用默认会话".to_owned()),
                );
            }
        };
        let file = match toml::from_str::<PersistedFile>(&raw) {
            Ok(file) => file,
            Err(_) => {
                return (
                    SearchSessions::default(),
                    Some("搜索会话文件无法解析，已使用默认会话".to_owned()),
                );
            }
        };
        if file.version != 1 {
            return (
                SearchSessions::default(),
                Some("搜索会话文件版本不受支持，已使用默认会话".to_owned()),
            );
        }
        (Self::from_file(file), None)
    }

    fn from_file(file: PersistedFile) -> SearchSessions {
        let mut tabs = Vec::with_capacity(file.sessions.len().min(SEARCH_SESSION_MAX));
        for item in file.sessions {
            if !item.pinned || tabs.len() >= SEARCH_SESSION_MAX {
                continue;
            }
            if let Some(session) = session_from_persisted(item) {
                tabs.push(session);
            }
        }
        if tabs.is_empty() {
            return SearchSessions::default();
        }
        let max_id = tabs.iter().map(|session| session.id).max().unwrap_or(0);
        let next_id = if max_id == u64::MAX {
            u64::MAX
        } else {
            max_id.checked_add(1).unwrap_or(1)
        };
        SearchSessions {
            next_id,
            active_index: 0,
            tabs,
        }
    }

    pub fn save(&self, data_dir: &Path, sessions: &SearchSessions) -> Result<(), String> {
        let persisted = PersistedFile {
            version: 1,
            next_id: sessions.next_id,
            active_index: sessions.active_index(),
            sessions: sessions
                .tabs
                .iter()
                .filter(|session| session.pinned)
                .map(persisted_from_session)
                .collect(),
        };
        let text = toml::to_string(&persisted).map_err(|e| format!("序列化失败: {e}"))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("搜索会话文件超限（{MAX_FILE_BYTES} 字节）"));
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

fn session_from_persisted(item: PersistedSession) -> Option<SearchSession> {
    if item.id == 0 {
        return None;
    }
    let time = parse_time_preset(&item.meta.time)?;
    let type_filter = parse_type_filter(&item.type_filter)?;
    let sort_mode = parse_sort_mode(&item.sort_mode)?;
    let meta_filter = MetaFilter {
        time,
        time_start_ms: item.meta.time_start_ms,
        time_end_ms: item.meta.time_end_ms,
        root_id: item.meta.root_id,
        path_prefix: item
            .meta
            .path_prefix
            .map(|value| trim_cap(&value, MAX_PATH_CHARS))
            .filter(|value| !value.is_empty()),
        path_exclude: item
            .meta
            .path_exclude
            .map(|value| trim_cap(&value, MAX_PATH_CHARS))
            .filter(|value| !value.is_empty()),
        extension: trim_cap(&item.meta.extension, MAX_EXTENSION_CHARS).to_ascii_lowercase(),
        size_min: item.meta.size_min,
        size_max: item.meta.size_max,
        has_duplicates: item.meta.has_duplicates,
        has_notes: item.meta.has_notes,
        in_any_collection: item.meta.in_any_collection,
        has_ocr: item.meta.has_ocr,
        has_asr: item.meta.has_asr,
        has_image_semantic: item.meta.has_image_semantic,
        include_files: item.meta.include_files,
        include_notes: item.meta.include_notes,
        include_bookmarks: item.meta.include_bookmarks,
        include_collections: item.meta.include_collections,
        include_schedules: item.meta.include_schedules,
        include_settings: item.meta.include_settings,
    };
    Some(SearchSession {
        id: item.id,
        pinned: true,
        query: trim_cap(&item.query, MAX_QUERY_CHARS),
        type_filter,
        meta_filter,
        filter_time_start: trim_cap(&item.filter_time_start, MAX_FILTER_DRAFT_CHARS),
        filter_time_end: trim_cap(&item.filter_time_end, MAX_FILTER_DRAFT_CHARS),
        filter_size_min_mb: trim_cap(&item.filter_size_min_mb, MAX_FILTER_DRAFT_CHARS),
        filter_size_max_mb: trim_cap(&item.filter_size_max_mb, MAX_FILTER_DRAFT_CHARS),
        builder: item
            .builder
            .map(|builder| builder.bounded())
            .unwrap_or_default(),
        builder_name_applied: item
            .builder_name_applied
            .map(|name| trim_cap(&name, MAX_QUERY_CHARS))
            .filter(|name| !name.is_empty()),
        builder_expr_applied: item
            .builder_expr_applied
            .filter(|expression| expression.validate().is_ok()),
        sort_mode,
        gallery: item.gallery,
        details: item.details,
        timeline: item.timeline,
        selected_id: item.selected_id,
        similar_pivot: item.similar.filter(SimilarPivot::is_valid),
    })
}

fn persisted_from_session(session: &SearchSession) -> PersistedSession {
    PersistedSession {
        id: session.id,
        pinned: session.pinned,
        query: trim_cap(&session.query, MAX_QUERY_CHARS),
        type_filter: type_filter_tag(session.type_filter).to_owned(),
        meta: PersistedMetaFilter {
            time: time_preset_tag(session.meta_filter.time).to_owned(),
            time_start_ms: session.meta_filter.time_start_ms,
            time_end_ms: session.meta_filter.time_end_ms,
            root_id: session.meta_filter.root_id,
            path_prefix: session
                .meta_filter
                .path_prefix
                .as_deref()
                .map(|value| trim_cap(value, MAX_PATH_CHARS)),
            path_exclude: session
                .meta_filter
                .path_exclude
                .as_deref()
                .map(|value| trim_cap(value, MAX_PATH_CHARS)),
            extension: trim_cap(&session.meta_filter.extension, MAX_EXTENSION_CHARS)
                .to_ascii_lowercase(),
            size_min: session.meta_filter.size_min,
            size_max: session.meta_filter.size_max,
            has_duplicates: session.meta_filter.has_duplicates,
            has_notes: session.meta_filter.has_notes,
            in_any_collection: session.meta_filter.in_any_collection,
            has_ocr: session.meta_filter.has_ocr,
            has_asr: session.meta_filter.has_asr,
            has_image_semantic: session.meta_filter.has_image_semantic,
            include_files: session.meta_filter.include_files,
            include_notes: session.meta_filter.include_notes,
            include_bookmarks: session.meta_filter.include_bookmarks,
            include_collections: session.meta_filter.include_collections,
            include_schedules: session.meta_filter.include_schedules,
            include_settings: session.meta_filter.include_settings,
        },
        filter_time_start: trim_cap(&session.filter_time_start, MAX_FILTER_DRAFT_CHARS),
        filter_time_end: trim_cap(&session.filter_time_end, MAX_FILTER_DRAFT_CHARS),
        filter_size_min_mb: trim_cap(&session.filter_size_min_mb, MAX_FILTER_DRAFT_CHARS),
        filter_size_max_mb: trim_cap(&session.filter_size_max_mb, MAX_FILTER_DRAFT_CHARS),
        builder: Some(session.builder.bounded()),
        builder_name_applied: session
            .builder_name_applied
            .as_deref()
            .map(|name| trim_cap(name, MAX_QUERY_CHARS))
            .filter(|name| !name.is_empty()),
        builder_expr_applied: session
            .builder_expr_applied
            .clone()
            .filter(|expression| expression.validate().is_ok()),
        sort_mode: sort_mode_tag(session.sort_mode).to_owned(),
        gallery: session.gallery,
        details: session.details,
        timeline: session.timeline,
        selected_id: session.selected_id,
        similar: session.similar_pivot.clone(),
    }
}

fn parse_time_preset(tag: &str) -> Option<TimePreset> {
    match tag {
        "all" => Some(TimePreset::All),
        "today" => Some(TimePreset::Today),
        "week" => Some(TimePreset::Week),
        "month" => Some(TimePreset::Month),
        "year" => Some(TimePreset::Year),
        "custom" => Some(TimePreset::Custom),
        _ => None,
    }
}

fn time_preset_tag(value: TimePreset) -> &'static str {
    match value {
        TimePreset::All => "all",
        TimePreset::Today => "today",
        TimePreset::Week => "week",
        TimePreset::Month => "month",
        TimePreset::Year => "year",
        TimePreset::Custom => "custom",
    }
}

fn parse_type_filter(tag: &str) -> Option<TypeFilter> {
    match tag {
        "all" => Some(TypeFilter::All),
        "documents" => Some(TypeFilter::Documents),
        "images" => Some(TypeFilter::Images),
        "videos" => Some(TypeFilter::Videos),
        "audio" => Some(TypeFilter::Audio),
        _ => None,
    }
}

fn type_filter_tag(value: TypeFilter) -> &'static str {
    match value {
        TypeFilter::All => "all",
        TypeFilter::Documents => "documents",
        TypeFilter::Images => "images",
        TypeFilter::Videos => "videos",
        TypeFilter::Audio => "audio",
    }
}

fn parse_sort_mode(tag: &str) -> Option<SortMode> {
    match tag {
        "relevance" => Some(SortMode::Relevance),
        "modified" => Some(SortMode::Modified),
        "created" => Some(SortMode::Created),
        "name" => Some(SortMode::Name),
        "size" => Some(SortMode::Size),
        _ => None,
    }
}

fn sort_mode_tag(value: SortMode) -> &'static str {
    match value {
        SortMode::Relevance => "relevance",
        SortMode::Modified => "modified",
        SortMode::Created => "created",
        SortMode::Name => "name",
        SortMode::Size => "size",
    }
}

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
            .join("search-sessions")
            .join(run)
    }

    fn pinned_session(id: u64, query: &str) -> SearchSession {
        SearchSession {
            id,
            pinned: true,
            query: query.to_owned(),
            type_filter: TypeFilter::Images,
            meta_filter: MetaFilter {
                time: TimePreset::Custom,
                path_prefix: Some("D:/reports".to_owned()),
                path_exclude: Some("D:/reports/private".to_owned()),
                extension: "pdf, txt".to_owned(),
                has_duplicates: true,
                has_notes: true,
                in_any_collection: true,
                ..MetaFilter::default()
            },
            filter_time_start: "2026-01-01".to_owned(),
            filter_size_min_mb: "1".to_owned(),
            sort_mode: SortMode::Modified,
            gallery: true,
            details: false,
            selected_id: Some(12),
            ..SearchSession::default()
        }
    }

    #[test]
    fn save_and_load_restores_a_bounded_builder_draft() {
        let dir = tmp_dir("builder-roundtrip");
        let mut session = pinned_session(1, "annual");
        session.builder = query_builder::Builder {
            conditions: vec![
                query_builder::Condition {
                    group: query_builder::Group::All,
                    field: query_builder::Field::Name,
                    value: "a".repeat(MAX_QUERY_CHARS + 1),
                    enabled: false,
                },
                query_builder::Condition {
                    group: query_builder::Group::All,
                    field: query_builder::Field::ExcludePath,
                    value: "D:/private".to_owned(),
                    enabled: true,
                },
            ],
            errors: vec!["stale".to_owned()],
        };
        session.builder_name_applied = Some(" applied ".to_owned());
        let expected_expression = ps_ipc::SearchFilterExpr::All(vec![
            ps_ipc::SearchFilterExpr::Leaf(ps_ipc::SearchFilter::PathPrefix("D:/reports".into())),
            ps_ipc::SearchFilterExpr::Any(vec![
                ps_ipc::SearchFilterExpr::Leaf(ps_ipc::SearchFilter::Extension("pdf".into())),
                ps_ipc::SearchFilterExpr::Leaf(ps_ipc::SearchFilter::Extension("docx".into())),
            ]),
        ]);
        session.builder_expr_applied = Some(expected_expression.clone());
        let sessions = SearchSessions {
            next_id: 2,
            active_index: 0,
            tabs: vec![session],
        };
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        let builder = &loaded.tabs[0].builder;
        assert_eq!(builder.conditions.len(), 2);
        assert!(!builder.conditions[0].enabled);
        assert_eq!(builder.conditions[0].value.chars().count(), MAX_QUERY_CHARS);
        assert_eq!(builder.conditions[1].value, "D:/private");
        assert!(builder.errors.is_empty());
        assert_eq!(
            loaded.tabs[0].builder_name_applied.as_deref(),
            Some("applied")
        );
        assert_eq!(
            loaded.tabs[0].builder_expr_applied,
            Some(expected_expression)
        );
    }

    #[test]
    fn invalid_persisted_builder_expression_is_dropped() {
        let dir = tmp_dir("invalid-builder-expression");
        let mut session = pinned_session(1, "annual");
        session.builder_expr_applied = Some(ps_ipc::SearchFilterExpr::Leaf(
            ps_ipc::SearchFilter::Extension("".into()),
        ));
        let sessions = SearchSessions {
            next_id: 2,
            active_index: 0,
            tabs: vec![session],
        };
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        assert!(loaded.tabs[0].builder_expr_applied.is_none());
    }

    #[test]
    fn sessions_start_with_one_bounded_tab() {
        let sessions = SearchSessions::default();
        assert_eq!(sessions.active_index(), 0);
        assert_eq!(sessions.tabs.len(), 1);
        assert_eq!(sessions.labels(), ["Session 1"]);
    }

    #[test]
    fn sessions_create_stores_lightweight_state() {
        let mut sessions = SearchSessions::default();
        sessions.tabs[0].query = "annual report".to_owned();
        sessions.create().unwrap();
        assert_eq!(sessions.active_index(), 1);
        assert!(sessions.tabs[1].query.is_empty());
        sessions.select(0);
        assert_eq!(sessions.labels(), ["annual report", "Session 2"]);
    }

    #[test]
    fn empty_query_labels_a_similar_session_by_pivot_name() {
        let mut sessions = SearchSessions::default();
        sessions.tabs[0].similar_pivot = Some(SimilarPivot::new(
            9,
            "风险分析报告.docx".to_owned(),
            "document".to_owned(),
            "D:/reports/report.docx".to_owned(),
        ));
        assert_eq!(sessions.labels()[0], "相似 · 风险分析报告.docx");
    }

    #[test]
    fn sessions_reject_above_hard_capacity() {
        let mut sessions = SearchSessions::default();
        while sessions.can_create() {
            sessions.create().unwrap();
        }
        assert_eq!(sessions.tabs.len(), SEARCH_SESSION_MAX);
        assert_eq!(sessions.create().err(), Some(SearchSessionsFull));
        assert_eq!(sessions.tabs.len(), SEARCH_SESSION_MAX);
    }

    #[test]
    fn sessions_select_ignores_invalid_index() {
        let mut sessions = SearchSessions::default();
        sessions.select(1);
        assert_eq!(sessions.active_index(), 0);
        sessions.select(usize::MAX);
        assert_eq!(sessions.active_index(), 0);
    }

    #[test]
    fn sessions_close_keeps_at_least_one_and_clamps_active() {
        let mut sessions = SearchSessions::default();
        assert!(!sessions.close_active());
        assert_eq!(sessions.tabs.len(), 1);
        sessions.create().unwrap();
        sessions.create().unwrap();
        sessions.select(2);
        assert!(sessions.close_active());
        assert_eq!(sessions.active_index(), 1);
        assert!(sessions.close_active());
        assert_eq!((sessions.active_index(), sessions.tabs.len()), (0, 1));
        assert!(!sessions.close_active());
    }

    #[test]
    fn session_labels_truncate_by_chars_and_mark_pins() {
        let session = SearchSession {
            query: "é".repeat(20),
            ..Default::default()
        };
        let mut sessions = SearchSessions {
            next_id: 2,
            active_index: 0,
            tabs: vec![session],
        };
        assert_eq!(sessions.labels()[0], "é".repeat(16));
        sessions.tabs[0].query.clear();
        sessions.tabs[0].pinned = true;
        assert_eq!(sessions.labels(), ["★Session 1"]);
    }

    #[test]
    fn sessions_full_error_names_the_limit() {
        assert_eq!(SearchSessionsFull.to_string(), "搜索会话已满（最多 8 个）");
    }

    #[test]
    fn missing_session_file_is_not_a_warning() {
        let dir = tmp_dir("missing");
        let (sessions, warning) = SearchSessionStore::load(&dir);
        assert_eq!(sessions, SearchSessions::default());
        assert_eq!(warning, None);
    }

    #[test]
    fn save_and_load_restores_pinned_sessions() {
        let dir = tmp_dir("roundtrip");
        let sessions = SearchSessions {
            next_id: 4,
            active_index: 2,
            tabs: vec![pinned_session(2, "annual"), pinned_session(3, "photos")],
        };
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(loaded.tabs, sessions.tabs);
        assert_eq!(loaded.next_id, 4);
        assert_eq!(loaded.active_index, 0);
        assert_eq!(loaded.tabs[1].meta_filter.extension, "pdf, txt");
    }

    #[test]
    fn save_and_load_restores_the_details_view() {
        let dir = tmp_dir("details-roundtrip");
        let mut sessions = SearchSessions::default();
        sessions.tabs[0].pinned = true;
        sessions.tabs[0].gallery = false;
        sessions.tabs[0].details = true;
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(loaded.tabs, sessions.tabs);
        assert!(loaded.tabs[0].details);
        assert!(!loaded.tabs[0].gallery);
    }

    #[test]
    fn save_and_load_restores_the_timeline_view() {
        let dir = tmp_dir("timeline-roundtrip");
        let mut sessions = SearchSessions::default();
        sessions.tabs[0].pinned = true;
        sessions.tabs[0].timeline = true;
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(loaded.tabs, sessions.tabs);
        assert!(loaded.tabs[0].timeline);
        assert!(!loaded.tabs[0].gallery);
        assert!(!loaded.tabs[0].details);
    }

    #[test]
    fn save_and_load_restores_a_bounded_similar_pivot() {
        let dir = tmp_dir("similar-roundtrip");
        let mut sessions = SearchSessions::default();
        sessions.tabs[0].pinned = true;
        sessions.tabs[0].similar_pivot = Some(SimilarPivot::new(
            42,
            "风险分析报告.docx".repeat(30),
            "document".to_owned(),
            "D:/reports/风险分析报告.docx".to_owned(),
        ));
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        let pivot = loaded.tabs[0].similar_pivot.as_ref().unwrap();
        assert_eq!(pivot.object_id, 42);
        assert_eq!(pivot.kind, "document");
        assert_eq!(pivot.path, "D:/reports/风险分析报告.docx");
        assert!(pivot.name.chars().count() <= 256);
    }

    #[test]
    fn save_and_load_restores_content_source_filters() {
        let dir = tmp_dir("source-filters");
        let mut session = pinned_session(1, "media");
        session.meta_filter.has_ocr = true;
        session.meta_filter.has_asr = true;
        session.meta_filter.has_image_semantic = true;
        let sessions = SearchSessions {
            next_id: 2,
            active_index: 0,
            tabs: vec![session],
        };
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        let meta = &loaded.tabs[0].meta_filter;
        assert!(meta.has_ocr && meta.has_asr && meta.has_image_semantic);
    }

    #[test]
    fn legacy_sessions_default_missing_content_source_filters() {
        let dir = tmp_dir("legacy-source-filters");
        let sessions = SearchSessions {
            next_id: 2,
            active_index: 0,
            tabs: vec![pinned_session(1, "legacy")],
        };
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let path = SearchSessionStore::path(&dir);
        let text = std::fs::read_to_string(&path).unwrap();
        let text = text
            .lines()
            .filter(|line| {
                !(line.starts_with("has_ocr = ")
                    || line.starts_with("has_asr = ")
                    || line.starts_with("has_image_semantic = "))
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, text).unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(warning, None);
        let meta = &loaded.tabs[0].meta_filter;
        assert!(!meta.has_ocr && !meta.has_asr && !meta.has_image_semantic);
        assert!(meta.has_duplicates);
    }

    #[test]
    fn invalid_similar_pivot_falls_back_to_a_plain_session() {
        let dir = tmp_dir("invalid-similar");
        let mut sessions = SearchSessions::default();
        sessions.tabs[0].pinned = true;
        sessions.tabs[0].similar_pivot = Some(SimilarPivot::new(
            0,
            "bad".to_owned(),
            "file".to_owned(),
            "D:/bad".to_owned(),
        ));
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, _) = SearchSessionStore::load(&dir);
        assert_eq!(loaded.tabs[0].similar_pivot, None);
    }

    #[test]
    fn blank_similar_path_is_invalid() {
        let pivot = SimilarPivot::new(1, "name".to_owned(), "file".to_owned(), "   ".to_owned());
        assert_eq!(pivot.path, "");
        assert!(!pivot.is_valid());
    }

    #[test]
    fn save_ignores_unpinned_sessions() {
        let dir = tmp_dir("unpinned");
        let mut unpinned = pinned_session(1, "annual");
        unpinned.pinned = false;
        SearchSessionStore
            .save(
                &dir,
                &SearchSessions {
                    next_id: 2,
                    active_index: 0,
                    tabs: vec![unpinned],
                },
            )
            .unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(loaded, SearchSessions::default());
        assert_eq!(warning, None);
    }

    #[test]
    fn load_caps_and_drops_over_capacity() {
        let dir = tmp_dir("capacity");
        let tabs: Vec<SearchSession> = (1..=10)
            .map(|id| pinned_session(id, &id.to_string()))
            .collect();
        let sessions = SearchSessions {
            next_id: 11,
            active_index: 0,
            tabs,
        };
        SearchSessionStore.save(&dir, &sessions).unwrap();
        let (loaded, _) = SearchSessionStore::load(&dir);
        assert_eq!(loaded.tabs.len(), SEARCH_SESSION_MAX);
        assert_eq!(
            loaded.next_id,
            u64::try_from(SEARCH_SESSION_MAX + 1).unwrap()
        );
    }

    #[test]
    fn corrupt_session_file_fails_tolerantly() {
        let dir = tmp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(SearchSessionStore::path(&dir), "not toml {{{").unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(loaded, SearchSessions::default());
        assert!(warning.unwrap().contains("无法解析"));
    }

    #[test]
    fn oversized_session_file_fails_tolerantly() {
        let dir = tmp_dir("oversize");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            SearchSessionStore::path(&dir),
            "# ".repeat(usize::try_from(MAX_FILE_BYTES).unwrap() + 1),
        )
        .unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(loaded, SearchSessions::default());
        assert!(warning.unwrap().contains("无法识别"));
    }

    #[test]
    fn unsupported_version_fails_tolerantly() {
        let dir = tmp_dir("version");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            SearchSessionStore::path(&dir),
            "version = 99\nnext_id = 1\nactive_index = 0\nsessions = []\n",
        )
        .unwrap();
        let (loaded, warning) = SearchSessionStore::load(&dir);
        assert_eq!(loaded, SearchSessions::default());
        assert!(warning.unwrap().contains("版本不受支持"));
    }

    #[test]
    fn invalid_enum_tag_drops_the_session() {
        let dir = tmp_dir("invalid");
        let mut session = pinned_session(1, "annual");
        session.type_filter = TypeFilter::All;
        SearchSessionStore
            .save(
                &dir,
                &SearchSessions {
                    next_id: 2,
                    active_index: 0,
                    tabs: vec![session],
                },
            )
            .unwrap();
        let mut text = std::fs::read_to_string(SearchSessionStore::path(&dir)).unwrap();
        text = text.replace("type_filter = \"all\"", "type_filter = \"unknown\"");
        std::fs::write(SearchSessionStore::path(&dir), text).unwrap();
        let (loaded, _) = SearchSessionStore::load(&dir);
        assert_eq!(loaded, SearchSessions::default());
    }
}
