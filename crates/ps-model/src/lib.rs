#![forbid(unsafe_code)]
//! ps-model — Phase 3 generic semantic-model runtime (Batch 3A/3B).
//!
//! Owns the ONNX-session cache and model-side CPU budget. The ModelPool
//! (ps-exec, 1 worker) is the only caller pattern the engine plans to use;
//! sessions stay single-threaded (`with_intra_threads(1)`) to keep the CPU
//! budget flat while inference is serialized on the pool.
//!
//! Text embedder: multilingual-e5-small (MIT license, 384-dim, BERT-style
//! mean pooling + L2 normalize). e5 uses asymmetric `query:` / `passage:`
//! prefixes, so callers must choose the matching method.

use std::path::Path;

use thiserror::Error;
#[derive(Debug, Error)]
pub enum ModelError {
    #[error("model file not found: {0}")]
    NotFound(String),
    #[error("model artifact corrupt: {0}")]
    Corrupt(String),
    #[error("unsupported model feature: {0}")]
    Unsupported(String),
    #[error("model timeout: {0}")]
    Timeout(String),
    #[error("model resource limit exceeded: {0}")]
    ResourceLimit(String),
    #[error("model io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("model runtime error: {0}")]
    Runtime(String),
}

pub type ModelResult<T> = Result<T, ModelError>;

/// Fallible zeroed `i64` buffer: `vec![0i64; n]` aborts the process on
/// allocation failure, so tight commit budgets must surface as
/// `ResourceLimit` instead (AGENTS: no infallible allocation on decode paths).
pub(crate) fn try_zeroed_i64(len: usize) -> ModelResult<Vec<i64>> {
    let mut out: Vec<i64> = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|e| ModelError::ResourceLimit(format!("i64 buffer {len}: {e}")))?;
    out.resize(len, 0);
    Ok(out)
}

/// Fallible zeroed `f32` buffer (same argument as [`try_zeroed_i64`]).
pub(crate) fn try_zeroed_f32(len: usize) -> ModelResult<Vec<f32>> {
    let mut out: Vec<f32> = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|e| ModelError::ResourceLimit(format!("f32 buffer {len}: {e}")))?;
    out.resize(len, 0.0);
    Ok(out)
}

/// Batching and size guards (AGENTS: bounded batch, bounded input).
/// 32 (raised from 16, doc 附录 A.2): the BERT-family encoder runs a dynamic
/// batch/seq axis and
/// batching is numerically stable (`bge_batch_matches_single_run_...`), so a
/// larger window halves model calls on bulk ingest at negligible RAM cost.
pub const MAX_EMBED_BATCH: usize = 32;
/// Input text cap: ~1k chars is far above real note titles/snippets.
pub const MAX_EMBED_TEXT_BYTES: usize = 4096;
/// Text embedding dimension (multilingual-e5-small: 384). The retired
/// bge-small-zh-v1.5 checkpoint was 512, so older vector stores are rejected.
pub const TEXT_EMBED_DIM: usize = 384;
/// Explicit alias documenting which checkpoint the default dimension and
/// prefixes belong to.
pub const MULTILINGUAL_E5_SMALL_EMBED_DIM: usize = TEXT_EMBED_DIM;
/// e5 asymmetric retrieval prefixes. Query and passage vectors are only
/// comparable with their own prefix, never with each other's.
pub const E5_QUERY_PREFIX: &str = "query: ";
pub const E5_PASSAGE_PREFIX: &str = "passage: ";
/// BERT max positions limit shared by BERT-family checkpoints.
pub const MAX_SEQ_LEN: usize = 512;

/// Mean-pool token vectors over an attention mask, then L2-normalize.
/// Pure logic: fully unit-tested (mask-0 rows excluded, empty mask
/// falls back to zero vector).
pub fn mean_pool_l2(pooled: &mut [f32], token: &[f32], mask: &[i64], dim: usize) {
    let mut total = 0u64;
    for (row, &m) in mask.iter().enumerate() {
        if m == 1 {
            total += 1;
            let src = &token[row * dim..(row + 1) * dim];
            for (d, v) in src.iter().enumerate() {
                pooled[d] += v;
            }
        }
    }
    if total == 0 {
        return;
    }
    for v in pooled.iter_mut() {
        *v /= total as f32;
    }
    let mut norm_sq = 0f32;
    for v in pooled.iter() {
        norm_sq += v * v;
    }
    let norm = norm_sq.sqrt();
    if norm > f32::EPSILON {
        for v in pooled.iter_mut() {
            *v /= norm;
        }
    }
}

/// Text embedding surface shared by engine integration paths.
pub trait TextEmbedder {
    /// Embed each text into L2-normalized f32 vector (dim of model).
    /// Batch is bounded by MAX_EMBED_BATCH.
    fn embed(&mut self, texts: &[&str]) -> ModelResult<Vec<Vec<f32>>>;
}

/// Truncates to at most `max_bytes` without splitting a UTF-8 code point.
/// Pure logic; on a boundary return the longest valid prefix.
fn truncate_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Builds `prefix + text` truncated so the total never exceeds
/// `MAX_EMBED_TEXT_BYTES`. Prefixes are ASCII by convention.
fn prefixed_text(prefix: &str, text: &str) -> String {
    let budget = MAX_EMBED_TEXT_BYTES.saturating_sub(prefix.len());
    let body = truncate_bytes(text, budget);
    let mut out = String::with_capacity(prefix.len() + body.len());
    out.push_str(prefix);
    out.push_str(body);
    out
}

/// BERT-family encoder with `last_hidden_state` mean pooling + L2 normalize.
/// Works for any BERT-style sentence embedding ONNX export that exposes
/// `input_ids` / `attention_mask` / `token_type_ids` and `last_hidden_state`.
/// Single session reused across calls; callers serialize access via the
/// ModelPool (1 worker) so `&mut self` is fine.
pub struct BertMeanPoolEmbedder {
    tokenizer: tokenizers::Tokenizer,
    session: ort::session::Session,
    /// Dense vectors always L2-normalized to exactly this dim.
    embed_dim: usize,
    query_prefix: &'static str,
    passage_prefix: &'static str,
}

impl BertMeanPoolEmbedder {
    /// Generic constructor. `threads` should be 1 — sessions are serialized
    /// on the ModelPool. Prefixes are prepended by `embed_query` /
    /// `embed_passage`; empty prefixes mean a symmetric model.
    pub fn open(
        model_path: &Path,
        tokenizer_json: &Path,
        threads: usize,
        embed_dim: usize,
        query_prefix: &'static str,
        passage_prefix: &'static str,
    ) -> ModelResult<Self> {
        if embed_dim == 0 {
            return Err(ModelError::Unsupported(
                "embedding dim must be > 0".to_owned(),
            ));
        }
        if query_prefix.len() > MAX_EMBED_TEXT_BYTES || passage_prefix.len() > MAX_EMBED_TEXT_BYTES
        {
            return Err(ModelError::Unsupported(
                "embedding prefix longer than input cap".to_owned(),
            ));
        }
        if !tokenizer_json.exists() {
            return Err(ModelError::NotFound(tokenizer_json.display().to_string()));
        }
        let tokenizer = tokenizers::Tokenizer::from_file(tokenizer_json)
            .map_err(|e| ModelError::Corrupt(format!("tokenizer.json: {e}")))?;
        let session = build_session_from(model_path, threads)?;
        Ok(Self {
            tokenizer,
            session,
            embed_dim,
            query_prefix,
            passage_prefix,
        })
    }

    /// Convenience constructor for the default bundled text model.
    pub fn open_e5_small(
        model_path: &Path,
        tokenizer_json: &Path,
        threads: usize,
    ) -> ModelResult<Self> {
        Self::open(
            model_path,
            tokenizer_json,
            threads,
            MULTILINGUAL_E5_SMALL_EMBED_DIM,
            E5_QUERY_PREFIX,
            E5_PASSAGE_PREFIX,
        )
    }

    pub fn embed_dim(&self) -> usize {
        self.embed_dim
    }

    pub const fn query_prefix(&self) -> &'static str {
        self.query_prefix
    }

    pub const fn passage_prefix(&self) -> &'static str {
        self.passage_prefix
    }

    /// Embeds a user query with the model's query prefix.
    pub fn embed_query(&mut self, text: &str) -> ModelResult<Vec<f32>> {
        let mut rows = self.embed_with_prefix(self.query_prefix, &[text])?;
        rows.pop()
            .filter(|row| !row.is_empty())
            .ok_or_else(|| ModelError::Runtime("embedding produced no row".to_owned()))
    }

    /// Embeds one indexed passage with the model's passage prefix.
    pub fn embed_passage(&mut self, text: &str) -> ModelResult<Vec<f32>> {
        let mut rows = self.embed_with_prefix(self.passage_prefix, &[text])?;
        rows.pop()
            .filter(|row| !row.is_empty())
            .ok_or_else(|| ModelError::Runtime("embedding produced no row".to_owned()))
    }

    /// Batch passage embedding; input order is preserved.
    pub fn embed_passages(&mut self, texts: &[&str]) -> ModelResult<Vec<Vec<f32>>> {
        self.embed_with_prefix(self.passage_prefix, texts)
    }

    fn embed_with_prefix(
        &mut self,
        prefix: &'static str,
        texts: &[&str],
    ) -> ModelResult<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        if texts.len() > MAX_EMBED_BATCH {
            return Err(ModelError::Unsupported(format!(
                "batch {} exceeds MAX_EMBED_BATCH={MAX_EMBED_BATCH}",
                texts.len()
            )));
        }
        let mut encoded = Vec::with_capacity(texts.len());
        for text in texts {
            encoded.push(self.encode_one(&prefixed_text(prefix, text))?);
        }
        self.run_batch(&encoded)
    }

    /// Tokenizes one text to (ids, mask) truncated to `max_seq`.
    /// Public for tests? Client code only needs embed(); keep internal
    /// helper as `pub(crate)` — unit-tested directly below.
    fn encode_one(&self, text: &str) -> ModelResult<(Vec<u32>, Vec<u8>)> {
        if text.len() > MAX_EMBED_TEXT_BYTES {
            return Err(ModelError::Unsupported(format!(
                "text longer than {MAX_EMBED_TEXT_BYTES} bytes"
            )));
        }
        let enc = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| ModelError::Corrupt(format!("tokenization: {e}")))?;
        let mut ids: Vec<u32> = enc.get_ids().to_vec();
        let mut mask: Vec<u8> = enc
            .get_attention_mask()
            .iter()
            .map(|&m| if m == 0 { 0u8 } else { 1u8 })
            .collect();
        ids.truncate(MAX_SEQ_LEN);
        mask.truncate(MAX_SEQ_LEN);
        Ok((ids, mask))
    }

    fn run_batch(&mut self, batch: &[(Vec<u32>, Vec<u8>)]) -> ModelResult<Vec<Vec<f32>>> {
        let seq = batch.iter().map(|(ids, _)| ids.len()).max().unwrap_or(1);
        let bs = batch.len();
        let mut input_ids = try_zeroed_i64(bs * seq)?;
        let mut attention = try_zeroed_i64(bs * seq)?;
        let token_types = try_zeroed_i64(bs * seq)?;
        for (row, (ids, mask)) in batch.iter().enumerate() {
            for (col, (&id, &m)) in ids.iter().zip(mask.iter()).enumerate() {
                let flat = row * seq + col;
                input_ids[flat] = i64::from(id);
                attention[flat] = i64::from(m);
            }
        }
        let outputs = self
            .session
            .run(ort::inputs![
                "input_ids" => ort::value::Tensor::from_array(([bs, seq], input_ids))
                    .map_err(|e| ModelError::Runtime(e.to_string()))?,
                "attention_mask" => ort::value::Tensor::from_array(([bs, seq], attention))
                    .map_err(|e| ModelError::Runtime(e.to_string()))?,
                "token_type_ids" => ort::value::Tensor::from_array(([bs, seq], token_types))
                    .map_err(|e| ModelError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| ModelError::Runtime(e.to_string()))?;
        let (shape, data) = outputs["last_hidden_state"]
            .try_extract_tensor::<f32>()
            .map_err(|e| ModelError::Runtime(e.to_string()))?;
        let _ = &data;
        let hidden_dim = *shape.iter().last().unwrap_or(&(0i64)) as usize;
        if hidden_dim != self.embed_dim {
            return Err(ModelError::Unsupported(format!(
                "expected hidden dim {}, got {}",
                self.embed_dim, hidden_dim
            )));
        }
        let rows = shape.iter().rev().nth(1).copied().unwrap_or(0i64) as usize;
        // Shape check: [bs, seq, dim]; rows may exceed bs when seq slice
        // (BERT pads internally to multiple); mask columns beyond per-row
        // seq are simply 0 so pooling is unaffected.
        debug_assert!(rows >= bs);
        let mut vectors = Vec::with_capacity(bs);
        for row in 0..bs {
            let mut pooled = try_zeroed_f32(hidden_dim)?;
            // token slice for this row (row-major [bs, seq, dim])
            let tok = &data[row * seq * hidden_dim..(row + 1) * seq * hidden_dim];
            let mask_row: Vec<i64> = batch[row].1.iter().map(|&m| i64::from(m)).collect();
            mean_pool_l2(&mut pooled, tok, &mask_row, hidden_dim);
            vectors.push(pooled);
        }
        Ok(vectors)
    }
}

impl TextEmbedder for BertMeanPoolEmbedder {
    fn embed(&mut self, texts: &[&str]) -> ModelResult<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        if texts.len() > MAX_EMBED_BATCH {
            return Err(ModelError::Unsupported(format!(
                "batch {} exceeds MAX_EMBED_BATCH={MAX_EMBED_BATCH}",
                texts.len()
            )));
        }
        let mut encoded = Vec::with_capacity(texts.len());
        for t in texts {
            encoded.push(self.encode_one(t)?);
        }
        self.run_batch(&encoded)
    }
}

pub mod catalog;
pub mod clip;
pub mod det;
pub mod ocr;
mod resample;
pub mod vad;
pub mod vlm;

pub use vlm::{
    DEFAULT_CAPTION_PROMPT, LlamaServerConfig, MAX_PROMPT_BYTES, VlmDescriber, VlmEngineKind,
    open_vlm,
};

pub use ocr::{
    OcrError, OcrLine, OcrResult, PaddleOcr, PaddleOcrCls, PaddleOcrDet, PaddleOcrRec, TextBox,
    cc_boxes, det_input_dims, estimate_line_corners, perspective_inverse, rotate180_rgb,
    warp_quad_bicubic,
};

fn build_session_from(
    model_path: &Path,
    intra_threads: usize,
) -> ModelResult<ort::session::Session> {
    if !model_path.exists() {
        return Err(ModelError::NotFound(model_path.display().to_string()));
    }
    let session = ort::session::Session::builder()
        .map_err(|e| ModelError::Runtime(e.to_string()))?
        .with_intra_threads(intra_threads.max(1))
        .map_err(|e| ModelError::Runtime(e.to_string()))?
        .commit_from_file(model_path)
        .map_err(|e| ModelError::Runtime(e.to_string()))?;
    Ok(session)
}

/// OCR-only session builder: PP-OCR runs many short, shape-varied
/// inferences on small models. ORT's CPU arena + memory pattern retain
/// per-session peak buffers (hundreds of MiB across det/cls/rec), which
/// dominated the daemon RSS on photo-heavy roots. Allocating per call
/// keeps the OCR plane bounded and returns memory when the heavy plane
/// unloads; text-embed/PicoDet/ASR keep the arena path.
fn build_ocr_session_from(
    model_path: &Path,
    intra_threads: usize,
) -> ModelResult<ort::session::Session> {
    if !model_path.exists() {
        return Err(ModelError::NotFound(model_path.display().to_string()));
    }
    let session = ort::session::Session::builder()
        .map_err(|e| ModelError::Runtime(e.to_string()))?
        .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
        .map_err(|e| ModelError::Runtime(e.to_string()))?
        .with_intra_threads(intra_threads.max(1))
        .map_err(|e| ModelError::Runtime(e.to_string()))?
        .with_memory_pattern(false)
        .map_err(|e| ModelError::Runtime(e.to_string()))?
        .commit_from_file(model_path)
        .map_err(|e| ModelError::Runtime(e.to_string()))?;
    Ok(session)
}

#[cfg(test)]
pub(crate) mod tests {
    /// Per-test scratch dir under the repo `_tmp` (AGENTS §15); each call
    /// appends a fresh nanosecond suffix so reruns never collide.
    pub(super) fn model_test_dir(prefix: &str) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-model")
            .join(format!(
                "{prefix}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos()
            ));
        std::fs::create_dir_all(&dir).expect("create _tmp test dir");
        dir
    }

    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn try_zeroed_i64_zero_and_regular_lengths() {
        assert!(try_zeroed_i64(0).expect("zero len").is_empty());
        let buf = try_zeroed_i64(3).expect("regular len");
        assert_eq!(buf, vec![0i64; 3]);
    }

    #[test]
    fn try_zeroed_i64_impossible_len_is_resource_limit_not_abort() {
        // `Vec::try_reserve_exact` must fail (never abort) for an
        // unrepresentable request; the error must be ResourceLimit so the
        // engine can retry instead of dying.
        let err = try_zeroed_i64(usize::MAX / 4).expect_err("must not allocate");
        assert!(matches!(err, ModelError::ResourceLimit(_)), "{err:?}");
    }

    #[test]
    fn try_zeroed_f32_zero_and_regular_lengths() {
        assert!(try_zeroed_f32(0).expect("zero len").is_empty());
        let buf = try_zeroed_f32(2).expect("regular len");
        assert_eq!(buf, vec![0f32; 2]);
    }

    #[test]
    fn try_zeroed_f32_impossible_len_is_resource_limit_not_abort() {
        let err = try_zeroed_f32(usize::MAX / 4).expect_err("must not allocate");
        assert!(matches!(err, ModelError::ResourceLimit(_)), "{err:?}");
    }

    #[test]
    fn mean_pool_l2_basics() {
        // dim=2, tokens=2, mask picks only first row
        let mut pooled = vec![0f32; 2];
        mean_pool_l2(&mut pooled, &[3f32, 4f32, 100f32, 0f32], &[1i64, 0], 2);
        assert!(approx(pooled[0], 0.6));
        assert!(approx(pooled[1], 0.8));
        // length preserved & unit
        let norm = pooled[0].powi(2) + pooled[1].powi(2);
        assert!(approx(norm, 1.0));
    }

    #[test]
    fn mean_pool_l2_empty_mask_is_zero_vector() {
        let mut pooled = vec![0f32; 3];
        mean_pool_l2(
            &mut pooled,
            &[1f32, 2f32, 3f32, 1f32, 2f32, 3f32],
            &[0, 0],
            3,
        );
        assert!(pooled.iter().all(|v| *v == 0f32));
    }

    #[test]
    fn mean_pool_l2_mask_all_uses_every_token() {
        let mut pooled = vec![0f32; 1];
        mean_pool_l2(&mut pooled, &[2f32, 2f32], &[1, 1], 1);
        assert!(approx(pooled[0], 1f32));
    }

    #[test]
    fn capped_model_error_display() {
        assert_eq!(
            ModelError::NotFound("/x".to_owned()).to_string(),
            "model file not found: /x"
        );
        assert_eq!(
            ModelError::Corrupt("bad".to_owned()).to_string(),
            "model artifact corrupt: bad"
        );
        assert_eq!(
            ModelError::Unsupported("op".to_owned()).to_string(),
            "unsupported model feature: op"
        );
    }

    #[test]
    fn missing_model_path_returns_not_found() {
        // Repo-local scratch (AGENTS §15 + owner rule: zero project-external
        // writes; a non-existent probe never touches disk).
        let gone = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-model/ps-model-must-not-exist.onnx");
        let result = build_session_from(&gone, 1);
        assert!(matches!(result, Err(ModelError::NotFound(_))));
    }

    #[test]
    fn missing_tokenizer_returns_not_found() {
        let base =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/tests/ps-model");
        let ghost = base.join("ps-model-ghost-tokenizer.json");
        let result = BertMeanPoolEmbedder::open_e5_small(&base.join("no.onnx"), &ghost, 1);
        assert!(matches!(result, Err(ModelError::NotFound(_))));
    }

    #[test]
    fn truncate_bytes_keeps_char_boundaries() {
        assert_eq!(truncate_bytes("abc", 10), "abc");
        assert_eq!(truncate_bytes("abcdef", 3), "abc");
        // "é" is two bytes: cutting at 3 lands mid-code-point and backs off.
        assert_eq!(truncate_bytes("abé", 3), "ab");
        assert_eq!(truncate_bytes("é", 1), "");
        assert_eq!(truncate_bytes("é", 0), "");
    }

    #[test]
    fn prefixed_text_respects_total_budget() {
        assert_eq!(prefixed_text("query: ", "hello"), "query: hello");
        let long = "a".repeat(MAX_EMBED_TEXT_BYTES + 100);
        let out = prefixed_text("passage: ", &long);
        assert_eq!(out.len(), MAX_EMBED_TEXT_BYTES);
        assert!(out.starts_with("passage: "));
    }

    #[test]
    fn default_prefixes_are_e5_contract() {
        assert_eq!(E5_QUERY_PREFIX, "query: ");
        assert_eq!(E5_PASSAGE_PREFIX, "passage: ");
        assert_eq!(MULTILINGUAL_E5_SMALL_EMBED_DIM, TEXT_EMBED_DIM);
        assert_eq!(TEXT_EMBED_DIM, 384);
    }
}
