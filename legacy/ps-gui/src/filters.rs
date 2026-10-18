//! TypeFilter — the unified result stream's type chips (GUI authority doc
//! §10/§23: one mixed list, type buttons are filters, default "全部").
//!
//! Pure mapping from a user-facing chip to backend extension filters
//! (`SearchFilter::Extension`, OR within a filter set). Fully unit-tested.

use serde::{Deserialize, Serialize};

use ps_ipc::SearchFilter;

/// doc §15.2 time preset: a local-timezone calendar window (今天/本周/本月/
/// 今年). `All` disables the dimension. The start instant is computed from
/// the local date at `now_ms`, so a query at 23:59 still covers the whole
/// current day and the week always begins Monday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TimePreset {
    #[default]
    All,
    Today,
    Week,
    Month,
    Year,
    /// Explicit `YYYY-MM-DD` range carried by `MetaFilter.time_start_ms` /
    /// `time_end_ms` (doc §15.2 时间·自定义); no automatic window.
    Custom,
}

/// Presets in display order.
pub const TIME_PRESETS: [TimePreset; 6] = [
    TimePreset::All,
    TimePreset::Today,
    TimePreset::Week,
    TimePreset::Month,
    TimePreset::Year,
    TimePreset::Custom,
];

impl TimePreset {
    pub fn label(self) -> &'static str {
        match self {
            TimePreset::All => "全部",
            TimePreset::Today => "今天",
            TimePreset::Week => "本周",
            TimePreset::Month => "本月",
            TimePreset::Year => "今年",
            TimePreset::Custom => "自定义",
        }
    }

    /// Local midnight of the window start in epoch ms; `All`/`Custom` and
    /// any calendar/clock edge (DST gap, impossible date) yield `None`
    /// (unbounded / explicit range instead).
    pub fn window_start(self, now_ms: i64) -> Option<i64> {
        use chrono::{Datelike, Local, TimeZone};
        if matches!(self, TimePreset::All | TimePreset::Custom) {
            return None;
        }
        let now = Local.timestamp_millis_opt(now_ms).single()?;
        let date = now.date_naive();
        let start_date = match self {
            TimePreset::All | TimePreset::Custom => return None,
            TimePreset::Today => date,
            TimePreset::Week => {
                let dow = i64::from(date.weekday().num_days_from_monday());
                date.checked_sub_signed(chrono::Duration::days(dow))?
            }
            TimePreset::Month => date.with_day(1)?,
            TimePreset::Year => chrono::NaiveDate::from_ymd_opt(date.year(), 1, 1)?,
        };
        let midnight = start_date.and_hms_opt(0, 0, 0)?;
        Local
            .from_local_datetime(&midnight)
            .single()
            .map(|dt| dt.timestamp_millis())
    }
}

/// doc §15.2 additional hard filters composed with the type chips: time
/// window, indexed root, extension list and size range. Every dimension is
/// optional; `is_active` drives the "筛选" button state and the summary
/// line, `to_filters` builds the IPC set (time/size/root AND together,
/// repeated extensions OR — engine semantics, doc §7A.2).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MetaFilter {
    pub time: TimePreset,
    /// Explicit window start (epoch ms, local date parsed to midnight);
    /// honored only when `time == Custom`.
    pub time_start_ms: Option<i64>,
    /// Explicit window end (epoch ms, inclusive end-of-day).
    pub time_end_ms: Option<i64>,
    pub root_id: Option<u64>,
    /// doc §17.1 所在位置: a directory-prefix filter (one prefix, AND with
    /// the other lanes). Set from the Related breadcrumb's subdirectory
    /// crumbs; cleared like every other meta lane via 清除 or a re-click.
    pub path_prefix: Option<String>,
    /// Builder-only directory exclusion; one directory boundary prefix.
    pub path_exclude: Option<String>,
    /// Comma-separated ASCII extensions; empty = all. Lowercased at parse.
    pub extension: String,
    pub size_min: Option<u64>,
    pub size_max: Option<u64>,
    /// doc §15.2 关系: only files with at least one additional copy.
    pub has_duplicates: bool,
    /// doc §15.2 关系: only files with an attached business note.
    pub has_notes: bool,
    /// doc §15.2 关系: only files belonging to any business collection.
    pub in_any_collection: bool,
    /// Content-source restriction: object has OCR-derived text.
    pub has_ocr: bool,
    /// Content-source restriction: object has ASR transcript text.
    pub has_asr: bool,
    /// Content-source restriction: object has image/video semantic text.
    pub has_image_semantic: bool,
    pub include_files: bool,
    pub include_notes: bool,
    pub include_bookmarks: bool,
    pub include_collections: bool,
    pub include_schedules: bool,
    pub include_settings: bool,
}

impl MetaFilter {
    /// Bounds persisted filter strings after loading an untrusted file.
    pub fn bounded(mut self) -> Self {
        let path_prefix = bounded_string(&self.path_prefix.take().unwrap_or_default(), 2_048);
        self.path_prefix = (!path_prefix.is_empty()).then_some(path_prefix);
        let path_exclude = bounded_string(&self.path_exclude.take().unwrap_or_default(), 2_048);
        self.path_exclude = (!path_exclude.is_empty()).then_some(path_exclude);
        self.extension = bounded_string(&self.extension, 256);
        self
    }
}

fn bounded_string(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Backend kind vocabulary paired with stable GUI labels. Repeated IPC
/// `Kind` filters OR; an empty selection means unrestricted.
pub const KIND_FILTERS: [(&str, &str); 6] = [
    ("file", "\u{6587}\u{4ef6}"),
    ("note", "\u{7b14}\u{8bb0}"),
    ("bookmark", "\u{6536}\u{85cf}"),
    ("collection", "\u{5408}\u{96c6}"),
    ("schedule", "\u{65e5}\u{7a0b}"),
    ("setting", "\u{8bbe}\u{7f6e}"),
];

impl MetaFilter {
    pub fn is_active(&self) -> bool {
        self.time != TimePreset::All
            || self.time_start_ms.is_some()
            || self.time_end_ms.is_some()
            || self.root_id.is_some()
            || self.path_prefix.is_some()
            || self.path_exclude.is_some()
            || !self.extension.is_empty()
            || self.size_min.is_some()
            || self.size_max.is_some()
            || self.has_duplicates
            || self.has_notes
            || self.in_any_collection
            || self.has_ocr
            || self.has_asr
            || self.has_image_semantic
            || self.include_files
            || self.include_notes
            || self.include_bookmarks
            || self.include_collections
            || self.include_schedules
            || self.include_settings
    }

    #[cfg(test)]
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Parsed, bounded extension list (empty = unbounded).
    pub fn extension_list(&self) -> Vec<String> {
        self.extension
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect()
    }

    pub fn to_filters(&self, now_ms: i64) -> Vec<SearchFilter> {
        let mut out = Vec::with_capacity(12);
        if self.time == TimePreset::Custom {
            if let Some(start) = self.time_start_ms {
                out.push(SearchFilter::MTimeStart(start));
            }
            if let Some(end) = self.time_end_ms {
                out.push(SearchFilter::MTimeEnd(end));
            }
        } else if let Some(start) = self.time.window_start(now_ms) {
            out.push(SearchFilter::MTimeStart(start));
        }
        if let Some(root_id) = self.root_id {
            out.push(SearchFilter::RootId(root_id));
        }
        if let Some(prefix) = &self.path_prefix {
            out.push(SearchFilter::PathPrefix(prefix.clone()));
        }
        if let Some(prefix) = &self.path_exclude {
            out.push(SearchFilter::NotPathPrefix(prefix.clone()));
        }
        for extension in self.extension_list() {
            out.push(SearchFilter::Extension(extension));
        }
        if let Some(min) = self.size_min {
            out.push(SearchFilter::SizeMin(min));
        }
        if let Some(max) = self.size_max {
            out.push(SearchFilter::SizeMax(max));
        }
        if self.has_duplicates {
            out.push(SearchFilter::HasDuplicates);
        }
        if self.has_notes {
            out.push(SearchFilter::HasNotes);
        }
        if self.in_any_collection {
            out.push(SearchFilter::InAnyCollection);
        }
        if self.has_ocr {
            out.push(SearchFilter::HasOcr);
        }
        if self.has_asr {
            out.push(SearchFilter::HasAsr);
        }
        if self.has_image_semantic {
            out.push(SearchFilter::HasImageSemantic);
        }
        if let Some(kinds) = self.selected_kinds() {
            out.extend(
                kinds
                    .into_iter()
                    .map(|kind| SearchFilter::Kind(kind.to_owned())),
            );
        }
        out
    }

    /// Short summary for the chip ("今天 · 大于 5MB"), empty when inactive.
    pub fn summary(&self) -> String {
        if !self.is_active() {
            return String::new();
        }
        let mut parts: Vec<String> = Vec::with_capacity(4);
        if self.time == TimePreset::Custom {
            match (self.time_start_ms, self.time_end_ms) {
                (Some(start), Some(end)) => {
                    parts.push(format!("{}~{}", fmt_date_ms(start), fmt_date_ms(end)));
                }
                (Some(start), None) => parts.push(format!("{} 起", fmt_date_ms(start))),
                (None, Some(end)) => parts.push(format!("{} 止", fmt_date_ms(end))),
                (None, None) => parts.push("自定义".to_owned()),
            }
        } else if self.time != TimePreset::All {
            parts.push(self.time.label().to_owned());
        }
        if let Some(min) = self.size_min {
            parts.push(format!("大于 {}", format_bytes_for_filter(min)));
        }
        if let Some(max) = self.size_max {
            parts.push(format!("小于 {}", format_bytes_for_filter(max)));
        }
        if self.has_duplicates {
            parts.push("有重复".to_owned());
        }
        if self.has_notes {
            parts.push("有笔记".to_owned());
        }
        if self.in_any_collection {
            parts.push("在收藏".to_owned());
        }
        if self.has_ocr {
            parts.push("OCR".to_owned());
        }
        if self.has_asr {
            parts.push("ASR".to_owned());
        }
        if self.has_image_semantic {
            parts.push("图像语义".to_owned());
        }
        if let Some(prefix) = &self.path_prefix {
            // Compact chip label: the deepest directory name (full prefix
            // is visible on the breadcrumb hover, removable via 清除).
            let label = std::path::Path::new(prefix)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| prefix.clone());
            parts.push(format!("目录 {label}"));
        }
        if let Some(prefix) = &self.path_exclude {
            let label = std::path::Path::new(prefix)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| prefix.clone());
            parts.push(format!("排除 {label}"));
        }
        if !self.extension.is_empty() {
            parts.push(self.extension.to_ascii_lowercase());
        }
        if parts.is_empty() && self.root_id.is_some() {
            parts.push("指定来源".to_owned());
        }
        if let Some(kinds) = self.selected_kind_labels() {
            parts.push(format!("{} {}", "\u{7c7b}\u{578b}", kinds.join("/")));
        }
        parts.join(" · ")
    }

    pub fn kind_enabled(&self, kind: &str) -> bool {
        match kind {
            "file" => self.include_files,
            "note" => self.include_notes,
            "bookmark" => self.include_bookmarks,
            "collection" => self.include_collections,
            "schedule" => self.include_schedules,
            "setting" => self.include_settings,
            _ => false,
        }
    }

    pub fn set_kind(&mut self, kind: &str, enabled: bool) {
        match kind {
            "file" => self.include_files = enabled,
            "note" => self.include_notes = enabled,
            "bookmark" => self.include_bookmarks = enabled,
            "collection" => self.include_collections = enabled,
            "schedule" => self.include_schedules = enabled,
            "setting" => self.include_settings = enabled,
            _ => {}
        }
    }

    pub fn selected_kinds(&self) -> Option<Vec<&'static str>> {
        let kinds: Vec<&'static str> = KIND_FILTERS
            .iter()
            .filter(|(kind, _)| self.kind_enabled(kind))
            .map(|(kind, _)| *kind)
            .collect();
        if kinds.is_empty() { None } else { Some(kinds) }
    }

    pub fn selected_kind_labels(&self) -> Option<Vec<&'static str>> {
        self.selected_kinds().map(|kinds| {
            KIND_FILTERS
                .iter()
                .filter(|(kind, _)| kinds.contains(kind))
                .map(|(_, label)| *label)
                .collect()
        })
    }
}

/// doc §15.2: the extension box refines the active type chip (AND), while
/// the engine ORs repeated `Extension` filters. `meta` must be non-empty;
/// returns the effective set: the meta list when no chip restricts
/// extensions, otherwise the intersection. An empty result means the
/// combination can never match.
pub fn effective_extensions(chip: &[&str], meta: &[String]) -> Vec<String> {
    if chip.is_empty() {
        meta.to_vec()
    } else {
        meta.iter()
            .filter(|ext| chip.contains(&ext.as_str()))
            .cloned()
            .collect()
    }
}

/// Local `YYYY-MM-DD` display for an epoch-ms instant (custom time range
/// summaries). Falls back to the epoch number on clock-edge instants.
fn fmt_date_ms(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| ms.to_string())
}

/// Parses a `YYYY-MM-DD` draft into a local-time window edge in epoch ms:
/// `end_of_day = false` → that day's midnight, `true` → the last millisecond
/// of that calendar day (inclusive, DST-safe via next-day arithmetic).
/// Malformed/empty input yields `None`.
pub fn parse_date_ms(input: &str, end_of_day: bool) -> Option<i64> {
    use chrono::{Local, TimeZone};
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let date = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").ok()?;
    if end_of_day {
        let next = date.succ_opt()?;
        let next_midnight = Local
            .from_local_datetime(&next.and_hms_opt(0, 0, 0)?)
            .single()?;
        Some(next_midnight.timestamp_millis() - 1)
    } else {
        let midnight = Local
            .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .single()?;
        Some(midnight.timestamp_millis())
    }
}

/// Compact byte label for the filter summary ("5MB"). Localized-free, like
/// the rest of the display layer.
fn format_bytes_for_filter(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        let mb = bytes as f64 / (1024.0 * 1024.0);
        format!("{mb:.0}MB")
    } else if bytes >= 1024 {
        format!("{}KB", bytes / 1024)
    } else {
        format!("{bytes}B")
    }
}

/// User-facing type chip on the unified stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TypeFilter {
    #[default]
    All,
    Documents,
    Images,
    Videos,
    Audio,
}

/// Chips in display order.
pub const TYPE_FILTERS: [TypeFilter; 5] = [
    TypeFilter::All,
    TypeFilter::Documents,
    TypeFilter::Images,
    TypeFilter::Videos,
    TypeFilter::Audio,
];

impl TypeFilter {
    pub fn label(self) -> &'static str {
        match self {
            TypeFilter::All => "全部",
            TypeFilter::Documents => "文档",
            TypeFilter::Images => "图片",
            TypeFilter::Videos => "视频",
            TypeFilter::Audio => "音频",
        }
    }

    /// Extensions restricted by this chip (empty = unrestricted).
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            TypeFilter::All => &[],
            TypeFilter::Documents => &[
                "pdf", "doc", "docx", "ppt", "pptx", "xls", "xlsx", "txt", "md", "rtf", "ofd",
                "odt", "ods", "csv",
            ],
            TypeFilter::Images => &[
                "jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif",
            ],
            TypeFilter::Videos => &[
                "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "ts", "mpg", "mpeg", "3gp",
            ],
            TypeFilter::Audio => &[
                "mp3", "wav", "flac", "m4a", "aac", "ogg", "oga", "wma", "opus", "ape", "aiff",
            ],
        }
    }

    /// True when this chip should use the streaming search path (no filters).
    pub fn is_unfiltered(self) -> bool {
        self.extensions().is_empty()
    }

    /// The chip a `Ctrl+<digit>` chord selects (authority doc keyboard
    /// table: `Ctrl/⌘+1..5` = 全部/文档/图片/视频/音频). Digits outside `1..=5`, and
    /// non-digits, yield `None` so the caller leaves the current tab alone.
    /// Pure on purpose: winit reads the real modifier state, so the WinAPI
    /// harness can never synthesize a Ctrl chord (FRAMEWORK_NOTES #8) — the
    /// mapping therefore has to be proven here.
    pub fn from_digit(digit: char) -> Option<Self> {
        let offset = u32::from(digit).checked_sub(u32::from('1'))?;
        let index = usize::try_from(offset).ok()?;
        TYPE_FILTERS.get(index).copied()
    }

    /// Next chip in display order (floating-box `Tab` cycles the five type
    /// tabs forward, SS launcher keyboard). Total on `TYPE_FILTERS`: wraps
    /// from `Audio` back to `All`.
    pub fn next(self) -> Self {
        let idx = TYPE_FILTERS.iter().position(|c| *c == self).unwrap_or(0);
        TYPE_FILTERS[(idx + 1) % TYPE_FILTERS.len()]
    }

    /// Previous chip in display order (`Shift+Tab` in the floating box).
    /// Total on `TYPE_FILTERS`: wraps from `All` back to `Audio`.
    pub fn prev(self) -> Self {
        let idx = TYPE_FILTERS.iter().position(|c| *c == self).unwrap_or(0);
        TYPE_FILTERS[(idx + TYPE_FILTERS.len() - 1) % TYPE_FILTERS.len()]
    }

    /// Builds the IPC filter set (empty for `All`).
    pub fn to_filters(self) -> Vec<SearchFilter> {
        self.extensions()
            .iter()
            .map(|ext| SearchFilter::Extension((*ext).to_string()))
            .collect()
    }
}

/// True when `path`'s extension is in the Images chip set (drives the
/// image preview thumbnail path).
pub fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    // Extension check without a per-row allocation: this runs once per
    // rendered row, so `format!(".{ext}")` would be a String per hit.
    let Some((_, ext)) = lower.rsplit_once('.') else {
        return false;
    };
    TypeFilter::Images.extensions().contains(&ext)
}

/// Video-path predicate (doc §63: video rows compare by scene keyframes).
pub fn is_video_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let Some((_, ext)) = lower.rsplit_once('.') else {
        return false;
    };
    TypeFilter::Videos.extensions().contains(&ext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_cycles_all_five_chips_forward_and_wraps() {
        let mut chip = TypeFilter::All;
        let mut seen = vec![chip];
        for _ in 0..TYPE_FILTERS.len() {
            chip = chip.next();
            seen.push(chip);
        }
        // All -> Documents -> Images -> Videos -> Audio -> All
        assert_eq!(
            seen,
            vec![
                TypeFilter::All,
                TypeFilter::Documents,
                TypeFilter::Images,
                TypeFilter::Videos,
                TypeFilter::Audio,
                TypeFilter::All,
            ]
        );
    }

    #[test]
    fn prev_is_exact_inverse_of_next() {
        for chip in TYPE_FILTERS {
            assert_eq!(chip.next().prev(), chip);
            assert_eq!(chip.prev().next(), chip);
        }
    }

    #[test]
    fn prev_wraps_from_all_to_audio() {
        assert_eq!(TypeFilter::All.prev(), TypeFilter::Audio);
        assert_eq!(TypeFilter::Audio.next(), TypeFilter::All);
    }

    #[test]
    fn all_is_default_and_unrestricted() {
        assert_eq!(TypeFilter::default(), TypeFilter::All);
        assert!(TypeFilter::All.is_unfiltered());
        assert!(TypeFilter::All.to_filters().is_empty());
        assert_eq!(TypeFilter::All.label(), "全部");
    }

    #[test]
    fn every_chip_produces_nonempty_filters_except_all() {
        for chip in TYPE_FILTERS {
            if chip == TypeFilter::All {
                assert!(chip.is_unfiltered());
                continue;
            }
            let filters = chip.to_filters();
            assert!(!filters.is_empty());
            assert!(!chip.is_unfiltered());
            for f in filters {
                // Type chips only ever map to non-empty extension filters.
                assert!(matches!(f, SearchFilter::Extension(ext) if !ext.is_empty()));
            }
        }
        assert_eq!(TYPE_FILTERS.len(), 5);
    }

    #[test]
    fn labels_are_stable_and_distinct() {
        // Evaluate every label, then assert the full set is unique.
        let labels: Vec<&str> = TYPE_FILTERS.iter().map(|chip| chip.label()).collect();
        let distinct: std::collections::HashSet<&str> = labels.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            labels.len(),
            "labels must be distinct: {labels:?}"
        );
        assert_eq!(TypeFilter::Documents.label(), "文档");
        assert_eq!(TypeFilter::Images.label(), "图片");
        assert_eq!(TypeFilter::Videos.label(), "视频");
        assert_eq!(TypeFilter::Audio.label(), "音频");
    }

    #[test]
    fn is_image_path_detects_images_and_rejects_others() {
        assert!(is_image_path("C:/p/IMG_8842.JPG"));
        assert!(is_image_path("C:/p/x.png"));
        assert!(is_image_path(r"E:\Pictures\a.webp"));
        assert!(!is_image_path("C:/p/x.txt"));
        assert!(!is_image_path("C:/p/x.mp4"));
        assert!(!is_image_path("C:/p/noext"));
    }

    #[test]
    fn is_video_path_detects_videos_and_rejects_others() {
        assert!(is_video_path(r"W:\downloads\complete\movie\a.mp4"));
        assert!(is_video_path("W:/downloads/complete/movie/b.MKV"));
        assert!(is_video_path(r"C:\vids\clip.mov"));
        assert!(is_video_path("x.webm"));
        assert!(!is_video_path("C:/vids/clip.jpg"));
        assert!(!is_video_path("C:/vids/clip.pdf"));
        assert!(!is_video_path("C:/vids/noext"));
        // A dot inside the directory is not a filename extension.
        assert!(!is_video_path("C:/v.1/clip"));
    }

    #[test]
    fn extension_sets_are_lowercased_and_sorted_stable() {
        let exts = TypeFilter::Images.extensions();
        assert!(exts.contains(&"jpg"));
        assert!(exts.contains(&"jpeg"));
        assert!(exts.contains(&"png"));
        assert!(exts.contains(&"heic"));
        for ext in exts {
            assert_eq!(*ext, ext.to_ascii_lowercase());
        }
        assert!(TypeFilter::Videos.extensions().contains(&"mp4"));
        assert!(TypeFilter::Videos.extensions().contains(&"mkv"));
        assert!(TypeFilter::Audio.extensions().contains(&"mp3"));
        assert!(TypeFilter::Documents.extensions().contains(&"pdf"));
    }

    #[test]
    fn ctrl_digits_one_to_five_map_to_the_five_tabs_in_order() {
        assert_eq!(TypeFilter::from_digit('1'), Some(TypeFilter::All));
        assert_eq!(TypeFilter::from_digit('2'), Some(TypeFilter::Documents));
        assert_eq!(TypeFilter::from_digit('3'), Some(TypeFilter::Images));
        assert_eq!(TypeFilter::from_digit('4'), Some(TypeFilter::Videos));
        assert_eq!(TypeFilter::from_digit('5'), Some(TypeFilter::Audio));
        // Every mapped chip is a real member of the frozen tab set.
        for digit in "12345".chars() {
            let chip = TypeFilter::from_digit(digit).expect("1..=5 must map");
            assert!(TYPE_FILTERS.contains(&chip));
        }
    }

    #[test]
    fn ctrl_digits_outside_the_tab_range_and_non_digits_map_to_nothing() {
        // Boundary: the tab set has exactly five entries, so 0 is below and
        // 6 above; both must leave the current tab untouched.
        assert_eq!(TypeFilter::from_digit('0'), None);
        assert_eq!(TypeFilter::from_digit('6'), None);
        assert_eq!(TypeFilter::from_digit('9'), None);
        for junk in ['a', ' ', '-', '\u{1f600}', '\u{2460}'] {
            assert_eq!(TypeFilter::from_digit(junk), None, "input {junk:?}");
        }
    }

    #[test]
    fn time_preset_all_is_unbounded_and_others_land_at_local_midnight() {
        assert_eq!(TimePreset::All.window_start(1_700_000_000_000), None);
        for preset in [
            TimePreset::Today,
            TimePreset::Week,
            TimePreset::Month,
            TimePreset::Year,
        ] {
            let now = 1_700_000_000_000i64;
            let start = preset.window_start(now).expect("window start");
            assert!(start <= now, "{preset:?} start {start} > now {now}");
            assert!(
                now - start < 370 * 24 * 3600 * 1000,
                "{preset:?} window implausibly old: {start}"
            );
        }
        // The window is local-midnight aligned and covers the full calendar
        // day containing `now` (DST-safe via chrono's calendar arithmetic).
        let now = 1_700_000_000_000i64;
        let today = TimePreset::Today.window_start(now).expect("today start");
        use chrono::{TimeZone, Timelike};
        let start_dt = chrono::Local
            .timestamp_millis_opt(today)
            .single()
            .expect("valid local midnight");
        assert_eq!(
            (start_dt.hour(), start_dt.minute(), start_dt.second()),
            (0, 0, 0)
        );
        let now_dt = chrono::Local
            .timestamp_millis_opt(now)
            .single()
            .expect("valid now");
        assert!(start_dt <= now_dt);
        assert!(
            now_dt < start_dt + chrono::Duration::days(1),
            "window must not escape the calendar day"
        );
    }

    #[test]
    fn meta_filter_builds_combined_ipc_filters() {
        let m = MetaFilter {
            time: TimePreset::Today,
            root_id: Some(7),
            path_prefix: Some("D:/Pictures/上海野生动物园".into()),
            extension: "PDF, Docx, ".into(),
            size_min: Some(5 * 1024 * 1024),
            size_max: Some(100 * 1024 * 1024),
            ..Default::default()
        };
        assert!(m.is_active());
        let f = m.to_filters(1_700_000_000_000);
        assert!(f.iter().any(|x| matches!(x, SearchFilter::MTimeStart(_))));
        assert!(f.iter().any(|x| matches!(x, SearchFilter::RootId(7))));
        assert!(
            f.contains(&SearchFilter::PathPrefix(
                "D:/Pictures/上海野生动物园".into()
            )),
            "doc §17.1 directory prefix must ride the filtered request"
        );
        assert_eq!(
            f.iter()
                .filter(|x| matches!(x, SearchFilter::Extension(_)))
                .count(),
            2,
            "pdf + docx, blank dropped, lowercased"
        );
        assert!(f.contains(&SearchFilter::SizeMin(5 * 1024 * 1024)));
        assert!(f.contains(&SearchFilter::SizeMax(100 * 1024 * 1024)));
        // Default stays fully inactive and yields no filters.
        let idle = MetaFilter::default();
        assert!(!idle.is_active());
        assert!(idle.to_filters(1_700_000_000_000).is_empty());
        assert_eq!(idle.summary(), "");
    }

    #[test]
    fn effective_extensions_intersects_with_the_active_chip() {
        // No chip restrictions: the meta list passes through unchanged.
        let meta = vec!["pdf".to_owned(), "png".to_owned()];
        assert_eq!(
            effective_extensions(&[], &meta),
            vec!["pdf".to_owned(), "png".to_owned()]
        );
        // Inside the Documents chip: only the overlapping extensions stay.
        let chip = TypeFilter::Documents.extensions();
        assert_eq!(effective_extensions(chip, &meta), vec!["pdf".to_owned()]);
        // Disjoint chips yield an empty set (combination can never match).
        assert!(effective_extensions(chip, &["mp4".to_owned()]).is_empty());
    }

    #[test]
    fn meta_filter_summary_and_clear_are_stable() {
        let mut m = MetaFilter {
            time: TimePreset::Week,
            path_prefix: Some("D:/Pictures/上海野生动物园".into()),
            size_min: Some(5 * 1024 * 1024),
            size_max: Some(100 * 1024 * 1024),
            ..Default::default()
        };
        let summary = m.summary();
        assert!(summary.contains("本周"), "{summary}");
        assert!(summary.contains("5MB"), "{summary}");
        assert!(summary.contains("100MB"), "{summary}");
        // doc §17.1: the directory chip shows the deepest segment only.
        assert!(summary.contains("目录 上海野生动物园"), "{summary}");
        m.clear();
        assert!(!m.is_active());
        assert_eq!(m.summary(), "");
    }

    #[test]
    fn meta_filter_kind_selection_builds_or_filters() {
        let mut m = MetaFilter::default();
        assert!(!m.is_active());
        assert!(m.to_filters(0).is_empty());

        m.set_kind("note", true);
        m.set_kind("bookmark", true);
        assert!(m.is_active());
        assert_eq!(m.selected_kinds(), Some(vec!["note", "bookmark"]));
        let filters = m.to_filters(0);
        assert_eq!(
            filters,
            vec![
                SearchFilter::Kind("note".into()),
                SearchFilter::Kind("bookmark".into())
            ]
        );
        assert!(m.summary().contains("类型 "));

        m.set_kind("unknown", true);
        assert_eq!(m.selected_kinds(), Some(vec!["note", "bookmark"]));
        assert!(!m.kind_enabled("unknown"));
        m.set_kind("note", false);
        m.set_kind("bookmark", false);
        assert!(!m.is_active());
        assert!(m.to_filters(0).is_empty());
    }

    #[test]
    fn duplicate_relation_filter_is_active_and_emits_one_filter() {
        let mut m = MetaFilter::default();
        assert!(!m.is_active());
        assert!(m.to_filters(0).is_empty());
        m.has_duplicates = true;
        assert!(m.is_active());
        assert_eq!(m.to_filters(0), vec![SearchFilter::HasDuplicates]);
        assert_eq!(m.summary(), "有重复");
        m.clear();
        assert!(!m.is_active());
        assert_eq!(m.summary(), "");
    }

    #[test]
    fn note_relation_filter_is_active_and_emits_one_filter() {
        let mut m = MetaFilter::default();
        assert!(!m.is_active());
        assert!(m.to_filters(0).is_empty());
        m.has_notes = true;
        assert!(m.is_active());
        assert_eq!(m.to_filters(0), vec![SearchFilter::HasNotes]);
        assert_eq!(m.summary(), "有笔记");
        m.clear();
        assert!(!m.is_active());
        assert_eq!(m.summary(), "");
    }

    #[test]
    fn collection_relation_filter_is_active_and_emits_one_filter() {
        let mut m = MetaFilter::default();
        assert!(!m.is_active());
        assert!(m.to_filters(0).is_empty());
        m.in_any_collection = true;
        assert!(m.is_active());
        assert_eq!(m.to_filters(0), vec![SearchFilter::InAnyCollection]);
        assert_eq!(m.summary(), "在收藏");
        m.clear();
        assert!(!m.is_active());
        assert_eq!(m.summary(), "");
    }

    #[test]
    fn content_source_filters_are_active_and_emit_exact_tags() {
        let mut m = MetaFilter::default();
        assert!(!m.is_active());
        assert!(m.to_filters(0).is_empty());

        m.has_ocr = true;
        assert!(m.is_active());
        assert_eq!(m.to_filters(0), vec![SearchFilter::HasOcr]);
        assert_eq!(m.summary(), "OCR");

        m.has_ocr = false;
        m.has_asr = true;
        assert_eq!(m.to_filters(0), vec![SearchFilter::HasAsr]);
        assert_eq!(m.summary(), "ASR");

        m.has_asr = false;
        m.has_image_semantic = true;
        assert_eq!(m.to_filters(0), vec![SearchFilter::HasImageSemantic]);
        assert_eq!(m.summary(), "图像语义");

        m.has_ocr = true;
        m.has_asr = true;
        assert_eq!(
            m.to_filters(0),
            vec![
                SearchFilter::HasOcr,
                SearchFilter::HasAsr,
                SearchFilter::HasImageSemantic
            ]
        );
        assert_eq!(m.summary(), "OCR · ASR · 图像语义");
        m.clear();
        assert!(!m.is_active());
        assert!(m.to_filters(0).is_empty());
        assert_eq!(m.summary(), "");
    }

    #[test]
    fn path_prefix_alone_is_active_and_emits_a_directory_filter() {
        let m = MetaFilter {
            path_prefix: Some("D:/Pictures/上海野生动物园".into()),
            ..Default::default()
        };
        assert!(m.is_active());
        let f = m.to_filters(1_700_000_000_000);
        assert_eq!(
            f,
            vec![SearchFilter::PathPrefix(
                "D:/Pictures/上海野生动物园".into()
            )]
        );
        // A bare drive root yields the drive letter as its chip label.
        let root = MetaFilter {
            path_prefix: Some("D:/".into()),
            ..Default::default()
        };
        assert!(root.summary().contains("目录 D:"), "{}", root.summary());
        assert!(!MetaFilter::default().is_active());
    }

    #[test]
    fn path_exclude_alone_is_active_and_emits_a_not_directory_filter() {
        let m = MetaFilter {
            path_exclude: Some("D:/Pictures/private".into()),
            ..Default::default()
        };
        assert!(m.is_active());
        assert_eq!(
            m.to_filters(0),
            vec![SearchFilter::NotPathPrefix("D:/Pictures/private".into())]
        );
        assert!(m.summary().contains("排除 private"), "{}", m.summary());
    }

    #[test]
    fn custom_time_range_builds_mtime_filters_and_summary() {
        let mut m = MetaFilter {
            time: TimePreset::Custom,
            time_start_ms: Some(1_700_000_000_000),
            time_end_ms: Some(1_700_100_000_000),
            ..Default::default()
        };
        assert!(m.is_active());
        let f = m.to_filters(1_700_000_000_000);
        assert!(f.contains(&SearchFilter::MTimeStart(1_700_000_000_000)));
        assert!(f.contains(&SearchFilter::MTimeEnd(1_700_100_000_000)));
        assert!(m.summary().contains("~"), "{}", m.summary());
        // Presets never emit the explicit range; Custom never auto-windows.
        m.time = TimePreset::Today;
        let f = m.to_filters(1_700_000_000_000);
        assert!(!f.iter().any(|x| matches!(x, SearchFilter::MTimeEnd(_))));
        assert!(TimePreset::Custom.window_start(1_700_000_000_000).is_none());
        // Clearing resets the explicit range too.
        m.clear();
        assert_eq!(m.time, TimePreset::All);
        assert!(m.time_start_ms.is_none() && m.time_end_ms.is_none());
        assert!(!m.is_active());
    }

    #[test]
    fn parse_date_ms_handles_days_inclusive_edges_and_garbage() {
        // Start edge = that day's local midnight.
        let start = parse_date_ms("2026-09-30", false).expect("valid start");
        let end = parse_date_ms("2026-09-30", true).expect("valid end");
        assert!(start < end);
        // The inclusive end sits inside the following calendar day.
        use chrono::{Datelike, Local, TimeZone, Timelike};
        let start_dt = Local.timestamp_millis_opt(start).single().unwrap();
        let end_dt = Local.timestamp_millis_opt(end).single().unwrap();
        assert_eq!(start_dt.day(), 30);
        // The inclusive end is the last millisecond of the same calendar day.
        assert_eq!((end_dt.month(), end_dt.day()), (9, 30));
        assert_eq!(
            (end_dt.hour(), end_dt.minute(), end_dt.second()),
            (23, 59, 59)
        );
        // A whole-day range covers less than 48h and more than 23h.
        assert!(end - start <= 48 * 3600 * 1000);
        assert!(end - start > 23 * 3600 * 1000);
        // Malformed inputs are rejected, never panicking.
        assert!(parse_date_ms("", false).is_none());
        assert!(parse_date_ms("  ", true).is_none());
        assert!(parse_date_ms("2026-13-01", false).is_none());
        assert!(parse_date_ms("2026-09-30 12:00", false).is_none());
        assert!(parse_date_ms("not a date", false).is_none());
    }
}
