//! In-memory reference SearchBackend — the executable definition of the
//! contract. Real engines (Tantivy et al., Batch 0E) must visibly agree with
//! these semantics: query matching, boosts, filters, Top-K, atomic upserts.

use std::collections::HashMap;
use std::path::Path;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    CommitToken, CompactBudget, IndexOp, LexicalField, LexicalHit, LexicalRequest, LexicalResult,
    LexicalTopK, MAX_BATCH_OPS, SearchBackend, SearchDoc, SearchStats,
};
use crate::ObjectId;
use crate::backend::{FieldFilter, FilterExpr, LexicalError, fuzzy_eligible, normalize_raw_path};
use crate::query_expr::{ParsedQuery, QueryExpr, parse_query};

pub struct MemoryBackend {
    state: RwLock<State>,
    generation: AtomicU64,
}

struct State {
    docs: HashMap<ObjectId, SearchDoc>,
    commit_id: u64,
}

/// ASCII word building + per-CJK-char tokens; folded by `ps-text`. Good enough to
/// define contract semantics deterministically (engines may differ in scoring
/// details, not in match/no-match).
pub fn tokenize(text: &str) -> Vec<String> {
    tokenize_spans(text)
        .into_iter()
        .map(|(token, _, _)| token)
        .collect()
}

/// Minimum CJK/substring n-gram length for the Name/Path substring flank
/// (doc 附录 A.5.4: `min_gram` 1→2). A single ASCII character is too noisy
/// to substring-match filenames (`p` must not hit `presentation`), so it is
/// neither indexed nor matched there. A single non-ASCII character is NOT
/// excluded: `ps_simple` keeps a whole CJK run as one token, so a hanzi can
/// never be a token and would otherwise be unreachable; both backends answer
/// it by substring containment (tantivy: word-field `RegexQuery`), pinned by
/// ADR-SEARCH-001 addendum.
pub const MIN_NGRAM: usize = 2;

/// Longest indexed substring n-gram. Mirrors the tantivy `ps_ngram`
/// tokenizer bound (`all_ngrams(MIN_NGRAM, MAX_NGRAM)`); longer needles are
/// only found through the exact word-term field, never through the substring
/// flank. Both backends read this one constant so the contract cannot drift.
pub const MAX_NGRAM: usize = 8;

/// Smallest substring-matchable CJK unit: one code point. `ps_simple` keeps a
/// whole CJK run as one word token and the n-gram dictionary starts at
/// [`MIN_NGRAM`], so a lone hanzi, kana or hangul syllable can only be
/// reached by substring containment. ASCII keeps the n-gram floor because one
/// letter would match almost every name. This is a per-script rule shared by
/// both backends and mirrored by the GUI highlighter; it is not a list of
/// special characters.
pub const MIN_CJK_UNITS: usize = 1;

/// True when `token` is exactly one non-ASCII code point. Every caller that
/// needs the single-character rule uses this predicate instead of repeating
/// the length and ASCII checks, so the rule has one definition.
#[must_use]
pub fn is_lone_cjk(token: &str) -> bool {
    let mut chars = token.chars();
    matches!((chars.next(), chars.next()), (Some(ch), None) if !ch.is_ascii())
}

/// A.5.4 combined CJK bigram: overlapping character pairs across every
/// maximal run of byte-adjacent non-ASCII characters, emitted WITH the
/// per-character unigrams (never replacing them) so precision improves while
/// the unigram phrase keeps its exact match/no-match semantics (zero recall
/// regression). Returns `(bigram, position_of_first_char, byte_from, byte_to)`.
///
/// `spans` is the unigram output of [`tokenize_spans`]; a bigram joins two
/// tokens only when both are single non-ASCII characters whose source byte
/// ranges touch (`prev.to == next.from`), so `北,京` (a separator between) and
/// `ab北` (ASCII adjacent) never fuse.
pub fn cjk_bigram_spans(spans: &[(String, usize, usize)]) -> Vec<(String, usize, usize, usize)> {
    let mut out = Vec::new();
    for (index, pair) in spans.windows(2).enumerate() {
        let (a, a_from, a_to) = &pair[0];
        let (b, _, b_to) = &pair[1];
        let single_non_ascii = |t: &String| t.chars().count() == 1 && !t.is_ascii();
        if single_non_ascii(a) && single_non_ascii(b) && a_to == &pair[1].1 {
            let mut bigram = a.clone();
            bigram.push_str(b);
            out.push((bigram, index, *a_from, *b_to));
        }
    }
    out
}

/// Combined index token stream for the body/section word field: every unigram
/// (position = its span index) plus every overlapping CJK bigram at its first
/// character's position (stacked positions are fine for tantivy phrase queries,
/// which only require the *unigram* sequence to occupy consecutive positions).
pub fn combined_index_spans(text: &str) -> Vec<(String, usize, usize, usize)> {
    let spans = tokenize_spans(text);
    let mut out: Vec<(String, usize, usize, usize)> = spans
        .iter()
        .enumerate()
        .map(|(pos, (t, f, to))| (t.clone(), pos, *f, *to))
        .collect();
    out.extend(cjk_bigram_spans(&spans));
    out
}

/// Distinct query-side bigrams for a lowercased query, mirroring
/// [`combined_index_spans`] exactly so query terms match index terms.
pub fn query_bigrams(query_lower: &str) -> Vec<String> {
    let mut out: Vec<String> = cjk_bigram_spans(&tokenize_spans(query_lower))
        .into_iter()
        .map(|(g, _, _, _)| g)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `tokenize` plus byte spans, one shared driver so the tantivy body
/// tokenizer and the reference semantics can never drift apart.
/// Span = byte range of the original run/char in the source text (folded
/// code points inherit the source span, expansions share one).
pub fn tokenize_spans(text: &str) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    let mut current = String::new();
    let mut current_start = 0usize;
    let mut current_end = 0usize;
    for (folded, from, to) in ps_text::fold_chars(text) {
        if folded.is_ascii_alphanumeric() {
            if current.is_empty() {
                current_start = from;
            }
            current.push(folded);
            current_end = to;
        } else {
            if !current.is_empty() {
                out.push((std::mem::take(&mut current), current_start, current_end));
            }
            // Non-ASCII alphanumeric (CJK etc.) becomes a standalone token.
            // The fold already applied lowercase/full-width/diacritic/
            // traditional-Chinese rules, so both sides share one alphabet.
            if folded.is_alphanumeric() {
                out.push((folded.to_string(), from, to));
            }
        }
    }
    if !current.is_empty() {
        out.push((current, current_start, current_end));
    }
    out
}

fn field_terms(doc: &SearchDoc, field: LexicalField) -> Option<&String> {
    doc.fields.get(&field).filter(|s| !s.is_empty())
}

fn field_filter_matches(doc: &SearchDoc, filter: &FieldFilter) -> bool {
    if filter.prefix {
        let Some(value) = doc.fields.get(&LexicalField::Path) else {
            return false;
        };
        let mut prefix = normalize_raw_path(&filter.value);
        prefix.push(std::path::MAIN_SEPARATOR);
        let included = normalize_raw_path(value).starts_with(&prefix);
        included != filter.negated
    } else {
        debug_assert!(!filter.negated, "negation is prefix-only");
        doc.fields.get(&filter.field) == Some(&filter.value)
    }
}

/// The top-level filter list: predicates on different fields AND together, and
/// several exact predicates on the SAME field OR. This is the same contract the
/// Tantivy backend implements (AGENTS 19 keeps both honest with one contract
/// suite), and it is what a type filter means: "jpg OR png OR webp" is one tab,
/// where same-field AND would be an impossible conjunction answering nothing.
/// Directory-prefix predicates and negated predicates stand on their own, each
/// having to hold by itself. Quadratic in the filter count -- the wire caps that
/// list -- and allocation-free, because this runs once per document on a scan.
fn field_filters_match(doc: &SearchDoc, filters: &[FieldFilter]) -> bool {
    for (position, filter) in filters.iter().enumerate() {
        if filter.prefix || filter.negated {
            if !field_filter_matches(doc, filter) {
                return false;
            }
            continue;
        }
        let same_field =
            |other: &FieldFilter| !other.prefix && !other.negated && other.field == filter.field;
        // Only the first filter of a field group decides for the group; the
        // group scan below already covered every later filter of that field.
        if filters[..position].iter().any(same_field) {
            continue;
        }
        if !filters[position..]
            .iter()
            .any(|member| same_field(member) && field_filter_matches(doc, member))
        {
            return false;
        }
    }
    true
}
fn filter_expr_matches(doc: &SearchDoc, expression: &FilterExpr) -> bool {
    match expression {
        FilterExpr::All(children) => children.iter().all(|child| filter_expr_matches(doc, child)),
        FilterExpr::Any(children) => children.iter().any(|child| filter_expr_matches(doc, child)),
        FilterExpr::Not(child) => !filter_expr_matches(doc, child),
        FilterExpr::Leaf(filter) => field_filter_matches(doc, filter),
    }
}

impl MemoryBackend {
    /// Stable display projection for all hit paths.
    fn display(doc: &SearchDoc) -> (String, String) {
        (
            doc.fields
                .get(&LexicalField::Name)
                .cloned()
                .unwrap_or_default(),
            doc.fields
                .get(&LexicalField::Path)
                .cloned()
                .unwrap_or_default(),
        )
    }
    /// Narrows a backend-default field list by `request.search_fields`
    /// (`None` keeps the default; `Some` is the caller order, deduplicated,
    /// minus fields this backend does not search). An empty allowlist yields
    /// no fields and therefore no match. Same rule as the tantivy backend.
    fn allowed_fields(request: &LexicalRequest, default: &[LexicalField]) -> Vec<LexicalField> {
        let Some(allow) = &request.search_fields else {
            return default.to_vec();
        };
        let mut out = Vec::with_capacity(allow.len().min(default.len()));
        for field in allow {
            if default.contains(field) && !out.contains(field) {
                out.push(*field);
            }
        }
        out
    }

    /// Doc matches when: (a) the filter list holds (see `field_filters_match`: OR
    /// within a field, AND across fields), and (b) some indexed field contains
    /// the query as: exact token set, prefix, or CJK substring.
    fn matches_legacy(
        doc: &SearchDoc,
        request: &LexicalRequest,
    ) -> Option<(f64, Vec<LexicalField>)> {
        if let Some(expression) = &request.filter_expr
            && !filter_expr_matches(doc, expression)
        {
            return None;
        }
        if !field_filters_match(doc, &request.filters) {
            return None;
        }
        let query_lower = ps_text::fold_str(&request.query);
        if query_lower.is_empty() {
            // empty query matches nothing (searchable index has no "all docs"
            // wildcard in the lexical contract)
            return None;
        }
        let query_tokens = tokenize(&query_lower);
        if query_tokens.is_empty() {
            // Spaces and punctuation tokenize to zero terms, which is the same
            // "nothing to match" case as the empty query.  The phrase and
            // single-term arms below read `query_tokens[0]`, so they must never
            // be reached with an empty token list.
            return None;
        }
        let mut total = 0.0f64;
        let mut matched = Vec::new();
        for field in Self::allowed_fields(
            request,
            &[
                LexicalField::Name,
                LexicalField::Path,
                LexicalField::Extension,
                LexicalField::Body,
                LexicalField::Section,
                LexicalField::Ocr,
            ],
        ) {
            let Some(text) = field_terms(doc, field) else {
                continue;
            };
            let text_lower = ps_text::fold_str(text);
            let terms = tokenize(&text_lower);
            let hit = if request.and_terms
                && query_tokens.len() > 1
                && query_tokens.iter().all(|t| t.is_ascii())
            {
                // A.5.3 AND-of-terms. The conjunction itself is never
                // widened: every token must be present. Name/Path repeat the
                // single-token clause shape (word term OR bounded ngram
                // substring) because the tokenizer splits `IMG_2016` into
                // `img` + `2016` and `IMG_20160918.jpg` only satisfies
                // `2016` through the substring flank. Content fields and the
                // raw Extension field stay exact-token, matching tantivy.
                // The contiguous phrase still adds the proximity ladder.
                let substring_flank = matches!(field, LexicalField::Name | LexicalField::Path);
                let all_present = !matches!(field, LexicalField::Extension)
                    && query_tokens.iter().all(|q| {
                        (substring_flank
                            && q.chars().count() >= MIN_NGRAM
                            && q.chars().count() <= MAX_NGRAM
                            && text_lower.contains(q.as_str()))
                            || terms.iter().any(|t| t == q)
                    });
                if all_present {
                    matched.push(field);
                    total += self_boost(request, field);
                    if terms.windows(query_tokens.len()).any(|w| w == query_tokens) {
                        total += self_boost(request, field) * request.and_terms_phrase_boost;
                    }
                    continue;
                }
                false
            } else if matches!(field, LexicalField::Name | LexicalField::Path)
                && query_tokens.len() == 1
            {
                // Per-script substring floor: a lone ASCII character stays
                // below the n-gram floor and must not match ("p" must never
                // hit "presentation"), while a lone CJK/kana/hangul code
                // point is a whole token under `ps_simple` and is answered by
                // containment - the analogue of tantivy's word-field
                // RegexQuery (ADR-SEARCH-001 addendum). The predicate is the
                // same one the GUI highlighter uses.
                let token = &query_tokens[0];
                if is_lone_cjk(token) {
                    text_lower.contains(token.as_str())
                } else if token.chars().count() < MIN_NGRAM {
                    false
                } else {
                    text_lower.contains(token.as_str()) || terms.iter().any(|term| term == token)
                }
            } else if query_tokens.len() > 1 {
                // phrase: contiguous TOKEN subsequence (separators invisible).
                // Name/Path also answer a contiguous substring of any length:
                // the tantivy backend routes a >MAX_NGRAM all-CJK needle to a
                // word-field RegexQuery, so this reference backend must mirror
                // it with plain containment (F-M1 follow-up).
                let long_cjk = matches!(field, LexicalField::Name | LexicalField::Path)
                    && query_tokens.iter().all(|t| is_lone_cjk(t))
                    && query_tokens
                        .iter()
                        .map(|t| t.chars().count())
                        .sum::<usize>()
                        > MAX_NGRAM;
                if long_cjk {
                    let concat = query_tokens.concat();
                    text_lower.contains(concat.as_str()) || terms.iter().any(|term| term == &concat)
                } else {
                    terms.windows(query_tokens.len()).any(|w| w == query_tokens)
                }
            } else {
                let q = &query_tokens[0];
                terms.iter().any(|t| t == q) || terms.iter().any(|t| t.starts_with(q))
            };
            if hit {
                matched.push(field);
                total += self_boost(request, field);
                // A.5.4 combined bigram: for a CJK multi-token field hit, add
                // a bonus proportional to how many query bigrams the field
                // also contains. Mirrors the tantivy bigram `Should` clauses so
                // ranking direction agrees; never affects match/no-match.
                if query_tokens.len() > 1 && has_non_ascii(&query_tokens) {
                    let doc_bigrams: std::collections::HashSet<String> =
                        cjk_bigram_spans(&tokenize_spans(&text_lower))
                            .into_iter()
                            .map(|(g, _, _, _)| g)
                            .collect();
                    let hits = query_bigrams(&query_lower)
                        .into_iter()
                        .filter(|g| doc_bigrams.contains(g))
                        .count();
                    total += self_boost(request, field) * request.cjk_bigram_bonus * hits as f64;
                }
            }
        }
        if matched.is_empty() {
            None
        } else {
            Some((total, matched))
        }
    }

    /// AST evaluation: every top-level conjunction operand must hold in the
    /// document, while a single operand may be satisfied by any field. That
    /// cross-field OR inside a document-level AND is the reference definition
    /// of `annual report` matching `annual.txt` whose body says `report`.
    fn matches_expr(
        doc: &SearchDoc,
        request: &LexicalRequest,
        expr: &QueryExpr,
    ) -> Option<(f64, Vec<LexicalField>)> {
        if let Some(expression) = &request.filter_expr
            && !filter_expr_matches(doc, expression)
        {
            return None;
        }
        if !field_filters_match(doc, &request.filters) {
            return None;
        }
        Self::match_node(doc, request, expr)
    }

    /// Single dispatch point shared by `search` and the unit tests: the parser
    /// decides between the AST evaluator and the legacy whole-query matcher.
    fn match_doc(
        doc: &SearchDoc,
        request: &LexicalRequest,
        parsed: &ParsedQuery,
    ) -> Option<(f64, Vec<LexicalField>)> {
        match parsed.expr.as_ref() {
            Some(expr) => Self::matches_expr(doc, request, expr),
            None => Self::matches_legacy(doc, request),
        }
    }

    fn match_node(
        doc: &SearchDoc,
        request: &LexicalRequest,
        expr: &QueryExpr,
    ) -> Option<(f64, Vec<LexicalField>)> {
        match expr {
            QueryExpr::Term(text) => Self::match_term(doc, request, text),
            QueryExpr::Phrase(text) => Self::match_phrase(doc, request, text),
            QueryExpr::And {
                children,
                proximity,
            } => {
                let mut total = 0.0f64;
                let mut matched: Vec<LexicalField> = Vec::new();
                let mut positives = 0usize;
                for child in children {
                    match child {
                        QueryExpr::Not(inner) => {
                            if Self::match_node(doc, request, inner).is_some() {
                                return None;
                            }
                        }
                        other => {
                            let (score, fields) = Self::match_node(doc, request, other)?;
                            positives += 1;
                            total += score;
                            for field in fields {
                                if !matched.contains(&field) {
                                    matched.push(field);
                                }
                            }
                        }
                    }
                }
                if positives == 0 {
                    return None;
                }
                if *proximity {
                    total += Self::proximity_bonus(doc, request, children);
                }
                Some((total, matched))
            }
            QueryExpr::Or(children) => {
                let mut total = 0.0f64;
                let mut matched: Vec<LexicalField> = Vec::new();
                let mut hits = 0usize;
                for child in children {
                    if matches!(child, QueryExpr::Not(_)) {
                        continue;
                    }
                    if let Some((score, fields)) = Self::match_node(doc, request, child) {
                        hits += 1;
                        total += score;
                        for field in fields {
                            if !matched.contains(&field) {
                                matched.push(field);
                            }
                        }
                    }
                }
                if hits == 0 {
                    None
                } else {
                    Some((total, matched))
                }
            }
            QueryExpr::Not(_) => None,
        }
    }

    /// One whitespace-delimited term: its fragments must all hold in the same
    /// field, and any field may satisfy it. Mirrors `compile_term` in the
    /// tantivy backend (same match/no-match contract, same scores).
    fn match_term(
        doc: &SearchDoc,
        request: &LexicalRequest,
        text: &str,
    ) -> Option<(f64, Vec<LexicalField>)> {
        let query_lower = ps_text::fold_str(text);
        let tokens = tokenize(&query_lower);
        if tokens.is_empty() {
            return None;
        }
        let mut total = 0.0f64;
        let mut matched: Vec<LexicalField> = Vec::new();
        for field in Self::allowed_fields(
            request,
            &[
                LexicalField::Name,
                LexicalField::Path,
                LexicalField::Extension,
                LexicalField::Body,
                LexicalField::Section,
                LexicalField::Ocr,
            ],
        ) {
            if let Some(score) = Self::field_term_score(doc, request, field, &tokens, &query_lower)
            {
                total += score;
                matched.push(field);
            }
        }
        if matched.is_empty() {
            None
        } else {
            Some((total, matched))
        }
    }

    fn field_term_score(
        doc: &SearchDoc,
        request: &LexicalRequest,
        field: LexicalField,
        tokens: &[String],
        query_lower: &str,
    ) -> Option<f64> {
        let text = field_terms(doc, field)?;
        let text_lower = ps_text::fold_str(text);
        let terms = tokenize(&text_lower);
        let boost = self_boost(request, field);
        let cjk_multi = tokens.len() > 1 && has_non_ascii(tokens);
        let hit = match field {
            LexicalField::Extension => tokens.len() == 1 && text_lower == tokens[0],
            // A single whitespace-delimited CJK term has no word boundaries
            // the user can express, so it stays a contiguous phrase — the
            // same rule `compile_term` -> `field_clause` applies in tantivy.
            // Treating `季度报告` as a bag of four chars would match
            // `季度总结与报告`, which is not what the user typed.
            LexicalField::Name | LexicalField::Path => {
                name_path_term_match_with_terms(&text_lower, tokens, &terms)
            }
            LexicalField::Body | LexicalField::Section | LexicalField::Ocr if cjk_multi => {
                terms.windows(tokens.len()).any(|window| window == tokens)
            }
            LexicalField::Body | LexicalField::Section | LexicalField::Ocr => tokens
                .iter()
                .all(|token| terms.iter().any(|term| term == token)),
            LexicalField::SourceOcr
            | LexicalField::SourceAsr
            | LexicalField::SourceImageSemantic => false,
        };
        if !hit {
            return None;
        }
        let mut score = boost;
        if !cjk_multi
            && tokens.len() > 1
            && terms.windows(tokens.len()).any(|window| window == tokens)
        {
            score += boost * request.and_terms_phrase_boost;
        }
        if cjk_multi
            && matches!(
                field,
                LexicalField::Body | LexicalField::Section | LexicalField::Ocr
            )
        {
            score += boost * request.cjk_bigram_bonus * Self::bigram_hits(&text_lower, query_lower);
        }
        Some(score)
    }

    /// Quoted phrase: contiguous token sequence on phrase-capable fields.
    fn match_phrase(
        doc: &SearchDoc,
        request: &LexicalRequest,
        text: &str,
    ) -> Option<(f64, Vec<LexicalField>)> {
        let tokens = tokenize(&ps_text::fold_str(text));
        if tokens.is_empty() {
            return None;
        }
        let mut total = 0.0f64;
        let mut matched: Vec<LexicalField> = Vec::new();
        // A lone hanzi sits below MIN_NGRAM and `ps_simple` keeps a CJK run
        // as one word token, so a token-window phrase can never match it.
        // Answer it with substring containment on name/path - the same rule
        // as the unquoted single-hanzi arm and tantivy's RegexQuery.
        let single_cjk = tokens.len() == 1 && is_lone_cjk(&tokens[0]);
        for field in Self::allowed_fields(
            request,
            &[
                LexicalField::Name,
                LexicalField::Path,
                LexicalField::Body,
                LexicalField::Section,
                LexicalField::Ocr,
            ],
        ) {
            if single_cjk && matches!(field, LexicalField::Name | LexicalField::Path) {
                let Some(text) = field_terms(doc, field) else {
                    continue;
                };
                if !ps_text::fold_str(text).contains(tokens[0].as_str()) {
                    continue;
                }
                let boost = self_boost(request, field);
                total += boost;
                matched.push(field);
                continue;
            }
            let Some(text) = field_terms(doc, field) else {
                continue;
            };
            let text_lower = ps_text::fold_str(text);
            let terms = tokenize(&text_lower);
            if !terms.windows(tokens.len()).any(|window| window == tokens) {
                continue;
            }
            let boost = self_boost(request, field);
            total += boost;
            matched.push(field);
        }
        if matched.is_empty() {
            None
        } else {
            Some((total, matched))
        }
    }

    /// Ranking-only contiguous bonus for a multi-term conjunction.
    fn proximity_bonus(doc: &SearchDoc, request: &LexicalRequest, children: &[QueryExpr]) -> f64 {
        let mut tokens: Vec<String> = Vec::new();
        for child in children {
            match child {
                QueryExpr::Term(text) => tokens.extend(tokenize(&ps_text::fold_str(text))),
                _ => return 0.0,
            }
        }
        if tokens.len() < 2 {
            return 0.0;
        }
        let mut total = 0.0f64;
        for field in Self::allowed_fields(
            request,
            &[
                LexicalField::Name,
                LexicalField::Path,
                LexicalField::Body,
                LexicalField::Section,
                LexicalField::Ocr,
            ],
        ) {
            let Some(text) = field_terms(doc, field) else {
                continue;
            };
            let terms = tokenize(&ps_text::fold_str(text));
            if terms.windows(tokens.len()).any(|window| window == tokens) {
                total += self_boost(request, field) * request.and_terms_phrase_boost;
            }
        }
        total
    }

    fn bigram_hits(text_lower: &str, query_lower: &str) -> f64 {
        let doc_bigrams: std::collections::HashSet<String> =
            cjk_bigram_spans(&tokenize_spans(text_lower))
                .into_iter()
                .map(|(bigram, _, _, _)| bigram)
                .collect();
        query_bigrams(query_lower)
            .into_iter()
            .filter(|bigram| doc_bigrams.contains(bigram))
            .count() as f64
    }
}

fn self_boost(request: &LexicalRequest, field: LexicalField) -> f64 {
    request.boosts.get(&field).copied().unwrap_or(1.0)
}

/// True when any token contains a non-ASCII character (CJK etc.).
fn has_non_ascii(tokens: &[String]) -> bool {
    tokens.iter().any(|tk| !tk.is_ascii())
}

/// The Name/Path substring rule, exposed so search-side consumers (the
/// folder-hit fold) answer "does this directory component match the query"
/// with exactly the backend's semantics instead of a look-alike copy.
///
/// `text_lower` is the lowercased candidate text (a file name, a path, or one
/// directory component). A multi-token CJK query is a contiguous phrase; any
/// other query needs every token present (2..=MAX_NGRAM chars) or the exact
/// whitespace word. Mirrors `field_term_score`'s Name/Path arms.
#[must_use]
pub fn name_path_term_match(text_lower: &str, tokens: &[String]) -> bool {
    name_path_term_match_with_terms(text_lower, tokens, &tokenize(text_lower))
}

/// [`name_path_term_match`] with the caller's already-computed [`tokenize`]
/// of `text_lower`. The caller must pass exactly `tokenize(text_lower)`; the
/// folder fold reuses one tokenization of a directory component across every
/// query leaf (hot path).
#[must_use]
pub fn name_path_term_match_with_terms(
    text_lower: &str,
    tokens: &[String],
    terms: &[String],
) -> bool {
    let cjk_multi = tokens.len() > 1 && has_non_ascii(tokens);
    if cjk_multi {
        let concat = tokens.concat();
        text_lower.contains(concat.as_str()) || terms.iter().any(|term| term == &concat)
    } else if tokens.len() == 1 && is_lone_cjk(&tokens[0]) {
        // Lone CJK/kana/hangul code point: substring containment, matching
        // tantivy's word-field RegexQuery and the GUI highlighter.
        text_lower.contains(tokens[0].as_str())
    } else if tokens.len() == 1 && tokens[0].chars().count() < MIN_NGRAM {
        // A lone ASCII char stays rejected by the ngram floor.
        false
    } else {
        tokens.iter().all(|token| {
            (token.chars().count() >= MIN_NGRAM
                && token.chars().count() <= MAX_NGRAM
                && text_lower.contains(token.as_str()))
                || terms.iter().any(|term| term == token)
        })
    }
}

/// Same envelope as tantivy_backend::fuzzy_distance (one policy, two impls).
fn fuzzy_distance(token: &str) -> u8 {
    if token.chars().count() >= 6 { 2 } else { 1 }
}

/// Early-exit DP; `None`-free bounded variant capped at 2 so the scan cannot
/// blow O(n²) on long file paths.
fn edit_distance_bounded(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let best = (prev[j] + cost, cur[j] + 1, prev[j + 1] + 1);
            cur.push(best.0.min(best.1).min(best.2));
        }
        if cur.iter().copied().min().unwrap_or(usize::MAX) > 2 {
            return 3;
        }
        prev = cur;
    }
    prev[b.len()]
}

impl SearchBackend for MemoryBackend {
    fn open(_dir: &Path) -> LexicalResult<Self> {
        Ok(Self {
            state: RwLock::new(State {
                docs: HashMap::new(),
                commit_id: 0,
            }),
            generation: AtomicU64::new(1),
        })
    }

    fn apply_batch(&self, ops: &[IndexOp]) -> LexicalResult<CommitToken> {
        if ops.len() > MAX_BATCH_OPS {
            return Err(LexicalError::BatchTooLarge(ops.len()));
        }
        let mut state = self
            .state
            .write()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        for op in ops {
            match op {
                IndexOp::Upsert(doc) => {
                    state.docs.insert(doc.object_id, doc.clone());
                }
                IndexOp::Delete(id) => {
                    state.docs.remove(id);
                }
            }
        }
        state.commit_id += 1;
        Ok(CommitToken::new(state.commit_id))
    }
    fn search(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        request.validate()?;
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        // One parser for both backends: explicit `|` / `-` / `!` / quoted
        // phrases mean the same thing here as in tantivy, and an operator-free
        // query with `and_terms == false` still uses the legacy whole-query
        // path so the reference phrase semantics do not drift.
        let parsed = parse_query(&request.query, request.and_terms)?;

        // Reference impl: full scan. Resource-bounded Top-K pruning
        // (BlockWAND etc.) is a production-engine responsibility.
        let mut hits: Vec<LexicalHit> = state
            .docs
            .iter()
            .filter_map(|(id, doc_data)| {
                let (score, matched) = Self::match_doc(doc_data, request, &parsed)?;
                let (name, path) = Self::display(doc_data);
                Some(LexicalHit {
                    object_id: *id,
                    parent: doc_data.parent_object_id,
                    score,
                    matched,
                    section: doc_data
                        .fields
                        .get(&LexicalField::Section)
                        .filter(|s| !s.is_empty())
                        .cloned(),
                    name,
                    path,
                    extension: doc_data
                        .fields
                        .get(&LexicalField::Extension)
                        .cloned()
                        .unwrap_or_default(),
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.object_id.cmp(&b.object_id))
        });
        hits.truncate(request.top_k);
        Ok(LexicalTopK {
            generation_id: self.generation.load(Ordering::Relaxed),
            hits,
        })
    }

    /// Reference fuzzy (§37.3): Name/Path tokens within a bounded edit
    /// distance of any query token. Distance mirrors the tantivy policy —
    /// long tokens may stretch to 2, short stay at 1 — so both backends
    /// broaded the SAME fallback envelope.
    fn search_fuzzy(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        request.validate()?;
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        // Explicit syntax is exact: a bounded typo fallback must never
        // resurrect an excluded term (`-music`) or drop an OR branch.
        let parsed = parse_query(&request.query, request.and_terms)?;
        if parsed.explicit {
            return Ok(LexicalTopK {
                generation_id: self.generation.load(Ordering::Relaxed),
                hits: Vec::new(),
            });
        }
        let query_lower = ps_text::fold_str(&request.query);
        // §37.3 stays ASCII-only (§`fuzzy_eligible`): single CJK characters
        // are one edit away from every other character, so the fallback would
        // otherwise recall the whole index for any missed Chinese query.
        let all_tokens = tokenize(&query_lower);
        let query_tokens: Vec<String> = all_tokens
            .iter()
            .filter(|token| fuzzy_eligible(token))
            .cloned()
            .collect();
        // A.5.3 strict conjunction: CJK tokens are excluded from the fuzzy
        // envelope, so a mixed multiword query would otherwise drop every CJK
        // requirement and turn AND into OR. Skip the fallback instead.
        if request.and_terms && all_tokens.len() > 1 && query_tokens.len() != all_tokens.len() {
            return Ok(LexicalTopK {
                generation_id: self.generation.load(Ordering::Relaxed),
                hits: Vec::new(),
            });
        }
        // A.5.3: mirror the tantivy fallback — with AND-of-terms set and
        // more than one ASCII token, every token must match on Name or Path.
        let conjunctive = request.and_terms && query_tokens.len() > 1;
        let mut hits: Vec<LexicalHit> = state
            .docs
            .iter()
            .filter_map(|(id, doc_data)| {
                if !field_filters_match(doc_data, &request.filters) {
                    return None;
                }
                let mut total = 0.0f64;
                let mut matched = Vec::new();
                let mut covered = if conjunctive {
                    vec![false; query_tokens.len()]
                } else {
                    Vec::new()
                };
                for field in [LexicalField::Name, LexicalField::Path] {
                    let Some(text) = field_terms(doc_data, field) else {
                        continue;
                    };
                    let terms = tokenize(&ps_text::fold_str(text));
                    let mut hit = false;
                    for term in &terms {
                        let mut term_hit = false;
                        for (index, q) in query_tokens.iter().enumerate() {
                            if edit_distance_bounded(term, q) <= usize::from(fuzzy_distance(q)) {
                                term_hit = true;
                                if conjunctive {
                                    covered[index] = true;
                                }
                            }
                        }
                        if term_hit {
                            hit = true;
                            if !conjunctive || covered.iter().all(|hit| *hit) {
                                break;
                            }
                        }
                    }
                    if hit {
                        matched.push(field);
                        total += self_boost(request, field);
                    }
                }
                if conjunctive && covered.iter().any(|hit| !*hit) {
                    return None;
                }
                if matched.is_empty() {
                    return None;
                }
                let (name, path) = Self::display(doc_data);
                Some(LexicalHit {
                    object_id: *id,
                    parent: doc_data.parent_object_id,
                    score: total,
                    matched,
                    section: doc_data
                        .fields
                        .get(&LexicalField::Section)
                        .filter(|s| !s.is_empty())
                        .cloned(),
                    name,
                    path,
                    extension: doc_data
                        .fields
                        .get(&LexicalField::Extension)
                        .cloned()
                        .unwrap_or_default(),
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.object_id.cmp(&b.object_id))
        });
        hits.truncate(request.top_k);
        Ok(LexicalTopK {
            generation_id: self.generation.load(Ordering::Relaxed),
            hits,
        })
    }

    fn reload(&self) -> LexicalResult<()> {
        // Reference backend holds all state in memory; nothing to re-read.
        Ok(())
    }

    fn compact(&self, _budget: CompactBudget) -> LexicalResult<()> {
        // Reference backend has no segments; vacuously compacted.
        Ok(())
    }

    fn get(&self, object_id: ObjectId) -> LexicalResult<Option<SearchDoc>> {
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        Ok(state.docs.get(&object_id).cloned())
    }

    fn stats(&self) -> LexicalResult<SearchStats> {
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        Ok(SearchStats {
            doc_count: u64::try_from(state.docs.len()).unwrap_or(u64::MAX),
            segment_count: 1,
            segments: vec![crate::SegmentId(0)],
            generation_id: self.generation.load(Ordering::Relaxed),
            ..SearchStats::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str) -> Vec<(String, usize, usize)> {
        tokenize_spans(text)
    }

    /// Fold expansions must keep one source byte range: an ASCII run that
    /// grew or shrank during folding still points at the original bytes.
    #[test]
    fn folded_expansions_keep_source_spans() {
        let s = spans("café Straße ＡＢ");
        assert_eq!(s[0], ("cafe".to_owned(), 0, 5));
        assert_eq!(s[1], ("strasse".to_owned(), 6, 13));
        assert_eq!(s[2], ("ab".to_owned(), 14, 20));
        for (_, from, to) in &s {
            assert!(from < to, "span must be non-empty");
            assert!(*to <= "café Straße ＡＢ".len());
        }
    }

    /// Folding happens before bigram construction, so traditional and
    /// simplified spellings share one bigram alphabet and a folded
    /// expansion cannot invent a CJK adjacency.
    #[test]
    fn cjk_bigram_spans_use_folded_characters() {
        let grams: Vec<String> = cjk_bigram_spans(&spans("臺灣北京"))
            .into_iter()
            .map(|(t, _, _, _)| t)
            .collect();
        assert_eq!(grams, ["台湾", "湾北", "北京"]);
        // `Straße` folds into one ASCII run and never fuses with a hanzi.
        assert!(cjk_bigram_spans(&spans("Straße北京")).len() == 1);
    }

    #[test]
    fn cjk_bigram_joins_adjacent_hanzi() {
        let g = cjk_bigram_spans(&spans("北京大学"));
        let grams: Vec<&str> = g.iter().map(|(t, _, _, _)| t.as_str()).collect();
        assert_eq!(grams, ["北京", "京大", "大学"]);
        // positions stack on the first char's unigram index
        assert_eq!(
            g.iter().map(|(_, p, _, _)| *p).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        // byte spans span both chars
        assert_eq!((g[0].2, g[0].3), (0, 6));
    }

    #[test]
    fn cjk_bigram_skips_ascii_adjacency() {
        // ASCII letter touching a hanzi must not fuse.
        assert!(
            cjk_bigram_spans(&spans("ab北京")).is_empty()
                || cjk_bigram_spans(&spans("ab北京"))
                    .iter()
                    .all(|(t, _, _, _)| t == "北京")
        );
    }

    #[test]
    fn cjk_bigram_skips_separator_gap() {
        // a comma between two hanzi breaks adjacency.
        assert!(cjk_bigram_spans(&spans("北,京")).is_empty());
    }

    #[test]
    fn combined_index_has_unigrams_then_bigrams() {
        let toks = combined_index_spans("北京");
        // unigrams 北(pos0) 京(pos1) then bigram 北京(pos0)
        assert!(toks.iter().any(|(t, p, _, _)| t == "北" && *p == 0));
        assert!(toks.iter().any(|(t, p, _, _)| t == "京" && *p == 1));
        assert!(toks.iter().any(|(t, p, _, _)| t == "北京" && *p == 0));
    }

    #[test]
    fn query_bigrams_sorted_and_deduped() {
        // "北京京" → overlapping 北京 (北+京) and 京京 (京+京); deduped + byte-sorted.
        let b = query_bigrams("北京京");
        assert_eq!(b, vec!["京京", "北京"]);
        assert!(b.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn query_bigrams_empty_for_ascii() {
        assert!(query_bigrams("hello").is_empty());
    }

    #[test]
    fn has_non_ascii_detects_cjk() {
        assert!(has_non_ascii(&["hello".into(), "北".into()]));
        assert!(!has_non_ascii(&["hello".into()]));
    }

    #[test]
    fn whitespace_and_punctuation_only_query_matches_nothing() {
        for query in [" ", "   ", "\t\n", "\u{00A0}", "\u{3000}", "，。！"] {
            assert!(
                try_match(&doc(LexicalField::Name, "report notes.txt"), &req(query)).is_none(),
                "term-free query {query:?} must match nothing"
            );
        }
        // A dangling negation is malformed syntax, not a term-free query.
        assert!(matches!(
            parse_query(" - - ", false),
            Err(LexicalError::QuerySyntax(_))
        ));
    }

    #[test]
    fn and_terms_requires_every_space_separated_term() {
        let request = LexicalRequest {
            query: "report notes".into(),
            and_terms: true,
            ..req("")
        };
        assert!(try_match(&doc(LexicalField::Name, "report.txt"), &request).is_none());
        assert!(try_match(&doc(LexicalField::Name, "report notes.txt"), &request).is_some());
    }

    #[test]
    fn contiguous_and_terms_phrase_outranks_scattered_terms() {
        let request = LexicalRequest {
            query: "report notes".into(),
            and_terms: true,
            ..req("")
        };
        let phrase = try_match(&doc(LexicalField::Name, "report notes draft.txt"), &request)
            .expect("contiguous terms must hit");
        let scattered = try_match(&doc(LexicalField::Name, "report of notes.txt"), &request)
            .expect("scattered terms must hit");
        assert!(
            phrase.0 > scattered.0,
            "phrase {} must beat scattered {}",
            phrase.0,
            scattered.0
        );
    }

    fn req(query: &str) -> LexicalRequest {
        LexicalRequest {
            query: query.into(),
            top_k: 10,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        }
    }

    fn doc(field: LexicalField, text: &str) -> SearchDoc {
        SearchDoc::new(ObjectId(1), HashMap::from([(field, text.into())]))
    }

    fn try_match(doc: &SearchDoc, request: &LexicalRequest) -> Option<(f64, Vec<LexicalField>)> {
        let parsed = parse_query(&request.query, request.and_terms).expect("query parses");
        MemoryBackend::match_doc(doc, request, &parsed)
    }

    #[test]
    fn name_single_hanzi_matches_by_containment() {
        // ADR-SEARCH-001 addendum: a lone hanzi has no word-token boundary to
        // hit (`ps_simple` keeps a CJK run whole), so substring containment
        // answers it. Every name containing it matches; a missing one does not.
        assert!(try_match(&doc(LexicalField::Name, "北京大学.txt"), &req("北")).is_some());
        assert!(try_match(&doc(LexicalField::Name, "北京大学.txt"), &req("学")).is_some());
        assert!(try_match(&doc(LexicalField::Name, "北京大学.txt"), &req("南")).is_none());
        // The ASCII floor is untouched: one ASCII char stays below MIN_NGRAM.
        assert!(try_match(&doc(LexicalField::Name, "cat.jpg"), &req("c")).is_none());
    }

    #[test]
    fn is_lone_cjk_covers_every_single_non_ascii_code_point() {
        // The rule is script-wide, not a character list: any one non-ASCII
        // code point is a complete token under `ps_simple`.
        assert!(is_lone_cjk("猫"));
        assert!(is_lone_cjk("の"));
        assert!(is_lone_cjk("한"));
        assert!(!is_lone_cjk("a"));
        assert!(!is_lone_cjk(""));
        assert!(!is_lone_cjk("电脑"));
        assert!(!is_lone_cjk("a猫"));
        assert_eq!(MIN_CJK_UNITS, 1);
    }

    #[test]
    fn body_single_code_point_matches_every_cjk_script() {
        assert!(try_match(&doc(LexicalField::Body, "这里有猫"), &req("猫")).is_some());
        assert!(try_match(&doc(LexicalField::Body, "这里有猫"), &req("狗")).is_none());
        assert!(try_match(&doc(LexicalField::Body, "ねこが好き"), &req("ね")).is_some());
        assert!(try_match(&doc(LexicalField::Body, "한국어 문서"), &req("한")).is_some());
    }

    #[test]
    fn path_single_hanzi_matches_the_same_component() {
        assert!(name_path_term_match("d:/照片/猫.jpg", &tokenize("猫")));
        assert!(!name_path_term_match("d:/照片/狗.jpg", &tokenize("猫")));
        // The ASCII floor is unchanged on the shared helper as well.
        assert!(!name_path_term_match("d:/photos/cat.jpg", &tokenize("c")));
    }

    #[test]
    fn name_multichar_substring_hits() {
        assert!(try_match(&doc(LexicalField::Name, "北京大学.txt"), &req("北京")).is_some());
    }

    #[test]
    fn name_long_cjk_substring_matches_any_length() {
        // MAX_NGRAM boundary -1 / boundary / +1 / +2: 7 and 8 chars are in
        // the ngram dictionary, 9 and 10 need the substring fallback that
        // mirrors tantivy's `long_substring_query`.
        let name = "一二三四五六七八九十.txt";
        for needle in [
            "一二三四五六七",
            "一二三四五六七八",
            "一二三四五六七八九",
            "一二三四五六七八九十",
        ] {
            assert!(
                try_match(&doc(LexicalField::Name, name), &req(needle)).is_some(),
                "missed {needle}"
            );
        }
        // Above the boundary but absent: containment must not invent a hit.
        assert!(try_match(&doc(LexicalField::Name, name), &req("一二三四五六七八一")).is_none());
        // Path components share the same arms through the folder fold helper.
        assert!(name_path_term_match(
            "d:/资料/一二三四五六七八九十.pdf",
            &tokenize("三四五六七八九十")
        ));
        assert!(!name_path_term_match(
            "d:/资料/一二三四五六七八九十.pdf",
            &tokenize("三四五六七八九一")
        ));
    }

    #[test]
    fn body_cjk_phrase_gets_bigram_bonus() {
        let hit = try_match(&doc(LexicalField::Body, "北京大学图书馆"), &req("北京大学"))
            .expect("phrase must hit");
        // base self_boost is 1.0; three query bigrams (北京/京大/大学) all
        // present → 1.0 + 3 * 0.5 = 2.5, proving the bigram bonus applied.
        assert!((hit.0 - 2.5).abs() < 1e-9, "score {0}", hit.0);
    }

    #[test]
    fn source_tags_are_exact_filters_and_never_match_query_text() {
        let backend = MemoryBackend::open(Path::new("memory")).expect("memory backend");
        for object_id in 1..=3u64 {
            let mut fields = HashMap::new();
            fields.insert(LexicalField::Name, "media".to_owned());
            fields.insert(LexicalField::Path, format!("D:/media/{object_id}.bin"));
            let source = match object_id {
                1 => LexicalField::SourceOcr,
                2 => LexicalField::SourceAsr,
                _ => LexicalField::SourceImageSemantic,
            };
            fields.insert(source, "1".to_owned());
            backend
                .apply_batch(&[IndexOp::Upsert(SearchDoc {
                    object_id: ObjectId(object_id),
                    parent_object_id: None,
                    fields,
                })])
                .expect("upsert tagged doc");
        }
        for (source, object_id) in [
            (LexicalField::SourceOcr, 1),
            (LexicalField::SourceAsr, 2),
            (LexicalField::SourceImageSemantic, 3),
        ] {
            let hits = backend
                .search(&LexicalRequest {
                    query: "media".to_owned(),
                    top_k: 10,
                    boosts: HashMap::new(),
                    filter_expr: None,
                    filters: vec![FieldFilter::exact(source, "1")],
                    and_terms: false,
                    ..Default::default()
                })
                .expect("search source filter");
            assert_eq!(hits.hits.len(), 1, "{source:?}: {hits:?}");
            assert_eq!(hits.hits[0].object_id, ObjectId(object_id));
        }
        let text_hits = backend
            .search(&LexicalRequest {
                query: "1".to_owned(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: Vec::new(),
                and_terms: false,
                ..Default::default()
            })
            .expect("query source tag");
        assert!(text_hits.hits.is_empty(), "{text_hits:?}");
    }

    #[test]
    fn not_path_prefix_excludes_directory_without_sibling_boundary_loss() {
        let backend = MemoryBackend::open(Path::new("memory")).expect("memory backend");
        for (object_id, path) in [
            (1u64, "D:/root/in/shared.txt"),
            (2, "D:/root/in2/shared.txt"),
            (3, "D:/root/elsewhere/shared.txt"),
        ] {
            let mut fields = HashMap::new();
            fields.insert(LexicalField::Name, "shared.txt".to_owned());
            fields.insert(LexicalField::Path, path.to_owned());
            backend
                .apply_batch(&[IndexOp::Upsert(SearchDoc {
                    object_id: ObjectId(object_id),
                    parent_object_id: None,
                    fields,
                })])
                .expect("upsert excluded-path fixture");
        }
        let hits = backend
            .search(&LexicalRequest {
                query: "shared".to_owned(),
                top_k: 10,
                boosts: HashMap::new(),
                filter_expr: None,
                filters: vec![FieldFilter::not_path_prefix("D:/root/in")],
                and_terms: false,
                ..Default::default()
            })
            .expect("not-path-prefix search");
        let mut ids: Vec<u64> = hits.hits.iter().map(|hit| hit.object_id.0).collect();
        ids.sort_unstable();
        assert_eq!(ids, [2, 3]);
    }

    #[test]
    fn filter_expr_all_any_not_matches_reference_semantics() {
        let backend = MemoryBackend::open(Path::new("memory")).expect("memory backend");
        for (object_id, extension, path) in [
            (1u64, "jpg", "D:/root/in/photo.jpg"),
            (2, "png", "D:/root/in/photo.png"),
            (3, "png", "D:/root/elsewhere/photo.png"),
        ] {
            let mut fields = HashMap::new();
            fields.insert(LexicalField::Name, "photo".to_owned());
            fields.insert(LexicalField::Extension, extension.to_owned());
            fields.insert(LexicalField::Path, path.to_owned());
            backend
                .apply_batch(&[IndexOp::Upsert(SearchDoc {
                    object_id: ObjectId(object_id),
                    parent_object_id: None,
                    fields,
                })])
                .expect("upsert filter fixture");
        }
        let request = LexicalRequest {
            query: "photo".into(),
            top_k: 10,
            boosts: HashMap::new(),
            filter_expr: Some(FilterExpr::All(vec![
                FilterExpr::Any(vec![
                    FilterExpr::leaf(FieldFilter::exact(LexicalField::Extension, "jpg")),
                    FilterExpr::leaf(FieldFilter::exact(LexicalField::Extension, "png")),
                ]),
                FilterExpr::Not(Box::new(FilterExpr::leaf(FieldFilter::path_prefix(
                    "D:/root/in",
                )))),
            ])),
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        };
        let hits = backend.search(&request).expect("boolean filter search");
        assert_eq!(
            hits.hits
                .iter()
                .map(|hit| hit.object_id.0)
                .collect::<Vec<_>>(),
            [3]
        );
    }
    #[test]
    fn allowed_fields_none_returns_default_and_some_narrows_in_caller_order() {
        let default = [LexicalField::Name, LexicalField::Path, LexicalField::Body];
        let none = LexicalRequest::default();
        assert_eq!(
            MemoryBackend::allowed_fields(&none, &default),
            default.to_vec()
        );
        let mut request = LexicalRequest {
            search_fields: Some(vec![
                LexicalField::Body,
                LexicalField::Name,
                LexicalField::Body,
                LexicalField::Extension,
                LexicalField::SourceImageSemantic,
            ]),
            ..Default::default()
        };
        // Caller order wins, duplicates collapse, and fields outside the
        // backend default (extension here, Source* always) are dropped.
        assert_eq!(
            MemoryBackend::allowed_fields(&request, &default),
            vec![LexicalField::Body, LexicalField::Name]
        );
        request.search_fields = Some(Vec::new());
        assert!(MemoryBackend::allowed_fields(&request, &default).is_empty());
        request.search_fields = Some(vec![LexicalField::SourceOcr]);
        assert!(MemoryBackend::allowed_fields(&request, &default).is_empty());
    }
}
