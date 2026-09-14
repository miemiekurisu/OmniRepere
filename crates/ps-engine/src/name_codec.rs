//! Non-native-encoding file-name retrieval variants.
//!
//! Linux/macOS filenames are raw bytes; non-UTF-8 names (commonly GBK from
//! Chinese download pipelines) stay invisible to text queries after the
//! mandated lossy projection (`to_string_lossy` → U+FFFD). Identity is never
//! affected (raw bytes / object_id, doc §34); this module only mints
//! retrieval text variants, placed into the object doc's lexical body so the
//! query path (fields/boosts/tokenizers) stays byte-for-byte unchanged.
//!
//! Performance contract: UTF-8 names — the overwhelming majority and all of
//! Windows (NTFS stores UTF-16 natively) — take the zero-allocation
//! `from_utf8` fast path and mint no variant. Only genuinely non-UTF-8 byte
//! names pay at most three O(n) decode attempts, bounded by the OS filename
//! length limit.
//!
//! Fidelity contract: GB18030/BIG5/Shift_JIS byte ranges overlap heavily, so
//! EVERY error-free decode becomes a variant instead of guessing one winner —
//! wrong-guess text can only widen recall noise for corrupted guesses, never
//! lose the correct one, and the variant count is bounded by DECODERS.len().

/// Decoding attempts: simplified Chinese, traditional Chinese, Japanese —
/// the sources of byte-level filenames seen in this product's mounts.
const DECODERS: [&encoding_rs::Encoding; 3] = [
    encoding_rs::GB18030,
    encoding_rs::BIG5,
    encoding_rs::SHIFT_JIS,
];

/// Retrieval text variants for a raw filename byte string.
///
/// Empty when the bytes are valid UTF-8 (the name field already carries the
/// exact text) or when no decoder succeeds cleanly — a corrupt or unknown
/// encoding then degrades to the lossy projection only, silently. Each
/// variant is capped by the OS filename length (≤ 255×4 bytes), so no
/// unbounded allocation is reachable from user data.
#[must_use]
pub fn name_text_variants(bytes: &[u8]) -> Vec<String> {
    // Fast path: exact UTF-8 text is already indexed via the name field.
    if std::str::from_utf8(bytes).is_ok() {
        return Vec::new();
    }
    let mut variants: Vec<String> = Vec::with_capacity(DECODERS.len());
    for encoding in DECODERS {
        // `decode` sniffs a BOM (irrelevant for FS names but harmless) and
        // reports decode validity via had_errors; error-free decodes are
        // the only accepted variants.
        let (text, _encoding, had_errors) = encoding.decode(bytes);
        if !had_errors
            && !text.is_empty()
            // An all-ASCII decode of a non-UTF-8 byte name means the input
            // contained only unmapped-but-ASCII-decodable control bytes;
            // such a variant adds noise without recall value.
            && !text.is_ascii()
            && !variants.iter().any(|existing| existing == text.as_ref())
        {
            variants.push(text.into_owned());
        }
    }
    variants
}

#[cfg(test)]
mod tests {
    use super::name_text_variants;

    #[test]
    fn utf8_fast_path_mints_no_variant() {
        assert!(name_text_variants("吸血姬美夕TV26.mp4".as_bytes()).is_empty());
        assert!(name_text_variants(b"plain.txt").is_empty());
        assert!(name_text_variants(b"").is_empty());
    }

    #[test]
    fn gbk_name_decodes_to_chinese() {
        // "吸血姬美夕TV26.mp4" in GBK (the real-corpus fixture bytes).
        let bytes: [u8; 18] = [
            0xce, 0xfc, 0xd1, 0xaa, 0xbc, 0xa7, 0xc3, 0xc0, 0xcf, 0xa6, 0x54, 0x56, 0x32, 0x36,
            0x2e, 0x6d, 0x70, 0x34,
        ];
        assert!(
            name_text_variants(&bytes).contains(&"吸血姬美夕TV26.mp4".to_owned()),
            "GBK bytes must yield their simplified-Chinese reading"
        );
    }

    #[test]
    fn big5_name_yields_traditional_reading() {
        // "邁體中文" in Big5 — cross-verified with the reference decoder.
        // GB18030 and BIG5 byte ranges overlap, so GB18030's second reading
        // may join the vec; the correct reading must always be present.
        let bytes: [u8; 8] = [0xc1, 0xda, 0xc5, 0xe9, 0xa4, 0xa4, 0xa4, 0xe5];
        let variants = name_text_variants(&bytes);
        assert!(
            variants.contains(&"邁體中文".to_owned()),
            "Big5 bytes must yield their traditional reading, got {variants:?}"
        );
    }

    #[test]
    fn all_decoder_failures_degrade_to_none() {
        // 0xFF is an invalid byte in all three encoders (trailing/lead out
        // of every range): corrupt names degrade to lossy-only retrieval.
        let bytes: [u8; 2] = [0xff, 0xaa];
        assert!(name_text_variants(&bytes).is_empty());
    }

    #[test]
    fn utf8_bom_stays_on_fast_path() {
        // UTF-8 BOM + valid UTF-8 body: from_utf8 succeeds → no variant —
        // Windows names keep one indexed truth (stored name).
        let mut bytes = vec![0xef, 0xbb, 0xbf];
        bytes.extend_from_slice("电视.mp4".as_bytes());
        assert!(name_text_variants(&bytes).is_empty());
    }
}
