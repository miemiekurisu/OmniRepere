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

/// One aggregated business-entity row (Batch 4C-v2): the density of
/// evidence across every file bound to a Book or Movie.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityAggregate {
    /// Business-plane row id (SQLite authority; opaque to search).
    pub entity_id: u64,
    /// Display title supplied by the projector closure.
    pub title: String,
    /// Sum of member hit scores — density semantics: many strong members
    /// beat one (complements the directory view's max semantics).
    pub score: f64,
    /// Number of member hits aggregated.
    pub file_count: u32,
    /// Strongest member hit, for evidence display.
    pub best_hit: Option<(String, f64)>,
}

/// Aggregate hits by owning business entity. `projector` answers "which
/// entity owns this path" (injected by the BusinessProjector bridge so the
/// engine keeps zero ps-business coupling, doc §18). Unbound paths are
/// skipped; output sorted by score desc, tie-break entity_id asc, capped.
pub fn aggregate_by_entity(
    hits: &[(String, f64)],
    projector: &mut dyn FnMut(&str) -> Option<(u64, String)>,
    max_entities: usize,
) -> Vec<EntityAggregate> {
    if max_entities == 0 || hits.is_empty() {
        return Vec::new();
    }
    struct Acc {
        score: f64,
        file_count: u32,
        best: Option<(String, f64)>,
        title: String,
    }
    let mut entities: HashMap<u64, Acc> = HashMap::new();
    for (path, score) in hits {
        let Some((entity_id, title)) = projector(path) else {
            continue;
        };
        let entry = entities.entry(entity_id).or_insert(Acc {
            score: 0.0,
            file_count: 0,
            best: None,
            title,
        });
        entry.score += *score;
        entry.file_count = entry.file_count.saturating_add(1);
        match &entry.best {
            Some((_, best_score)) if *best_score >= *score => {}
            _ => entry.best = Some((path.clone(), *score)),
        }
    }
    let mut rows: Vec<EntityAggregate> = entities
        .into_iter()
        .map(|(entity_id, acc)| EntityAggregate {
            entity_id,
            title: acc.title,
            score: acc.score,
            file_count: acc.file_count,
            best_hit: acc.best,
        })
        .collect();
    rows.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.entity_id.cmp(&b.entity_id))
    });
    rows.truncate(max_entities);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, score: f64) -> (String, f64) {
        (path.to_owned(), score)
    }

    fn entity(id: u64, title: &str) -> impl FnMut(&str) -> Option<(u64, String)> + '_ {
        move |_path| Some((id, title.to_owned()))
    }

    #[test]
    fn entity_empty_hits_or_zero_cap_returns_empty() {
        let mut projector = entity(1, "x");
        assert!(aggregate_by_entity(&[], &mut projector, 10).is_empty());
        let hits = [row("/a", 1.0)];
        assert!(aggregate_by_entity(&hits, &mut projector, 0).is_empty());
    }

    #[test]
    fn entity_unbound_paths_are_skipped() {
        let hits = [row("/a", 0.9), row("/b", 0.5)];
        let mut projector = |p: &str| (p == "/a").then(|| (1u64, "only-a".to_owned()));
        let rows = aggregate_by_entity(&hits, &mut projector, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].entity_id, 1);
        assert_eq!(rows[0].file_count, 1);
        assert_eq!(rows[0].best_hit, Some(("/a".to_owned(), 0.9)));
    }

    #[test]
    fn entity_density_sums_scores_and_tracks_best() {
        let hits = [row("/a", 0.3), row("/b", 0.9), row("/c", 0.5)];
        let mut projector = |p: &str| {
            // /a and /c -> entity 1, /b -> entity 2.
            match p {
                "/a" | "/c" => Some((1, "e1".to_owned())),
                "/b" => Some((2, "e2".to_owned())),
                _ => None,
            }
        };
        let rows = aggregate_by_entity(&hits, &mut projector, 10);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].entity_id, 2,
            "single 0.9 beats summed 0.8? sum wins"
        );
        // Density semantics: entity 1 sums to 0.8 < 0.9 — entity 2 first.
        assert_eq!(rows[0].score, 0.9);
        assert_eq!(rows[1].entity_id, 1);
        assert!((rows[1].score - 0.8).abs() < 1e-9);
        assert_eq!(rows[1].file_count, 2);
        assert_eq!(rows[1].best_hit, Some(("/c".to_owned(), 0.5)));
    }

    #[test]
    fn entity_cap_bounds_and_tie_breaks_by_id() {
        let hits = [row("/a", 0.5), row("/b", 0.5)];
        let mut projector = |p: &str| match p {
            "/b" => Some((2, "e2".to_owned())),
            _ => Some((1, "e1".to_owned())),
        };
        let rows = aggregate_by_entity(&hits, &mut projector, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].entity_id, 1, "tie broken by lower entity id");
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
