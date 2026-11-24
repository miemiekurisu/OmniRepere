//! ps-model::clip — L2 multilingual dense-vision emb (ADR-MODEL-005 §1a,
//! elected EMB-B: M-CLIP text tower + openai CLIP ViT-B/32 image tower).
//!
//! Contract facts (verified against the exported ONNX graphs):
//! - `text_tower.onnx`: `input_ids`/`attention_mask` (i64, [batch, seq])
//!   → `text_embeds` ([batch, 512]). Pooling + the 768→512 Dense are
//!   already baked; NO L2 normalization — callers normalize here.
//! - `vision_tower.onnx`: `pixel_values` (f32, [1, 3, 224, 224]) →
//!   `image_embeds` ([1, 512]). Projection baked; NO L2 normalization.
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
}

impl ClipTextTower {
    /// `threads` should be 1 — sessions serialize on the ModelPool.
    pub fn open(
        model_path: &Path,
        tokenizer_json: &Path,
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
        Ok(Self { tokenizer, session })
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
        let (shape, data) = outputs["text_embeds"]
            .try_extract_tensor::<f32>()
            .map_err(|e| ClipError::Runtime(e.to_string()))?;
        let dim = *shape.iter().last().unwrap_or(&0) as usize;
        if dim != CLIP_EMBED_DIM {
            return Err(ClipError::Unsupported(format!(
                "expected text embed dim {CLIP_EMBED_DIM}, got {dim}"
            )));
        }
        let rows = shape.first().copied().unwrap_or(0) as usize;
        let mut vectors = Vec::with_capacity(bs);
        for row in 0..bs.min(rows) {
            let mut vec = data[row * CLIP_EMBED_DIM..(row + 1) * CLIP_EMBED_DIM].to_vec();
            l2_normalize(&mut vec);
            vectors.push(vec);
        }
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
        let (shape, data) = outputs["image_embeds"]
            .try_extract_tensor::<f32>()
            .map_err(|e| ClipError::Runtime(e.to_string()))?;
        let dim = *shape.iter().last().unwrap_or(&0) as usize;
        if dim != CLIP_EMBED_DIM {
            return Err(ClipError::Unsupported(format!(
                "expected image embed dim {CLIP_EMBED_DIM}, got {dim}"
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
}
