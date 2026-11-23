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
use std::collections::HashMap;
use std::sync::OnceLock;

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
/// 4. `name_weak`: the name only contains the hanzi inside a long marketing
///    or collection title (`麻豆猫爪传媒555...`). It is a title, not a topic,
///    and must sit below real captions and real body text.
/// 5. `vector`: semantic recall with no lexical field.
/// 6. `path`: only the containing folder name matched.
/// 7. `body_weak`: the body text matched only inside timed media segments
///    (ASR windows / subtitle scenes), with no name, caption or path backup.
/// 8. `noise`: proven alias rows / denylisted compounds only.
/// 9. `none`: no comparable evidence.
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
/// Within-tier quality for a body match that lives ONLY in timed segments
/// (ASR windows / subtitle scenes) and has no name, caption or folder
/// evidence behind it. One hanzi spoken somewhere in a long transcript is
/// incidental, not a topic label, so the row is damped well below real
/// prose (OCR, document body) while still beating proven alias noise.
const SINGLE_CJK_BODY_WEAK: f64 = 0.15;
/// Within-tier quality for a row whose body/OCR mention is proven noise.
/// The tier already sinks it; the low multiplier keeps every such row below
/// any honest row of the same tier if tier assignment ever changes.
const SINGLE_CJK_NOISE: f64 = 0.05;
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
/// A name that merely CONTAINS the hanzi inside a long marketing or
/// collection title (`麻豆猫爪传媒555...`, `国产CD系列...猫儿...`). It is not
/// evidence about the query topic, so it ranks below a verified caption and
/// below real body text. UAT 2026-11-19: these titles filled the first page
/// of a `猫` query while the actual cat photos started at #18.
const SINGLE_CJK_TIER_NAME_WEAK: u8 = 3;
const SINGLE_CJK_TIER_VECTOR: u8 = 4;
const SINGLE_CJK_TIER_PATH: u8 = 5;
/// The body text matched only inside TIMED media segments (ASR windows /
/// subtitle scenes), with no name, caption or folder evidence. A single
/// hanzi occurring once in a transcript is not a statement about the file,
/// and UAT 2026-11-19 showed such rows burying real files on `猫`/`狗`. It
/// ranks below `path` (a folder name is a deliberate label) and above
/// proven alias noise.
const SINGLE_CJK_TIER_BODY_WEAK: u8 = 6;
/// The body/OCR match is proven noise: a PicoDet alias row
/// (`cat 猫 0.58`), or the character only occurs inside a denylisted
/// compound such as 熊猫. Ranked below real evidence, including a bare
/// folder-name hit, so detector false positives cannot occupy the head.
const SINGLE_CJK_TIER_NOISE: u8 = 7;
const SINGLE_CJK_TIER_NONE: u8 = 8;

/// Lowercase tokenization: ASCII alphanumeric runs are words, CJK chars
/// are single-word units. Deterministic, allocation-bounded via caps.
pub(crate) fn tokens_of(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    for ch in ps_text::folded(text).chars() {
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
    let query = ps_text::folded(query);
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
    for ch in ps_text::folded(query).chars() {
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
    let folded = ps_text::folded(query.trim());
    let mut chars = folded.chars();
    let ch = chars.next()?;
    if chars.next().is_some() || ch.is_ascii() || ch.is_whitespace() || (ch as u32) < 0x2E80 {
        return None;
    }
    Some(ch)
}

/// Compounds whose shared character does not denote the subject the user
/// typed. A one-hanzi query matches the character anywhere, so 熊猫 (panda)
/// and 热狗 (hot dog) would otherwise be indistinguishable from 猫 (cat) and
/// 狗 (dog).
///
/// The table ships as vendored data, not inline logic: any hanzi without an
/// entry keeps the general tier ordering, and adding a character can never
/// change the behaviour of another character. The reviewable decision set in
/// `data/single_cjk_decisions.txt` pins this behaviour; see the tests below.
const SINGLE_CJK_COMPOUNDS_DATA: &str = include_str!("../data/single_cjk_compounds.txt");

/// `hanzi -> [(required_prefix, required_suffix)]`, parsed once from
/// [`SINGLE_CJK_COMPOUNDS_DATA`]. Prefixes and suffixes borrow the `&'static`
/// slices of `include_str!`, so the only allocation is the bounded map.
static SINGLE_CJK_COMPOUNDS: OnceLock<HashMap<char, Vec<(&'static str, &'static str)>>> =
    OnceLock::new();

fn single_cjk_compounds() -> &'static HashMap<char, Vec<(&'static str, &'static str)>> {
    SINGLE_CJK_COMPOUNDS.get_or_init(|| {
        let mut table: HashMap<char, Vec<(&'static str, &'static str)>> = HashMap::new();
        for line in SINGLE_CJK_COMPOUNDS_DATA.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split('|');
            let (Some(hanzi), Some(prefix), Some(suffix)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if parts.next().is_some() {
                continue;
            }
            let mut chars = hanzi.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                continue;
            };
            if prefix.is_empty() && suffix.is_empty() {
                continue;
            }
            table.entry(ch).or_default().push((prefix, suffix));
        }
        table
    })
}

/// Is the occurrence of `ch` starting at byte `index` part of a suppressed
/// compound? `index` must be a char boundary where `ch` starts; callers get
/// it from `find`/`char_indices`, so the check re-slices only at boundaries.
fn char_occurrence_suppressed(text: &str, index: usize, ch: char) -> bool {
    single_cjk_compounds().get(&ch).is_some_and(|entries| {
        entries.iter().any(|(prefix, suffix)| {
            (!prefix.is_empty() && text[..index].ends_with(*prefix))
                || (!suffix.is_empty() && text[index + ch.len_utf8()..].starts_with(*suffix))
        })
    })
}

/// Does `text` contain `ch` at least once outside a suppressed compound?
///
/// Empty text, a missing character and compound-only text are all `false`.
/// The scan is linear in `text`; the table is a fixed, bounded map, so the
/// work per occurrence is constant.
#[must_use]
pub(crate) fn has_free_char_occurrence(text: &str, ch: char) -> bool {
    let text = ps_text::folded(text);
    let text = text.as_ref();
    let mut from = 0usize;
    while let Some(relative) = text[from..].find(ch) {
        let index = from + relative;
        if !char_occurrence_suppressed(text, index, ch) {
            return true;
        }
        from = index + ch.len_utf8();
    }
    false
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
    let name_owned = ps_text::folded(name);
    let path_owned = ps_text::folded(path);
    let name = name_owned.as_ref();
    let path = path_owned.as_ref();
    let mut occurrences = 0usize;
    let mut first_index = None;
    for (index, (byte_index, candidate)) in name.char_indices().enumerate() {
        if candidate == ch && !char_occurrence_suppressed(name, byte_index, ch) {
            occurrences += 1;
            if first_index.is_none() {
                first_index = Some(index);
            }
        }
    }
    let Some(first) = first_index else {
        return if has_free_char_occurrence(path, ch) {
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

/// Longest name (in CJK-and-neighbour units) that still reads as a topic
/// label rather than a marketing sentence. `偶们家可爱的狗狗~` (8) and
/// `这样坐着猫猫好爽` (8) stay inside; a shelf title with a cast list and a
/// resolution tag does not.
const SINGLE_CJK_STRONG_NAME_LIMIT: usize = 12;

/// Marketing / collection / download-site vocabulary. A name that contains
/// any of these is a title, not a statement that the file is the thing. The
/// list is deliberately short and high precision: it is checked only for
/// single-hanzi queries and only to move a row from the name tier to the
/// weak-name tier, never to drop it.
const SINGLE_CJK_WEAK_NAME_TOKENS: &[&str] = &[
    "传媒",
    "工作室",
    "出品",
    "系列",
    "合集",
    "合辑",
    "专辑",
    "官网",
    "独家",
    "精品",
    "首发",
    "补发",
    "高清",
    "无水印",
    "原版",
    "私拍",
    "写真",
    "图包",
    "套图",
    "福利",
    "网红",
    "会员",
    "完整版",
    "极品",
    "直播",
    "推特",
    "电报",
    "俱乐部",
    ".com",
    "www.",
    "http",
    "2048",
    "jav",
    "onlyfans",
];

/// CJK-and-neighbour character count, matching `tokens_of`'s floor. Full
/// width punctuation is counted too; it only makes a shelf title longer.
fn cjk_like_char_count(text: &str) -> usize {
    ps_text::folded(text)
        .chars()
        .filter(|ch| (*ch as u32) >= 0x2E80)
        .count()
}

/// Is a free occurrence of `ch` inside `name` a topic label the user would
/// recognise? Short names and names without marketing vocabulary qualify.
/// The check is allocation-free apart from one bounded ASCII lowercase copy.
pub(crate) fn single_cjk_name_is_strong(name: &str, ch: char) -> bool {
    let owned = ps_text::folded(name);
    let name = owned.as_ref();
    if !has_free_char_occurrence(name, ch) {
        return false;
    }
    if cjk_like_char_count(name) > SINGLE_CJK_STRONG_NAME_LIMIT {
        return false;
    }
    let ascii_lower = name.to_ascii_lowercase();
    !SINGLE_CJK_WEAK_NAME_TOKENS.iter().any(|token| {
        if token.is_ascii() {
            ascii_lower.contains(token)
        } else {
            name.contains(token)
        }
    })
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
    let owned = ps_text::folded(name);
    let name = owned.as_ref();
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

/// Order a window exactly as [`rerank_merged`] would, WITHOUT rewriting any
/// score.
///
/// Every truncation site (the lexical core head, both semantic fusion legs,
/// the lane fetch) cuts the window BEFORE the final rerank runs. A plain
/// score sort there re-derives the raw RRF order and can drop the very rows
/// the rerank would have promoted (UAT 2026-11-19: a `猫`/`狗` name hit fell
/// out of the window while body/caption noise stayed). This is the rerank
/// comparator computed on the fly, so every intermediate cut keeps the same
/// head; the final `rerank_merged` stays the only score rewrite, which is
/// what keeps the whole chain free of double-applied bonuses.
pub(crate) fn sort_window(merged: &mut Vec<MergedHit>, query: &str) {
    if let Some(ch) = single_cjk_char(query) {
        sort_window_single_cjk(merged, ch);
        return;
    }
    let anchor = merged.iter().map(|hit| hit.1.0).fold(0.0f64, f64::max);
    if anchor <= 0.0 {
        sort_merged(merged);
        return;
    }
    let features = query_features(query);
    if features.tokens.is_empty() && features.extension.is_none() && features.substrings.is_empty()
    {
        sort_merged(merged);
        return;
    }
    let mut keyed: Vec<(f64, u64, MergedHit)> = Vec::with_capacity(merged.len());
    for hit in merged.drain(..) {
        let effective = if hit.1.3 {
            hit.1.0
        } else {
            hit.1.0 + name_bonus(&features, name_view(hit.1.1.as_str())) * anchor
        };
        keyed.push((effective, hit.0, hit));
    }
    keyed.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    *merged = keyed.into_iter().map(|(_, _, hit)| hit).collect();
}

/// Single-hanzi half of [`sort_window`]: tier first, then the same
/// floor-plus-slope weighting `rerank_single_cjk` stores, then object id.
fn sort_window_single_cjk(merged: &mut Vec<MergedHit>, ch: char) {
    let anchor = merged.iter().map(|hit| hit.1.0).fold(0.0f64, f64::max);
    if anchor <= 0.0 {
        sort_merged(merged);
        return;
    }
    let mut keyed: Vec<(u8, f64, u64, MergedHit)> = Vec::with_capacity(merged.len());
    for hit in merged.drain(..) {
        let tier = single_cjk_tier(
            ch,
            name_view(hit.1.1.as_str()),
            hit.1.2.as_str(),
            hit.1.3,
            &hit.1.4,
        );
        let effective = if hit.1.3 {
            hit.1.0
        } else {
            let quality = single_cjk_evidence_quality(
                ch,
                name_view(hit.1.1.as_str()),
                hit.1.2.as_str(),
                &hit.1.4,
            );
            hit.1.0 * (SINGLE_CJK_FLOOR + SINGLE_CJK_SLOPE * quality)
        };
        keyed.push((tier, effective, hit.0, hit));
    }
    keyed.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.2.cmp(&b.2))
    });
    *merged = keyed.into_iter().map(|(_, _, _, hit)| hit).collect();
}

/// Within-tier quality for a single-hanzi query. [`single_cjk_tier`]
/// decides WHICH rows lead; this grader decides how far a row rises inside
/// its own tier, from name geometry (position, length, repeats, cleanliness),
/// a fixed caption boost, or a fixed body/path weight. Before this, a caption
/// row with a clean name had quality 0.0 (no hanzi in the file name) and was
/// multiplied by the floor, which sank real `两只猫...` captions below
/// folder-name debris.
fn single_cjk_evidence_quality(ch: char, name: &str, path: &str, evidence: &HitEvidence) -> f64 {
    let path = ps_text::folded(path);
    let path = path.as_ref();
    let geometric = single_cjk_quality(ch, name, path);
    if evidence.semantic_caption {
        return geometric.max(SINGLE_CJK_SEMANTIC);
    }
    if evidence.fields.contains(&LexicalField::Name) {
        return geometric;
    }
    if evidence.body_noise_only {
        return SINGLE_CJK_NOISE;
    }
    // Keep the same order as `single_cjk_tier`: a row that matched both
    // body and path text is body-tier and must keep the body weight.
    if evidence.fields.iter().any(|field| {
        matches!(
            field,
            LexicalField::Body | LexicalField::Ocr | LexicalField::Section
        )
    }) {
        if evidence.timed_only {
            return SINGLE_CJK_BODY_WEAK;
        }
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
/// `name` is a short, topic-like display name; `caption` is a verified VLM
/// caption for this character; `body` is OCR/ASR/document text; `name_weak`
/// is a long marketing/collection title that merely contains the hanzi;
/// `vector` is semantic recall with no lexical field; `path` is only the
/// containing folder name; `none` is a row with no comparable evidence. A
/// name hit is checked by containment rather than by the matched-field tag,
/// so a folded folder row (which carries no field vector) still lands in its
/// honest tier.
pub(crate) fn single_cjk_tier(
    ch: char,
    name: &str,
    path: &str,
    vector_only: bool,
    evidence: &HitEvidence,
) -> u8 {
    let name_owned = ps_text::folded(name);
    let path_owned = ps_text::folded(path);
    let name = name_owned.as_ref();
    let path = path_owned.as_ref();
    // A vector-only row carries no lexical evidence at all in production
    // (`HitEvidence::default()`), so it owns exactly one tier and may never
    // claim a caption/name/body tier even if a future merge attaches a flag.
    if vector_only {
        return SINGLE_CJK_TIER_VECTOR;
    }
    let name_free = has_free_char_occurrence(name, ch);
    // A short name that contains the character is the strongest one-hanzi
    // evidence. Long marketing titles are not: `麻豆猫爪传媒555...` is a
    // brand plus a shelf of unrelated words, and treating it as a topic
    // label buried every real cat photo in UAT 2026-11-19.
    if name_free && single_cjk_name_is_strong(name, ch) {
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
        if evidence.body_noise_only {
            // The text match was an alias row or a compound, but an honest
            // name still earns its (weak) tier and a folder name keeps PATH.
            if name_free {
                return SINGLE_CJK_TIER_NAME_WEAK;
            }
            return if has_free_char_occurrence(path, ch) {
                SINGLE_CJK_TIER_PATH
            } else {
                SINGLE_CJK_TIER_NOISE
            };
        }
        // ASR/subtitle-only evidence: the character was spoken or written
        // somewhere inside a timed transcript. It is not a label for the
        // file, so it sits below a deliberate folder name and far below a
        // caption written about the object.
        if evidence.timed_only && !name_free {
            return SINGLE_CJK_TIER_BODY_WEAK;
        }
        return SINGLE_CJK_TIER_BODY;
    }
    if name_free {
        return SINGLE_CJK_TIER_NAME_WEAK;
    }
    // A `Path` field tag only says the stored path tokenized to the query
    // character. It does NOT say the folder name mentions the thing: the
    // UAT `狗` probe surfaced `...肛交土豪调教性奴小母狗` folders whose only
    // occurrence is the denylisted `母狗` compound, while the real
    // `偶们家可爱的狗狗~` folder sat below them. Path evidence must be as
    // honest as name evidence, so the free-occurrence test decides.
    if has_free_char_occurrence(path, ch) {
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
pub(crate) fn name_view(name: &str) -> &str {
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
    fn single_cjk_timed_only_body_sinks_below_path_and_body() {
        let mut timed = evidence(&[LexicalField::Body], false);
        timed.timed_only = true;
        assert_eq!(
            single_cjk_tier('狗', "clip.mp4", "/p/clip.mp4", false, &timed),
            SINGLE_CJK_TIER_BODY_WEAK
        );
        assert_eq!(
            single_cjk_evidence_quality('狗', "clip.mp4", "/p/clip.mp4", &timed),
            SINGLE_CJK_BODY_WEAK
        );
        // A deliberate folder name still outranks a spoken mention.
        let path = evidence(&[LexicalField::Path], false);
        assert!(
            single_cjk_tier('狗', "clip.mp4", "/p/狗/clip.mp4", false, &path)
                < SINGLE_CJK_TIER_BODY_WEAK
        );
        // So does untimed body text.
        let body = evidence(&[LexicalField::Body], false);
        assert!(
            single_cjk_tier('狗', "notes.txt", "/p/notes.txt", false, &body)
                < SINGLE_CJK_TIER_BODY_WEAK
        );
        // A file name that contains the hanzi keeps its honest name tier.
        let mut named = evidence(&[LexicalField::Name, LexicalField::Body], false);
        named.timed_only = true;
        assert_eq!(
            single_cjk_tier('狗', "狗狗.mp4", "/p/狗狗.mp4", false, &named),
            SINGLE_CJK_TIER_NAME
        );
    }

    #[test]
    fn sort_window_single_cjk_keeps_timed_rows_below_honest_body() {
        let mut timed = hit(1, 1.0, "clip.mp4", false);
        timed.1.4 = evidence(&[LexicalField::Body], false);
        timed.1.4.timed_only = true;
        let mut body = hit(2, 1.0, "notes.txt", false);
        body.1.4 = evidence(&[LexicalField::Body], false);
        let mut merged = vec![timed, body];
        sort_window(&mut merged, "狗");
        assert_eq!(
            merged.first().map(|h| h.0),
            Some(2),
            "an honest body row outranks a timed mention"
        );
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

    fn noise_evidence(fields: &[LexicalField]) -> HitEvidence {
        HitEvidence {
            fields: fields.to_vec(),
            body_noise_only: true,
            ..HitEvidence::default()
        }
    }

    #[test]
    fn has_free_char_occurrence_rejects_denylisted_compounds() {
        assert!(!has_free_char_occurrence("", '猫'));
        assert!(!has_free_char_occurrence("一只狗", '猫'));
        assert!(!has_free_char_occurrence("熊猫", '猫'));
        assert!(!has_free_char_occurrence("大熊猫", '猫'));
        assert!(!has_free_char_occurrence("猫熊", '猫'));
        assert!(!has_free_char_occurrence("猫头鹰", '猫'));
        assert!(!has_free_char_occurrence("猫腻", '猫'));
        assert!(!has_free_char_occurrence("猫耳", '猫'));
        assert!(!has_free_char_occurrence("猫娘", '猫'));
        assert!(!has_free_char_occurrence("猫爪杯", '猫'));
        assert!(!has_free_char_occurrence("猫尾巴", '猫'));
        assert!(!has_free_char_occurrence("猫属性", '猫'));
        assert!(!has_free_char_occurrence("热狗", '狗'));
        assert!(!has_free_char_occurrence("狗仔队", '狗'));
        assert!(!has_free_char_occurrence("狗血", '狗'));
        assert!(!has_free_char_occurrence("母狗", '狗'));
        assert!(!has_free_char_occurrence("小母狗", '狗'));
        assert!(!has_free_char_occurrence("大骚狗", '狗'));
        assert!(!has_free_char_occurrence("狗娘养的", '狗'));
        assert!(!has_free_char_occurrence("狗日的", '狗'));
        assert!(!has_free_char_occurrence("狗男女", '狗'));
        assert!(!has_free_char_occurrence("走狗", '狗'));
        assert!(!has_free_char_occurrence("猫砂", '猫'));
        assert!(!has_free_char_occurrence("猫粮", '猫'));
        assert!(!has_free_char_occurrence("猫步", '猫'));
        assert!(!has_free_char_occurrence("猫科", '猫'));
        assert!(!has_free_char_occurrence("猫奴", '猫'));
        assert!(!has_free_char_occurrence("狗粮", '狗'));
        assert!(!has_free_char_occurrence("狗腿子", '狗'));
        assert!(!has_free_char_occurrence("狗带", '狗'));
        assert!(!has_free_char_occurrence("丧家之狗", '狗'));
        assert!(!has_free_char_occurrence("丧家狗", '狗'));
        assert!(has_free_char_occurrence("两只猫", '猫'));
        assert!(has_free_char_occurrence("猫猫", '猫'));
        assert!(has_free_char_occurrence("猫咪", '猫'));
        assert!(has_free_char_occurrence("猫和老鼠", '猫'));
        assert!(has_free_char_occurrence("猫舍", '猫'));
        assert!(has_free_char_occurrence("大熊猫和猫", '猫'));
        assert!(has_free_char_occurrence("猫砂和猫", '猫'));
        assert!(has_free_char_occurrence("一只狗", '狗'));
        assert!(has_free_char_occurrence("狗狗", '狗'));
        assert!(has_free_char_occurrence("我家狗子", '狗'));
        assert!(has_free_char_occurrence("热狗和狗", '狗'));
    }

    #[test]
    fn single_cjk_name_strength_boundaries() {
        // Short topic names are strong.
        assert!(single_cjk_name_is_strong("猫.jpg", '猫'));
        assert!(single_cjk_name_is_strong("猫咪.jpg", '猫'));
        assert!(single_cjk_name_is_strong("偶们家可爱的狗狗~", '狗'));
        assert!(single_cjk_name_is_strong("两只猫.mp4", '猫'));
        // Marketing / collection titles are weak even when short.
        assert!(!single_cjk_name_is_strong("猫系列.jpg", '猫'));
        assert!(!single_cjk_name_is_strong("柚子猫工作室", '猫'));
        // A name without a free occurrence is never strong.
        assert!(!single_cjk_name_is_strong("熊猫.jpg", '猫'));
        assert!(!single_cjk_name_is_strong("report.txt", '猫'));
        // Length boundary: 12 CJK units stay strong, 13 do not.
        let twelve = format!("猫{}", "中".repeat(11));
        let thirteen = format!("猫{}", "中".repeat(12));
        assert_eq!(cjk_like_char_count(&twelve), 12);
        assert!(single_cjk_name_is_strong(&twelve, '猫'));
        assert_eq!(cjk_like_char_count(&thirteen), 13);
        assert!(!single_cjk_name_is_strong(&thirteen, '猫'));
        // ASCII site vocabulary is matched case-insensitively.
        assert!(!single_cjk_name_is_strong("猫.GC2048.COM.mp4", '猫'));
    }

    #[test]
    fn single_cjk_long_marketing_name_is_weak_not_name() {
        let weak = evidence(&[LexicalField::Name], false);
        // The only 猫 in this brand title is the suppressed compound 猫爪,
        // so the row has no free occurrence and no honest tier at all.
        assert_eq!(
            single_cjk_tier(
                '猫',
                "麻豆猫爪传媒555.【国产 剧情】正宫与小三拉拉游戏2.TS",
                "/p/麻豆/猫爪传媒555.TS",
                false,
                &weak
            ),
            SINGLE_CJK_TIER_NONE
        );
        // A free occurrence inside a marketing title is a weak name, not a
        // topic label, even when the name is short.
        assert_eq!(
            single_cjk_tier('猫', "柚子猫工作室独家出品", "/p/a.mp4", false, &weak),
            SINGLE_CJK_TIER_NAME_WEAK
        );
        // A long plain name (13 CJK units) is a weak name as well.
        let long_plain = format!("猫{}", "中".repeat(12));
        assert_eq!(
            single_cjk_tier('猫', &long_plain, "/p/a.mp4", false, &weak),
            SINGLE_CJK_TIER_NAME_WEAK
        );
        assert_eq!(
            single_cjk_tier(
                '猫',
                "国产CD系列清纯美娇娘猫儿慰菊飞机杯自慰 双重享受爽的呻吟不断.mp4",
                "/p/a.mp4",
                false,
                &weak
            ),
            SINGLE_CJK_TIER_NAME_WEAK
        );
        // The real dog folder is a topic label and keeps the strong tier.
        assert_eq!(
            single_cjk_tier(
                '狗',
                "偶们家可爱的狗狗~",
                "/p/偶们家可爱的狗狗~/",
                false,
                &HitEvidence::default()
            ),
            SINGLE_CJK_TIER_NAME
        );
    }

    #[test]
    fn single_cjk_caption_and_body_outrank_a_weak_name() {
        let mut weak_name = hit(
            1,
            9.0,
            "麻豆猫爪传媒555.【国产 剧情】正宫与小三拉拉游戏2.TS",
            false,
        );
        weak_name.1.2 = "/p/麻豆/x.TS".to_owned();
        weak_name.1.4 = evidence(&[LexicalField::Name], false);

        let mut caption = hit(2, 0.1, "20240117_003018000_iOS.jpg", false);
        caption.1.2 = "/p/本机照片/x.jpg".to_owned();
        caption.1.4 = evidence(&[LexicalField::Body], true);

        let mut body = hit(3, 0.1, "note.txt", false);
        body.1.2 = "/p/note.txt".to_owned();
        body.1.4 = evidence(&[LexicalField::Body], false);

        let ranked = rerank_single_cjk(vec![weak_name, caption, body], '猫');
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [2, 3, 1]);
    }

    #[test]
    fn single_cjk_compound_only_adult_name_falls_to_none() {
        // 母狗 is not a dog, and neither the name nor the folder may claim a
        // name/path tier. The row survives (never dropped) at the bottom.
        let mut hit_row = hit(1, 9.0, "小母狗 高潮抽搐.mp4", false);
        hit_row.1.2 = "/p/91先生/小母狗 高潮抽搐/x.mp4".to_owned();
        hit_row.1.4 = evidence(&[LexicalField::Name, LexicalField::Path], false);
        let mut dog = hit(2, 0.1, "偶们家可爱的狗狗~", false);
        dog.1.2 = "/p/偶们家可爱的狗狗~/".to_owned();
        let ranked = rerank_single_cjk(vec![hit_row, dog], '狗');
        assert_eq!(ranked[0].0, 2);
        assert_eq!(ranked.len(), 2);
    }

    #[test]
    fn single_cjk_compound_only_name_never_claims_the_name_tier() {
        // UAT 2026-11-19: a photo literally named 大熊猫.jpg used to lead a
        // 猫 query by name containment.
        let mut panda = hit(1, 9.0, "大熊猫.jpg", false);
        panda.1.2 = "/p/大熊猫.jpg".to_owned();
        panda.1.4 = evidence(&[LexicalField::Name], false);
        let mut owl = hit(2, 8.0, "猫头鹰.jpg", false);
        owl.1.2 = "/p/猫头鹰.jpg".to_owned();
        owl.1.4 = evidence(&[LexicalField::Name], false);
        let mut cat = hit(3, 0.1, "猫.jpg", false);
        cat.1.2 = "/p/猫.jpg".to_owned();
        cat.1.4 = evidence(&[LexicalField::Name], false);
        let ranked = rerank_single_cjk(vec![panda, owl, cat], '猫');
        assert_eq!(ranked[0].0, 3, "only a free 猫 name is the name tier");
        assert_eq!(
            single_cjk_tier(
                '猫',
                "大熊猫.jpg",
                "/p/大熊猫.jpg",
                false,
                &evidence(&[LexicalField::Name], false)
            ),
            SINGLE_CJK_TIER_NONE
        );
    }

    #[test]
    fn single_cjk_tiers_rank_alias_noise_last_but_keep_a_free_path() {
        let alias = noise_evidence(&[LexicalField::Body]);
        assert_eq!(
            single_cjk_tier('猫', "photo.jpg", "/p/a/photo.jpg", false, &alias),
            SINGLE_CJK_TIER_NOISE
        );
        let alias_with_path = noise_evidence(&[LexicalField::Body, LexicalField::Path]);
        assert_eq!(
            single_cjk_tier(
                '猫',
                "photo.jpg",
                "/p/猫乐多/photo.jpg",
                false,
                &alias_with_path
            ),
            SINGLE_CJK_TIER_PATH
        );
        let caption = evidence(&[LexicalField::Body], true);
        assert_eq!(
            single_cjk_tier('猫', "photo.jpg", "/p/a/photo.jpg", false, &caption),
            SINGLE_CJK_TIER_CAPTION
        );
        let real_body = evidence(&[LexicalField::Body], false);
        assert_eq!(
            single_cjk_tier('猫', "photo.jpg", "/p/a/photo.jpg", false, &real_body),
            SINGLE_CJK_TIER_BODY
        );
    }

    #[test]
    fn single_cjk_path_tier_rejects_a_denylisted_folder_compound() {
        // UAT 2026-11-19 `狗` probe: `...肛交土豪调教性奴小母狗` folders
        // ranked above `偶们家可爱的狗狗~`. The Path field tag alone must not
        // earn PATH when the only occurrence is the `母狗` compound.
        let path_only = evidence(&[LexicalField::Path], false);
        assert_eq!(
            single_cjk_tier(
                '狗',
                "a.mp4",
                "/z/085-推特女神小母狗/a.mp4",
                false,
                &path_only
            ),
            SINGLE_CJK_TIER_NONE
        );
        assert_eq!(
            single_cjk_tier(
                '狗',
                "a.jpg",
                "/z/偶们家可爱的狗狗~/a.jpg",
                false,
                &path_only
            ),
            SINGLE_CJK_TIER_PATH
        );
    }

    #[test]
    fn single_cjk_alias_noise_body_falls_below_a_real_folder_path() {
        let mut noise = hit(1, 9.0, "IMG_20151224.jpg", false);
        noise.1.2 = "/p/相机/IMG_20151224.jpg".to_owned();
        noise.1.4 = noise_evidence(&[LexicalField::Body]);
        let mut path = hit(2, 0.1, "unrelated.mp4", false);
        path.1.2 = "/p/猫乐多/unrelated.mp4".to_owned();
        path.1.4 = evidence(&[LexicalField::Path], false);
        let ranked = rerank_single_cjk(vec![noise, path], '猫');
        assert_eq!(ranked.iter().map(|h| h.0).collect::<Vec<_>>(), [2, 1]);
    }

    #[test]
    fn single_cjk_evidence_quality_marks_alias_noise_at_the_floor() {
        let alias = noise_evidence(&[LexicalField::Body]);
        assert_eq!(
            single_cjk_evidence_quality('猫', "photo.jpg", "/p/photo.jpg", &alias),
            SINGLE_CJK_NOISE
        );
        // A stale noise flag must never sink real name evidence.
        let named = HitEvidence {
            fields: vec![LexicalField::Name],
            body_noise_only: true,
            ..HitEvidence::default()
        };
        assert!(
            single_cjk_evidence_quality('猫', "猫.jpg", "/p/猫.jpg", &named) > SINGLE_CJK_NOISE
        );
    }

    #[test]
    fn sort_window_orders_like_rerank_without_rewriting_scores() {
        // Every truncation site calls `sort_window` before the final
        // `rerank_merged`. It must produce the head the rerank would keep
        // while leaving the fused base untouched (one score rewrite only).
        let mut merged = vec![
            hit(1, 9.0, "clip.mp4", false),
            hit(2, 0.4, "猫.jpg", false),
            hit(3, 0.5, "unrelated.mp4", false),
        ];
        merged[0].1.4 = noise_evidence(&[LexicalField::Body]);
        merged[1].1.2 = "/p/猫.jpg".to_owned();
        merged[1].1.4 = evidence(&[LexicalField::Name], false);
        merged[2].1.2 = "/p/猫乐多/unrelated.mp4".to_owned();
        merged[2].1.4 = evidence(&[LexicalField::Path], false);
        let before: std::collections::HashMap<u64, f64> =
            merged.iter().map(|row| (row.0, row.1.0)).collect();

        sort_window(&mut merged, "猫");
        let after: std::collections::HashMap<u64, f64> =
            merged.iter().map(|row| (row.0, row.1.0)).collect();
        assert_eq!(before, after, "sort_window must not rewrite any score");
        assert_eq!(
            merged.iter().map(|row| row.0).collect::<Vec<_>>(),
            [2, 3, 1],
            "name tier, then a real folder path, then proven alias noise"
        );
    }

    #[test]
    fn sort_window_multi_word_matches_rerank_merged_order() {
        let merged = vec![
            hit(7, 1.0, "report-body", false),
            hit(4, 0.9, "quarterly-report.docx", false),
            hit(9, 1.1, "other.docx", true),
        ];
        let mut window = merged.clone();
        sort_window(&mut window, "quarterly report");
        let reranked = rerank_merged(merged, "quarterly report");
        assert_eq!(
            window.iter().map(|row| row.0).collect::<Vec<_>>(),
            reranked.iter().map(|row| row.0).collect::<Vec<_>>(),
            "intermediate cuts must keep the final rerank head"
        );
    }

    #[test]
    fn sort_window_zero_anchor_and_empty_query_fall_back_to_plain_sort() {
        let mut zero = vec![hit(2, 0.0, "猫.jpg", false), hit(1, 0.0, "b.jpg", false)];
        sort_window(&mut zero, "猫");
        assert_eq!(zero.iter().map(|row| row.0).collect::<Vec<_>>(), [1, 2]);

        let mut empty = vec![hit(9, 1.0, "x", false), hit(3, 1.0, "x", false)];
        sort_window(&mut empty, "   ");
        assert_eq!(empty.iter().map(|row| row.0).collect::<Vec<_>>(), [3, 9]);
    }
    #[test]
    fn single_cjk_compound_table_is_well_formed_and_bounded() {
        let table = single_cjk_compounds();
        assert!(!table.is_empty());
        assert!(table.len() <= 64, "table must stay a small bounded map");
        let mut total = 0usize;
        for (ch, entries) in table {
            assert!((*ch as u32) >= 0x2E80 && !ch.is_ascii(), "non-CJK key {ch}");
            assert!(!entries.is_empty());
            for (prefix, suffix) in entries {
                total += 1;
                assert!(
                    !prefix.is_empty() || !suffix.is_empty(),
                    "empty entry for {ch}"
                );
                assert!(!prefix.contains(*ch), "prefix repeats {ch}");
                assert!(!suffix.contains(*ch), "suffix repeats {ch}");
                assert_eq!(ps_text::folded(prefix).as_ref(), *prefix);
                assert_eq!(ps_text::folded(suffix).as_ref(), *suffix);
            }
        }
        assert!(total <= 512, "entry count must stay bounded, got {total}");
    }

    #[test]
    fn single_cjk_decision_set_matches_expectation() {
        let data = include_str!("../data/single_cjk_decisions.txt");
        let mut checked = 0usize;
        for line in data.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split('|');
            let query = parts.next().expect("query column");
            let text = parts.next().expect("text column");
            let expected = match parts.next().expect("expectation column") {
                "free" => true,
                "compound" => false,
                other => panic!("bad expectation {other:?} in {line:?}"),
            };
            assert!(parts.next().is_none(), "extra columns in {line:?}");
            let ch = single_cjk_char(query)
                .unwrap_or_else(|| panic!("query {query:?} must be one hanzi"));
            assert_eq!(
                has_free_char_occurrence(text, ch),
                expected,
                "{query:?} in {text:?}"
            );
            checked += 1;
        }
        assert!(checked >= 60, "decision set too small: {checked}");
    }

    #[test]
    fn single_cjk_tier_uses_table_for_more_than_cat_and_dog() {
        // A zebra is not a horse and a whale is not a fish: the generalised
        // table must sink those names below a genuine name hit for any hanzi.
        let mut zebra = hit(1, 1.0, "斑马.jpg", false);
        zebra.1.2 = "/p/zebra/斑马.jpg".to_owned();
        zebra.1.4 = evidence(&[LexicalField::Name], false);
        let horse = hit(2, 1.0, "马.jpg", false);
        let ranked = rerank_merged(vec![zebra, horse], "马");
        assert_eq!(ranked[0].0, 2, "a real 马 row must outrank 斑马");

        let mut whale = hit(3, 1.0, "鲸鱼.jpg", false);
        whale.1.2 = "/p/whale/鲸鱼.jpg".to_owned();
        whale.1.4 = evidence(&[LexicalField::Name], false);
        let fish = hit(4, 1.0, "鱼.jpg", false);
        let ranked = rerank_merged(vec![whale, fish], "鱼");
        assert_eq!(ranked[0].0, 4, "a real 鱼 row must outrank 鲸鱼");
    }
}

#[cfg(test)]
mod fold_tests {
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
    fn tokens_of_folds_latin_diacritics_and_traditional_cjk() {
        assert_eq!(
            tokens_of("Café 貓咪"),
            vec!["cafe".to_owned(), "猫".to_owned(), "咪".to_owned()]
        );
        assert_eq!(tokens_of("ＡＢＣ１２３"), vec!["abc123".to_owned()]);
        assert_eq!(tokens_of("Straße"), vec!["strasse".to_owned()]);
    }

    #[test]
    fn cjk_substrings_folds_traditional_and_full_width() {
        assert_eq!(
            cjk_substrings("找 貓咪 照片"),
            vec!["猫咪".to_owned(), "照片".to_owned()]
        );
        assert_eq!(cjk_substrings("臺灣"), vec!["台湾".to_owned()]);
        assert!(cjk_substrings("ＡＢＣ.ＴＸＴ").len() <= MAX_SUBSTRINGS);
    }

    #[test]
    fn extension_of_folds_full_width_and_case() {
        assert_eq!(extension_of("report.ＴＸＴ"), Some("txt".to_owned()));
        assert_eq!(extension_of("ÄRGER.PDF"), Some("pdf".to_owned()));
        assert_eq!(extension_of("plain"), None);
    }

    #[test]
    fn single_cjk_char_folds_traditional_to_simplified() {
        assert_eq!(single_cjk_char("貓"), Some('猫'));
        assert_eq!(single_cjk_char(" 狗 "), Some('狗'));
        assert_eq!(single_cjk_char("狗猫"), None);
        assert_eq!(single_cjk_char("a"), None);
    }

    #[test]
    fn traditional_query_matches_simplified_name_evidence() {
        let merged = vec![
            hit(1, 1.0, "猫咪.jpg", false),
            hit(2, 1.0, "furniture.jpg", false),
        ];
        let ranked = rerank_merged(merged, "貓咪");
        assert_eq!(
            ranked[0].0, 1,
            "folded traditional query must credit the simplified name"
        );
    }
}
