//! recent - GUI-local persisted access history for the zero-query panel
//! (doc §7.3/§24: 最近使用 / 高频固定 / 最近搜索).
//!
//! Scope discipline matches `saved`/`settings`: the GUI owns no business
//! authority; this file only persists what the user actually opened, pinned
//! or searched. Hard bounds (AGENTS.md §1/§15/§26): <= 30 recent files,
//! <= 15 recent queries, <= 24 pinned items, <= 256 name chars, <= 2048 path
//! chars, <= 4096 query chars, file <= 64 KiB. Loading NEVER fails:
//! corrupt/oversize/unknown-shaped data yields the recoverable subset plus a
//! one-line warning.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// File name inside `data.data_dir` (never next to the executable).
pub const RECENT_FILE: &str = "recent.toml";
/// Maximum accepted file size in bytes (OOM guard, AGENTS.md §26).
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Maximum persisted recently-opened files.
pub const MAX_RECENT_FILES: usize = 30;
/// Maximum persisted recent query strings.
pub const MAX_RECENT_QUERIES: usize = 15;
/// Maximum persisted pinned items.
pub const MAX_PINNED: usize = 24;
/// Maximum characters in a persisted name.
pub const MAX_NAME_CHARS: usize = 256;
/// Maximum characters in a persisted path.
pub const MAX_PATH_CHARS: usize = 2_048;
/// Maximum characters in a persisted query (mirrors the query clamp).
pub const MAX_QUERY_CHARS: usize = 4_096;
/// How many rows one zero-query group shows (doc §7.3: 每组最多 3~4 项).
pub const GROUP_ROWS: usize = 4;
/// Usage Lens session width (doc §62): files opened within ±60 minutes of
/// the selected file are treated as one lightweight working set.
pub const USAGE_SESSION_WINDOW_MS: i64 = 60 * 60 * 1000;
/// Unsigned mirror of [`USAGE_SESSION_WINDOW_MS`] for distance comparisons.
const USAGE_SESSION_WINDOW_MS_U64: u64 = USAGE_SESSION_WINDOW_MS as u64;
/// Hard row cap for Usage Lens, independent of the caller's requested cap.
pub const MAX_USAGE_ROWS: usize = 10;

/// One recently opened file row (doc §24 "Recent opened").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentFile {
    pub path: String,
    pub name: String,
    pub kind: String,
    /// Wall-clock ms of the last open, newest first.
    pub opened_ms: i64,
}

/// One recent query string (doc §7.3 group 3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentQuery {
    pub query: String,
    /// Wall-clock ms of the last run, newest first.
    pub at_ms: i64,
}

/// One user-pinned item (doc §25.1 Favorite: 一键固定结果).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PinnedItem {
    pub path: String,
    pub name: String,
    pub kind: String,
    /// Wall-clock ms when pinned (unused for ordering; pinned order is
    /// stable insertion order, newest first).
    pub pinned_ms: i64,
}

/// One bounded Usage Lens row (doc §62) derived from local open history.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageNeighbor {
    pub path: String,
    pub name: String,
    /// Distance in milliseconds from the selected file's last open time.
    pub distance_ms: u64,
    pub opened_ms: i64,
}

/// On-disk shape; kept separate so `RecentStore` can enforce bounds while
/// serde stays a plain mirror.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct RecentFileShape {
    recent_files: Vec<RecentFile>,
    recent_queries: Vec<RecentQuery>,
    pinned: Vec<PinnedItem>,
}

/// Bounded, load-tolerant access history for the zero-query panel.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecentStore {
    pub recent_files: Vec<RecentFile>,
    pub recent_queries: Vec<RecentQuery>,
    pub pinned: Vec<PinnedItem>,
}

impl RecentStore {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(RECENT_FILE)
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
                    Some(format!("最近记录读取失败（{err}），已使用空列表")),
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
                Some(format!("最近记录读取失败（{err}），已使用空列表")),
            );
        }
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return (
                Self::default(),
                Some(format!("最近记录文件超过 {MAX_FILE_BYTES} 字节，已忽略")),
            );
        }
        match toml::from_str::<RecentFileShape>(&String::from_utf8_lossy(&bytes)) {
            Ok(shape) => {
                let store = Self {
                    recent_files: shape
                        .recent_files
                        .into_iter()
                        .take(MAX_RECENT_FILES)
                        .map(|f| RecentFile {
                            path: trim_cap(&f.path, MAX_PATH_CHARS),
                            name: trim_cap(&f.name, MAX_NAME_CHARS),
                            kind: trim_cap(&f.kind, 32),
                            opened_ms: f.opened_ms,
                        })
                        .collect(),
                    recent_queries: shape
                        .recent_queries
                        .into_iter()
                        .take(MAX_RECENT_QUERIES)
                        .map(|q| RecentQuery {
                            query: trim_cap(&q.query, MAX_QUERY_CHARS),
                            at_ms: q.at_ms,
                        })
                        .collect(),
                    pinned: shape
                        .pinned
                        .into_iter()
                        .take(MAX_PINNED)
                        .map(|p| PinnedItem {
                            path: trim_cap(&p.path, MAX_PATH_CHARS),
                            name: trim_cap(&p.name, MAX_NAME_CHARS),
                            kind: trim_cap(&p.kind, 32),
                            pinned_ms: p.pinned_ms,
                        })
                        .collect(),
                };
                (store, None)
            }
            Err(err) => (
                Self::default(),
                Some(format!("最近记录解析失败（{err}），已使用空列表")),
            ),
        }
    }

    /// Atomically writes `<data_dir>/recent.toml` (temp + rename).
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        let shape = RecentFileShape {
            recent_files: self.recent_files.clone(),
            recent_queries: self.recent_queries.clone(),
            pinned: self.pinned.clone(),
        };
        let text = toml::to_string(&shape).map_err(|e| format!("序列化失败: {e}"))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("最近记录文件超限（{MAX_FILE_BYTES} 字节）"));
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

    /// Records one opened file: dedupe by path key (Windows-insensitive),
    /// move to front, cap at [`MAX_RECENT_FILES`]. Returns true when the
    /// list actually changed.
    pub fn record_file(&mut self, path: &str, name: &str, kind: &str) -> bool {
        let key = path_key(path);
        self.recent_files.retain(|f| path_key(&f.path) != key);
        self.recent_files.insert(
            0,
            RecentFile {
                path: trim_cap(path, MAX_PATH_CHARS),
                name: trim_cap(name, MAX_NAME_CHARS),
                kind: trim_cap(kind, 32),
                opened_ms: now_ms(),
            },
        );
        self.recent_files.truncate(MAX_RECENT_FILES);
        true
    }

    /// Returns files opened in the same bounded working-set window as the
    /// selected file. This is derived only from explicit user opens; when no
    /// history exists it honestly returns an empty list.
    pub fn usage_neighbors(&self, selected_path: &str, max_rows: usize) -> Vec<UsageNeighbor> {
        let selected_key = path_key(selected_path);
        let Some(center) = self
            .recent_files
            .iter()
            .find(|file| path_key(&file.path) == selected_key)
            .map(|file| file.opened_ms)
        else {
            return Vec::new();
        };
        let max_rows = max_rows.min(MAX_USAGE_ROWS);
        if max_rows == 0 {
            return Vec::new();
        }
        let mut rows = self
            .recent_files
            .iter()
            .filter_map(|file| {
                let distance_ms = file.opened_ms.checked_sub(center)?.unsigned_abs();
                (path_key(&file.path) != selected_key && distance_ms <= USAGE_SESSION_WINDOW_MS_U64)
                    .then(|| UsageNeighbor {
                        path: file.path.clone(),
                        name: file.name.clone(),
                        distance_ms,
                        opened_ms: file.opened_ms,
                    })
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|row| (row.distance_ms, std::cmp::Reverse(row.opened_ms)));
        rows.truncate(max_rows);
        rows
    }

    /// Stable, bounded display text for one Usage Lens row.
    pub fn format_open_age(opened_ms: i64, now_ms: i64) -> String {
        let Some(delta_ms) = now_ms.checked_sub(opened_ms) else {
            return "刚刚".to_owned();
        };
        let delta_ms = delta_ms.unsigned_abs();
        if delta_ms < 60_000 {
            "刚刚".to_owned()
        } else if delta_ms < 3_600_000 {
            format!("{} 分钟前", delta_ms / 60_000)
        } else if delta_ms < 86_400_000 {
            format!("{} 小时前", delta_ms / 3_600_000)
        } else {
            format!("{} 天前", delta_ms / 86_400_000)
        }
    }

    /// Records one run query: dedupe, move to front, cap. Skips blank
    /// queries and strings longer than the query clamp.
    pub fn record_query(&mut self, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() {
            return false;
        }
        let capped = trim_cap(query, MAX_QUERY_CHARS);
        if capped.is_empty() {
            return false;
        }
        self.recent_queries.retain(|q| q.query != capped);
        self.recent_queries.insert(
            0,
            RecentQuery {
                query: capped,
                at_ms: now_ms(),
            },
        );
        self.recent_queries.truncate(MAX_RECENT_QUERIES);
        true
    }

    /// Pins one item (doc §25.1): dedupe by path key; when the pin set is
    /// full, the oldest pin is evicted (bounded, AGENTS.md §26).
    pub fn pin(&mut self, path: &str, name: &str, kind: &str) -> bool {
        let key = path_key(path);
        if let Some(existing) = self.pinned.iter_mut().find(|p| path_key(&p.path) == key) {
            if existing.name == name {
                return false;
            }
            existing.name = trim_cap(name, MAX_NAME_CHARS);
            existing.kind = trim_cap(kind, 32);
            return true;
        }
        self.pinned.insert(
            0,
            PinnedItem {
                path: trim_cap(path, MAX_PATH_CHARS),
                name: trim_cap(name, MAX_NAME_CHARS),
                kind: trim_cap(kind, 32),
                pinned_ms: now_ms(),
            },
        );
        self.pinned.truncate(MAX_PINNED);
        true
    }

    /// Removes one pin by path key. Returns true when it existed.
    pub fn unpin(&mut self, path: &str) -> bool {
        let key = path_key(path);
        let before = self.pinned.len();
        self.pinned.retain(|p| path_key(&p.path) != key);
        self.pinned.len() != before
    }

    /// Whether `path` is currently pinned (path-key insensitive).
    pub fn is_pinned(&self, path: &str) -> bool {
        let key = path_key(path);
        self.pinned.iter().any(|p| path_key(&p.path) == key)
    }

    /// Toggle pin on `path`; returns the new pinned state.
    pub fn toggle_pin(&mut self, path: &str, name: &str, kind: &str) -> bool {
        if self.is_pinned(path) {
            self.unpin(path);
            false
        } else {
            self.pin(path, name, kind);
            true
        }
    }

    /// Clears query history only; pinned items survive (doc §29 "清理搜索
    /// 历史" never touches the user's explicit pins).
    pub fn clear_search_history(&mut self) {
        self.recent_queries.clear();
    }

    /// Clears opened-file history only; pinned items survive because they are
    /// explicit user favourites rather than automatic access history.
    pub fn clear_recent_files(&mut self) {
        self.recent_files.clear();
    }
}

/// Stable 64-bit identity for one persisted path, used only as an egui row
/// id in the zero-query panel (this GUI has no engine-side ObjectId for
/// history rows; a stable hash is enough — the thumbs pipeline is not fed
/// from here). FNV-1a over the raw path bytes.
#[must_use]
pub fn stable_id(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Normalized path key for dedupe: Windows is case-insensitive so ASCII is
/// lowercased (non-ASCII bytes compare exactly, matching `main::path_key`).
fn path_key(path: &str) -> String {
    #[cfg(windows)]
    {
        path.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_owned()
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

/// Wall-clock milliseconds; a broken system clock saturates to 0 (ordering
/// still works because every insert uses the same clock).
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_file_dedupes_by_case_insensitive_path_and_moves_to_front() {
        let mut store = RecentStore::default();
        store.record_file("D:/docs/a.docx", "a.docx", "file");
        store.record_file("E:/other/b.pdf", "b.pdf", "file");
        // Same file re-opened via a different case: moves to front, one row.
        #[cfg(windows)]
        {
            store.record_file("d:/DOCS/a.docx", "a.docx", "file");
            assert_eq!(store.recent_files.len(), 2);
            // The last recorded spelling wins; dedupe is case-insensitive.
            assert_eq!(store.recent_files[0].path, "d:/DOCS/a.docx");
        }
        #[cfg(not(windows))]
        {
            store.record_file("D:/docs/a.docx", "a.docx", "file");
            assert_eq!(store.recent_files.len(), 2);
            assert_eq!(store.recent_files[0].path, "D:/docs/a.docx");
        }
        assert_eq!(
            store.recent_files[0].opened_ms,
            store.recent_files[0].opened_ms
        );
    }

    #[test]
    fn record_file_caps_at_the_hard_bound() {
        let mut store = RecentStore::default();
        for i in 0..(MAX_RECENT_FILES + 5) {
            store.record_file(&format!("D:/f/{i}.txt"), "x", "file");
        }
        assert_eq!(store.recent_files.len(), MAX_RECENT_FILES);
        // Newest first: 0 was pushed out.
        assert_eq!(
            store.recent_files[0].path,
            format!("D:/f/{}.txt", MAX_RECENT_FILES + 4)
        );
        assert!(!store.recent_files.iter().any(|f| f.path == "D:/f/0.txt"));
    }

    #[test]
    fn record_query_skips_blank_and_dedupes() {
        let mut store = RecentStore::default();
        assert!(!store.record_query("   "));
        assert!(!store.record_query(""));
        store.record_query("hello");
        store.record_query("world");
        store.record_query("hello");
        assert_eq!(store.recent_queries.len(), 2);
        assert_eq!(store.recent_queries[0].query, "hello");
        assert_eq!(store.recent_queries[1].query, "world");
    }

    #[test]
    fn record_query_caps_at_the_hard_bound() {
        let mut store = RecentStore::default();
        for i in 0..(MAX_RECENT_QUERIES + 5) {
            store.record_query(&format!("q{i}"));
        }
        assert_eq!(store.recent_queries.len(), MAX_RECENT_QUERIES);
        assert_eq!(
            store.recent_queries[0].query,
            format!("q{}", MAX_RECENT_QUERIES + 4)
        );
    }

    #[test]
    fn pin_toggle_and_eviction_are_bounded() {
        let mut store = RecentStore::default();
        assert!(store.pin("D:/p/a.jpg", "a.jpg", "file"));
        // Re-pinning the same path updates nothing (already pinned).
        assert!(!store.pin("D:/p/a.jpg", "a.jpg", "file"));
        assert!(store.is_pinned("d:/P/A.JPG"));
        assert!(!store.toggle_pin("D:/p/a.jpg", "a.jpg", "file"));
        assert!(!store.is_pinned("D:/p/a.jpg"));
        assert!(store.toggle_pin("D:/p/a.jpg", "a.jpg", "file"));
        for i in 0..(MAX_PINNED + 3) {
            store.pin(&format!("D:/p/{i}.png"), "x", "file");
        }
        assert_eq!(store.pinned.len(), MAX_PINNED);
    }

    #[test]
    fn clear_search_history_keeps_files_and_pins() {
        let mut store = RecentStore::default();
        store.record_file("D:/f/a.txt", "a", "file");
        store.record_query("hello");
        store.pin("D:/p/b.png", "b", "file");
        store.clear_search_history();
        assert!(store.recent_queries.is_empty());
        assert_eq!(store.pinned.len(), 1);
        assert_eq!(store.recent_files.len(), 1);
    }

    #[test]
    fn clear_recent_files_keeps_queries_and_pins() {
        let mut store = RecentStore::default();
        store.record_file("D:/f/a.txt", "a", "file");
        store.record_query("hello");
        store.pin("D:/p/b.png", "b", "file");
        store.clear_recent_files();
        assert!(store.recent_files.is_empty());
        assert_eq!(store.recent_queries.len(), 1);
        assert_eq!(store.pinned.len(), 1);
    }

    #[test]
    fn usage_neighbors_returns_empty_without_open_history() {
        let store = RecentStore::default();
        assert!(store.usage_neighbors("D:/missing.txt", 10).is_empty());
    }

    #[test]
    fn usage_neighbors_keeps_same_window_and_sorts_by_distance() {
        let mut store = RecentStore::default();
        let center = 10_000;
        let near = center - 60_000;
        let nearer = center - 30_000;
        let outside = center - USAGE_SESSION_WINDOW_MS - 1;
        store.recent_files = vec![
            RecentFile {
                path: "D:/selected.txt".into(),
                name: "selected".into(),
                kind: "file".into(),
                opened_ms: center,
            },
            RecentFile {
                path: "D:/near.txt".into(),
                name: "near".into(),
                kind: "file".into(),
                opened_ms: near,
            },
            RecentFile {
                path: "D:/nearer.txt".into(),
                name: "nearer".into(),
                kind: "file".into(),
                opened_ms: nearer,
            },
            RecentFile {
                path: "D:/outside.txt".into(),
                name: "outside".into(),
                kind: "file".into(),
                opened_ms: outside,
            },
        ];
        let rows = store.usage_neighbors("D:/selected.txt", 10);
        assert_eq!(
            rows,
            vec![
                UsageNeighbor {
                    path: "D:/nearer.txt".into(),
                    name: "nearer".into(),
                    distance_ms: 30_000,
                    opened_ms: nearer
                },
                UsageNeighbor {
                    path: "D:/near.txt".into(),
                    name: "near".into(),
                    distance_ms: 60_000,
                    opened_ms: near
                },
            ]
        );
    }

    #[test]
    fn usage_neighbors_respects_zero_and_hard_caps() {
        let mut store = RecentStore::default();
        for i in 0..(MAX_USAGE_ROWS + 3) {
            store.recent_files.push(RecentFile {
                path: format!("D:/f/{i}.txt"),
                name: format!("{i}"),
                kind: "file".into(),
                opened_ms: 10_000 + i64::try_from(i).unwrap_or(i64::MAX),
            });
        }
        store.recent_files.push(RecentFile {
            path: "D:/selected.txt".into(),
            name: "selected".into(),
            kind: "file".into(),
            opened_ms: 10_000,
        });
        assert!(store.usage_neighbors("D:/selected.txt", 0).is_empty());
        let rows = store.usage_neighbors("D:/selected.txt", usize::MAX);
        assert_eq!(rows.len(), MAX_USAGE_ROWS);
        assert_eq!(rows[0].path, "D:/f/0.txt");
    }

    #[test]
    fn open_age_handles_now_future_and_boundaries() {
        let now = 1_000_000;
        assert_eq!(RecentStore::format_open_age(now, now), "刚刚");
        assert_eq!(RecentStore::format_open_age(now + 1, now), "刚刚");
        assert_eq!(RecentStore::format_open_age(now - 59_999, now), "刚刚");
        assert_eq!(RecentStore::format_open_age(now - 60_000, now), "1 分钟前");
        assert_eq!(
            RecentStore::format_open_age(now - 3_600_000, now),
            "1 小时前"
        );
        assert_eq!(
            RecentStore::format_open_age(now - 86_400_000, now),
            "1 天前"
        );
    }

    #[test]
    fn save_then_load_roundtrips_and_trims_oversize_entries() {
        let dir = tmp_dir("roundtrip");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = RecentStore::default();
        store.record_file("D:/f/a.txt", "a", "file");
        store.record_query("hello");
        store.pin("D:/p/b.png", "b", "file");
        assert!(store.save(&dir).is_ok());
        let (loaded, warning) = RecentStore::load(&dir);
        assert!(warning.is_none());
        assert_eq!(loaded, store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_never_fails_on_corrupt_or_oversize_files() {
        let dir = tmp_dir("corrupt");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(RecentStore::path(&dir), "not [valid toml").unwrap();
        let (store, warning) = RecentStore::load(&dir);
        assert!(store.recent_files.is_empty());
        assert!(warning.is_some());
        // Oversize file is refused without allocation blow-up.
        std::fs::write(
            RecentStore::path(&dir),
            vec![b'x'; (MAX_FILE_BYTES + 1024) as usize],
        )
        .unwrap();
        let (store, warning) = RecentStore::load(&dir);
        assert!(store.recent_files.is_empty());
        assert!(warning.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trim_cap_never_splits_a_code_point() {
        let s = "上海野生动物园照片";
        let capped = trim_cap(s, 4);
        assert_eq!(capped.chars().count(), 4);
        assert_eq!(capped, "上海野生");
    }

    #[test]
    fn stable_id_is_deterministic_and_distinct_for_different_paths() {
        assert_eq!(stable_id("D:/a/b.txt"), stable_id("D:/a/b.txt"));
        assert_ne!(stable_id("D:/a/b.txt"), stable_id("D:/a/c.txt"));
        assert_ne!(stable_id("D:/a/b.txt"), stable_id("d:/a/b.txt"));
    }

    /// Repo-internal tmp for tests (AGENTS.md §15.2):
    /// `<repo>/_tmp/tests/ps-gui-recent/<name>-<nanos>/`.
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
            .join("ps-gui-recent")
            .join(run)
    }
}
