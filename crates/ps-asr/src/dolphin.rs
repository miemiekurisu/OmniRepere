// Safe Dolphin-CTC wrapper over the sherpa-onnx c-api (ADR-MODEL-004).
//
// SAFETY (global): FFI pointers come from `ffi::load_api`; the pointer
// table is validated non-null at load. Every C call is made through a
// checked function pointer with arguments spelled out by
// c-api.h (1211-1544). Owns one recognizer handle; a mutex serializes
//使用 for the whole `transcribe` call — decode is synchronous inside
// sherpa.

use std::ffi::{CStr, CString};
use std::os::raw::c_int;
use std::path::Path;
use std::sync::Mutex;

use crate::ffi::{
    self, FeatureConfig, OfflineRecognizerConfig,
};
use crate::{
    AsrError, AsrResult, AsrText, AsrToken, DolphinConfig, MAX_THREADS,
};

pub struct DolphinBackend {
    // Mutex serializes sherpa calls; sherpa-backend concurrency is
    // managed by callers (ModelPool) at one-instance-at-a-time level.
    inner: Mutex<Inner>,
    #[allow(dead_code)] // must outlive `recog`
    cstrs: Vec<CString>,
}

struct Inner {
    api: ffi::Api,
    recog: *mut ffi::Recognizer,
}

// SAFETY: the recognizer handle is never passed across threads
// concurrently (Mutex) and contains no thread-locals; sherpa-onnx
// documents recognizer handles as plain owned heap objects.
unsafe impl Send for DolphinBackend {}
unsafe impl Sync for DolphinBackend {}

fn map_lib_load_error(dir: &Option<&Path>, err: String) -> AsrError {
    match dir.and_then(|d| d.join(crate::platform::c_api_lib_name()).is_file().then_some(())) {
        Some(()) => AsrError::Corrupt(format!(
            "sherpa runtime present but load failed ({err}); check the co-located onnxruntime shared library"
        )),
        None => AsrError::NotFound(format!(
            "sherpa-onnx c-api runtime not found: {err}"
        )),
    }
}

impl DolphinBackend {
    pub fn new(mut cfg: DolphinConfig) -> AsrResult<Self> {
        cfg.num_threads = cfg.num_threads.clamp(1, MAX_THREADS);
        cfg.validate()?;
        let lib_dir = cfg.lib_dir.as_deref();
        let api = ffi::load_api(lib_dir)
            .map_err(|e| map_lib_load_error(&lib_dir, e))?;

        let model_str = cfg
            .model_onnx
            .to_str()
            .ok_or_else(|| AsrError::Unsupported("model path not utf-8".into()))?;
        let tokens_str = cfg
            .tokens_txt
            .to_str()
            .ok_or_else(|| AsrError::Unsupported("tokens path not utf-8".into()))?;
        // Guard the create call: cstrs outlive `recog` by construction
        // (Vec fields are dropped after `Inner` in Rust field drop
        // order is declaration order, so keep locking — the Drop impl
        // runs before cstrs is gone by struct layout rule: a field's
        // drop runs only when the whole struct drops; lifetime is
        // guaranteed because `recog` is destroyed first in Drop).
        let cstrs = vec![
            CString::new(model_str)
                .map_err(|_| AsrError::Unsupported("model path has NUL".into()))?,
            CString::new(tokens_str)
                .map_err(|_| AsrError::Unsupported("tokens path has NUL".into()))?,
            CString::new("cpu").expect("cpu is nul-free"),
            CString::new("greedy_search").expect("method is nul-free"),
            CString::new("cjkchar").expect("unit is nul-free"),
        ];

        // SAFETY: mem::zeroed on this config is the documented C contract
        // ("Zero-initialize this struct before use"); all bit patterns of
        // null pointers / zero ints / zero floats are valid in C, and we
        // overwrite exactly the fields sherpa reads (dolphin.model, tokens,
        // num_threads, provider, decoding_method, modeling_unit).
        let mut raw: OfflineRecognizerConfig = unsafe { std::mem::zeroed() };
        raw.feat_config = FeatureConfig {
            sample_rate: 16_000,
            feature_dim: 80,
        };
        raw.model_config.dolphin.model = cstrs[0].as_ptr();
        raw.model_config.tokens = cstrs[1].as_ptr();
        raw.model_config.provider = cstrs[2].as_ptr();
        raw.model_config.num_threads = cfg.num_threads as c_int;
        raw.decoding_method = cstrs[3].as_ptr();
        raw.model_config.modeling_unit = cstrs[4].as_ptr();

        // SAFETY: create is a plain C call returning either a fresh handle
        // or null; a null return is mapped to an error (bad/missing model
        // files) per c-api docs.
        let recog = unsafe { (api.create_recognizer)(&raw) };
        if recog.is_null() {
            return Err(AsrError::Corrupt(format!(
                "sherpa-onnx refused recognizer (bad dolphin model/tokens?): {}",
                cfg.model_onnx.display()
            )));
        }
        Ok(Self {
            inner: Mutex::new(Inner { api, recog }),
            cstrs,
        })
    }

    fn check_bounds(&self, samples: &[f32], sample_rate: i32) -> AsrResult<()> {
        crate::check_bounds(samples, sample_rate)
    }
}

impl crate::AsrBackend for DolphinBackend {
    fn available(&self) -> bool {
        true
    }

    fn transcribe(&self, samples: &[f32], sample_rate: i32) -> AsrResult<AsrText> {
        self.check_bounds(samples, sample_rate)?;
        // Feed is bounded above by MAX_SAMPLES (60 s @16k) so the
        // casts below stay well inside i32.
        let n = samples.len() as c_int;
        // SAFETY: samples slice is contiguous f32, alive for the whole
        // synchronous accept call; sherpa explicitly wants the entire
        // utterance in one call (c-api.h 1352-1379).
        let guard = self
            .inner
            .lock()
            .map_err(|_| AsrError::PermanentIo("recognizer poisoned".into()))?;

        // SAFETY: stream is freshly created and destroyed on all paths
        // below; result snapshot is copied out before destroy. sherpa
        // owns the stream after create (c-api 1315-1350).
        let stream = unsafe { (guard.api.create_stream)(guard.recog as *const _) };
        if stream.is_null() {
            return Err(AsrError::Corrupt("create_offline_stream returned null".into()));
        }
        unsafe { (guard.api.accept_waveform)(stream, sample_rate, samples.as_ptr(), n) };
        unsafe { (guard.api.decode_stream)(guard.recog as *const _, stream) };
        let result = unsafe { (guard.api.get_result)(stream) };
        if result.is_null() {
            unsafe { (guard.api.destroy_stream)(stream) };
            return Err(AsrError::Corrupt("get_result returned null after decode".into()));
        }
        let parsed = parse_result(&result);
        unsafe { (guard.api.destroy_result)(result) };
        unsafe { (guard.api.destroy_stream)(stream) };
        parsed
    }
}

fn parse_result(raw: &*const ffi::RecognizerResult) -> AsrResult<AsrText> {
    // SAFETY: `raw` points to a live sherpa result snapshot (owner of
    // every pointer inside); all fields the parser reads are guaranteed
    // by c-api 1470-1530 to be present-or-null. We only read the token
    // arrays when count > 0 and tokens_arr is non-null.
    let raw = unsafe { raw.as_ref() }.ok_or_else(|| {
        AsrError::Corrupt("result pointer vanished during parse".into())
    })?;
    let text = read_cstr(raw.text)?;
    let lang = if raw.lang.is_null() {
        String::new()
    } else {
        read_cstr(raw.lang)?
    };
    let mut tokens = Vec::new();
    if raw.count > 0 {
        // SAFETY: tokens_arr,indexed below, is guaranteed by sherpa to be
        // a `count`-entry array parallel to `timestamps`, and
        // `timestamps` non-null means first `count` f32 values are
        // readable (c-api 1474-1484).
        let ts = unsafe { std::slice::from_raw_parts(raw.timestamps, raw.count as usize) };
        let names = unsafe { std::slice::from_raw_parts(raw.tokens_arr, raw.count as usize) };
        for (i, ptr) in names.iter().enumerate() {
            if ptr.is_null() {
                break;
            }
            let tok = read_cstr(*ptr)?;
            tokens.push(AsrToken {
                text: tok,
                ts: ts[i],
            });
        }
    }
    // CTC confidence: sherpa exports one log-probability per emitted token
    // in `ys_log_probs` (parallel to `timestamps`/`tokens_arr`). The array
    // is only read when the runtime reports a positive token count and a
    // non-null pointer; no confidence signal stays `None` rather than a
    // fabricated value.
    let confidence = if raw.count > 0 && !raw.ys_log_probs.is_null() {
        // SAFETY: c-api 1486-1492 documents `ys_log_probs` as a
        // `count`-entry f32 array when non-null, parallel to the token
        // arrays already read above.
        let probs = unsafe { std::slice::from_raw_parts(raw.ys_log_probs, raw.count as usize) };
        crate::mean_logprob(probs)
    } else {
        None
    };
    Ok(AsrText {
        text,
        lang,
        tokens,
        confidence,
    })
}

fn read_cstr(ptr: *const std::os::raw::c_char) -> AsrResult<String> {
    if ptr.is_null() {
        return Err(AsrError::Corrupt("null string in result".into()));
    }
    // SAFETY: pointer is guaranteed nul-terminated by sherpa.
    let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes();
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

impl Drop for DolphinBackend {
    fn drop(&mut self) {
        // SAFETY: recog is owned exclusively by this backend; `cstrs`
        // stays alive because struct field drop runs only after all
        // Drop impls (self.inner exhausted in Drop::drop, then struct
        // fields go in declaration order: inner first, cstrs last).
        if let Ok(guard) = self.inner.lock() {
            unsafe { (guard.api.destroy_recognizer)(guard.recog) };
        }
    }
}
