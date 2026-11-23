//! Folder-level fold for path-only matches.
//!
//! The lexical index stores the FULL display path in `LexicalField::Path`, so
//! an ancestor folder name admits every file below it: searching "电影" lists
//! thousands of unrelated files that merely live in a folder called "电影".
//! Everything's "match path" mode
//! (<https://voidtools.com/en-us/support/everything/search_syntax/>) has the
//! same failure mode; Listary v7
//! (<https://help.listary.com/advanced-search-syntax>) instead answers a bare
//! word with a distinct folder result. This module adopts the Listary shape:
//! a file whose ONLY matched field is the path is folded into one synthetic
//! folder row per matched directory, ranked by the best child score so the
//! overall ordering is unchanged, and rendered with a folder icon by the GUI.
//!
//! Bounds (AGENTS.md section 1): the ancestor walk is capped at
//! `MAX_FOLDER_DEPTH`, the query is capped at `MAX_FOLDER_LEAVES` AND leaves
//! with `MAX_FOLDER_LEAF_TOKENS` tokens each, and the fold runs over the
//! already-bounded fetch window -- it never issues I/O and never allocates
//! proportional to the index.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ps_ipc::{MatchEvidence, SearchHit, evidence_kind};
use ps_search::memory_backend::{name_path_term_match_with_terms, tokenize};
use ps_search::{QueryExpr, parse_query};

/// High-bits band marking a synthetic folder row in ObjectId space. The low
/// 32 bits carry a path hash so one directory always maps to one id; the
/// "Fold" spelling cannot collide with the note/bookmark/collection/schedule/
/// setting bands.
pub const FOLDER_ID_PREFIX: u64 = 0x466F_6C64_0000_0000; // "Fold"

/// Bounded ancestor walk: a hostile or pathological path can never make the
/// folder fold walk further than this.
const MAX_FOLDER_DEPTH: usize = 64;
/// Bounded AND leaves: each leaf costs one component tokenization per
/// ancestor, so the fold stops accepting more work past this count.
const MAX_FOLDER_LEAVES: usize = 8;
/// Bounded tokens per leaf (mirrors the lexical query envelope).
const MAX_FOLDER_LEAF_TOKENS: usize = 32;

/// Stable synthetic ObjectId for a directory row.
#[must_use]
pub fn folder_object_id(dir: &Path) -> u64 {
    FOLDER_ID_PREFIX | (crate::path_object_id(dir) & 0x0000_0000_FFFF_FFFF)
}

/// The AND leaves of `query`, tokenized and lowercased, when the query has a
/// folder-foldable shape: one bare term, or an implicit/explicit AND whose
/// children are all bare terms. Phrases, OR and negation are rejected -- a
/// folder row would have to claim a semantics the lexical plane does not have
/// for those shapes, and a silently-wrong row is worse than no row.
#[must_use]
pub fn folder_query_leaves(query: &str) -> Option<Vec<Vec<String>>> {
    let parsed = parse_query(query, true).ok()?;
    let expr = parsed.expr?;
    let mut raw: Vec<&str> = Vec::new();
    match &expr {
        QueryExpr::Term(text) => raw.push(text),
        QueryExpr::And { children, .. } => {
            for child in children {
                match child {
                    QueryExpr::Term(text) => raw.push(text),
                    QueryExpr::Phrase(_)
                    | QueryExpr::And { .. }
                    | QueryExpr::Or(_)
                    | QueryExpr::Not(_) => {
                        return None;
                    }
                }
            }
        }
        QueryExpr::Phrase(_) | QueryExpr::Or(_) | QueryExpr::Not(_) => return None,
    }
    if raw.is_empty() || raw.len() > MAX_FOLDER_LEAVES {
        return None;
    }
    let mut leaves = Vec::with_capacity(raw.len());
    for text in raw {
        let tokens = tokenize(&ps_text::fold_str(text));
        if tokens.is_empty() || tokens.len() > MAX_FOLDER_LEAF_TOKENS {
            return None;
        }
        leaves.push(tokens);
    }
    Some(leaves)
}

/// True when one folded directory component satisfies one query leaf,
/// using exactly the backend's Name/Path substring rule so a folder row can
/// never appear for a component the lexical plane would not have matched.
///
/// `component_lower` must already be [`ps_text::fold_str`]-ed by the caller;
/// folding is 1:1 for the CJK/simplified forms this module sees, so byte-based
/// name/path spans stay aligned.
#[must_use]
pub fn component_matches_leaf(component_lower: &str, leaf_tokens: &[String]) -> bool {
    let component_tokens = tokenize(component_lower);
    if component_tokens.len() > MAX_FOLDER_LEAF_TOKENS {
        return false;
    }
    // Contract of `name_path_term_match_with_terms`: arg 2 is the QUERY
    // tokens, arg 3 is `tokenize(text_lower)` of the candidate component.
    name_path_term_match_with_terms(component_lower, leaf_tokens, &component_tokens)
}

/// The deepest ancestor component that matched, when EVERY leaf is satisfied
/// by some ancestor component (leaves may hit different components, mirroring
/// the AND the lexical plane applied). `None` means the path itself carries
/// no folder worth reporting and the file row must be kept as-is.
#[must_use]
pub fn matched_ancestor(path: &Path, leaves: &[Vec<String>]) -> Option<(PathBuf, String)> {
    if leaves.is_empty() || path.as_os_str().is_empty() {
        return None;
    }
    let mut satisfied = vec![false; leaves.len()];
    // `ancestors()` yields nearest-first, so the first hit is the deepest
    // matched component -- the most specific folder the user meant.
    let mut best: Option<(PathBuf, String)> = None;
    for ancestor in path.ancestors().skip(1).take(MAX_FOLDER_DEPTH) {
        let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) else {
            // A volume root (`C:\\`, `/`) has no component name to match and
            // must never become a folder row.
            continue;
        };
        let lower = ps_text::fold_str(name);
        let mut matched = false;
        for (index, leaf) in leaves.iter().enumerate() {
            if component_matches_leaf(&lower, leaf) {
                satisfied[index] = true;
                matched = true;
            }
        }
        if matched && best.is_none() {
            best = Some((ancestor.to_path_buf(), name.to_owned()));
        }
    }
    if !satisfied.iter().all(|hit| *hit) {
        return None;
    }
    best
}

/// Display projection of a directory: exactly one trailing separator, so the
/// GUI's `IsDirectoryHit` (which tests the trailing separator as well as the
/// kind) recognises the row even on a volume root that already ends with one.
#[must_use]
fn folder_display_path(dir: &Path) -> String {
    let mut text = dir.to_string_lossy().into_owned();
    if !text.ends_with('\\') && !text.ends_with('/') {
        text.push(std::path::MAIN_SEPARATOR);
    }
    text
}

/// Folds path-only file rows into synthetic folder rows, one per matched
/// directory, scored by the best child so the ranking order is preserved.
///
/// Only rows whose primary evidence is `Path` are folded: a file that matched
/// its own name/extension/body/OCR/section is a genuine file hit and stays a
/// file row. `requested == 0` yields nothing (the caller asked for no rows);
/// rows that do not fold are returned untouched, in their original order.
#[must_use]
pub fn fold_path_only_hits(hits: Vec<SearchHit>, query: &str, requested: usize) -> Vec<SearchHit> {
    if requested == 0 {
        return Vec::new();
    }
    let Some(leaves) = folder_query_leaves(query) else {
        return hits;
    };
    // A one-hanzi query folds only folders whose name is a STRONG topic
    // label. `...小母狗` tokenizes to `狗`, so the lexical plane admits it,
    // but the occurrence is the denylisted `母狗` compound; folding it would
    // hand it the folder-first partition and bury the real
    // `偶们家可爱的狗狗~` directory (UAT 2026-11-19). The same applies to
    // long marketing titles (`冷艳女友系长腿小猫咪CD「猫乐多」...`,
    // `猫七工作室`): they are shelf names, not the thing itself. Filtering
    // here keeps the child file rows, which `rerank` then demotes, instead of
    // inventing a folder row the rerank never sees.
    let single_cjk = crate::rerank::single_cjk_char(query);
    let mut out: Vec<SearchHit> = Vec::with_capacity(hits.len());
    let mut slots: HashMap<PathBuf, usize> = HashMap::new();
    for hit in hits {
        let foldable = hit.kind == "file"
            && !hit.path.is_empty()
            && hit
                .evidence
                .as_ref()
                .is_some_and(|evidence| evidence.kind == evidence_kind::PATH);
        if !foldable {
            out.push(hit);
            continue;
        }
        let Some((dir, name)) = matched_ancestor(Path::new(&hit.path), &leaves) else {
            out.push(hit);
            continue;
        };
        if single_cjk.is_some_and(|ch| !crate::rerank::single_cjk_name_is_strong(&name, ch)) {
            out.push(hit);
            continue;
        }
        if let Some(slot) = slots.get(&dir).copied() {
            // The best child score keeps the folder row where the strongest
            // of its files would have ranked.
            if hit.score > out[slot].score {
                out[slot].score = hit.score;
            }
            continue;
        }
        slots.insert(dir.clone(), out.len());
        out.push(SearchHit {
            object_id: folder_object_id(&dir),
            score: hit.score,
            kind: "folder".to_owned(),
            name,
            path: folder_display_path(&dir),
            duplicates: 0,
            group_token: None,
            duplicate_sample: Vec::new(),
            evidence: Some(MatchEvidence {
                kind: evidence_kind::FOLDER.to_owned(),
                ..Default::default()
            }),
            indexed_size: None,
            indexed_mtime_ms: None,
            similar: 0,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(text: &str) -> Vec<String> {
        tokenize(text)
    }

    fn leaf(text: &str) -> Vec<String> {
        tokenize(&ps_text::fold_str(text))
    }

    fn hits(rows: &[(&str, f64)]) -> Vec<SearchHit> {
        rows.iter()
            .map(|(path, score)| SearchHit {
                object_id: crate::path_object_id(Path::new(path)),
                score: *score,
                kind: "file".to_owned(),
                name: "file.txt".to_owned(),
                path: (*path).to_owned(),
                evidence: Some(MatchEvidence {
                    kind: evidence_kind::PATH.to_owned(),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn folder_object_id_is_stable_and_banded() {
        let one = folder_object_id(Path::new("/lib/电影"));
        assert_eq!(one, folder_object_id(Path::new("/lib/电影")));
        assert_ne!(one, folder_object_id(Path::new("/lib/其他")));
        assert_eq!(one & FOLDER_ID_PREFIX, FOLDER_ID_PREFIX);
        assert_eq!(one & 0xFFFF_FFFF_0000_0000, FOLDER_ID_PREFIX);
        assert_eq!(
            one & 0x0000_0000_FFFF_FFFF,
            crate::path_object_id(Path::new("/lib/电影")) & 0x0000_0000_FFFF_FFFF
        );
    }

    #[test]
    fn folder_object_id_never_matches_file_bands() {
        for dir in ["/a", "/b", "/lib/电影", "/x/y/z"] {
            let id = folder_object_id(Path::new(dir));
            assert_eq!(id & FOLDER_ID_PREFIX, FOLDER_ID_PREFIX, "{dir}");
        }
    }

    #[test]
    fn folder_query_leaves_accepts_single_and_multi_term() {
        assert_eq!(folder_query_leaves("电影"), Some(vec![leaf("电影")]));
        assert_eq!(
            folder_query_leaves("电影 korea"),
            Some(vec![leaf("电影"), leaf("korea")])
        );
        assert_eq!(
            folder_query_leaves("IMG-2024"),
            Some(vec![tokens("img-2024")])
        );
    }

    #[test]
    fn folder_query_leaves_rejects_other_shapes() {
        assert_eq!(folder_query_leaves(""), None);
        assert_eq!(folder_query_leaves("\"电影 海报\""), None);
        assert_eq!(folder_query_leaves("电影|海报"), None);
        assert_eq!(folder_query_leaves("电影 -海报"), None);
        assert_eq!(folder_query_leaves("<>"), None);
    }

    #[test]
    fn folder_query_leaves_bounds_leaf_count() {
        let ok = ["a", "b", "c", "d", "e", "f", "g", "h"].join(" ");
        assert!(folder_query_leaves(&ok).is_some());
        let too_many = ["a", "b", "c", "d", "e", "f", "g", "h", "i"].join(" ");
        assert_eq!(folder_query_leaves(&too_many), None);
    }

    #[test]
    fn single_char_term_never_folds() {
        // A one-character term is below MIN_NGRAM for the substring flank, so
        // it can never match a folder component: the query parses, the fold
        // finds nothing and the file rows survive untouched.
        assert_eq!(folder_query_leaves("a"), Some(vec![vec!["a".to_owned()]]));
        let input = hits(&[("/lib/电影/a.txt", 1.0)]);
        assert_eq!(fold_path_only_hits(input.clone(), "a", 10), input);
    }

    #[test]
    fn component_matches_leaf_follows_backend_rule() {
        assert!(component_matches_leaf("电影", &leaf("电影")));
        assert!(!component_matches_leaf("其他", &leaf("电影")));
        assert!(component_matches_leaf("korea", &leaf("korea")));
        assert!(component_matches_leaf("korea", &leaf("kore")));
        assert!(!component_matches_leaf("korea", &leaf("k")));
        assert!(!component_matches_leaf("korea", &leaf("koreankorea")));
        assert!(component_matches_leaf("电影海报", &leaf("电影 海报")));
        assert!(!component_matches_leaf("电影海报", &leaf("电影 生日")));
        assert!(component_matches_leaf("images-2024-raw", &leaf("images")));
        assert!(component_matches_leaf("12345678", &leaf("12345678")));
    }

    #[test]
    fn matched_ancestor_returns_deepest_component() {
        let path = Path::new("/lib/电影/korea/file.mp4");
        let got = matched_ancestor(path, &[leaf("电影")]).expect("folder matches");
        assert_eq!(got.0, PathBuf::from("/lib/电影"));
        assert_eq!(got.1, "电影");
        let got = matched_ancestor(path, &[leaf("电影"), leaf("korea")]).expect("both match");
        assert_eq!(got.0, PathBuf::from("/lib/电影/korea"));
        assert_eq!(got.1, "korea");
    }

    #[test]
    fn matched_ancestor_requires_every_leaf() {
        let path = Path::new("/lib/电影/korea/file.mp4");
        assert_eq!(matched_ancestor(path, &[leaf("电影"), leaf("生日")]), None);
        assert_eq!(matched_ancestor(path, &[]), None);
    }

    #[test]
    fn matched_ancestor_does_not_match_a_shallower_sibling() {
        // "library" matches the root component, but "lib" alone must not make
        // a nested folder row appear from an unrelated parent.
        let path = Path::new("/library/电影/file.mp4");
        let got = matched_ancestor(path, &[leaf("lib")]).expect("substring of library");
        assert_eq!(got.0, PathBuf::from("/library"));
        assert_eq!(matched_ancestor(path, &[leaf("生日")]), None);
    }

    #[test]
    fn matched_ancestor_skips_volume_root() {
        assert_eq!(
            matched_ancestor(Path::new("C:\\file.txt"), &[leaf("file")]),
            None
        );
        assert_eq!(matched_ancestor(Path::new(""), &[leaf("a")]), None);
    }

    #[test]
    fn matched_ancestor_respects_depth_cap() {
        let mut path = PathBuf::from("/deep");
        for index in 0..(MAX_FOLDER_DEPTH + 2) {
            path.push(format!("x{index}"));
        }
        path.push("target.txt");
        // The matching component sits beyond the walk cap, so nothing folds.
        assert_eq!(matched_ancestor(&path, &[leaf("deep")]), None);
    }

    #[test]
    fn fold_returns_nothing_for_zero_requested() {
        assert!(fold_path_only_hits(hits(&[("/lib/电影/a.txt", 1.0)]), "电影", 0).is_empty());
    }

    #[test]
    fn fold_preserves_rows_it_cannot_place() {
        let input = hits(&[("/lib/电影/a.txt", 1.0)]);
        let out = fold_path_only_hits(input.clone(), "生日", 10);
        assert_eq!(out, input);
    }

    #[test]
    fn fold_keeps_non_path_evidence_files() {
        let mut row = hits(&[("/lib/电影/a.txt", 1.0)]).remove(0);
        row.evidence = Some(MatchEvidence {
            kind: evidence_kind::NAME.to_owned(),
            ..Default::default()
        });
        let out = fold_path_only_hits(vec![row.clone()], "电影", 10);
        assert_eq!(out, vec![row.clone()]);

        let mut vector = row;
        vector.evidence = None;
        let out = fold_path_only_hits(vec![vector.clone()], "电影", 10);
        assert_eq!(out, vec![vector]);
    }

    #[test]
    fn fold_keeps_non_file_kinds() {
        let mut row = hits(&[("/lib/电影/a.txt", 1.0)]).remove(0);
        row.kind = "note".to_owned();
        let out = fold_path_only_hits(vec![row.clone()], "电影", 10);
        assert_eq!(out, vec![row]);
    }

    #[test]
    fn fold_collapses_one_directory_into_one_row() {
        let out = fold_path_only_hits(
            hits(&[
                ("/lib/电影/a.txt", 1.0),
                ("/lib/电影/b.txt", 3.0),
                ("/lib/电影/c.txt", 2.0),
            ]),
            "电影",
            10,
        );
        assert_eq!(out.len(), 1);
        let row = &out[0];
        assert_eq!(row.kind, "folder");
        assert_eq!(row.name, "电影");
        assert_eq!(row.path, format!("/lib/电影{}", std::path::MAIN_SEPARATOR));
        assert_eq!(row.score, 3.0, "best child score wins");
        assert_eq!(row.object_id, folder_object_id(Path::new("/lib/电影")));
        assert_eq!(
            row.evidence.as_ref().map(|evidence| evidence.kind.as_str()),
            Some(evidence_kind::FOLDER)
        );
        assert_eq!(row.duplicates, 0);
        assert!(row.group_token.is_none());
        assert!(row.indexed_size.is_none());
        assert!(row.indexed_mtime_ms.is_none());
    }

    #[test]
    fn fold_separates_distinct_directories() {
        let out = fold_path_only_hits(
            hits(&[("/lib/电影/a.txt", 1.0), ("/lib/电影子集/b.txt", 2.0)]),
            "电影",
            10,
        );
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|hit| hit.kind == "folder"));
    }

    #[test]
    fn fold_keeps_unmatched_rows_beside_folders() {
        let out = fold_path_only_hits(
            hits(&[("/lib/电影/a.txt", 1.0), ("/other/c.txt", 0.5)]),
            "电影",
            10,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].kind, "folder");
        assert_eq!(out[1].kind, "file");
        assert_eq!(out[1].path, "/other/c.txt");
    }

    #[test]
    fn fold_does_not_truncate() {
        let rows: Vec<(String, f64)> = (0..32)
            .map(|index| (format!("/lib/电影/{index}.txt"), index as f64))
            .collect();
        let input: Vec<SearchHit> = rows
            .iter()
            .map(|(path, score)| SearchHit {
                object_id: crate::path_object_id(Path::new(path)),
                score: *score,
                kind: "file".to_owned(),
                name: "file.txt".to_owned(),
                path: path.clone(),
                evidence: Some(MatchEvidence {
                    kind: evidence_kind::PATH.to_owned(),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect();
        let out = fold_path_only_hits(input, "电影", 3);
        assert_eq!(out.len(), 1, "cutting is fold_content_hits' job");
        assert_eq!(out[0].score, 31.0);
    }

    #[test]
    fn fold_ignores_empty_path_rows() {
        let mut row = hits(&[("/lib/电影/a.txt", 1.0)]).remove(0);
        row.path.clear();
        let out = fold_path_only_hits(vec![row.clone()], "电影", 10);
        assert_eq!(out, vec![row]);
    }

    #[test]
    fn folder_display_path_adds_exactly_one_separator() {
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            folder_display_path(Path::new("/lib/电影")),
            format!("/lib/电影{sep}")
        );
        assert_eq!(
            folder_display_path(Path::new(&format!("/lib/电影{sep}"))),
            format!("/lib/电影{sep}")
        );
    }

    #[test]
    fn folder_query_leaves_rejects_a_term_that_cannot_fold() {
        // A punctuation-only term has no token the lexical plane could match,
        // and a single CJK run past the token envelope would make the fold
        // tokenize without a bound. Neither may invent a folder row.
        assert_eq!(folder_query_leaves("!!!"), None);
        let long_run = "电".repeat(MAX_FOLDER_LEAF_TOKENS + 1);
        assert_eq!(folder_query_leaves(&long_run), None);
    }

    #[test]
    fn component_matches_leaf_rejects_an_over_budget_component() {
        // A component longer than the lexical envelope cannot match anything:
        // the guard returns false instead of tokenizing without a bound.
        let component = (0..=MAX_FOLDER_LEAF_TOKENS)
            .map(|_| "a")
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!component_matches_leaf(&component, &leaf("a")));
    }

    #[test]
    fn single_hanzi_fold_skips_a_denylisted_folder_compound() {
        // `小母狗` satisfies the lexical `狗` token, but the occurrence is the
        // denylisted adult compound. Folding it would create a folder row the
        // single-hanzi rerank never sees, and the folder-first partition
        // would put it above a real dog directory.
        let out = fold_path_only_hits(hits(&[("/lib/085-推特女神小母狗/a.mp4", 9.0)]), "狗", 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "file", "no folder row for compound debris");
    }

    #[test]
    fn single_hanzi_fold_keeps_a_real_dog_folder() {
        let out = fold_path_only_hits(hits(&[("/lib/偶们家可爱的狗狗~/a.jpg", 1.0)]), "狗", 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "folder");
        assert_eq!(out[0].name, "偶们家可爱的狗狗~");
    }

    #[test]
    fn single_hanzi_fold_skips_a_long_marketing_folder() {
        // A marketing shelf name mentions the character but is a title, not
        // the topic. Folded, it would inherit the folder-first partition and
        // outrank a real cat photo caption (UAT 2026-11-19 `猫` probe).
        let out = fold_path_only_hits(
            hits(&[("/lib/冷艳女友系长腿小猫咪CD「猫乐多」精华小合集/a.mp4", 1.0)]),
            "猫",
            10,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "file");
    }

    #[test]
    fn multi_word_fold_ignores_the_single_hanzi_filter() {
        // The filter is single-hanzi only: `母狗` as an explicit two-character
        // query is a real query and must keep folding its folder.
        let out = fold_path_only_hits(hits(&[("/lib/小母狗/a.mp4", 1.0)]), "母狗", 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "folder");
    }
}

#[cfg(test)]
mod fold_tests {
    use super::*;

    fn leaf(text: &str) -> Vec<String> {
        tokenize(&ps_text::fold_str(text))
    }

    #[test]
    fn traditional_folder_matches_simplified_query() {
        let path = Path::new("/lib/繁體資料夾/file.mp4");
        let got = matched_ancestor(path, &[leaf("繁体资料夹")]).expect("folded folder matches");
        assert_eq!(got.1, "繁體資料夾", "display keeps the original component");
    }

    #[test]
    fn simplified_folder_matches_traditional_query() {
        let path = Path::new("/lib/繁体资料夹/file.mp4");
        let got = matched_ancestor(path, &[leaf("繁體資料夾")]).expect("folded query matches");
        assert_eq!(got.0, PathBuf::from("/lib/繁体资料夹"));
    }

    #[test]
    fn full_width_component_matches_ascii_query() {
        let folded = ps_text::fold_str("ＡＢＣ资料");
        assert!(component_matches_leaf(&folded, &leaf("abc")));
        assert!(component_matches_leaf(&folded, &leaf("ABC资料")));
    }

    #[test]
    fn folder_query_leaves_fold_every_leaf() {
        assert_eq!(
            folder_query_leaves("貓咪 臺灣"),
            Some(vec![leaf("貓咪"), leaf("臺灣")])
        );
    }
}
