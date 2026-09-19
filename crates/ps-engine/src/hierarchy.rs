//! Batch 4C-v1: hierarchical aggregation over the file tree
//! (doc Batch 4C: "Book → Chapter → Chunk / Movie → Scene → Shot").
//!
//! The full batch needs chapter/scene business entities that do not exist
//! yet; v1 delivers the tree hierarchy that already exists (Root → Dir →
//! File → content chunk) as a query-side aggregate: which directories hold
//! the strongest evidence for a query. Pure functions over hit streams;
//! hard-bounded output.

use std::collections::HashMap;
use std::path::Path;

/// One aggregated directory row: strongest child evidence first.
#[derive(Debug, Clone, PartialEq)]
pub struct DirAggregate {
    /// Parent directory of the aggregated hits, as given (display
    /// projection; identity stays on object ids, doc §34).
    pub path: String,
    /// Max child score under this directory.
    pub max_score: f64,
    /// Number of child hits aggregated (bounded by the input window).
    pub hits: u32,
}

/// Aggregate `(path, score)` hits by parent directory. Score = max child
/// score (one great file beats many weak ones — mirrors how the fused
/// ranking already treats best-evidence). Output sorted by max score desc,
/// tie-break path asc, truncated to `max_dirs`.
pub fn aggregate_by_directory(hits: &[(String, f64)], max_dirs: usize) -> Vec<DirAggregate> {
    if max_dirs == 0 || hits.is_empty() {
        return Vec::new();
    }
    let mut dirs: HashMap<String, (f64, u32)> = HashMap::new();
    for (path, score) in hits {
        let parent = Path::new(path)
            .parent()
            .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
        let entry = dirs.entry(parent).or_insert((*score, 0));
        entry.0 = entry.0.max(*score);
        entry.1 = entry.1.saturating_add(1);
    }
    let mut rows: Vec<DirAggregate> = dirs
        .into_iter()
        .map(|(path, (max_score, hits))| DirAggregate {
            path,
            max_score,
            hits,
        })
        .collect();
    rows.sort_by(|a, b| {
        b.max_score
            .total_cmp(&a.max_score)
            .then_with(|| a.path.cmp(&b.path))
    });
    rows.truncate(max_dirs);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, score: f64) -> (String, f64) {
        (path.to_owned(), score)
    }

    #[test]
    fn empty_input_returns_empty() {
        assert!(aggregate_by_directory(&[], 10).is_empty());
    }

    #[test]
    fn max_dirs_zero_returns_empty() {
        let hits = [row("/a/b/f.txt", 1.0)];
        assert!(aggregate_by_directory(&hits, 0).is_empty());
    }

    #[test]
    fn single_hit_aggregates_to_parent_dir() {
        let hits = [row("/photos/2024/斑马.JPG", 0.9)];
        let rows = aggregate_by_directory(&hits, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "/photos/2024");
        assert_eq!(rows[0].max_score, 0.9);
        assert_eq!(rows[0].hits, 1);
    }

    #[test]
    fn same_dir_takes_max_and_counts() {
        let hits = [
            row("/docs/a.txt", 0.5),
            row("/docs/b.txt", 0.9),
            row("/docs/c.txt", 0.7),
        ];
        let rows = aggregate_by_directory(&hits, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].max_score, 0.9);
        assert_eq!(rows[0].hits, 3);
    }

    #[test]
    fn dirs_sorted_by_max_score_desc_then_path() {
        let hits = [
            row("/b/f.txt", 0.8),
            row("/a/f.txt", 0.8),
            row("/c/f.txt", 0.9),
        ];
        let rows = aggregate_by_directory(&hits, 10);
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, ["/c", "/a", "/b"]);
    }

    #[test]
    fn max_dirs_truncates_hard() {
        let hits: Vec<(String, f64)> = (0..10)
            .map(|i| row(&format!("/d{i}/f.txt"), 0.5 + f64::from(i) * 0.01))
            .collect();
        let rows = aggregate_by_directory(&hits, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].max_score, 0.59); // highest first
    }

    #[test]
    fn deep_nesting_aggregates_immediate_parent_only() {
        let hits = [row("/r/one/two/three/deep.txt", 1.0)];
        let rows = aggregate_by_directory(&hits, 10);
        assert_eq!(rows[0].path, "/r/one/two/three");
    }

    #[test]
    fn file_at_volume_root_has_empty_parent_projection() {
        let hits = [row("f.txt", 0.4)];
        let rows = aggregate_by_directory(&hits, 10);
        assert_eq!(rows[0].path, "");
    }

    #[test]
    fn unicode_paths_survive_roundtrip() {
        let hits = [row("/照片/二〇二四/斑马.JPG", 0.9)];
        let rows = aggregate_by_directory(&hits, 10);
        assert_eq!(rows[0].path, "/照片/二〇二四");
    }

    #[test]
    fn saturating_count_cannot_overflow() {
        let hits: Vec<(String, f64)> = (0..1000)
            .map(|i| row(&format!("/d/f{i}.txt"), 0.5))
            .collect();
        let rows = aggregate_by_directory(&hits, 1);
        assert_eq!(rows[0].hits, 1000);
    }
}
