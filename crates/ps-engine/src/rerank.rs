//! Batch 4D-v1: cheap deterministic rerank of the fused ranking
//! (doc Batch 4D: "Top-K → query-specific cheap classifier/CV → rerank").
//!
//! v1 features are handcrafted lexical-evidence signals on the display
//! name only. v2 adds the "query-specific" half: extension-intent tails
//! and contiguous CJK substring evidence, still pure rules — a learned
//! classifier stays behind the Phase 6 self-trained model gate. Pure
//! functions; the engine calls this once per fused query on the merged
//! window (bounded by fetch_k), never on raw corpus data.

use super::HitEvidence;
use super::MergedHit;
use ps_search::LexicalField;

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

/// Single-hanzi query shaping (UAT 2026-11-19).
///
/// A one-character CJK query is a launcher-style substring probe. The lexical
/// plane scores every name hit of this shape as one constant (see
/// `single_cjk_substring_query` in ps-search) and the fused base depends on
/// which plane matched, so this module alone decides the order. Rows are
/// sorted by an evidence TIER first, strongest first:
///
/// 1. `name`: the display name itself contains the character. A user who
///    names a file or folder `猫.jpg` / `狗狗~` is stating what it is, and a
///    one-hanzi query has no BM25 token weighting that could recover that
///    signal. UAT 2026-11-19: video ASR/concept noise in the caption plane
///    buried these rows below the first page.
/// 2. `caption`: a VLM caption written for this character. A single hanzi is
///    not a word token, so a caption that literally describes `猫` is strong
///    evidence, but it never outranks a file that NAMES the thing.
/// 3. `body`: OCR / ASR / document / section text matched.
/// 4. `vector`: semantic recall with no lexical field.
/// 5. `path`: only the containing folder name matched.
/// 6. `none`: no comparable evidence.
///
/// Inside a tier the row is scaled by a MULTIPLIER, not an additive bonus:
/// RRF rank steps are ~1e-4, so a small additive term cannot separate rows
/// whose fused scores already straddle dozens of rank steps. The name tier is
/// graded from name geometry:
///
/// - position: a name that opens with the character beats one that mentions
///   it halfway through (`中国资本市场...` > `...（中）...`);
/// - length: a short name is closer to "this file IS 猫.jpg";
/// - repeats: the character twice is stronger evidence than once;
/// - cleanliness: CJK chars spaced one per token (`國 産 TS系 列 ...`) are
///   rename/OCR debris, not a Chinese title.
const SINGLE_CJK_SHORT_NAME: f64 = 8.0;
const SINGLE_CJK_PATH_ONLY: f64 = 0.2;
const SINGLE_CJK_FLOOR: f64 = 0.55;
const SINGLE_CJK_SLOPE: f64 = 1.10;
/// Evidence tier: the hit's indexed body text is an image caption that the
/// VLM wrote for THIS query character. A single hanzi cannot be a word token,
/// so a caption body hit is the strongest semantic evidence a `猫` query can
/// get and must outrank folder-name debris.
const SINGLE_CJK_SEMANTIC: f64 = 0.85;
/// Evidence tier: body/OCR/section text matched, but it is not a caption
/// (document body, ASR, OCR). Real content, weaker than a targeted caption.
const SINGLE_CJK_BODY: f64 = 0.45;
/// Single-hanzi evidence tiers, strongest first. A one-hanzi query has no
/// token weighting that could compare a caption row against a name row, and
/// the fused base score depends on WHICH plane matched (a body-only row can
/// carry a larger base than a name-only row), so the multiplier below cannot
/// keep the promise in the `single_cjk_quality` comment on its own. The tier
/// is therefore the primary sort key; the fused score only orders rows
/// inside one tier.
const SINGLE_CJK_TIER_NAME: u8 = 0;
const SINGLE_CJK_TIER_CAPTION: u8 = 1;
const SINGLE_CJK_TIER_BODY: u8 = 2;
const SINGLE_CJK_TIER_VECTOR: u8 = 3;
const SINGLE_CJK_TIER_PATH: u8 = 4;
const SINGLE_CJK_TIER_NONE: u8 = 5;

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

/// The query is exactly one non-ASCII, non-whitespace character. The
/// `0x2E80` floor is the same CJK-and-neighbours boundary `tokens_of` uses,
/// so the classifier and the tokenizer agree on "one CJK unit".
pub(crate) fn single_cjk_char(query: &str) -> Option<char> {
    let mut chars = query.trim().chars();
    let ch = chars.next()?;
    if chars.next().is_some() || ch.is_ascii() || ch.is_whitespace() || (ch as u32) < 0x2E80 {
        return None;
    }
    Some(ch)
}

/// Fraction of CJK chars delimited by a real whitespace neighbour on BOTH
/// sides. A normal Chinese title has none (`复旦大学 专利...` keeps 学 next
/// to 大); space-gridded rename/OCR debris (`國 産 TS系 列 高 顔 値 ...`) is
/// almost entirely isolated. String boundaries do not count as whitespace,
/// so a one-character name stays clean.
fn fragmentation_ratio(name: &str) -> f64 {
    let mut total = 0usize;
    let mut isolated = 0usize;
    let mut previous: Option<char> = None;
    let mut chars = name.chars().peekable();
    while let Some(current) = chars.next() {
        let next = chars.peek().copied();
        if (current as u32) >= 0x2E80 {
            total += 1;
            let before = previous.is_some_and(|c| c.is_whitespace());
            let after = next.is_some_and(|c| c.is_whitespace());
            if before && after {
                isolated += 1;
            }
        }
        previous = Some(current);
    }
    if total == 0 {
        0.0
    } else {
        isolated as f64 / total as f64
    }
}

/// Quality in 0..=1 for one hit against a single-hanzi query. Pure and
/// allocation-free; callers cap the name they hand in.
fn single_cjk_quality(ch: char, name: &str, path: &str) -> f64 {
    let mut occurrences = 0usize;
    let mut first_index = None;
    for (index, candidate) in name.chars().enumerate() {
        if candidate == ch {
            occurrences += 1;
            if first_index.is_none() {
                first_index = Some(index);
            }
        }
    }
    let Some(first) = first_index else {
        return if path.contains(ch) {
            SINGLE_CJK_PATH_ONLY
        } else {
            0.0
        };
    };
    let length = name.chars().count().max(1) as f64;
    let position = 1.0 - (first as f64 / length);
    let shortness = SINGLE_CJK_SHORT_NAME / (SINGLE_CJK_SHORT_NAME + length);
    let repeats = (occurrences as f64).min(3.0) / 3.0;
    let cleanliness = 1.0 - fragmentation_ratio(name);
    (0.40 * position + 0.30 * shortness + 0.12 * repeats + 0.18 * cleanliness).clamp(0.0, 1.0)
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
    // One hanzi has its own tier grader (see `single_cjk_tier`); every
    // other
    // shape keeps the v1/v2 token ladder unchanged.
    if let Some(ch) = single_cjk_char(query) {
        return rerank_single_cjk(merged, ch);
    }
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
        let bonus = name_bonus(&features, name_view(name.as_str()));
        if bonus > 0.0 {
            *score += bonus * anchor;
        }
    }
    sort_merged(&mut merged);
    merged
}

/// Within-tier quality for a single-hanzi query. [`single_cjk_tier`]
/// decides WHICH rows lead; this grader decides how far a row rises inside
/// its own tier, from name geometry (position, length, repeats, cleanliness),
/// a fixed caption boost, or a fixed body/path weight. Before this, a caption
/// row with a clean name had quality 0.0 (no hanzi in the file name) and was
/// multiplied by the floor, which sank real `两只猫...` captions below
/// folder-name debris.
fn single_cjk_evidence_quality(ch: char, name: &str, path: &str, evidence: &HitEvidence) -> f64 {
    let geometric = single_cjk_quality(ch, name, path);
    if evidence.semantic_caption {
        return geometric.max(SINGLE_CJK_SEMANTIC);
    }
    if evidence.fields.contains(&LexicalField::Name) {
        return geometric;
    }
    // Keep the same order as `single_cjk_tier`: a row that matched both
    // body and path text is body-tier and must keep the body weight.
    if evidence.fields.iter().any(|field| {
        matches!(
            field,
            LexicalField::Body | LexicalField::Ocr | LexicalField::Section
        )
    }) {
        return SINGLE_CJK_BODY;
    }
    if evidence.fields.contains(&LexicalField::Path) {
        return if path.contains(ch) {
            SINGLE_CJK_PATH_ONLY
        } else {
            geometric
        };
    }
    geometric
}

/// Primary single-hanzi sort key: WHY the row matched, strongest first.
///
/// `name` is the display name itself; `caption` is a verified VLM caption for
/// this character; `body` is OCR/ASR/document text; `vector` is semantic
/// recall with no lexical field; `path` is only the containing folder name;
/// `none` is a row with no comparable evidence. A name hit is checked by
/// containment rather than by the matched-field tag, so a folded folder row
/// (which carries no field vector) still lands in its honest tier. A row that
/// matches BOTH a name and a caption stays in the name tier.
fn single_cjk_tier(
    ch: char,
    name: &str,
    path: &str,
    vector_only: bool,
    evidence: &HitEvidence,
) -> u8 {
    // A vector-only row carries no lexical evidence at all in production
    // (`HitEvidence::default()`), so it owns exactly one tier and may never
    // claim a caption/name/body tier even if a future merge attaches a flag.
    if vector_only {
        return SINGLE_CJK_TIER_VECTOR;
    }
    // Name before caption: a row that names the character is the strongest
    // one-hanzi evidence, while the caption plane also carries video ASR and
    // PicoDet alias noise for the same field (UAT 2026-11-19).
    if name.contains(ch) {
        return SINGLE_CJK_TIER_NAME;
    }
    if evidence.semantic_caption {
        return SINGLE_CJK_TIER_CAPTION;
    }
    if evidence.fields.iter().any(|field| {
        matches!(
            field,
            LexicalField::Body | LexicalField::Ocr | LexicalField::Section
        )
    }) {
        return SINGLE_CJK_TIER_BODY;
    }
    if evidence.fields.contains(&LexicalField::Path) || path.contains(ch) {
        return SINGLE_CJK_TIER_PATH;
    }
    SINGLE_CJK_TIER_NONE
}

/// Single-hanzi ranking: tier first (see [`single_cjk_tier`]), then the
/// multiplicative quality reweighting inside the tier (the constants above
/// explain why additive terms cannot work here).
fn rerank_single_cjk(merged: Vec<MergedHit>, ch: char) -> Vec<MergedHit> {
    let anchor = merged.iter().map(|h| h.1.0).fold(0.0f64, f64::max);
    if anchor <= 0.0 {
        return merged;
    }
    let mut rows: Vec<(u8, MergedHit)> = Vec::with_capacity(merged.len());
    for (id, (score, name, path, vector_only, evidence)) in merged {
        let tier = single_cjk_tier(
            ch,
            name_view(name.as_str()),
            path.as_str(),
            vector_only,
            &evidence,
        );
        // A vector-only row carries no lexical evidence, so the grader must
        // neither demote nor boost it with a tier it does not own.
        let score = if vector_only {
            score
        } else {
            let quality =
                single_cjk_evidence_quality(ch, name_view(name.as_str()), path.as_str(), &evidence);
            score * (SINGLE_CJK_FLOOR + SINGLE_CJK_SLOPE * quality)
        };
        rows.push((tier, (id, (score, name, path, vector_only, evidence))));
    }
    rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| {
                b.1.1
                    .0
                    .partial_cmp(&a.1.1.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.1.0.cmp(&b.1.0))
    });
    rows.into_iter().map(|row| row.1).collect()
}

/// Display names are projections and can be long; the cap bounds the work
/// per hit (MAX_NAME_WORDS words, 8 bytes each, as before).
fn name_view(name: &str) -> &str {
    let cut = name.char_indices().nth(MAX_NAME_WORDS * 8);
    cut.map_or(name, |(i, _)| &name[..i])
}

/// Score descending, then object id: deterministic for equal scores.
fn sort_merged(merged: &mut [MergedHit]) {
    merged.sort_by(|a, b| {
        b.1.0
            .partial_cmp(&a.1.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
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
    fn single_cjk_char_detection_boundaries() {
        assert_eq!(single_cjk_char("猫"), Some('猫'));
        assert_eq!(single_cjk_char("  猫  "), Some('猫')); // trimmed
        assert_eq!(single_cjk_char("猫狗"), None);
        assert_eq!(single_cjk_char("猫 狗"), None);
        assert_eq!(single_cjk_char("cat"), None);
        assert_eq!(single_cjk_char("c"), None);
        assert_eq!(single_cjk_char(""), None);
        assert_eq!(single_cjk_char("   "), None);
        assert_eq!(single_cjk_char("1"), None);
        assert_eq!(single_cjk_char("猫猫"), None);
    }

    #[test]
    fn single_cjk_char_query_rewards_name_evidence_over_body_noise() {
        // Every name hit arrives with one identical constant score from the
        // lexical plane, so only the grader decides.
        let merged = vec![
            hit(1, 1.0, "orig_dict.txt", false), // char only in the body
            hit(2, 1.0, "柚子猫.mp4", false),
        ];
        let ranked = rerank_merged(merged, "猫");
        assert_eq!(ranked[0].0, 2);
        assert_eq!(ranked[1].0, 1);
        // The body-only row is damped, never dropped (SINGLE_CJK_FLOOR).
        assert!((ranked[1].1.0 - SINGLE_CJK_FLOOR).abs() < 1e-12);
    }

    #[test]
    fn single_cjk_char_query_prefers_leading_char_in_short_name() {
        // UAT: "中" used to surface a rename-debris TS file first.
        let merged = vec![
            hit(
                1,
                1.0,
                "guochan2048.com-[原创]03母狗情趣内衣（中）（已更新） - 副本.ts",
                false,
            ),
            hit(2, 1.0, "中国资本市场的中长期动量研究.pdf", false),
        ];
        let ranked = rerank_merged(merged, "中");
        assert_eq!(ranked[0].0, 2);
    }

    #[test]
    fn single_cjk_char_query_demotes_space_gridded_names() {
        // UAT: "大" used to surface a per-char space-gridded TS name first.
        let merged = vec![
            hit(
                1,
                1.0,
                "國 産 TS系 列 高 顔 值 的 人 妖 姐 姐 在 直 播 平 台 叫 上 閨 蜜 一 起 上 演 3P互 操 大 秀.mp4",
                false,
            ),
            hit(2, 1.0, "复旦大学 专利共同申请协议.docx", false),
        ];
        let ranked = rerank_merged(merged, "大");
        assert_eq!(ranked[0].0, 2);
    }

    #[test]
    fn single_cjk_char_query_prefers_name_over_path_only() {
        let mut path_only = hit(1, 1.0, "unrelated.mp4", false);
        path_only.1.2 = "/p/猫乐多/unrelated.mp4".to_owned();
        let mut name_hit = hit(2, 1.0, "柚子猫.mp4", false);
        name_hit.1.2 = "/p/other/柚子猫.mp4".to_owned();
        let ranked = rerank_merged(vec![path_only, name_hit], "猫");
        assert_eq!(ranked[0].0, 2);
        // Path-only evidence is graded, not discarded: it keeps the
        // floor-plus-path multiplier, which sits below a name hit.
        let expected = SINGLE_CJK_FLOOR + SINGLE_CJK_SLOPE * SINGLE_CJK_PATH_ONLY;
        assert!((ranked[1].1.0 - expected).abs() < 1e-12);
        assert!(ranked[1].1.0 > 0.0 && ranked[1].1.0 < ranked[0].1.0);
    }

    #[test]
    fn single_cjk_char_query_counts_repeats() {
        let merged = vec![
            hit(1, 1.0, "猫好爽.mp4", false),
            hit(2, 1.0, "猫猫好爽.mp4", false),
        ];
        let ranked = rerank_merged(merged, "猫");
        assert_eq!(ranked[0].0, 2); // equal length/position; two hits win
    }

    #[test]
    fn single_cjk_char_query_is_bounded_and_keeps_every_row() {
        let merged = vec![
            hit(1, 1.0, "猫.txt", false),
            hit(2, 1.0, "noise.txt", false),
        ];
        let ranked = rerank_merged(merged, "猫");
        assert_eq!(ranked.len(), 2);
        // Ideal-name multiplier is SINGLE_CJK_FLOOR + SINGLE_CJK_SLOPE.
        assert!(ranked[0].1.0 > 1.0);
        assert!(ranked[0].1.0 <= SINGLE_CJK_FLOOR + SINGLE_CJK_SLOPE + 1e-12);
        assert!(ranked[1].1.0 > 0.0);
    }

    #[test]
    fn single_cjk_char_query_zero_anchor_short_circuits() {
        let merged = vec![hit(1, 0.0, "猫.txt", false)];
        let ranked = rerank_merged(merged.clone(), "猫");
        assert_eq!(ranked, merged);
    }

    #[test]
    fn single_cjk_char_query_stable_ties_for_equal_quality() {
        let merged = vec![
            hit(9, 1.0, "noise-a.txt", false),
            hit(3, 1.0, "noise-b.txt", false),
        ];
        let ranked = rerank_merged(merged, "猫");
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [3, 9]);
    }

    #[test]
    fn fragmentation_ratio_boundaries() {
        assert_eq!(fragmentation_ratio(""), 0.0);
        assert_eq!(fragmentation_ratio("猫"), 0.0);
        assert_eq!(fragmentation_ratio("猫乐多"), 0.0);
        assert_eq!(fragmentation_ratio("复旦大学 专利"), 0.0);
        assert!(fragmentation_ratio("國 産 系 列 高") > 0.5);
        assert!((fragmentation_ratio("猫 猫 猫") - 1.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn single_cjk_quality_boundaries() {
        // No evidence at all.
        assert_eq!(single_cjk_quality('猫', "report.txt", "/p/report.txt"), 0.0);
        // Path-only evidence is a fixed small quality.
        assert_eq!(
            single_cjk_quality('猫', "report.txt", "/p/猫/report.txt"),
            SINGLE_CJK_PATH_ONLY
        );
        // Ideal name saturates the top of the range.
        let best = single_cjk_quality('猫', "猫.txt", "/p/猫.txt");
        assert!((0.0..=1.0).contains(&best));
        assert!(best > 0.7);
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

    fn evidence(fields: &[LexicalField], caption: bool) -> HitEvidence {
        HitEvidence {
            fields: fields.to_vec(),
            semantic_caption: caption,
            ..HitEvidence::default()
        }
    }

    #[test]
    fn single_cjk_evidence_quality_caption_weight_is_never_below_semantic() {
        let ev = evidence(&[LexicalField::Body], true);
        // A caption row with no name character keeps the semantic weight.
        assert_eq!(
            single_cjk_evidence_quality('猫', "report.txt", "/p/report.txt", &ev),
            SINGLE_CJK_SEMANTIC
        );
        // A row with both a name and a caption keeps the better of the two.
        assert!(
            single_cjk_evidence_quality('猫', "猫.txt", "/p/猫.txt", &ev) >= SINGLE_CJK_SEMANTIC
        );
    }

    #[test]
    fn single_cjk_evidence_quality_name_tier_uses_name_geometry() {
        let ev = evidence(&[LexicalField::Name, LexicalField::Body], false);
        let name = "柚子猫.mp4";
        let path = "/p/x/柚子猫.mp4";
        let q = single_cjk_evidence_quality('猫', name, path, &ev);
        assert_eq!(q, single_cjk_quality('猫', name, path));
        // The name tier outranks the body tier even when both matched.
        assert!(q > SINGLE_CJK_BODY);
    }

    #[test]
    fn single_cjk_evidence_quality_path_tier_is_fixed_and_falls_back() {
        let ev = evidence(&[LexicalField::Path], false);
        assert_eq!(
            single_cjk_evidence_quality('猫', "report.txt", "/p/猫/report.txt", &ev),
            SINGLE_CJK_PATH_ONLY
        );
        // Path field matched, but the char is absent from the stored
        // path: geometry is the honest answer, not invented evidence.
        assert_eq!(
            single_cjk_evidence_quality('猫', "report.txt", "/p/other/report.txt", &ev),
            0.0
        );
        // Path tier sits between body and no evidence.
        let body = evidence(&[LexicalField::Body], false);
        let body_q = single_cjk_evidence_quality('猫', "report.txt", "/p/report.txt", &body);
        assert!(body_q > SINGLE_CJK_PATH_ONLY);
    }

    #[test]
    fn single_cjk_evidence_quality_body_ocr_section_share_the_middle_tier() {
        for field in [LexicalField::Body, LexicalField::Ocr, LexicalField::Section] {
            let ev = evidence(&[field], false);
            assert_eq!(
                single_cjk_evidence_quality('猫', "report.txt", "/p/report.txt", &ev),
                SINGLE_CJK_BODY,
                "{field:?}"
            );
        }
    }

    #[test]
    fn single_cjk_evidence_quality_without_text_fields_falls_back_to_geometry() {
        let ev = HitEvidence::default();
        assert_eq!(
            single_cjk_evidence_quality('猫', "report.txt", "/p/report.txt", &ev),
            0.0
        );
        // Filter-only source tags are not lexical text evidence.
        let ev = evidence(&[LexicalField::SourceImageSemantic], false);
        assert_eq!(
            single_cjk_evidence_quality('猫', "report.txt", "/p/report.txt", &ev),
            0.0
        );
        let name = "柚子猫.mp4";
        let path = "/p/柚子猫.mp4";
        assert_eq!(
            single_cjk_evidence_quality('猫', name, path, &ev),
            single_cjk_quality('猫', name, path)
        );
    }

    #[test]
    fn single_cjk_rerank_orders_name_caption_body_and_path_tiers() {
        let mut caption = hit(1, 1.0, "report.txt", false);
        caption.1.4 = evidence(&[LexicalField::Body], true);

        let mut name = hit(4, 1.0, "柚子猫.mp4", false);
        name.1.2 = "/p/x/柚子猫.mp4".to_owned();
        name.1.4 = evidence(&[LexicalField::Name], false);

        let mut body = hit(2, 1.0, "report.txt", false);
        body.1.4 = evidence(&[LexicalField::Ocr], false);

        let mut path = hit(3, 1.0, "unrelated.mp4", false);
        path.1.2 = "/p/猫乐多/unrelated.mp4".to_owned();
        path.1.4 = evidence(&[LexicalField::Path], false);

        let ranked = rerank_merged(vec![body, path, name, caption], "猫");
        // Name leads, then caption, then body, then path. The tier is the
        // primary sort key, so within-tier multipliers are not compared
        // across tiers (a clean caption row may outscale a long name).
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [4, 1, 2, 3]);
    }

    #[test]
    fn single_cjk_rerank_never_scales_or_promotes_a_vector_only_row() {
        // A semantic-recall row carries no lexical evidence in production,
        // so the one-hanzi grader must neither rescale it nor let a stale
        // evidence flag move it out of the vector tier.
        let mut vector = hit(9, 0.9, "unrelated.bin", true);
        vector.1.4 = evidence(&[LexicalField::Body], true);
        let mut body = hit(1, 1.0, "report.txt", false);
        body.1.4 = evidence(&[LexicalField::Ocr], false);
        let ranked = rerank_single_cjk(vec![vector, body], '猫');
        let vector_score = ranked.iter().find(|h| h.0 == 9).expect("vector row").1.0;
        assert_eq!(vector_score, 0.9, "the fused score is left untouched");
        assert_eq!(ranked[0].0, 1, "the lexical body row still leads");
    }
    #[test]
    fn single_cjk_name_tier_beats_caption_tier_with_lower_base_score() {
        // UAT 2026-11-19: caption-plane rows (video ASR / concept aliases)
        // arrive with a larger fused base than a file named after the animal.
        let mut caption = hit(1, 9.0, "clip.mp4", false);
        caption.1.4 = evidence(&[LexicalField::Body], true);
        let mut name = hit(2, 0.1, "猫.jpg", false);
        name.1.2 = "/p/猫.jpg".to_owned();
        name.1.4 = evidence(&[LexicalField::Name], false);
        let ranked = rerank_single_cjk(vec![caption, name], '猫');
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [2, 1]);
    }

    #[test]
    fn single_cjk_tier_beats_a_larger_base_score_from_a_weaker_plane() {
        // UAT 2026-11-19: ASR/OCR body rows arrive with a bigger fused base
        // score than name rows, and a multiplier-only order let them outrank
        // a file literally named after the character.
        let mut name = hit(1, 0.2, "柚子猫.mp4", false);
        name.1.2 = "/p/x/柚子猫.mp4".to_owned();
        name.1.4 = evidence(&[LexicalField::Name], false);
        let mut body = hit(2, 9.0, "clip.mp4", false);
        body.1.4 = evidence(&[LexicalField::Body], false);
        let ranked = rerank_single_cjk(vec![body, name], '猫');
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn single_cjk_folder_row_without_fields_uses_name_tier() {
        // Folded folder rows carry no matched-field vector; containment in
        // the display name is the honest evidence they do have.
        let mut folder = hit(1, 0.1, "猫乐多", false);
        folder.1.2 = "/p/猫乐多/".to_owned();
        let mut body = hit(2, 5.0, "clip.mp4", false);
        body.1.4 = evidence(&[LexicalField::Body], false);
        let ranked = rerank_single_cjk(vec![body, folder], '猫');
        assert_eq!(ranked[0].0, 1);
    }

    #[test]
    fn single_cjk_vector_row_outranks_path_only_row() {
        let mut path = hit(1, 5.0, "unrelated.mp4", false);
        path.1.2 = "/p/猫乐多/unrelated.mp4".to_owned();
        path.1.4 = evidence(&[LexicalField::Path], false);
        let vector = hit(2, 1.0, "photo.jpg", true);
        let mut body = hit(3, 1.0, "clip.mp4", false);
        body.1.4 = evidence(&[LexicalField::Body], false);
        let ranked = rerank_single_cjk(vec![path, vector, body], '猫');
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [3, 2, 1]);
    }
}
