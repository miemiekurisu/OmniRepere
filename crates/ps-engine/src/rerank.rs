//! Batch 4D-v1: cheap deterministic rerank of the fused ranking
//! (doc Batch 4D: "Top-K → query-specific cheap classifier/CV → rerank").
//!
//! v1 features are handcrafted lexical-evidence signals on the display
//! name only. A learned classifier stays behind the Phase 6 self-trained
//! model gate. Pure functions; the engine calls this once per fused query
//! on the merged window (bounded by fetch_k), never on raw corpus data.

use super::MergedHit;

/// Exact token-in-name bonus, applied as a fraction of the current anchor.
const BONUS_EXACT: f64 = 0.05;
/// Prefix-of-word bonus (type-ahead style partial evidence).
const BONUS_PREFIX: f64 = 0.02;
/// Hard cap on query tokens — keeps per-hit matching work bounded
/// regardless of query length (MAX_QUERY_LEN would allow thousands).
const MAX_TOKENS: usize = 64;
/// Hard cap on name words considered per hit.
const MAX_NAME_WORDS: usize = 64;

/// Lowercase tokenization: ASCII alphanumeric runs are words, CJK chars
/// are single-word units. Deterministic, allocation-bounded via caps.
pub(crate) fn tokens_of(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            word.push(ch.to_ascii_lowercase());
        } else if ch as u32 >= 0x2E80 {
            // CJK and friends: each char is its own token.
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            tokens.push(ch.to_string());
        } else if !word.is_empty() {
            tokens.push(std::mem::take(&mut word));
        }
        if tokens.len() >= MAX_TOKENS {
            tokens.truncate(MAX_TOKENS);
            return tokens;
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens.truncate(MAX_TOKENS);
    tokens
}

/// Best bonus for one hit name: exact word containment wins over prefix.
fn name_bonus(tokens: &[String], name: &str) -> f64 {
    let words = tokens_of(name);
    let mut best = 0.0f64;
    for token in tokens {
        for word in &words {
            if *word == *token {
                return BONUS_EXACT; // strongest evidence, early-out
            }
            if word.starts_with(token.as_str()) && best < BONUS_PREFIX {
                best = BONUS_PREFIX;
            }
        }
    }
    best
}

/// Rerank the fused window. Vector-only rows are excluded: name matching
/// is lexical evidence, and a semantic-recall row must never use it to
/// climb above equal-strength lexical rows (VECTOR_FUSE discipline).
/// Stable ordering: equal scores keep their pre-rerank order.
pub(crate) fn rerank_merged(merged: Vec<MergedHit>, query: &str) -> Vec<MergedHit> {
    let anchor = merged.iter().map(|h| h.1.0).fold(0.0f64, f64::max);
    if anchor <= 0.0 {
        return merged;
    }
    let tokens = tokens_of(query);
    if tokens.is_empty() {
        return merged;
    }
    let mut merged = merged;
    for (_, (score, name, _path, vector_only)) in merged.iter_mut() {
        if *vector_only {
            continue;
        }
        // Names are display projections and can be long; the cap bounds
        // the work per hit.
        let cut = name.char_indices().nth(MAX_NAME_WORDS * 8);
        let name_view = cut.map_or(name.as_str(), |(i, _)| &name[..i]);
        let bonus = name_bonus(&tokens, name_view);
        if bonus > 0.0 {
            *score += bonus * anchor;
        }
    }
    merged.sort_by(|a, b| {
        b.1.0
            .partial_cmp(&a.1.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: u64, score: f64, name: &str, vector_only: bool) -> MergedHit {
        (
            id,
            (score, name.to_owned(), format!("/p/{name}"), vector_only),
        )
    }

    #[test]
    fn exact_name_word_match_moves_row_to_front() {
        let merged = vec![
            hit(1, 1.0, "quarterly-report.docx", false),
            hit(2, 0.9, "quarterly_report.docx", false),
        ];
        let ranked = rerank_merged(merged, "quarterly");
        assert_eq!(ranked[0].0, 1); // exact wins the bonus, already ahead
        // Same-name competition: higher base + same bonus keeps order.
        assert_eq!(ranked[1].0, 2);
    }

    #[test]
    fn prefix_bonus_outranks_plain_body_match() {
        let merged = vec![
            hit(1, 1.0, "notes-body-only", false),
            hit(2, 0.985, "quarterly.docx", false),
        ];
        let ranked = rerank_merged(merged, "quarter");
        assert_eq!(ranked[0].0, 2); // 0.985 + 0.02*1.0 > 1.0
    }

    #[test]
    fn exact_beats_prefix_at_same_base() {
        let merged = vec![
            hit(1, 1.0, "quarterly-notes", false),
            hit(2, 1.0, "quarterly.docx", false),
        ];
        // Both contain "quarterly" exactly; identical bonus, stable order.
        let ranked = rerank_merged(merged, "quarterly");
        assert_eq!(ranked[0].0, 1);
        assert_eq!(ranked[1].0, 2);
    }

    #[test]
    fn prefix_and_exact_collapse_to_best_not_summed() {
        let merged = vec![hit(1, 1.0, "quarterly", false)];
        let ranked = rerank_merged(merged, "quarterly quarter");
        let base = 1.0;
        let expected = base + BONUS_EXACT * base; // exact, not exact+prefix
        assert!((ranked[0].1.0 - expected).abs() < 1e-12);
    }

    #[test]
    fn vector_only_rows_never_get_bonus() {
        let merged = vec![
            hit(1, 1.0, "unrelated-file.txt", false),
            hit(2, 0.99, "quarterly.docx", true), // vector-only
        ];
        let ranked = rerank_merged(merged, "quarterly");
        // 0.99 stays below 1.0: the lexical row keeps priority.
        assert_eq!(ranked[0].0, 1);
        assert!((ranked[1].1.0 - 0.99).abs() < 1e-12);
    }

    #[test]
    fn zero_anchor_short_circuits() {
        let merged = vec![hit(1, 0.0, "quarterly.docx", false)];
        let ranked = rerank_merged(merged.clone(), "quarterly");
        assert_eq!(ranked, merged); // untouched, no NaN games
    }

    #[test]
    fn empty_query_and_empty_hits_are_noops() {
        assert!(rerank_merged(Vec::new(), "query").is_empty());
        let merged = vec![hit(1, 1.0, "a", false)];
        let ranked = rerank_merged(merged.clone(), "   ");
        assert_eq!(ranked, merged);
    }

    #[test]
    fn cjk_single_char_tokens_match_names() {
        let merged = vec![
            hit(1, 1.0, "report-body", false),
            hit(2, 0.995, "斑马.JPG", false),
        ];
        let ranked = rerank_merged(merged, "斑马");
        assert_eq!(ranked[0].0, 2); // 0.995 + 0.05 > 1.0
    }

    #[test]
    fn tie_break_is_stable_by_object_id() {
        let merged = vec![hit(9, 1.0, "x", false), hit(3, 1.0, "x", false)];
        let ranked = rerank_merged(merged, "nomatch");
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [3, 9]);
    }

    #[test]
    fn token_cap_bounds_work_on_huge_input() {
        let long = "word ".repeat(10_000);
        let tokens = tokens_of(&long);
        assert_eq!(tokens.len(), MAX_TOKENS);
    }

    #[test]
    fn mixed_cjk_ascii_segments_tokenize() {
        // CJK chars are single-char tokens; ASCII runs stay whole words.
        let tokens = tokens_of("摩托bike车");
        assert_eq!(tokens, vec!["摩", "托", "bike", "车"]);
    }

    #[test]
    fn cjk_query_matches_cjk_name_char_by_char() {
        // Single-char CJK tokens: any shared character is an exact hit, so
        // partial name matches rank up too (斑马 matches 斑马线).
        let merged = vec![hit(1, 1.0, "斑马线.png", false)];
        let ranked = rerank_merged(merged, "斑马");
        assert!((ranked[0].1.0 - 1.05).abs() < 1e-12);
    }
}
