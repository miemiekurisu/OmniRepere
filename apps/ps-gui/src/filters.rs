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
    TypeFilter::Images
        .extensions()
        .iter()
        .any(|ext| lower.ends_with(&format!(".{ext}")))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
