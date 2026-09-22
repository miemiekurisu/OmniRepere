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
        assert!(matches!(
            check_bounds(&[f32::NAN], 16_000),
            Err(AsrError::Unsupported(_))
        ));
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
