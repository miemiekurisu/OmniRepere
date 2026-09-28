//! Batch 4D-v1: cheap deterministic rerank of the fused ranking
//! (doc Batch 4D: "Top-K → query-specific cheap classifier/CV → rerank").
//!
//! v1 features are handcrafted lexical-evidence signals on the display
//! name only. v2 adds the "query-specific" half: extension-intent tails
//! and contiguous CJK substring evidence, still pure rules — a learned
//! classifier stays behind the Phase 6 self-trained model gate. Pure
//! functions; the engine calls this once per fused query on the merged
//! window (bounded by fetch_k), never on raw corpus data.

#[cfg(test)]
use super::HitEvidence;
use super::MergedHit;

/// Exact token-in-name bonus, applied as a fraction of the current anchor.
const BONUS_EXACT: f64 = 0.05;
/// Prefix-of-word bonus (type-ahead style partial evidence).
const BONUS_PREFIX: f64 = 0.02;
/// Contiguous multi-char CJK run found intact in the name (v2).
const BONUS_SUBSTRING: f64 = 0.08;
/// Query carried an explicit dotted extension matching the file (v2).
/// Above BONUS_EXACT on purpose: an explicit ".pdf" tail is a stronger
/// intent signal than the word "pdf" appearing anywhere in the name.
/// (A name ending in .pdf always tokenizes "pdf" as a word, so a bonus
/// at or below exact would be unreachable.)
const BONUS_EXTENSION: f64 = 0.06;
/// Hard cap on query tokens — keeps per-hit matching work bounded
/// regardless of query length (MAX_QUERY_LEN would allow thousands).
const MAX_TOKENS: usize = 64;
/// Hard cap on name words considered per hit.
const MAX_NAME_WORDS: usize = 64;
/// Longest recognized dotted-extension tail (v2): ".tar", ".jpeg", but
/// not accidental dots inside arbitrary words.
const MAX_EXT_LEN: usize = 8;
/// Cap on contiguous CJK runs extracted per query (v2).
const MAX_SUBSTRINGS: usize = 32;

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

/// Query-specific features extracted once per query (4D-v2).
struct QueryFeatures {
    tokens: Vec<String>,
    /// Contiguous CJK runs of length >= 2, capped (e.g. "斑马线" in
    /// "找 斑马线 照片").
    substrings: Vec<String>,
    /// Lowercased dotted extension tail, when the query names one.
    extension: Option<String>,
}

/// Recognize a dotted extension tail: the text after the LAST dot, when it
/// is 1..=MAX_EXT_LEN ascii alphanumerics. A bare dot, a dot with no
/// trailing alnum, or an over-long tail is not an extension.
fn extension_of(query: &str) -> Option<String> {
    let tail = query
        .rsplit('.')
        .next()
        .filter(|t| t.len() != query.len())?;
    if tail.is_empty()
        || tail.len() > MAX_EXT_LEN
        || !tail.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(tail.to_ascii_lowercase())
}

/// Extract contiguous CJK runs of length >= 2 (capped count). Single CJK
/// chars stay handled by the per-char token path in v1.
fn cjk_substrings(query: &str) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    let mut run = String::new();
    for ch in query.chars() {
        if ch as u32 >= 0x2E80 {
            run.push(ch);
        } else {
            if run.chars().count() >= 2 && runs.len() < MAX_SUBSTRINGS {
                runs.push(std::mem::take(&mut run));
            }
            run.clear();
        }
    }
    if run.chars().count() >= 2 && runs.len() < MAX_SUBSTRINGS {
        runs.push(run);
    }
    runs
}

fn query_features(query: &str) -> QueryFeatures {
    QueryFeatures {
        tokens: tokens_of(query),
        substrings: cjk_substrings(query),
        extension: extension_of(query),
    }
}

/// Does `name` end with ".{ext}" (case-insensitive)?
fn name_has_extension(name: &str, ext: &str) -> bool {
    name.rfind('.').is_some_and(|i| {
        name[i + 1..].len() == ext.len() && name[i + 1..].eq_ignore_ascii_case(ext)
    })
}

/// Best bonus for one hit name — the strongest single signal, never the
/// sum: substring > extension > exact > prefix.
fn name_bonus(features: &QueryFeatures, name: &str) -> f64 {
    for run in &features.substrings {
        if name.contains(run.as_str()) {
            return BONUS_SUBSTRING;
        }
    }
    let mut best = 0.0f64;
    if features
        .extension
        .as_ref()
        .is_some_and(|ext| name_has_extension(name, ext))
    {
        best = BONUS_EXTENSION;
    }
    let words = tokens_of(name);
    for token in &features.tokens {
        for word in &words {
            if *word == *token {
                return BONUS_EXACT.max(best); // strongest token evidence, early-out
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
    let features = query_features(query);
    if features.tokens.is_empty() && features.extension.is_none() && features.substrings.is_empty()
    {
        return merged;
    }
    let mut merged = merged;
    for (_, (score, name, _path, vector_only, _evidence)) in merged.iter_mut() {
        if *vector_only {
            continue;
        }
        // Names are display projections and can be long; the cap bounds
        // the work per hit.
        let cut = name.char_indices().nth(MAX_NAME_WORDS * 8);
        let name_view = cut.map_or(name.as_str(), |(i, _)| &name[..i]);
        let bonus = name_bonus(&features, name_view);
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
            (
                score,
                name.to_owned(),
                format!("/p/{name}"),
                vector_only,
                HitEvidence::default(),
            ),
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
        // v2: "斑马" is a contiguous run found intact in "斑马线.png" ->
        // substring bonus (0.08), above the old single-char exact signal.
        let merged = vec![hit(1, 1.0, "斑马线.png", false)];
        let ranked = rerank_merged(merged, "斑马");
        assert!((ranked[0].1.0 - 1.08).abs() < 1e-12);
    }

    #[test]
    fn cjk_substring_beats_scattered_chars_at_equal_base() {
        // "斑马线" query: the intact-run name wins over one that only
        // shares the individual chars.
        let merged = vec![
            hit(1, 1.0, "斑马.png", false),
            hit(2, 1.0, "斑马线.png", false),
        ];
        let ranked = rerank_merged(merged, "斑马线");
        assert_eq!(ranked[0].0, 2);
        assert!((ranked[0].1.0 - 1.08).abs() < 1e-12);
        assert!((ranked[1].1.0 - 1.05).abs() < 1e-12); // scattered exact
    }

    #[test]
    fn single_cjk_char_query_keeps_v1_exact_signal() {
        let merged = vec![hit(1, 1.0, "斑马.png", false)];
        let ranked = rerank_merged(merged, "斑");
        assert!((ranked[0].1.0 - 1.05).abs() < 1e-12);
    }

    #[test]
    fn extension_intent_flips_near_equal_bases() {
        // Explicit ".pdf": the extension file must win once the base gap
        // is smaller than the intent delta (0.06 ext vs 0.05 exact).
        let merged = vec![
            hit(1, 1.0, "report.txt", false),
            hit(2, 0.995, "report.pdf", false),
        ];
        let ranked = rerank_merged(merged, "report.pdf");
        assert_eq!(ranked[0].0, 2);
        assert!((ranked[0].1.0 - 1.055).abs() < 1e-12);
        // A large base gap is NOT flipped by the small intent bonus.
        let merged = vec![
            hit(1, 1.0, "report.txt", false),
            hit(2, 0.985, "report.pdf", false),
        ];
        let ranked = rerank_merged(merged, "report.pdf");
        assert_eq!(ranked[0].0, 1);
    }

    #[test]
    fn extension_intent_beats_bare_word_match() {
        // ".pdf" tokenizes to ["pdf"] too; a name merely CONTAINING the
        // word pdf must lose to a name actually ending in .pdf.
        let merged = vec![
            hit(1, 1.0, "pdf-notes.txt", false), // exact word 0.05
            hit(2, 0.995, "报告.pdf", false),    // extension 0.06
        ];
        let ranked = rerank_merged(merged, ".pdf");
        assert_eq!(ranked[0].0, 2);
        assert!((ranked[0].1.0 - 1.055).abs() < 1e-12);
        assert!((ranked[1].1.0 - 1.05).abs() < 1e-12);
    }

    #[test]
    fn extension_classification_boundaries() {
        assert_eq!(extension_of("report.pdf").as_deref(), Some("pdf"));
        assert_eq!(extension_of("report.PDF").as_deref(), Some("pdf"));
        assert_eq!(extension_of(".pdf").as_deref(), Some("pdf"));
        assert_eq!(extension_of("archive.tar.gz").as_deref(), Some("gz"));
        assert_eq!(extension_of("no dots here"), None);
        assert_eq!(extension_of("trailing."), None); // empty tail
        assert_eq!(extension_of("."), None); // empty tail, not full-len
        assert_eq!(extension_of("a.12345678").as_deref(), Some("12345678")); // at cap
        assert_eq!(extension_of("a.123456789"), None); // over cap
        assert_eq!(extension_of("照片.测试"), None); // non-ascii tail
        assert_eq!(extension_of("a.b-c"), None); // dash breaks alnum
        assert_eq!(extension_of("a b.pdf").as_deref(), Some("pdf")); // tail after last dot
    }

    #[test]
    fn name_extension_match_is_exact_suffix() {
        assert!(name_has_extension("f.pdf", "pdf"));
        assert!(name_has_extension("f.PDF", "pdf"));
        assert!(!name_has_extension("f.pdf.txt", "pdf"));
        assert!(!name_has_extension("pdf", "pdf")); // no dot
        assert!(!name_has_extension("f.pdfx", "pdf"));
        assert!(name_has_extension(".pdf", "pdf")); // dotfile-style
    }

    #[test]
    fn cjk_substring_extraction_boundaries() {
        assert_eq!(
            cjk_substrings("找 斑马线 照片"),
            ["斑马线".to_owned(), "照片".to_owned()]
        );
        assert!(cjk_substrings("单").is_empty()); // len 1 stays token-level
        assert!(cjk_substrings("pure ascii").is_empty());
        let many = "斑马 ".repeat(100);
        // runs are separated by ascii space: each "斑马" is a run, capped.
        assert_eq!(cjk_substrings(&many).len(), MAX_SUBSTRINGS);
        assert!(cjk_substrings("a斑马线b").len() == 1);
    }

    #[test]
    fn substring_bonus_wins_over_extension_at_same_name() {
        let features = QueryFeatures {
            tokens: vec!["pdf".to_owned()],
            substrings: vec!["斑马".to_owned()],
            extension: Some("pdf".to_owned()),
        };
        // name has both the run and the ext: ladder returns the best (0.08).
        assert_eq!(name_bonus(&features, "斑马.pdf"), BONUS_SUBSTRING);
    }
}
