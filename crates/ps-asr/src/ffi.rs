// Raw sherpa-onnx c-api mirror (layout must match c-api.h exactly) and
// the runtime function-pointer loader.
//
// SAFETY (global): every `#[repr(C)]` struct below mirrors its C
// counterpart field-for-field, in declaration order, from
// sherpa-onnx 1.13.7 c-api.h (lines 287-311, 841-1120, 1176-1203).
// All pointers point to `CString` values held alive in
// `cstrs: Vec<CString>` until `SherpaOnnxCreateOfflineRecognizer`
// returns; the backend also keeps them for the recognizer lifetime.
//
// Loader: each fn pointer is a raw address out of `GetProcAddress` /
// `dlsym`; the loader aborts with a structured error on the first
// missing symbol.

use std::os::raw::{c_char, c_int};

pub type CStrPtr = *const c_char;

// ---- struct mirrors -----------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FeatureConfig {
    pub sample_rate: c_int,
    pub feature_dim: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct TransducerModelConfig {
    pub encoder: CStrPtr,
    pub decoder: CStrPtr,
    pub joiner: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParaformerModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NemoEncDecCtcModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WhisperModelConfig {
    pub encoder: CStrPtr,
    pub decoder: CStrPtr,
    pub language: CStrPtr,
    pub task: CStrPtr,
    pub tail_paddings: c_int,
    pub enable_token_timestamps: c_int,
    pub enable_segment_timestamps: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct TdnnModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SenseVoiceModelConfig {
    pub model: CStrPtr,
    pub language: CStrPtr,
    pub use_itn: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MoonshineModelConfig {
    pub preprocessor: CStrPtr,
    pub encoder: CStrPtr,
    pub uncached_decoder: CStrPtr,
    pub cached_decoder: CStrPtr,
    pub merged_decoder: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FireRedAsrModelConfig {
    pub encoder: CStrPtr,
    pub decoder: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FireRedAsrCtcModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DolphinModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ZipformerCtcModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CanaryModelConfig {
    pub encoder: CStrPtr,
    pub decoder: CStrPtr,
    pub src_lang: CStrPtr,
    pub tgt_lang: CStrPtr,
    pub use_pnc: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WenetCtcModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OmnilingualModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MedasrModelConfig {
    pub model: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FunasrNanoModelConfig {
    pub encoder_adaptor: CStrPtr,
    pub llm: CStrPtr,
    pub embedding: CStrPtr,
    pub tokenizer: CStrPtr,
    pub system_prompt: CStrPtr,
    pub user_prompt: CStrPtr,
    pub max_new_tokens: c_int,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: c_int,
    pub language: CStrPtr,
    pub itn: c_int,
    pub hotwords: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Qwen3AsrModelConfig {
    pub conv_frontend: CStrPtr,
    pub encoder: CStrPtr,
    pub decoder: CStrPtr,
    pub tokenizer: CStrPtr,
    pub max_total_len: c_int,
    pub max_new_tokens: c_int,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: c_int,
    pub hotwords: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CohereTranscribeModelConfig {
    pub encoder: CStrPtr,
    pub decoder: CStrPtr,
    pub language: CStrPtr,
    pub use_punct: c_int,
    pub use_itn: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineModelConfig {
    pub transducer: TransducerModelConfig,
    pub paraformer: ParaformerModelConfig,
    pub nemo_ctc: NemoEncDecCtcModelConfig,
    pub whisper: WhisperModelConfig,
    pub tdnn: TdnnModelConfig,
    pub tokens: CStrPtr,
    pub num_threads: c_int,
    pub debug: c_int,
    pub provider: CStrPtr,
    pub model_type: CStrPtr,
    pub modeling_unit: CStrPtr,
    pub bpe_vocab: CStrPtr,
    pub telespeech_ctc: CStrPtr,
    pub sense_voice: SenseVoiceModelConfig,
    pub moonshine: MoonshineModelConfig,
    pub fire_red_asr: FireRedAsrModelConfig,
    pub dolphin: DolphinModelConfig,
    pub zipformer_ctc: ZipformerCtcModelConfig,
    pub canary: CanaryModelConfig,
    pub wenet_ctc: WenetCtcModelConfig,
    pub omnilingual: OmnilingualModelConfig,
    pub medasr: MedasrModelConfig,
    pub funasr_nano: FunasrNanoModelConfig,
    pub fire_red_asr_ctc: FireRedAsrCtcModelConfig,
    pub qwen3_asr: Qwen3AsrModelConfig,
    pub cohere_transcribe: CohereTranscribeModelConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineLMConfig {
    pub model: CStrPtr,
    pub scale: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HomophoneReplacerConfig {
    pub dict_dir: CStrPtr,
    pub lexicon: CStrPtr,
    pub rule_fsts: CStrPtr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineRecognizerConfig {
    pub feat_config: FeatureConfig,
    pub model_config: OfflineModelConfig,
    pub lm_config: OfflineLMConfig,
    pub decoding_method: CStrPtr,
    pub max_active_paths: c_int,
    pub hotwords_file: CStrPtr,
    pub hotwords_score: f32,
    pub rule_fsts: CStrPtr,
    pub rule_fars: CStrPtr,
    pub blank_penalty: f32,
    pub hr: HomophoneReplacerConfig,
}

// ---- opaque handles -----------------------------------------------------

#[repr(C)]
pub struct Recognizer {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct OfflineStream {
    _opaque: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RecognizerResult {
    pub text: *const c_char,
    pub timestamps: *mut f32,
    pub count: c_int,
    pub tokens: *const c_char,
    pub tokens_arr: *const *const c_char,
    pub json: *const c_char,
    pub lang: *const c_char,
    pub emotion: *const c_char,
    pub event: *const c_char,
    pub durations: *mut f32,
    pub ys_log_probs: *mut f32,
    pub segment_timestamps: *const f32,
    pub segment_durations: *const f32,
    pub segment_texts: *const c_char,
    pub segment_texts_arr: *const *const c_char,
    pub segment_count: c_int,
}

// ---- function pointer table --------------------------------------------

pub type FnCreateRecognzier = unsafe extern "C" fn(*const OfflineRecognizerConfig) -> *mut Recognizer;
pub type FnDestroyRecognizer = unsafe extern "C" fn(*mut Recognizer);
pub type FnCreateStream = unsafe extern "C" fn(*const Recognizer) -> *mut OfflineStream;
pub type FnDestroyStream = unsafe extern "C" fn(*mut OfflineStream);
pub type FnAcceptWaveform = unsafe extern "C" fn(*const OfflineStream, c_int, *const f32, c_int);
pub type FnDecodeStream = unsafe extern "C" fn(*const Recognizer, *const OfflineStream);
pub type FnGetResult = unsafe extern "C" fn(*const OfflineStream) -> *const RecognizerResult;
pub type FnDestroyResult = unsafe extern "C" fn(*const RecognizerResult);

pub use crate::platform::load_platform_lib;

pub struct Api {
    pub create_recognizer: FnCreateRecognzier,
    pub destroy_recognizer: FnDestroyRecognizer,
    pub create_stream: FnCreateStream,
    pub destroy_stream: FnDestroyStream,
    pub accept_waveform: FnAcceptWaveform,
    pub decode_stream: FnDecodeStream,
    pub get_result: FnGetResult,
    pub destroy_result: FnDestroyResult,
    #[allow(dead_code)] // must outlive every resolved fn pointer
    lib: Box<dyn crate::platform::LibHandle>,
}

pub fn load_api(dir: Option<&std::path::Path>) -> Result<Api, String> {
    let lib = load_platform_lib(dir)?;
    macro_rules! sym {
        ($name:literal) => {{
            let ptr = lib.sym(concat!($name, "\0").as_bytes());
            if ptr.is_null() {
                return Err(format!("symbol missing: {}", $name));
            }
            ptr
        }};
    }
    // SAFETY: each cast is from a symbol address whose C prototype matches
    // the corresponding function type declared above (c-api.h
    // 1211-1544); mistyping surfaces at the first gated call.
    let api = Api {
        create_recognizer: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnCreateRecognzier>(sym!(
                "SherpaOnnxCreateOfflineRecognizer"
            ))
        },
        destroy_recognizer: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnDestroyRecognizer>(sym!(
                "SherpaOnnxDestroyOfflineRecognizer"
            ))
        },
        create_stream: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnCreateStream>(sym!(
                "SherpaOnnxCreateOfflineStream"
            ))
        },
        destroy_stream: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnDestroyStream>(sym!(
                "SherpaOnnxDestroyOfflineStream"
            ))
        },
        accept_waveform: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnAcceptWaveform>(sym!(
                "SherpaOnnxAcceptWaveformOffline"
            ))
        },
        decode_stream: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnDecodeStream>(sym!(
                "SherpaOnnxDecodeOfflineStream"
            ))
        },
        get_result: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnGetResult>(sym!(
                "SherpaOnnxGetOfflineStreamResult"
            ))
        },
        destroy_result: unsafe {
            std::mem::transmute::<*mut core::ffi::c_void, FnDestroyResult>(sym!(
                "SherpaOnnxDestroyOfflineRecognizerResult"
            ))
        },
        lib,
    };
    Ok(api)
}
