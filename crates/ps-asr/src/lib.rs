//! ps-asr — thin, bounded shell around sherpa-onnx c-api for the Dolphin
//! CTC ASR branch (ADR-MODEL-004 / Batch 3E).
//!
//! Design notes:
//! - Functions are resolved at runtime (LoadLibrary / dlopen) from an
//!   explicit DLL directory; no import-lib at link time, so a missing or
//!   corrupt runtime surfaces as a structured error, never an
//!   unsatisfiable import at process start.
//! - The bind mirrors the c-api.h struct order exactly; layout drift would
//!   surface as wrong results at integration time and is covered by the
//!   gated real-recognition test.
//! - Every allocation and sample count is bounded here; sherpa receives
//!   samples only through one `AcceptWaveform` call per stream.

pub mod wav;

// Single source of truth for the sherpa-onnx c-api shared-library file name,
// hoisted to the crate root so it is available in every build (with or without
// the `with_sherpa` FFI gate). `build.rs` and `src/platform.rs` include the
// same file for their own units; callers outside the crate (e.g. ps-engine's
// speech-lane runtime probe) use this `pub` copy so the platform-specific name
// (`.dll` / `.dylib` / `.so`) can never drift.
include!("../capi_lib_name.rs");

#[derive(Debug)]
pub enum AsrError {
    NotFound(String),
    Corrupt(String),
    PermanentIo(String),
    Unsupported(String),
    ResourceLimit(String),
}

impl std::fmt::Display for AsrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AsrError::NotFound(m) => write!(f, "asr not found: {m}"),
            AsrError::Corrupt(m) => write!(f, "asr corrupt: {m}"),
            AsrError::PermanentIo(m) => write!(f, "asr permanent io: {m}"),
            AsrError::Unsupported(m) => write!(f, "asr unsupported: {m}"),
            AsrError::ResourceLimit(m) => write!(f, "asr resource limit: {m}"),
        }
    }
}

impl std::error::Error for AsrError {}

pub type AsrResult<T> = Result<T, AsrError>;

/// Sample-count bounds, per ADR-MODEL-004 (segment inputs are
/// VAD-scoped, so 10h would never be legal at this layer).
pub const MIN_SAMPLES: usize = 1_600;
pub const MAX_SAMPLES: usize = 60 * 16_000;
pub const MAX_THREADS: i32 = 4;

/// One Chinese/Asian CTC token + its timestamp (seconds from utterance
/// start, as sherpa reports).
#[derive(Debug, Clone)]
pub struct AsrToken {
    pub text: String,
    pub ts: f32,
}

/// Full result of one offline transcribe call.
#[derive(Debug, Clone, Default)]
pub struct AsrText {
    pub text: String,
    pub lang: String,
    pub tokens: Vec<AsrToken>,
    /// Mean per-token CTC log-probability of the emitted tokens, when the
    /// runtime exports one (sherpa's `ys_log_probs`). `None` means the
    /// runtime gave no confidence signal; callers must not synthesize a
    /// value, and must not treat `None` as "low quality" by itself.
    pub confidence: Option<f32>,
}

/// Script family of one alphabetic character. Used only by the speech
/// admission check to reject multi-script garbage (measured on the real
/// corpus: an instrumental track produced Thai/Cyrillic/Korean fragments
/// in one 60s slice). Punctuation, digits and combining marks are not
/// classified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptFamily {
    Ideographic,
    Kana,
    Hangul,
    Latin,
    Cyrillic,
    Greek,
    Thai,
    Arabic,
    Hebrew,
    Devanagari,
    Other,
}

impl ScriptFamily {
    fn of(c: char) -> Option<Self> {
        // Digits and punctuation share several of these code-point ranges
        // (Thai/Arabic-Indic digits, Greek punctuation). Only alphabetic
        // base characters count as letters; combining marks attach to a
        // base character and are skipped by the caller.
        if !c.is_alphabetic() || is_combining_mark(c) {
            return None;
        }
        let family = match c as u32 {
            0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => Self::Kana,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F => {
                Self::Ideographic
            }
            0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7AF => Self::Hangul,
            0x00C0..=0x024F | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A => Self::Latin,
            0x0370..=0x03FF | 0x1F00..=0x1FFF => Self::Greek,
            0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => Self::Cyrillic,
            0x0590..=0x05FF => Self::Hebrew,
            0x0600..=0x06FF | 0x0750..=0x077F => Self::Arabic,
            0x0900..=0x097F => Self::Devanagari,
            0x0E00..=0x0E7F => Self::Thai,
            _ => {
                if c.is_ascii_alphabetic() {
                    Self::Latin
                } else {
                    Self::Other
                }
            }
        };
        Some(family)
    }

    fn is_cjk(self) -> bool {
        matches!(self, Self::Ideographic | Self::Kana | Self::Hangul)
    }
}

/// Combining-mark ranges of the scripts this gate handles. A run of two
/// identical combining marks has no base character between them and is
/// malformed text; the real corpus produced exactly that pattern for an
/// instrumental track (`"\\u{e31}\\u{e31}"` in a Thai fragment).
fn is_combining_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x0591..=0x05BD
            | 0x093E..=0x094F
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x3099..=0x309A
            | 0x064B..=0x065F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

/// Why one transcribed window was refused. `Debug` is part of the debug
/// log contract (reason only, never transcript text - see §32).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechRejection {
    /// Replacement character or control character in the transcript.
    Unreadable,
    /// No letters at all after stripping punctuation/digits/whitespace.
    NoLetters,
    /// Fewer letters than the script minimum (CJK 2, Latin 3, other
    /// scripts 4).
    TooFewLetters,
    /// Implausible script mixture for one short utterance.
    ScriptSalad,
    /// `confidence` was supplied and sits below the floor (or is NaN).
    LowConfidence,
    /// Tokens neither span the window nor arrive at a usable rate; this
    /// is what instrumental music looks like (1-4 tokens bunched near the
    /// start of a 2-10s window).
    SparseTimeline,
}

/// Minimum letters for an utterance that contains CJK/kana/hangul.
pub const MIN_CJK_LETTERS: usize = 2;
/// Minimum letters for a Latin-only utterance. Two-letter Latin terms
/// ("OK", "AI") are dropped; measured music noise also produced 2-3
/// letter Latin-ish fragments, so 3 is the conservative floor.
pub const MIN_LATIN_LETTERS: usize = 3;
/// Minimum letters for one non-Latin, non-CJK script (Cyrillic, Thai,
/// Arabic ...). Measured on `vocal02_60s.wav`: the 3-letter fragment
/// "яса" came out of singing with no retrievable content.
pub const MIN_OTHER_SCRIPT_LETTERS: usize = 4;
/// Provisional mean-log-prob floor. Sherpa's Dolphin CTC branch does not
/// populate `ys_log_probs` (verified on 1.13), so `None` bypasses this
/// check today; it exists so a future runtime that does export log-probs
/// is gated without another code change.
pub const MIN_MEAN_LOGPROB: f32 = -2.0;
/// A window is refused only when its tokens BOTH cover less than this
/// fraction of the window AND arrive below `MIN_TOKENS_PER_SECOND`.
/// Measured: real Chinese "后来介绍" (2 tokens in 1.0s) spans 16% but
/// runs at 2.4 tokens/s and must stay admitted, while the Thai
/// instrumental fragment (span 39%, 1.18 tokens/s) must not.
pub const MIN_TIMELINE_SPAN_RATIO: f32 = 0.50;
pub const MIN_TOKENS_PER_SECOND: f32 = 1.5;

/// Everything the admission check may look at for one ASR window.
pub struct SpeechEvidence<'a> {
    pub text: &'a str,
    pub tokens: &'a [AsrToken],
    pub confidence: Option<f32>,
    pub window_seconds: f32,
}

/// Speech admission gate for one decoded/VAD-scoped window. Pure logic:
/// text sanity first, then optional confidence, then temporal evidence
/// when the backend reports token timestamps. Returns the first failing
/// reason so the caller can log it without the transcript.
pub fn speech_admission(evidence: &SpeechEvidence<'_>) -> Result<(), SpeechRejection> {
    let mut letters = 0usize;
    let mut cjk_letters = 0usize;
    // At most three distinct families are legal; the fourth is refused on
    // sight, so this Vec never grows past four entries (bounded).
    let mut families: Vec<ScriptFamily> = Vec::with_capacity(4);
    let mut previous: Option<char> = None;
    let mut last_base: Option<char> = None;
    for c in evidence.text.chars() {
        if c == '\u{FFFD}' || (c.is_control() && !c.is_whitespace()) {
            return Err(SpeechRejection::Unreadable);
        }
        if is_combining_mark(c) {
            // Two identical marks have no base between them, and a mark
            // with no base before it (start of text, or after space or
            // punctuation) is malformed CTC output. Stacked marks on one
            // base (Thai vowel + tone) remain legal.
            if Some(c) == previous {
                return Err(SpeechRejection::Unreadable);
            }
            if !last_base.is_some_and(|base| base.is_alphanumeric()) {
                return Err(SpeechRejection::Unreadable);
            }
        } else {
            last_base = Some(c);
            if let Some(family) = ScriptFamily::of(c) {
                letters += 1;
                if family.is_cjk() {
                    cjk_letters += 1;
                }
                if !families.contains(&family) {
                    if families.len() >= 3 {
                        return Err(SpeechRejection::ScriptSalad);
                    }
                    families.push(family);
                }
            }
        }
        previous = Some(c);
    }
    if letters == 0 {
        return Err(SpeechRejection::NoLetters);
    }
    let non_cjk: Vec<ScriptFamily> = families
        .iter()
        .copied()
        .filter(|family| !family.is_cjk())
        .collect();
    if non_cjk.len() > 1 {
        return Err(SpeechRejection::ScriptSalad);
    }
    let floor = if cjk_letters > 0 {
        MIN_CJK_LETTERS
    } else if non_cjk.first() == Some(&ScriptFamily::Latin) {
        MIN_LATIN_LETTERS
    } else {
        MIN_OTHER_SCRIPT_LETTERS
    };
    if letters < floor {
        return Err(SpeechRejection::TooFewLetters);
    }
    if let Some(only) = non_cjk.first()
        && cjk_letters > 0
        && *only != ScriptFamily::Latin
    {
        return Err(SpeechRejection::ScriptSalad);
    }
    if families.contains(&ScriptFamily::Kana) && families.contains(&ScriptFamily::Hangul) {
        return Err(SpeechRejection::ScriptSalad);
    }
    if let Some(confidence) = evidence.confidence
        && (!confidence.is_finite() || confidence < MIN_MEAN_LOGPROB)
    {
        return Err(SpeechRejection::LowConfidence);
    }
    if !evidence.tokens.is_empty() {
        // Tokens without a usable window (or with non-finite stamps) are
        // contradictory data, not evidence; refuse instead of guessing.
        if !evidence.window_seconds.is_finite() || evidence.window_seconds <= 0.0 {
            return Err(SpeechRejection::SparseTimeline);
        }
        let mut first = f32::INFINITY;
        let mut last = f32::NEG_INFINITY;
        for token in evidence.tokens {
            if !token.ts.is_finite() {
                return Err(SpeechRejection::SparseTimeline);
            }
            first = first.min(token.ts);
            last = last.max(token.ts);
        }
        let span_ratio = (last - first).max(0.0) / evidence.window_seconds;
        let tokens_per_second = evidence.tokens.len() as f32 / evidence.window_seconds;
        if span_ratio < MIN_TIMELINE_SPAN_RATIO && tokens_per_second < MIN_TOKENS_PER_SECOND {
            return Err(SpeechRejection::SparseTimeline);
        }
    }
    Ok(())
}

/// Convenience wrapper for callers that only need the boolean.
pub fn speech_admitted(evidence: &SpeechEvidence<'_>) -> bool {
    speech_admission(evidence).is_ok()
}

/// Mean of finite per-token log-probabilities; `None` when the slice is
/// empty or carries no finite value. Accumulates in f64 so a long token
/// stream cannot drift, then narrows the single result to f32.
#[cfg(any(with_sherpa, test))]
pub(crate) fn mean_logprob(values: &[f32]) -> Option<f32> {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for value in values {
        if value.is_finite() {
            sum += f64::from(*value);
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    let mean = sum / count as f64;
    Some(mean as f32)
}

/// Produces one AsrText from a bounded utterance. Reporters of
/// resource use live on the caller (ps-model audio face).
pub trait AsrBackend: Send + Sync {
    fn transcribe(&self, samples: &[f32], sample_rate: i32) -> AsrResult<AsrText>;
    /// Loads token strings sizes etc; None means the backend is a stub
    /// (sherpa runtime absent) and callers must not use it.
    fn available(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct DolphinConfig {
    /// sharten model.int8.onnx path.
    pub model_onnx: std::path::PathBuf,
    /// tokens.txt path; must exist, one token per line.
    pub tokens_txt: std::path::PathBuf,
    /// Directory containing sherpa-onnx-c-api.dll / libsherpa-onnx-c-api.so
    /// (+ onnxruntime.dll). None uses the default loader search.
    pub lib_dir: Option<std::path::PathBuf>,
    /// 1..=MAX_THREADS, clamped.
    pub num_threads: i32,
}

impl DolphinConfig {
    // Stub builds compile no FFI consumer, so the linter cannot see the
    // use site; the function itself is contract-shared with dolphin.rs.
    #[allow(dead_code)]
    pub(crate) fn validate(&self) -> AsrResult<()> {
        if !self.model_onnx.is_file() {
            return Err(AsrError::NotFound(format!(
                "model onnx missing: {}",
                self.model_onnx.display()
            )));
        }
        if !self.tokens_txt.is_file() {
            return Err(AsrError::NotFound(format!(
                "tokens.txt missing: {}",
                self.tokens_txt.display()
            )));
        }
        if self.num_threads < 1 {
            return Err(AsrError::Unsupported(format!(
                "num_threads {} < 1",
                self.num_threads
            )));
        }
        Ok(())
    }
}

/// Shared input-bound check (pure logic, unit-tested without FFI):
/// `[MIN_SAMPLES, MAX_SAMPLES]`, sample_rate in [8000, 96000], all
/// samples finite.
#[allow(dead_code)] // stub builds compile no FFI consumer for it
pub(crate) fn check_bounds(samples: &[f32], sample_rate: i32) -> AsrResult<()> {
    if !(8_000..=96_000).contains(&sample_rate) {
        return Err(AsrError::Unsupported(format!(
            "sample_rate {sample_rate} outside [8000, 96000]"
        )));
    }
    if samples.is_empty() {
        return Err(AsrError::Unsupported("empty utterance".into()));
    }
    if samples.len() < MIN_SAMPLES {
        return Err(AsrError::Unsupported(format!(
            "utterance {} samples < MIN_SAMPLES {MIN_SAMPLES}",
            samples.len()
        )));
    }
    if samples.len() > MAX_SAMPLES {
        return Err(AsrError::ResourceLimit(format!(
            "utterance {} samples > MAX_SAMPLES {MAX_SAMPLES}",
            samples.len()
        )));
    }
    if samples.iter().any(|v| !v.is_finite()) {
        return Err(AsrError::Unsupported("non-finite sample".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_path(name: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-asr/config")
            .join(name);
        // Fresh per-run: stale leftovers from a previous run must not
        // flip missing-file assertions.
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn error_display_maps_every_variant() {
        // All five variants route through Display; the labels are part
        // of the log contract (§31) — changing wording is an audit item.
        assert_eq!(
            AsrError::NotFound("x".into()).to_string(),
            "asr not found: x"
        );
        assert_eq!(AsrError::Corrupt("x".into()).to_string(), "asr corrupt: x");
        assert_eq!(
            AsrError::PermanentIo("x".into()).to_string(),
            "asr permanent io: x"
        );
        assert_eq!(
            AsrError::Unsupported("x".into()).to_string(),
            "asr unsupported: x"
        );
        assert_eq!(
            AsrError::ResourceLimit("x".into()).to_string(),
            "asr resource limit: x"
        );
    }

    #[test]
    fn config_validation_bands() {
        let dir = tmp_path("bands");
        let model = dir.join("model.int8.onnx");
        let tokens = dir.join("tokens.txt");
        std::fs::write(&tokens, b"<blk> 0\n").expect("tokens write");

        // Missing model / missing tokens / threads 0 before any FFI work.
        let mut cfg = DolphinConfig {
            model_onnx: model.clone(),
            tokens_txt: tokens.clone(),
            lib_dir: None,
            num_threads: 1,
        };
        assert!(matches!(cfg.validate(), Err(AsrError::NotFound(_))));
        std::fs::write(&model, b"\0\0").expect("model write");
        assert!(cfg.validate().is_ok(), "both files present");

        cfg.num_threads = 0;
        assert!(matches!(cfg.validate(), Err(AsrError::Unsupported(_))));
        cfg.num_threads = 1;

        cfg.tokens_txt = dir.join("nope.txt");
        assert!(matches!(cfg.validate(), Err(AsrError::NotFound(_))));
    }

    #[test]
    fn utterance_bounds_min_max_and_rate() {
        // Zero-length and below-minimum (1599, 1600, 1601) plus the
        // over-max boundary; rate bands [8000,96000] inside/outside.
        let min = vec![0.0f32; MIN_SAMPLES];
        assert!(matches!(
            check_bounds(&[], 16_000),
            Err(AsrError::Unsupported(_))
        ));
        assert!(check_bounds(&min[..MIN_SAMPLES - 1], 16_000).is_err());
        assert!(check_bounds(&min, 16_000).is_ok());
        let over = vec![0.0f32; MAX_SAMPLES + 1];
        assert!(matches!(
            check_bounds(&over, 16_000),
            Err(AsrError::ResourceLimit(_))
        ));
        let max = vec![0.0f32; MAX_SAMPLES];
        assert!(check_bounds(&max, 16_000).is_ok());

        assert!(matches!(
            check_bounds(&min, 7_999),
            Err(AsrError::Unsupported(_))
        ));
        assert!(matches!(
            check_bounds(&min, 96_001),
            Err(AsrError::Unsupported(_))
        ));
        assert!(check_bounds(&min, 96_000).is_ok()); // max band
        let mut poisoned = vec![0.0f32; MIN_SAMPLES];
        poisoned[0] = f32::NAN;
        assert!(matches!(
            check_bounds(&poisoned, 16_000),
            Err(AsrError::Unsupported(_))
        ));
    }

    #[test]
    fn mean_logprob_skips_non_finite_and_handles_empty() {
        // Empty and all-non-finite streams carry no signal: None, never 0.
        assert_eq!(mean_logprob(&[]), None);
        assert_eq!(mean_logprob(&[f32::NAN, f32::INFINITY]), None);
        // One finite value among poisoned neighbours is still a signal.
        let got = mean_logprob(&[f32::NAN, -2.0, f32::NEG_INFINITY]).expect("finite");
        assert_eq!(got, -2.0);
    }

    #[test]
    fn mean_logprob_matches_arithmetic_mean_across_bounds() {
        // One-token (minimum) and a long stream: the accumulator must not
        // drift or overflow the f32 cast.
        assert_eq!(mean_logprob(&[-0.25]), Some(-0.25));
        assert_eq!(mean_logprob(&[-0.5, -1.5]), Some(-1.0));
        let long = vec![-1.0f32; 10_000];
        assert_eq!(mean_logprob(&long), Some(-1.0));
        // f32::MIN is finite and must round-trip through the f64 sum.
        assert_eq!(mean_logprob(&[f32::MIN]), Some(f32::MIN));
    }

    fn tok(text: &str, ts: f32) -> AsrToken {
        AsrToken {
            text: text.into(),
            ts,
        }
    }

    fn ev<'a>(
        text: &'a str,
        tokens: &'a [AsrToken],
        confidence: Option<f32>,
        window_seconds: f32,
    ) -> SpeechEvidence<'a> {
        SpeechEvidence {
            text,
            tokens,
            confidence,
            window_seconds,
        }
    }

    #[test]
    fn script_family_covers_every_range_and_cjk_set() {
        assert_eq!(ScriptFamily::of('中'), Some(ScriptFamily::Ideographic));
        assert_eq!(ScriptFamily::of('あ'), Some(ScriptFamily::Kana));
        assert_eq!(ScriptFamily::of('가'), Some(ScriptFamily::Hangul));
        assert_eq!(ScriptFamily::of('A'), Some(ScriptFamily::Latin));
        assert_eq!(ScriptFamily::of('é'), Some(ScriptFamily::Latin));
        assert_eq!(ScriptFamily::of('Ａ'), Some(ScriptFamily::Latin));
        assert_eq!(ScriptFamily::of('α'), Some(ScriptFamily::Greek));
        assert_eq!(ScriptFamily::of('я'), Some(ScriptFamily::Cyrillic));
        assert_eq!(ScriptFamily::of('א'), Some(ScriptFamily::Hebrew));
        assert_eq!(ScriptFamily::of('ع'), Some(ScriptFamily::Arabic));
        assert_eq!(ScriptFamily::of('क'), Some(ScriptFamily::Devanagari));
        assert_eq!(ScriptFamily::of('ก'), Some(ScriptFamily::Thai));
        assert_eq!(ScriptFamily::of('அ'), Some(ScriptFamily::Other));
        assert_eq!(ScriptFamily::of('1'), None);
        assert_eq!(ScriptFamily::of('。'), None);

        assert!(ScriptFamily::Ideographic.is_cjk());
        assert!(ScriptFamily::Kana.is_cjk());
        assert!(ScriptFamily::Hangul.is_cjk());
        assert!(!ScriptFamily::Latin.is_cjk());
        assert!(!ScriptFamily::Other.is_cjk());
    }

    #[test]
    fn combining_mark_ranges_are_exact() {
        for c in [
            '\u{0301}', '\u{0591}', '\u{093E}', '\u{0E31}', '\u{0E34}', '\u{0E47}', '\u{3099}',
            '\u{064B}', '\u{1AB0}', '\u{1DC0}', '\u{20D0}', '\u{FE20}',
        ] {
            assert!(is_combining_mark(c), "expected mark: U+{:04X}", c as u32);
        }
        assert!(!is_combining_mark('a'));
        assert!(!is_combining_mark('\u{0E32}'));
    }

    #[test]
    fn measured_real_speech_windows_are_admitted() {
        // "后来介绍" (2 tokens in 1.0s): span ratio 0.19 but 2.4 tps.
        let real = [tok("后来", 0.0), tok("介绍", 0.2)];
        assert!(speech_admitted(&ev("后来介绍", &real, None, 1.0)));

        let long = [
            tok("今", 0.0),
            tok("天", 0.8),
            tok("天", 1.6),
            tok("气", 2.4),
            tok("不", 3.2),
            tok("错", 4.0),
        ];
        assert!(speech_admitted(&ev("今天天气不错", &long, Some(-0.4), 4.5)));
    }

    #[test]
    fn measured_instrumental_fragments_are_rejected() {
        // Two identical Thai marks with no base between them.
        assert_eq!(
            speech_admission(&ev("\u{0E31}\u{0E31}", &[], None, 1.0)),
            Err(SpeechRejection::Unreadable)
        );
        assert_eq!(
            speech_admission(&ev("กก", &[], None, 1.0)),
            Err(SpeechRejection::TooFewLetters)
        );
        assert_eq!(
            speech_admission(&ev("яса", &[], None, 1.0)),
            Err(SpeechRejection::TooFewLetters)
        );
        assert_eq!(
            speech_admission(&ev("。", &[], None, 1.0)),
            Err(SpeechRejection::NoLetters)
        );
        // Four Thai tokens over 3.4s: 1.18 tps, 39% span.
        let sparse = [tok("ก", 0.0), tok("ข", 0.4), tok("ค", 0.8), tok("ง", 1.2)];
        assert_eq!(
            speech_admission(&ev("กขคง", &sparse, None, 3.4)),
            Err(SpeechRejection::SparseTimeline)
        );
    }

    #[test]
    fn timeline_uses_and_not_or_at_boundaries() {
        // Span exactly 0.50 with only 1.0 tps is admitted (AND semantics).
        let span_half = [tok("a", 0.0), tok("b", 1.0)];
        assert!(speech_admitted(&ev("abc", &span_half, None, 2.0)));
        // Exactly 1.5 tps with a 0.10 span is admitted.
        let rate_floor = [tok("a", 0.0), tok("b", 0.1), tok("c", 0.2)];
        assert!(speech_admitted(&ev("abc", &rate_floor, None, 2.0)));
        // Just below both floors is refused.
        let below = [tok("a", 0.0), tok("b", 0.2)];
        assert_eq!(
            speech_admission(&ev("abc", &below, None, 2.0)),
            Err(SpeechRejection::SparseTimeline)
        );
        // Span just above the floor alone admits even at 1.0 tps.
        let span_over = [tok("a", 0.0), tok("b", 1.02)];
        assert!(speech_admitted(&ev("abc", &span_over, None, 2.0)));
    }

    #[test]
    fn contradictory_timeline_data_is_refused() {
        let tokens = [tok("a", 0.0), tok("b", 0.1)];
        for window in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                speech_admission(&ev("abc", &tokens, None, window)),
                Err(SpeechRejection::SparseTimeline),
                "window {window}"
            );
        }
        let nan_ts = [tok("a", f32::NAN)];
        assert_eq!(
            speech_admission(&ev("abc", &nan_ts, None, 1.0)),
            Err(SpeechRejection::SparseTimeline)
        );
        let inf_ts = [tok("a", f32::INFINITY)];
        assert_eq!(
            speech_admission(&ev("abc", &inf_ts, None, 1.0)),
            Err(SpeechRejection::SparseTimeline)
        );
        // No token stream means no temporal claim; text alone decides.
        assert!(speech_admitted(&ev("中文", &[], None, f32::NAN)));
    }

    #[test]
    fn confidence_floor_and_finite_check() {
        assert!(speech_admitted(&ev(
            "中文",
            &[],
            Some(MIN_MEAN_LOGPROB),
            1.0
        )));
        assert_eq!(
            speech_admission(&ev("中文", &[], Some(-2.0001), 1.0)),
            Err(SpeechRejection::LowConfidence)
        );
        assert_eq!(
            speech_admission(&ev("中文", &[], Some(f32::NAN), 1.0)),
            Err(SpeechRejection::LowConfidence)
        );
        assert_eq!(
            speech_admission(&ev("中文", &[], Some(f32::INFINITY), 1.0)),
            Err(SpeechRejection::LowConfidence)
        );
        assert!(speech_admitted(&ev("中文", &[], None, 1.0)));
    }

    #[test]
    fn script_salad_and_cjk_mixing_rules() {
        // CJK + non-Latin script is refused even above the letter floor.
        assert_eq!(
            speech_admission(&ev("中文กขคง", &[], None, 1.0)),
            Err(SpeechRejection::ScriptSalad)
        );
        assert_eq!(
            speech_admission(&ev("中あ가", &[], None, 1.0)),
            Err(SpeechRejection::ScriptSalad)
        );
        // Two non-Latin, non-CJK families in one window.
        assert_eq!(
            speech_admission(&ev("中กขคงαβγδ", &[], None, 1.0)),
            Err(SpeechRejection::ScriptSalad)
        );
        // A fourth distinct family is refused on sight (bounded vector).
        assert_eq!(
            speech_admission(&ev("中あ가A", &[], None, 1.0)),
            Err(SpeechRejection::ScriptSalad)
        );
        // CJK + Latin is legal and uses the CJK floor.
        assert!(speech_admitted(&ev("中文OK", &[], None, 1.0)));
    }

    #[test]
    fn letter_floors_per_script() {
        assert_eq!(
            speech_admission(&ev("ok", &[], None, 1.0)),
            Err(SpeechRejection::TooFewLetters)
        );
        assert!(speech_admitted(&ev("okay", &[], None, 1.0)));
        assert_eq!(
            speech_admission(&ev("яса", &[], None, 1.0)),
            Err(SpeechRejection::TooFewLetters)
        );
        assert!(speech_admitted(&ev("ясая", &[], None, 1.0)));
        assert_eq!(
            speech_admission(&ev("中", &[], None, 1.0)),
            Err(SpeechRejection::TooFewLetters)
        );
        assert!(speech_admitted(&ev("中文", &[], None, 1.0)));
        assert_eq!(ScriptFamily::of('。'), None);
    }

    #[test]
    fn unreadable_text_and_stacked_marks() {
        assert_eq!(
            speech_admission(&ev("中\u{FFFD}文", &[], None, 1.0)),
            Err(SpeechRejection::Unreadable)
        );
        assert_eq!(
            speech_admission(&ev("中\u{0}文", &[], None, 1.0)),
            Err(SpeechRejection::Unreadable)
        );
        assert_eq!(
            speech_admission(&ev("\u{0301}中文", &[], None, 1.0)),
            Err(SpeechRejection::Unreadable)
        );
        assert_eq!(
            speech_admission(&ev("中文 \u{0301}", &[], None, 1.0)),
            Err(SpeechRejection::Unreadable)
        );
        // Stacked marks on one base character stay legal.
        assert!(speech_admitted(&ev("กขคง\u{0E31}\u{0E34}", &[], None, 1.0)));
        assert_eq!(
            speech_admission(&ev("กขคง\u{0E31}\u{0E31}", &[], None, 1.0)),
            Err(SpeechRejection::Unreadable)
        );
    }

    #[test]
    fn boolean_wrapper_mirrors_verdict() {
        assert!(speech_admitted(&ev("中文", &[], None, 1.0)));
        assert!(!speech_admitted(&ev("", &[], None, 1.0)));
        let name = c_api_lib_name();
        let suffixes = [".dll", ".dylib", ".so"];
        let matched = suffixes.iter().filter(|s| name.ends_with(**s)).count();
        assert_eq!(matched, 1, "c-api lib name must match exactly one suffix");
        #[cfg(windows)]
        assert!(name.ends_with(".dll"));
        #[cfg(target_os = "macos")]
        assert!(name.ends_with(".dylib"));
        #[cfg(all(not(windows), not(target_os = "macos")))]
        assert!(name.ends_with(".so"));
    }

    #[test]
    fn c_api_lib_name_maps_every_host_os() {
        let cases = [
            (HostOs::Windows, "sherpa-onnx-c-api.dll"),
            (HostOs::MacOs, "libsherpa-onnx-c-api.dylib"),
            (HostOs::Other, "libsherpa-onnx-c-api.so"),
        ];
        for (host, expected) in cases {
            assert_eq!(c_api_lib_name_for(std::hint::black_box(host)), expected);
        }
        let os_cases = [
            ("windows", HostOs::Windows),
            ("macos", HostOs::MacOs),
            ("linux", HostOs::Other),
            ("freebsd", HostOs::Other),
        ];
        for (name, expected) in os_cases {
            assert_eq!(host_os_from(std::hint::black_box(name)), expected);
        }
        assert_eq!(c_api_lib_name(), c_api_lib_name_for(host_os()));
        #[cfg(windows)]
        assert_eq!(host_os(), HostOs::Windows);
        #[cfg(target_os = "macos")]
        assert_eq!(host_os(), HostOs::MacOs);
        #[cfg(all(not(windows), not(target_os = "macos")))]
        assert_eq!(host_os(), HostOs::Other);
    }
}

#[cfg(with_sherpa)]
mod ffi {
    include!("ffi.rs");
}

#[cfg(with_sherpa)]
mod platform {
    include!("platform.rs");
}

#[cfg(with_sherpa)]
mod dolphin {
    include!("dolphin.rs");
}

#[cfg(not(with_sherpa))]
mod dolphin {
    include!("dolphin_stub.rs");
}

pub use dolphin::DolphinBackend;

/// Compile-time truth: whether this build includes the sherpa-onnx FFI face.
/// A stub build cannot be repaired by setting `SHERPA_ONNX_DLL_DIR` at run
/// time, so diagnostics must report this instead of "not configured".
pub const SHERPA_RUNTIME_COMPILED: bool = cfg!(with_sherpa);
