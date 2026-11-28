//! ps-model::clip — L2 multilingual dense-vision emb (ADR-MODEL-005 §1a,
//! elected EMB-B: M-CLIP text tower + openai CLIP ViT-B/32 image tower).
//!
//! Contract facts (verified against both exported ONNX variants):
//! - `text_tower.onnx` A (`text_embeds` contract): `input_ids`/
//!   `attention_mask` (i64, [batch, seq]) → `text_embeds` ([batch, 512]).
//!   Pooling + the 768→512 Dense are baked into the graph.
//! - `text_tower.onnx` B (`last_hidden_state` contract, upstream M-CLIP
//!   export): same inputs → `last_hidden_state` ([batch, seq, 768]); CLS
//!   pooling and the Dense projection ship out-of-graph as
//!   `text_dense.safetensors` (`linear.weight`, [512, 768]).
//!   [`ClipTextTower::open_with_dense`] consumes that artifact; without it
//!   the tower fails closed instead of panicking on a missing output name.
//! - `vision_tower.onnx`: `pixel_values` (f32, [1, 3, 224, 224]) →
//!   `image_embeds` ([1, 512]). Projection baked; NO L2 normalization.
//!   Callers L2-normalize in this module.
//!
//! Preprocess = the official OpenAI CLIP transform: shortest-side resize
//! to 224 (bicubic), center crop, scale 1/255, then
//! (x - mean) / std with CLIP mean/std. Bounded work: single-threaded
//! sessions on the ModelPool, allocations ≤ a 224·224·3 f32 scratch.

use std::path::Path;

use thiserror::Error;

use crate::resample;

/// Aligned embedding dim of both towers (matches VectorStore MAX_DIM).
pub const CLIP_EMBED_DIM: usize = 512;
/// Official CLIP visual input side.
pub const CLIP_INPUT_SIDE: usize = 224;
/// Official CLIP text budget (tokens incl. BOS/EOS).
pub const CLIP_MAX_SEQ: usize = 77;
const CLIP_MEAN: [f32; 3] = [0.481_454_7, 0.457_827_5, 0.408_210_7];
const CLIP_STD: [f32; 3] = [0.268_629_6, 0.261_302_6, 0.275_777_1];

/// Bounded batch for the text tower (query is 1; index side stays 1 too).
pub const MAX_CLIP_TEXT_BATCH: usize = 16;

/// Hidden width of the M-CLIP XLM-R text encoder before the Dense layer.
pub const CLIP_TEXT_HIDDEN_DIM: usize = 768;
/// Hard cap on the external Dense artifact (the shipped file is ~1.5 MiB).
const CLIP_DENSE_MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ClipError {
    #[error("clip model file not found: {0}")]
    NotFound(String),
    #[error("clip artifact corrupt: {0}")]
    Corrupt(String),
    #[error("clip input unsupported: {0}")]
    Unsupported(String),
    #[error("clip runtime error: {0}")]
    Runtime(String),
    #[error("clip resource limit: {0}")]
    ResourceLimit(String),
    #[error("clip graph output missing: {0}")]
    MissingOutput(String),
}

/// L2-normalize in place; a zero vector stays zero (no NaN).
pub(crate) fn l2_normalize(vec: &mut [f32]) {
    let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > f32::EPSILON {
        for v in vec.iter_mut() {
            *v /= norm;
        }
    }
}

/// External 768→512 text projection for exports whose Dense layer is NOT
/// baked into the ONNX graph. The artifact is a single-tensor safetensors
/// file (`linear.weight` [512, 768], PyTorch linear layout, y = W·x).
pub struct ClipTextDense {
    /// Row-major [CLIP_EMBED_DIM, CLIP_TEXT_HIDDEN_DIM].
    weight: Vec<f32>,
}

impl ClipTextDense {
    /// Loads the artifact, bounded to `CLIP_DENSE_MAX_BYTES`.
    pub fn load(path: &Path) -> Result<Self, ClipError> {
        Self::load_with_cap(path, CLIP_DENSE_MAX_BYTES)
    }

    fn load_with_cap(path: &Path, cap: u64) -> Result<Self, ClipError> {
        let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ClipError::NotFound(path.display().to_string()),
            _ => ClipError::Corrupt(format!("{}: {e}", path.display())),
        })?;
        if meta.len() > cap {
            return Err(ClipError::ResourceLimit(format!(
                "text_dense {} B exceeds cap {cap}",
                meta.len()
            )));
        }
        // Bounded by `cap` above; the shipped artifact is ~1.5 MiB and the
        // read never scales with user input.
        let bytes = std::fs::read(path)
            .map_err(|e| ClipError::Corrupt(format!("{}: {e}", path.display())))?;
        Self::from_safetensors(&bytes)
    }

    /// Strict single-tensor safetensors parse. Fail-closed on every layout
    /// surprise (extra tensors, wrong dtype/shape, torn or trailing data):
    /// a silently mis-projected vector would corrupt recall invisibly.
    fn from_safetensors(bytes: &[u8]) -> Result<Self, ClipError> {
        if bytes.len() < 8 {
            return Err(ClipError::Corrupt(
                "text_dense shorter than header".to_owned(),
            ));
        }
        let mut len_bytes = [0u8; 8];
        len_bytes.copy_from_slice(&bytes[..8]);
        let header_len_raw = u64::from_le_bytes(len_bytes);
        let room = bytes.len() - 8;
        if header_len_raw < 2 || header_len_raw > room as u64 {
            return Err(ClipError::Corrupt(format!(
                "text_dense header length {header_len_raw} outside 2..={room}"
            )));
        }
        // `header_len_raw <= room` proves the cast is lossless.
        let header_len = header_len_raw as usize;
        let data_start = 8 + header_len;
        let header = &bytes[8..data_start];
        let header: serde_json::Value = serde_json::from_slice(header)
            .map_err(|e| ClipError::Corrupt(format!("text_dense header json: {e}")))?;
        let tensors = header
            .as_object()
            .ok_or_else(|| ClipError::Corrupt("text_dense header not an object".to_owned()))?;
        // `__metadata__` is safetensors' reserved string map (the shipped
        // export carries `{"format":"pt"}`); it is not a tensor.
        if let Some(meta) = tensors.get("__metadata__")
            && !meta.is_object()
        {
            return Err(ClipError::Corrupt(
                "text_dense __metadata__ not an object".to_owned(),
            ));
        }
        let tensor_count = tensors
            .keys()
            .filter(|k| k.as_str() != "__metadata__")
            .count();
        if tensor_count != 1 {
            return Err(ClipError::Corrupt(format!(
                "text_dense expects exactly `linear.weight`, found {tensor_count} tensors"
            )));
        }
        let meta = tensors
            .get("linear.weight")
            .ok_or_else(|| ClipError::Corrupt("text_dense lacks `linear.weight`".to_owned()))?;
        if meta.get("dtype").and_then(|v| v.as_str()) != Some("F32") {
            return Err(ClipError::Corrupt(
                "text_dense dtype must be F32".to_owned(),
            ));
        }
        let shape = meta
            .get("shape")
            .and_then(|v| v.as_array())
            .ok_or_else(|| ClipError::Corrupt("text_dense shape missing".to_owned()))?;
        let mut dims = Vec::with_capacity(shape.len());
        for value in shape {
            let dim = value
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| ClipError::Corrupt("text_dense shape invalid".to_owned()))?;
            dims.push(dim);
        }
        if dims.as_slice() != [CLIP_EMBED_DIM, CLIP_TEXT_HIDDEN_DIM] {
            return Err(ClipError::Corrupt(format!(
                "text_dense shape {dims:?} != [{CLIP_EMBED_DIM}, {CLIP_TEXT_HIDDEN_DIM}]"
            )));
        }
        let expected = CLIP_EMBED_DIM
            .checked_mul(CLIP_TEXT_HIDDEN_DIM)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| ClipError::ResourceLimit("text_dense size overflow".to_owned()))?;
        let offsets = meta
            .get("data_offsets")
            .and_then(|v| v.as_array())
            .ok_or_else(|| ClipError::Corrupt("text_dense offsets missing".to_owned()))?;
        let mut bounds = Vec::with_capacity(offsets.len());
        for value in offsets {
            let bound = value
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| ClipError::Corrupt("text_dense offsets invalid".to_owned()))?;
            bounds.push(bound);
        }
        if bounds.as_slice() != [0, expected] {
            return Err(ClipError::Corrupt(format!(
                "text_dense offsets {bounds:?} != [0, {expected}]"
            )));
        }
        let data_end = data_start
            .checked_add(expected)
            .ok_or_else(|| ClipError::ResourceLimit("text_dense end overflow".to_owned()))?;
        if data_end != bytes.len() {
            return Err(ClipError::Corrupt(format!(
                "text_dense payload {} B != expected {expected} B",
                bytes.len().saturating_sub(data_start)
            )));
        }
        let mut weight = Vec::with_capacity(CLIP_EMBED_DIM * CLIP_TEXT_HIDDEN_DIM);
        for chunk in bytes[data_start..data_end].as_chunks::<4>().0 {
            let value = f32::from_le_bytes(*chunk);
            if !value.is_finite() {
                return Err(ClipError::Corrupt(
                    "text_dense weight non-finite".to_owned(),
                ));
            }
            weight.push(value);
        }
        Ok(Self { weight })
    }

    /// `out[j] = Σ_i weight[j, i] * x[i]`; the caller L2-normalizes.
    fn project_into(&self, x: &[f32], out: &mut [f32]) -> Result<(), ClipError> {
        project_row(&self.weight, CLIP_EMBED_DIM, CLIP_TEXT_HIDDEN_DIM, x, out)
    }

    /// Weight length in f32s (diagnostics/tests).
    #[must_use]
    pub fn weight_len(&self) -> usize {
        self.weight.len()
    }
}

/// Shared projection core, shape- and overflow-checked so tests can cover
/// it independently of the 1.5 MiB artifact.
fn project_row(
    weight: &[f32],
    out_dim: usize,
    in_dim: usize,
    x: &[f32],
    out: &mut [f32],
) -> Result<(), ClipError> {
    if x.len() != in_dim || out.len() != out_dim {
        return Err(ClipError::Corrupt(format!(
            "projection shape mismatch: x {} / out {} vs {in_dim} / {out_dim}",
            x.len(),
            out.len()
        )));
    }
    let need = out_dim
        .checked_mul(in_dim)
        .ok_or_else(|| ClipError::ResourceLimit("projection size overflow".to_owned()))?;
    if weight.len() != need {
        return Err(ClipError::Corrupt(format!(
            "projection weight {} != {need}",
            weight.len()
        )));
    }
    for (row, slot) in out.iter_mut().enumerate() {
        let base = row * in_dim; // row < out_dim and need == out_dim * in_dim
        let mut acc = 0f32;
        for (wi, xi) in weight[base..base + in_dim].iter().zip(x) {
            acc += wi * xi;
        }
        *slot = acc;
    }
    Ok(())
}

/// Validates the `last_hidden_state` [rows, seq, hidden] contract.
fn hidden_shape(shape: &[i64]) -> Result<(usize, usize, usize), ClipError> {
    if shape.len() != 3 {
        return Err(ClipError::Unsupported(format!(
            "last_hidden_state rank {} != 3",
            shape.len()
        )));
    }
    let mut dims = [0usize; 3];
    for (slot, &raw) in dims.iter_mut().zip(shape) {
        *slot = usize::try_from(raw)
            .map_err(|_| ClipError::Corrupt(format!("last_hidden_state dim {raw} is negative")))?;
    }
    let (rows, seq, hidden) = (dims[0], dims[1], dims[2]);
    if rows == 0 || seq == 0 {
        return Err(ClipError::Unsupported("last_hidden_state empty".to_owned()));
    }
    if hidden != CLIP_TEXT_HIDDEN_DIM {
        return Err(ClipError::Unsupported(format!(
            "expected last_hidden_state dim {CLIP_TEXT_HIDDEN_DIM}, got {hidden}"
        )));
    }
    Ok((rows, seq, hidden))
}

/// CLS pooling: row `r` starts at flat index r*seq*hidden (M-CLIP uses
/// `last_hidden_state[:, 0, :]`). Bounds-checked: a short payload is a
/// `Corrupt` error, never a slice panic.
fn cls_slice(data: &[f32], row: usize, seq: usize, hidden: usize) -> Result<&[f32], ClipError> {
    let base = row
        .checked_mul(seq)
        .and_then(|v| v.checked_mul(hidden))
        .ok_or_else(|| ClipError::ResourceLimit("last_hidden_state offset overflow".to_owned()))?;
    let end = base
        .checked_add(hidden)
        .ok_or_else(|| ClipError::ResourceLimit("last_hidden_state end overflow".to_owned()))?;
    data.get(base..end).ok_or_else(|| {
        ClipError::Corrupt(format!(
            "last_hidden_state payload {} f32 < CLS row end {end}",
            data.len()
        ))
    })
}

/// Official CLIP image preprocess for one RGB frame:
/// shortest side → 224 (bicubic) → center crop 224×224 → CHW f32 pixels
/// scaled and standardized.
///
/// Allocation bound (structural, independent of source resolution): one
/// f32 row of `src_w * 4` (≤ 128 KiB at the 8192-px decode axis cap) plus
/// the 224·224·3 f32 destination. The decoded plane is never copied:
/// [`crate::resample::rgb_catmullrom_crop_chw`] samples the borrowed `rgb`
/// slice in place and reserves every buffer fallibly (`ResourceLimit`), so
/// a 24 MP frame cannot allocate a whole-plane clone (17,978,112 B — the
/// 2026-11-23 `memory allocation of 17978112 bytes failed` abort) nor an
/// aspect-ratio-sized resize grid (a 1×8192 frame wanted ~1.2 GiB).
pub(crate) fn clip_pixel_values(
    width: u32,
    height: u32,
    rgb: &[u8],
) -> Result<Vec<f32>, ClipError> {
    if width == 0 || height == 0 {
        return Err(ClipError::Unsupported("empty image".to_owned()));
    }
    let want = (width as usize)
        .checked_mul(height as usize)
        .and_then(|p| p.checked_mul(3))
        .ok_or_else(|| ClipError::Unsupported(format!("{width}x{height}x3 overflows")))?;
    if rgb.len() != want {
        return Err(ClipError::Unsupported(format!(
            "rgb len {} != {width}x{height}x3",
            rgb.len()
        )));
    }
    let side = u32::try_from(CLIP_INPUT_SIDE).unwrap_or(u32::MAX);
    // Same expression order as the legacy f32 math, but the rounded value
    // is range-checked before the `as u32` cast (non-finite or overflowing
    // ratios used to produce garbage dimensions).
    let scaled = |dim: u32, base: u32| -> Result<u32, ClipError> {
        let v = (dim as f32 / base as f32 * CLIP_INPUT_SIDE as f32).round();
        if !v.is_finite() || v < side as f32 || v > u32::MAX as f32 {
            return Err(ClipError::Unsupported("degenerate resize".to_owned()));
        }
        Ok(v as u32)
    };
    let (new_w, new_h): (u32, u32) = if width <= height {
        (side, scaled(height, width)?)
    } else {
        (scaled(width, height)?, side)
    };
    // new_w/new_h >= side by construction, so the centered crop window
    // is always a valid in-bounds view.
    let plan = resample::ResamplePlan {
        dst_w: new_w,
        dst_h: new_h,
        crop_x: (new_w - side) / 2,
        crop_y: (new_h - side) / 2,
        crop_w: side,
        crop_h: side,
        mean: CLIP_MEAN,
        std: CLIP_STD,
    };
    resample::rgb_catmullrom_crop_chw(rgb, width, height, &plan).map_err(|e| match e {
        resample::ResampleError::Input(m) => ClipError::Unsupported(m),
        resample::ResampleError::ResourceLimit(m) => ClipError::ResourceLimit(m),
    })
}

/// M-CLIP multilingual text tower (XLM-R + Dense baked into the graph).
pub struct ClipTextTower {
    tokenizer: tokenizers::Tokenizer,
    session: ort::session::Session,
    /// Present only for `last_hidden_state` exports (external Dense).
    dense: Option<ClipTextDense>,
}

impl ClipTextTower {
    /// `threads` should be 1 — sessions serialize on the ModelPool.
    pub fn open(
        model_path: &Path,
        tokenizer_json: &Path,
        threads: usize,
    ) -> Result<Self, ClipError> {
        Self::open_with_dense(model_path, tokenizer_json, None, threads)
    }

    /// Opens the tower. `dense` must point at `text_dense.safetensors` when
    /// the graph exports `last_hidden_state` instead of baked `text_embeds`;
    /// the baked contract ignores it. Passing `None` against a
    /// `last_hidden_state` graph fails closed at embed time with
    /// [`ClipError::MissingOutput`].
    pub fn open_with_dense(
        model_path: &Path,
        tokenizer_json: &Path,
        dense: Option<&Path>,
        threads: usize,
    ) -> Result<Self, ClipError> {
        if !tokenizer_json.exists() {
            return Err(ClipError::NotFound(tokenizer_json.display().to_string()));
        }
        let tokenizer = tokenizers::Tokenizer::from_file(tokenizer_json)
            .map_err(|e| ClipError::Corrupt(format!("tokenizer.json: {e}")))?;
        let session = ort::session::Session::builder()
            .map_err(|e| ClipError::Runtime(e.to_string()))?
            .with_intra_threads(threads.max(1))
            .map_err(|e| ClipError::Runtime(e.to_string()))?
            .commit_from_file(model_path)
            .map_err(|e| ClipError::Runtime(e.to_string()))?;
        let dense = match dense {
            Some(path) => Some(ClipTextDense::load(path)?),
            None => None,
        };
        Ok(Self {
            tokenizer,
            session,
            dense,
        })
    }

    fn encode_one(&self, text: &str) -> Result<(Vec<i64>, Vec<i64>), ClipError> {
        if text.len() > ps_model_max_text_bytes() {
            return Err(ClipError::Unsupported(format!(
                "text longer than {} bytes",
                ps_model_max_text_bytes()
            )));
        }
        let enc = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| ClipError::Corrupt(format!("tokenization: {e}")))?;
        let ids: Vec<i64> = enc
            .get_ids()
            .iter()
            .take(CLIP_MAX_SEQ)
            .map(|&i| i64::from(i))
            .collect();
        let mask: Vec<i64> = enc
            .get_attention_mask()
            .iter()
            .take(CLIP_MAX_SEQ)
            .map(|&m| i64::from(m))
            .collect();
        Ok((ids, mask))
    }

    /// Embeds each text; batch bounded. Returns L2-normalized vectors.
    pub fn embed(&mut self, texts: &[&str]) -> Result<Vec<Vec<f32>>, ClipError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        if texts.len() > MAX_CLIP_TEXT_BATCH {
            return Err(ClipError::Unsupported(format!(
                "batch {} exceeds MAX_CLIP_TEXT_BATCH={MAX_CLIP_TEXT_BATCH}",
                texts.len()
            )));
        }
        let mut batch = Vec::with_capacity(texts.len());
        for text in texts {
            batch.push(self.encode_one(text)?);
        }
        let seq = batch.iter().map(|(ids, _)| ids.len()).max().unwrap_or(1);
        let bs = batch.len();
        let mut input_ids =
            crate::try_zeroed_i64(bs * seq).map_err(|e| ClipError::ResourceLimit(e.to_string()))?;
        let mut attention =
            crate::try_zeroed_i64(bs * seq).map_err(|e| ClipError::ResourceLimit(e.to_string()))?;
        for (row, (ids, mask)) in batch.iter().enumerate() {
            for (col, (&id, &m)) in ids.iter().zip(mask.iter()).enumerate() {
                let flat = row * seq + col;
                input_ids[flat] = id;
                attention[flat] = m;
            }
        }
        let outputs = self
            .session
            .run(ort::inputs![
                "input_ids" => ort::value::Tensor::from_array(([bs, seq], input_ids))
                    .map_err(|e| ClipError::Runtime(e.to_string()))?,
                "attention_mask" => ort::value::Tensor::from_array(([bs, seq], attention))
                    .map_err(|e| ClipError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| ClipError::Runtime(e.to_string()))?;
        let vectors = if let Some(out) = outputs.get("text_embeds") {
            let (shape, data) = out
                .try_extract_tensor::<f32>()
                .map_err(|e| ClipError::Runtime(e.to_string()))?;
            let dim = *shape.iter().last().unwrap_or(&0) as usize;
            if dim != CLIP_EMBED_DIM {
                return Err(ClipError::Unsupported(format!(
                    "expected text embed dim {CLIP_EMBED_DIM}, got {dim}"
                )));
            }
            let rows = shape.first().copied().unwrap_or(0) as usize;
            let need = bs
                .checked_mul(CLIP_EMBED_DIM)
                .ok_or_else(|| ClipError::ResourceLimit("text embed size overflow".to_owned()))?;
            if rows < bs || data.len() < need {
                return Err(ClipError::Corrupt(format!(
                    "text embed payload {rows}x{CLIP_EMBED_DIM} over {} f32",
                    data.len()
                )));
            }
            let mut vectors = Vec::with_capacity(bs);
            for row in 0..bs {
                let mut vec = data[row * CLIP_EMBED_DIM..(row + 1) * CLIP_EMBED_DIM].to_vec();
                l2_normalize(&mut vec);
                vectors.push(vec);
            }
            vectors
        } else if let Some(out) = outputs.get("last_hidden_state") {
            let (shape, data) = out
                .try_extract_tensor::<f32>()
                .map_err(|e| ClipError::Runtime(e.to_string()))?;
            let (rows, seq, hidden) = hidden_shape(shape)?;
            if rows < bs {
                return Err(ClipError::Corrupt(format!(
                    "last_hidden_state rows {rows} < batch {bs}"
                )));
            }
            let dense = self.dense.as_ref().ok_or_else(|| {
                ClipError::MissingOutput(
                    "last_hidden_state export needs text_dense.safetensors".to_owned(),
                )
            })?;
            let mut vectors = Vec::with_capacity(bs);
            for row in 0..bs {
                let cls = cls_slice(data, row, seq, hidden)?;
                let mut vec = vec![0f32; CLIP_EMBED_DIM];
                dense.project_into(cls, &mut vec)?;
                l2_normalize(&mut vec);
                vectors.push(vec);
            }
            vectors
        } else {
            return Err(ClipError::MissingOutput(
                "text tower exposes neither `text_embeds` nor `last_hidden_state`".to_owned(),
            ));
        };
        Ok(vectors)
    }
}

/// CLIP ViT-B/32 image tower (projection baked into the graph).
pub struct ClipImageTower {
    session: ort::session::Session,
}

impl ClipImageTower {
    /// `threads` should be 1 — sessions serialize on the ModelPool.
    pub fn open(model_path: &Path, threads: usize) -> Result<Self, ClipError> {
        let session = ort::session::Session::builder()
            .map_err(|e| ClipError::Runtime(e.to_string()))?
            .with_intra_threads(threads.max(1))
            .map_err(|e| ClipError::Runtime(e.to_string()))?
            .commit_from_file(model_path)
            .map_err(|e| ClipError::Runtime(e.to_string()))?;
        Ok(Self { session })
    }

    /// Embeds one decoded RGB frame; returns an L2-normalized 512 vector.
    pub fn embed(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<Vec<f32>, ClipError> {
        let pixels = clip_pixel_values(width, height, rgb)?;
        let side = CLIP_INPUT_SIDE as u32;
        let outputs = self
            .session
            .run(ort::inputs![
                "pixel_values" => ort::value::Tensor::from_array(
                    ([1usize, 3, side as usize, side as usize], pixels)
                )
                .map_err(|e| ClipError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| ClipError::Runtime(e.to_string()))?;
        let out = outputs.get("image_embeds").ok_or_else(|| {
            ClipError::MissingOutput("image tower has no `image_embeds`".to_owned())
        })?;
        let (shape, data) = out
            .try_extract_tensor::<f32>()
            .map_err(|e| ClipError::Runtime(e.to_string()))?;
        let dim = *shape.iter().last().unwrap_or(&0) as usize;
        if dim != CLIP_EMBED_DIM {
            return Err(ClipError::Unsupported(format!(
                "expected image embed dim {CLIP_EMBED_DIM}, got {dim}"
            )));
        }
        if data.len() < CLIP_EMBED_DIM {
            return Err(ClipError::Corrupt(format!(
                "image embed payload {} f32 < {CLIP_EMBED_DIM}",
                data.len()
            )));
        }
        let mut vec = data[..CLIP_EMBED_DIM].to_vec();
        l2_normalize(&mut vec);
        Ok(vec)
    }
}

fn ps_model_max_text_bytes() -> usize {
    // keep parity with the lexical embed lane's bound
    crate::MAX_EMBED_TEXT_BYTES
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn artifact(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/downloads/emb-bench")
            .join(name)
    }

    #[test]
    fn clip_pixel_values_official_contract_shape_and_values() {
        // 4x2 image (w>h): shortest side is h → resized (h→224) stays wide,
        // center crop trims both sides symmetrically. Value contract on a
        // pure-color image: every channel cell = (color/255 - mean)/std.
        let w = 4_u32;
        let h = 2_u32;
        let mut rgb = Vec::with_capacity((w * h) as usize * 3);
        for _ in 0..w * h {
            rgb.extend_from_slice(&[255u8, 128, 10]);
        }
        let pixels = clip_pixel_values(w, h, &rgb).expect("preprocess");
        assert_eq!(pixels.len(), 3 * 224 * 224);
        let want_r = (1.0f32 - CLIP_MEAN[0]) / CLIP_STD[0];
        let want_g = (128f32 / 255.0 - CLIP_MEAN[1]) / CLIP_STD[1];
        let want_b = (10f32 / 255.0 - CLIP_MEAN[2]) / CLIP_STD[2];
        let cell = |row: usize, col: usize| {
            let base = (row * 224 + col) * 3;
            let _ = base;
            (
                pixels[base / 3],
                pixels[224 * 224 + base / 3],
                pixels[2 * 224 * 224 + base / 3],
            )
        };
        for (row, col) in [(0usize, 0usize), (112, 112), (223, 223)] {
            let (r, g, b) = cell(row, col);
            assert!((r - want_r).abs() < 1e-5, "R {r} != {want_r}");
            assert!((g - want_g).abs() < 1e-5, "G {g} != {want_g}");
            assert!((b - want_b).abs() < 1e-5, "B {b} != {want_b}");
        }
    }

    #[test]
    fn clip_pixel_values_pure_color_image_center_crop_uniform() {
        // 1000x400 (w>h): shortest=400→224 ⇒ (550,224) resized; center
        // crop keeps a full-bleed window — pixel uniformity must survive.
        let w = 1000_u32;
        let h = 400_u32;
        let rgb = vec![64u8; (w * h) as usize * 3];
        let pixels = clip_pixel_values(w, h, &rgb).expect("preprocess");
        let want_r = (64f32 / 255.0 - CLIP_MEAN[0]) / CLIP_STD[0];
        let want_g = (64f32 / 255.0 - CLIP_MEAN[1]) / CLIP_STD[1];
        let want_b = (64f32 / 255.0 - CLIP_MEAN[2]) / CLIP_STD[2];
        for (probe, name) in [(0usize, "top-left"), (112 * 224 + 112, "center")] {
            let (r, g, b) = (
                pixels[probe],
                pixels[224 * 224 + probe],
                pixels[2 * 224 * 224 + probe],
            );
            assert!((r - want_r).abs() < 1e-5, "{name} R {r} != {want_r}");
            assert!((g - want_g).abs() < 1e-5, "{name} G {g} != {want_g}");
            assert!((b - want_b).abs() < 1e-5, "{name} B {b} != {want_b}");
        }
    }

    #[test]
    fn clip_pixel_values_rejects_bad_shapes() {
        assert!(clip_pixel_values(0, 4, &[0u8; 12]).is_err());
        assert!(clip_pixel_values(2, 2, &[0u8; 5]).is_err());
    }

    #[test]
    fn l2_normalize_zero_vector_stays_zero() {
        let mut v = vec![0f32; 4];
        l2_normalize(&mut v);
        assert!(v.iter().all(|x| *x == 0.0));
    }

    /// Real-artifact contract smoke (skips cleanly in CI): the towers must
    /// produce unit-norm 512 vectors; Chinese/English same-meaning text
    /// pairs must sit closer than unrelated text in the aligned space.
    #[test]
    fn clip_towers_artifact_contract_smoke() {
        let text_onnx = artifact("mclip/text_tower.onnx");
        let vision_onnx = artifact("clip-vit-base-patch32/vision_tower.onnx");
        let tokenizer = artifact("mclip/tokenizer.json");
        let frame =
            std::path::Path::new("../../_tmp/downloads/det-bench/coco/val2017/000000000139.jpg");
        let Ok(mut text) = ClipTextTower::open(&text_onnx, &tokenizer, 1) else {
            eprintln!("skip: M-CLIP artifacts absent; contract smoke gated");
            return;
        };
        let Ok(mut vision) = ClipImageTower::open(&vision_onnx, 1) else {
            eprintln!("skip: CLIP vision artifact absent; contract smoke gated");
            return;
        };
        let Ok(img) = image::open(frame) else {
            eprintln!("skip: bench frame absent; contract smoke gated");
            return;
        };
        let img = img.to_rgb8();
        let (w, h) = (img.width(), img.height());

        // image tower: dim + unit norm + determinism
        let img_vec = vision.embed(w, h, img.as_raw()).expect("image embed");
        assert_eq!(img_vec.len(), CLIP_EMBED_DIM);
        let norm: f32 = img_vec.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-3, "norm {norm}");
        let img_again = vision.embed(w, h, img.as_raw()).expect("re-embed");
        for (a, b) in img_vec.iter().zip(img_again.iter()) {
            assert!((a - b).abs() < 1e-5);
        }

        // text tower: dim + unit norm per row
        let queries = ["一辆白色汽车", "a white car", "一只黑猫"];
        let texts = text.embed(&queries).expect("text embed");
        assert_eq!(texts.len(), queries.len());
        for vec in &texts {
            assert_eq!(vec.len(), CLIP_EMBED_DIM);
            let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-3, "norm {norm}");
        }
        let dot = |a: &[f32], b: &[f32]| -> f32 {
            a.iter().zip(b.iter()).map(|(x, y)| x * y).sum::<f32>()
        };
        // same-meaning pair must beat the unrelated pair in BOTH directions
        let close = dot(&texts[0], &texts[1]);
        let far = dot(&texts[0], &texts[2]);
        assert!(
            close > far + 0.01,
            "zh/en \"a white car\" {close:.4} should outrun zh-car/zh-cat {far:.4}"
        );

        // cross-modal: the frame contains a TV/chairs (living room), so an
        // image-text alignment probe only asserts bounded finite scores.
        let q_room = "一个客厅";
        let q_dogs = "many dogs";
        let qs = text.embed(&[q_room, q_dogs]).expect("q embeds");
        let s_room = dot(&img_vec, &qs[0]);
        let s_dogs = dot(&img_vec, &qs[1]);
        assert!(s_room.is_finite() && s_dogs.is_finite());
        assert!(
            s_room > s_dogs,
            "living-room frame must beat many-dogs: room {s_room:.4} vs dogs {s_dogs:.4}"
        );
    }

    fn dense_bytes(header: &str, data: &[u8]) -> Vec<u8> {
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header.as_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    fn dense_header(shape: &str, offsets: &str) -> String {
        format!(
            "{{\"linear.weight\":{{\"dtype\":\"F32\",\"shape\":{shape},\"data_offsets\":{offsets}}}}}"
        )
    }

    #[test]
    fn text_dense_accepts_reserved_metadata_and_rejects_bad_metadata_type() {
        let data = weight_bytes(&identity_dense_weight());
        let header = format!(
            "{{\"__metadata__\":{{\"format\":\"pt\"}},\"linear.weight\":{{\"dtype\":\"F32\",\"shape\":[512,768],\"data_offsets\":[0,{}]}}}}",
            data.len()
        );
        ClipTextDense::from_safetensors(&dense_bytes(&header, &data)).expect("metadata ok");
        let bad = format!(
            "{{\"__metadata__\":1,\"linear.weight\":{{\"dtype\":\"F32\",\"shape\":[512,768],\"data_offsets\":[0,{}]}}}}",
            data.len()
        );
        assert!(ClipTextDense::from_safetensors(&dense_bytes(&bad, &data)).is_err());
    }

    fn identity_dense_weight() -> Vec<f32> {
        let mut weight = vec![0f32; CLIP_EMBED_DIM * CLIP_TEXT_HIDDEN_DIM];
        for row in 0..CLIP_EMBED_DIM {
            weight[row * CLIP_TEXT_HIDDEN_DIM + (row % CLIP_TEXT_HIDDEN_DIM)] = 1.0;
        }
        weight
    }

    fn weight_bytes(weight: &[f32]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(weight.len() * 4);
        for value in weight {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    fn dense_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-model/clip-dense")
    }

    #[test]
    fn text_dense_parses_and_projects_the_cls_row() {
        let weight = identity_dense_weight();
        let data = weight_bytes(&weight);
        let header = dense_header("[512, 768]", &format!("[0, {}]", data.len()));
        let dense = ClipTextDense::from_safetensors(&dense_bytes(&header, &data)).expect("parse");
        assert_eq!(dense.weight_len(), CLIP_EMBED_DIM * CLIP_TEXT_HIDDEN_DIM);
        let mut x = vec![0f32; CLIP_TEXT_HIDDEN_DIM];
        x[3] = 2.0;
        let mut out = vec![0f32; CLIP_EMBED_DIM];
        dense.project_into(&x, &mut out).expect("project");
        assert_eq!(out[3], 2.0);
        assert_eq!(out[4], 0.0);
    }

    #[test]
    fn text_dense_rejects_every_layout_surprise() {
        let data = weight_bytes(&identity_dense_weight());
        let good = dense_header("[512, 768]", &format!("[0, {}]", data.len()));
        assert!(ClipTextDense::from_safetensors(&dense_bytes(&good, &data)).is_ok());

        let mut non_finite = data.clone();
        non_finite[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        let cases = vec![
            b"short".to_vec(),
            (1u64).to_le_bytes().to_vec(),
            {
                let mut bytes = (100u64).to_le_bytes().to_vec();
                bytes.extend_from_slice(b"{}");
                bytes
            },
            dense_bytes("not json", &[]),
            dense_bytes("[]", &[]),
            dense_bytes("{}", &[]),
            dense_bytes("{\"a\":1,\"b\":2}", &[]),
            dense_bytes("{\"other\":{\"dtype\":\"F32\"}}", &[]),
            dense_bytes(&good.replace("\"F32\"", "\"F16\""), &data),
            dense_bytes(
                &dense_header("[768, 512]", &format!("[0, {}]", data.len())),
                &data,
            ),
            dense_bytes(
                &dense_header("[512, -1]", &format!("[0, {}]", data.len())),
                &data,
            ),
            dense_bytes(
                "{\"linear.weight\":{\"dtype\":\"F32\",\"shape\":[512,768]}}",
                &[],
            ),
            dense_bytes(
                "{\"linear.weight\":{\"dtype\":\"F32\",\"shape\":[512,768],\"data_offsets\":[0,-1]}}",
                &[],
            ),
            dense_bytes(&dense_header("[512, 768]", "[0, 1]"), &data),
            dense_bytes(&good, &data[..data.len() - 4]),
            dense_bytes(&good, &[data.clone(), vec![0u8; 4]].concat()),
            dense_bytes(&good, &non_finite),
        ];
        for (index, bytes) in cases.iter().enumerate() {
            assert!(
                ClipTextDense::from_safetensors(bytes).is_err(),
                "case {index} was accepted"
            );
        }
    }

    #[test]
    fn text_dense_load_caps_and_maps_io_errors() {
        let dir = dense_dir();
        std::fs::create_dir_all(&dir).expect("tmp dir");

        let missing = dir.join("missing.safetensors");
        let _ = std::fs::remove_file(&missing);
        assert!(matches!(
            ClipTextDense::load(&missing),
            Err(ClipError::NotFound(_))
        ));

        let sub = dir.join("a-directory");
        std::fs::create_dir_all(&sub).expect("sub dir");
        assert!(matches!(
            ClipTextDense::load(&sub),
            Err(ClipError::Corrupt(_))
        ));

        let data = weight_bytes(&identity_dense_weight());
        let header = dense_header("[512, 768]", &format!("[0, {}]", data.len()));
        let file = dir.join("dense.safetensors");
        std::fs::write(&file, dense_bytes(&header, &data)).expect("write");
        assert!(matches!(
            ClipTextDense::load_with_cap(&file, 1024),
            Err(ClipError::ResourceLimit(_))
        ));
        let dense = ClipTextDense::load(&file).expect("load");
        assert_eq!(dense.weight_len(), CLIP_EMBED_DIM * CLIP_TEXT_HIDDEN_DIM);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn project_row_covers_shape_and_weight_errors() {
        let weight = vec![1.0f32; 6];
        let mut out = vec![0f32; 2];
        project_row(&weight, 2, 3, &[1.0, 2.0, 3.0], &mut out).expect("project");
        assert_eq!(out, vec![6.0, 6.0]);
        assert!(project_row(&weight, 2, 3, &[1.0, 2.0], &mut out).is_err());
        let mut short = vec![0f32; 1];
        assert!(project_row(&weight, 2, 3, &[1.0, 2.0, 3.0], &mut short).is_err());
        assert!(project_row(&[1.0f32; 5], 2, 3, &[1.0, 2.0, 3.0], &mut out).is_err());
    }

    #[test]
    fn hidden_shape_and_cls_slice_are_bounds_checked() {
        assert_eq!(hidden_shape(&[1, 7, 768]).expect("ok"), (1, 7, 768));
        assert!(hidden_shape(&[1, 768]).is_err());
        assert!(hidden_shape(&[1, -1, 768]).is_err());
        assert!(hidden_shape(&[0, 7, 768]).is_err());
        assert!(hidden_shape(&[1, 0, 768]).is_err());
        assert!(hidden_shape(&[1, 7, 512]).is_err());

        let data = vec![0.5f32; 2 * 3 * 768];
        let row = cls_slice(&data, 1, 3, 768).expect("cls");
        assert_eq!(row.len(), 768);
        assert!(cls_slice(&data, 2, 3, 768).is_err());
        assert!(cls_slice(&data, usize::MAX, 2, 768).is_err());
        assert!(cls_slice(&data[..10], usize::MAX, 1, 768).is_err());
    }

    #[test]
    fn staging_last_hidden_state_artifact_smoke() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/staging/OmniRepere/Release/models/clip");
        let text_onnx = dir.join("text_tower.onnx");
        let tokenizer = dir.join("tokenizer.json");
        let dense = dir.join("text_dense.safetensors");
        if !(text_onnx.exists() && tokenizer.exists() && dense.exists()) {
            eprintln!("skip: staging last_hidden_state artifacts absent");
            return;
        }
        let mut tower =
            ClipTextTower::open_with_dense(&text_onnx, &tokenizer, Some(&dense), 1).expect("open");
        let vectors = tower
            .embed(&["一辆白色汽车", "a white car", "一只黑猫"])
            .expect("embed");
        assert_eq!(vectors.len(), 3);
        for vector in &vectors {
            assert_eq!(vector.len(), CLIP_EMBED_DIM);
            let norm: f32 = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-3, "norm {norm}");
        }
        let dot = |a: &[f32], b: &[f32]| -> f32 { a.iter().zip(b).map(|(x, y)| x * y).sum() };
        assert!(
            dot(&vectors[0], &vectors[1]) > dot(&vectors[0], &vectors[2]) + 0.01,
            "zh/en car pair must outrun zh-car/zh-cat"
        );
    }
}
