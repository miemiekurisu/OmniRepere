#![forbid(unsafe_code)]
//! Shared, deterministic text folding for query and index paths.
//!
//! One choke point keeps the reference backend, the tantivy tokenizers and the
//! engine-side comparison helpers bit-for-bit consistent:
//!
//! 1. full-width ASCII (`U+FF01..=U+FF5E`) and ideographic space (`U+3000`),
//! 2. Unicode lowercase (may expand to several code points),
//! 3. combining diacritics `U+0300..=U+036F` dropped (NFD input),
//! 4. Latin diacritic/ligature folding (`café` -> `cafe`, `ß` -> `ss`),
//! 5. Traditional -> Simplified single-character folding (OpenCC table).
//!
//! No NFKC, no half-width katakana, no Cyrillic/Greek folding: those would
//! change user-visible semantics beyond what search needs and are deliberately
//! out of scope.

mod latin_fold;
mod ts_characters;

use std::borrow::Cow;

use latin_fold::LATIN_FOLD;
use ts_characters::TS_CHARACTERS;

/// Fold `text` into `out` (appending; `out` is not cleared).
pub fn fold_into(out: &mut String, text: &str) {
    for ch in text.chars() {
        fold_source_char(ch, out);
    }
}

/// Fold `text` into a new [`String`].
#[must_use]
pub fn fold_str(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    fold_into(&mut out, text);
    out
}

/// Does folding change `text` at all? Cheap pre-check that lets hot callers
/// borrow the original string instead of allocating a copy.
#[must_use]
pub fn needs_folding(text: &str) -> bool {
    text.chars().any(char_needs_fold)
}

/// Fold `text` only when it would change, borrowing the original otherwise.
#[must_use]
pub fn folded(text: &str) -> Cow<'_, str> {
    if needs_folding(text) {
        Cow::Owned(fold_str(text))
    } else {
        Cow::Borrowed(text)
    }
}

/// Would [`fold_source_char`] emit exactly `ch` itself?
fn char_needs_fold(ch: char) -> bool {
    if fold_width(ch) != ch {
        return true;
    }
    let mut lower = ch.to_lowercase();
    if lower.next() != Some(ch) || lower.next().is_some() {
        return true;
    }
    ('\u{0300}'..='\u{036F}').contains(&ch)
        || LATIN_FOLD
            .binary_search_by_key(&ch, |(key, _)| *key)
            .is_ok()
        || TS_CHARACTERS
            .binary_search_by_key(&ch, |(key, _)| *key)
            .is_ok()
}

/// Fold `text` and keep, for every output code point, the byte span of the
/// source character it came from. Expansions (`ß` -> `ss`) share one span.
#[must_use]
pub fn fold_chars(text: &str) -> Vec<(char, usize, usize)> {
    let mut out = Vec::with_capacity(text.len());
    let mut buffer = String::new();
    for (offset, ch) in text.char_indices() {
        let end = offset + ch.len_utf8();
        buffer.clear();
        fold_source_char(ch, &mut buffer);
        for folded in buffer.chars() {
            out.push((folded, offset, end));
        }
    }
    out
}

/// Fold one source character, appending zero or more code points.
fn fold_source_char(ch: char, out: &mut String) {
    let ch = fold_width(ch);
    for lower in ch.to_lowercase() {
        fold_lower_char(lower, out);
    }
}

/// Full-width ASCII -> ASCII, ideographic space -> ASCII space.
fn fold_width(ch: char) -> char {
    if ('\u{FF01}'..='\u{FF5E}').contains(&ch) {
        // The range is deliberate and contiguous, so the subtraction cannot
        // leave the ASCII range.
        char::from((ch as u32 - 0xFEE0) as u8)
    } else if ch == '\u{3000}' {
        ' '
    } else {
        ch
    }
}

/// Fold one already-lowercased code point.
fn fold_lower_char(ch: char, out: &mut String) {
    if ('\u{0300}'..='\u{036F}').contains(&ch) {
        return;
    }
    if let Ok(index) = LATIN_FOLD.binary_search_by_key(&ch, |(key, _)| *key) {
        out.push_str(LATIN_FOLD[index].1);
        return;
    }
    if let Ok(index) = TS_CHARACTERS.binary_search_by_key(&ch, |(key, _)| *key) {
        out.push(TS_CHARACTERS[index].1);
        return;
    }
    out.push(ch);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_latin_diacritics_and_ligatures() {
        assert_eq!(fold_str("café"), "cafe");
        assert_eq!(fold_str("Straße"), "strasse");
        assert_eq!(fold_str("Ærø"), "aero");
        assert_eq!(fold_str("Œuvre"), "oeuvre");
        assert_eq!(fold_str("naïve Đþ"), "naive dth");
    }

    #[test]
    fn folds_traditional_to_simplified() {
        assert_eq!(fold_str("繁體中文"), "繁体中文");
        assert_eq!(fold_str("電腦"), "电脑");
        assert_eq!(fold_str("學說"), "学说");
    }

    #[test]
    fn folds_full_width_and_ideographic_space() {
        assert_eq!(fold_str("ＡＢＣ１２３"), "abc123");
        assert_eq!(fold_str("！＃"), "!#");
        assert_eq!(fold_str("a\u{3000}b"), "a b");
    }

    #[test]
    fn full_width_range_edges_fold() {
        assert_eq!(fold_str("\u{FF01}"), "!");
        assert_eq!(fold_str("\u{FF5E}"), "~");
        // Neighbours of the range are left untouched.
        assert_eq!(fold_str("\u{FF00}"), "\u{FF00}");
        assert_eq!(fold_str("\u{FF5F}"), "\u{FF5F}");
    }

    #[test]
    fn drops_combining_diacritics() {
        assert_eq!(fold_str("cafe\u{0301}"), "cafe");
        assert_eq!(fold_str("\u{0300}x"), "x");
        // The last mark inside the range and the first outside it.
        assert_eq!(fold_str("a\u{036F}"), "a");
        assert_eq!(fold_str("a\u{0375}"), "a\u{0375}");
        // Lowercasing U+0130 expands to `i` + combining dot, then drops it.
        assert_eq!(fold_str("\u{0130}"), "i");
    }

    #[test]
    fn leaves_kana_hangul_and_emoji_unchanged() {
        assert_eq!(fold_str("ひらがなカタカナ"), "ひらがなカタカナ");
        assert_eq!(fold_str("한글"), "한글");
        assert_eq!(fold_str("🙂🚀"), "🙂🚀");
    }

    #[test]
    fn empty_and_ascii_identity() {
        assert_eq!(fold_str(""), "");
        assert_eq!(fold_str("plain ASCII 123"), "plain ascii 123");
    }

    #[test]
    fn folding_is_idempotent() {
        for input in ["café", "繁體", "ＡＢＣ　１２３", "Straße", "🙂한글"] {
            let once = fold_str(input);
            assert_eq!(fold_str(&once), once, "input {input:?}");
        }
    }

    #[test]
    fn fold_into_appends_and_matches_fold_str() {
        let mut out = String::from("prefix:");
        fold_into(&mut out, "Café");
        assert_eq!(out, "prefix:cafe");
        assert_eq!(out, format!("prefix:{}", fold_str("Café")));
    }

    #[test]
    fn folded_borrows_when_nothing_changes() {
        assert!(matches!(folded("plain ascii 123"), Cow::Borrowed(_)));
        assert!(matches!(folded("已经简体"), Cow::Borrowed(_)));
        match folded("Café") {
            Cow::Owned(value) => assert_eq!(value, "cafe"),
            Cow::Borrowed(value) => panic!("expected owned fold, got {value:?}"),
        }
        assert!(needs_folding("ＡＢＣ"));
        assert!(needs_folding("café"));
        assert!(needs_folding("繁體"));
        assert!(!needs_folding("abc 123 简体"));
        assert!(!needs_folding("ひらがな한글🙂"));
    }

    #[test]
    fn fold_chars_reports_source_spans() {
        let text = "aßé";
        let folded: String = fold_chars(text).iter().map(|(ch, _, _)| *ch).collect();
        assert_eq!(folded, "asse");
        assert_eq!(
            fold_chars(text),
            vec![('a', 0, 1), ('s', 1, 3), ('s', 1, 3), ('e', 3, 5),]
        );
    }

    #[test]
    fn fold_chars_spans_cover_every_source_byte_in_order() {
        let text = "Ａ\u{3000}É";
        let spans = fold_chars(text);
        assert_eq!(spans, vec![('a', 0, 3), (' ', 3, 6), ('e', 6, 8)]);
        let mut last_end = 0;
        for (_, from, to) in spans {
            assert!(from >= last_end);
            assert!(to > from);
            last_end = to;
        }
    }

    #[test]
    fn fold_chars_handles_empty_input() {
        assert!(fold_chars("").is_empty());
    }

    proptest::proptest! {
        #[test]
        fn fold_str_is_deterministic_and_idempotent(input in ".*") {
            let once = fold_str(&input);
            proptest::prop_assert_eq!(fold_str(&input), once.clone());
            proptest::prop_assert_eq!(fold_str(&once), once);
        }

        #[test]
        fn fold_chars_offsets_are_monotonic(input in ".*") {
            let mut previous_from = 0;
            let mut previous_to = 0;
            for (_, from, to) in fold_chars(&input) {
                proptest::prop_assert!(from >= previous_from);
                proptest::prop_assert!(to > from);
                previous_from = from;
                previous_to = to;
            }
            proptest::prop_assert!(previous_to <= input.len());
        }
    }
}
