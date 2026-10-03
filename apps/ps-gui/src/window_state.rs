//! window_state — GUI-local persisted Full Search window state (doc §43.1):
//! the window size, the list/gallery/timeline/details view mode and the last
//! query draft.
//!
//! Persistence mirrors `recent`/`saved`: loading NEVER fails (missing file
//! is the normal first run, corrupt/oversize data degrades to defaults plus
//! a one-line warning), the file is size-capped, and writes are atomic
//! (temp file + rename). All remembered values are hard-bounded so a hostile
//! or corrupt file can never grow memory or resize the window off-screen.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// File name inside `data.data_dir` (never next to the executable).
pub const WINDOW_STATE_FILE: &str = "window_state.toml";
/// Maximum accepted file size in bytes (OOM guard, AGENTS.md §26).
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Minimum remembered Full Search width (logical points).
pub const MIN_W: f32 = 640.0;
/// Minimum remembered Full Search height (logical points).
pub const MIN_H: f32 = 480.0;
/// Maximum remembered Full Search width (logical points; far beyond any
/// real monitor, but finite so a corrupt file cannot request an absurd size).
pub const MAX_W: f32 = 8_000.0;
/// Maximum remembered Full Search height (logical points).
pub const MAX_H: f32 = 6_000.0;
/// Maximum characters in the remembered query draft.
pub const MAX_QUERY_CHARS: usize = 4_096;
/// Maximum characters in a dropped-file path used for find-similar.
pub const MAX_PATH_CHARS: usize = 2_048;

/// On-disk shape; kept separate so `WindowState` can enforce bounds while
/// serde stays a plain mirror.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct WindowStateShape {
    full_size: Option<(f32, f32)>,
    gallery: Option<bool>,
    #[serde(default)]
    details: Option<bool>,
    #[serde(default)]
    timeline: Option<bool>,
    last_query: Option<String>,
}

/// Bounded, load-tolerant Full Search window state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WindowState {
    /// Last remembered Full Search size (w, h) in logical points.
    pub full_size: Option<[f32; 2]>,
    /// `true` = Gallery view, `false` = the default List view.
    pub gallery: bool,
    /// `true` = Details/Table view; Gallery/Timeline take precedence when set.
    pub details: bool,
    /// `true` = Timeline view; it takes precedence over Gallery and Details.
    pub timeline: bool,
    /// Last issued query, restored into the search draft on the next run.
    pub last_query: String,
}

impl WindowState {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(WINDOW_STATE_FILE)
    }

    /// Loads the state; never fails. A missing file is the normal first-run
    /// case; a corrupt/oversize file degrades to defaults plus a warning.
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
                    Some(format!("窗口状态读取失败（{err}），已使用默认值")),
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
                Some(format!("窗口状态读取失败（{err}），已使用默认值")),
            );
        }
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return (
                Self::default(),
                Some(format!("窗口状态文件超过 {MAX_FILE_BYTES} 字节，已忽略")),
            );
        }
        match toml::from_str::<WindowStateShape>(&String::from_utf8_lossy(&bytes)) {
            Ok(shape) => {
                let full_size = shape
                    .full_size
                    .map(|(w, h)| [clamp_finite(w, MIN_W, MAX_W), clamp_finite(h, MIN_H, MAX_H)]);
                let gallery = shape.gallery.unwrap_or(false);
                let details = shape.details.unwrap_or(false);
                let timeline = shape.timeline.unwrap_or(false);
                let last_query = shape
                    .last_query
                    .map(|q| trim_cap(&q, MAX_QUERY_CHARS))
                    .unwrap_or_default();
                (
                    Self {
                        full_size,
                        gallery,
                        details,
                        timeline,
                        last_query,
                    },
                    None,
                )
            }
            Err(err) => (
                Self::default(),
                Some(format!("窗口状态解析失败（{err}），已使用默认值")),
            ),
        }
    }

    /// Atomically writes `<data_dir>/window_state.toml` (temp + rename).
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        let shape = WindowStateShape {
            full_size: self.full_size.map(|[w, h]| (w, h)),
            gallery: Some(self.gallery),
            details: Some(self.details),
            timeline: Some(self.timeline),
            last_query: Some(trim_cap(&self.last_query, MAX_QUERY_CHARS)),
        };
        let text = toml::to_string(&shape).map_err(|e| format!("序列化失败: {e}"))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("窗口状态文件超限（{MAX_FILE_BYTES} 字节）"));
        }
        let path = Self::path(data_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, &text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    /// Records a new Full Search size; returns whether it actually changed.
    /// NaN/Infinity/absurd values are clamped to the legal window.
    pub fn set_full_size(&mut self, w: f32, h: f32) -> bool {
        let next = [clamp_finite(w, MIN_W, MAX_W), clamp_finite(h, MIN_H, MAX_H)];
        if self.full_size == Some(next) {
            return false;
        }
        self.full_size = Some(next);
        true
    }

    /// Records the view mode; returns whether it actually changed.
    pub fn set_gallery(&mut self, gallery: bool) -> bool {
        if self.gallery == gallery {
            return false;
        }
        self.gallery = gallery;
        true
    }

    /// Records the Details/Table mode; returns whether it actually changed.
    pub fn set_details(&mut self, details: bool) -> bool {
        if self.details == details {
            return false;
        }
        self.details = details;
        true
    }

    /// Records the Timeline mode; returns whether it actually changed.
    pub fn set_timeline(&mut self, timeline: bool) -> bool {
        if self.timeline == timeline {
            return false;
        }
        self.timeline = timeline;
        true
    }

    /// Records the last issued query; returns whether it actually changed.
    pub fn set_last_query(&mut self, query: &str) -> bool {
        let capped = trim_cap(query, MAX_QUERY_CHARS);
        if self.last_query == capped {
            return false;
        }
        self.last_query = capped;
        true
    }
}

/// Clamps a finite value into `[min, max]`; NaN and infinities fall back to
/// `min` so corrupt persisted sizes can never create an invalid window.
fn clamp_finite(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    }
}

/// Truncates `text` to at most `max` chars, preserving the longest valid
/// UTF-8 prefix (never cuts inside a code point).
fn trim_cap(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_loads_defaults_without_warning() {
        let dir = crate::scratch::scratch("ws-missing");
        let (state, warning) = WindowState::load(&dir);
        assert_eq!(state, WindowState::default());
        assert!(warning.is_none());
    }

    #[test]
    fn save_then_load_roundtrips_exact_state() {
        let dir = crate::scratch::scratch("ws-round");
        let mut state = WindowState::default();
        assert!(state.set_full_size(1200.0, 800.0));
        assert!(state.set_gallery(true));
        assert!(state.set_timeline(true));
        assert!(!state.set_details(false));
        assert!(state.set_last_query("宠物险 欺诈"));
        state.save(&dir).unwrap();
        let (loaded, warning) = WindowState::load(&dir);
        assert_eq!(loaded, state);
        assert!(warning.is_none());
    }

    #[test]
    fn details_state_roundtrips_without_gallery() {
        let dir = crate::scratch::scratch("ws-details");
        let mut state = WindowState::default();
        assert!(state.set_details(true));
        state.save(&dir).unwrap();
        let (loaded, warning) = WindowState::load(&dir);
        assert_eq!(loaded, state);
        assert!(loaded.details);
        assert!(warning.is_none());
    }

    #[test]
    fn load_ignores_corrupt_and_oversize_files_with_warning() {
        let dir = crate::scratch::scratch("ws-corrupt");
        std::fs::write(WindowState::path(&dir), "not toml at all {{{").unwrap();
        let (state, warning) = WindowState::load(&dir);
        assert_eq!(state, WindowState::default());
        assert!(warning.is_some());

        std::fs::write(
            WindowState::path(&dir),
            vec![b'x'; (MAX_FILE_BYTES + 1) as usize],
        )
        .unwrap();
        let (state, warning) = WindowState::load(&dir);
        assert_eq!(state, WindowState::default());
        assert!(warning.is_some());
    }

    #[test]
    fn size_is_clamped_to_the_legal_window_and_nan_is_rejected() {
        let mut state = WindowState::default();
        assert!(state.set_full_size(f32::NAN, 500.0));
        assert_eq!(state.full_size, Some([MIN_W, 500.0]));
        assert!(state.set_full_size(10.0, 10_000.0));
        assert_eq!(state.full_size, Some([MIN_W, MAX_H]));
        // Same clamped value again is a no-op.
        assert!(!state.set_full_size(MIN_W, MAX_H));
        assert!(state.set_full_size(f32::INFINITY, -3.0));
        assert_eq!(state.full_size, Some([MIN_W, MIN_H]));
    }

    #[test]
    fn query_is_capped_without_cutting_a_code_point() {
        let mut state = WindowState::default();
        let long = "中".repeat(MAX_QUERY_CHARS + 10);
        assert!(state.set_last_query(&long));
        assert_eq!(state.last_query.chars().count(), MAX_QUERY_CHARS);
        // Setter is idempotent once capped.
        let capped = state.last_query.clone();
        assert!(!state.set_last_query(&capped));
        assert!(state.set_last_query("abc"));
        assert_eq!(state.last_query, "abc");
    }
}
