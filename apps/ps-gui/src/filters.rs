//! TypeFilter — the unified result stream's type chips (GUI authority doc
//! §10/§23: one mixed list, type buttons are filters, default "全部").
//!
//! Pure mapping from a user-facing chip to backend extension filters
//! (`SearchFilter::Extension`, OR within a filter set). Fully unit-tested.

use ps_ipc::SearchFilter;

/// User-facing type chip on the unified stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
}
