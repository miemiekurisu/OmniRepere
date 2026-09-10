use crate::{AsrBackend, AsrError, AsrResult, AsrText};

/// Stub backend for builds without the sherpa-onnx runtime (CI, or
/// machines where `SHERPA_ONNX_DLL_DIR` is unset). Real recognition is
/// ADR-MODEL-004; the stub keeps the crate buildable with no FFI.
pub struct DolphinBackend;

impl DolphinBackend {
    pub fn new(_: crate::DolphinConfig) -> AsrResult<Self> {
        Err(AsrError::NotFound(
            "ps-asr built without sherpa-onnx runtime; set SHERPA_ONNX_DLL_DIR to enable"
                .into(),
        ))
    }

    pub fn transcribe(&self, _: &[f32], _: i32) -> AsrResult<AsrText> {
        Err(AsrError::NotFound(
            "ps-asr built without sherpa-onnx runtime; set SHERPA_ONNX_DLL_DIR to enable"
                .into(),
        ))
    }

    pub fn available(&self) -> bool {
        false
    }
}

impl AsrBackend for DolphinBackend {
    fn available(&self) -> bool {
        false
    }
    fn transcribe(&self, samples: &[f32], sample_rate: i32) -> AsrResult<AsrText> {
        DolphinBackend::transcribe(self, samples, sample_rate)
    }
}
