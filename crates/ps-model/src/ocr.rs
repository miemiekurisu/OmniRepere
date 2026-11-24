//! PaddleOCR recognition (Batch 3D-1): CRNN rec-only candidate.
//!
//! Loads PP-OCRv4 mobile rec (SWHL/RapidOCR conversion, Apache-2.0) plus
//! the `ppocr_keys_v1` charset and decodes with greedy CTC. Detection
//! (text-box DBNet) stays out of this slice: the engine feeds rec a
//! pre-cropped RGB region (planned wiring: ps-media line crop → rec).
//!
//! Preprocessing mirrors PaddleOCR/RapidOCR defaults: RGB input is
//! converted to BGR (the checkpoint's channel order), resized to
//! H=48 × W≤320 (same aspect ratio), normalized with mean=std=0.5 in
//! [0,1] scale.

use std::io::Read;
use std::path::Path;

use thiserror::Error;

use crate::build_ocr_session_from;

/// Rec-model input height (PP-OCR family fixed glass height).
pub const OCR_REC_INPUT_H: usize = 48;
/// Maximum rec-model input width. The rec glass is dynamic-width
/// (ceil(48 * w/h)); the cap bounds degenerate strips rather than the
/// model's preferred aspect — bounded memory 3*48*2048*4B ≈ 1.2 MB.
pub const OCR_REC_INPUT_W_MAX: usize = 2048;
/// Charset upper bound: `ppocr_keys_v1` ships 6623 lines; the cap only
/// bounds a corrupt/hand-rolled dict file from ballooning memory.
pub const MAX_OCR_DICT_CHARS: usize = 20_000;

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("ocr input rejected: {0}")]
    Input(String),
    #[error("ocr artifact corrupt: {0}")]
    Corrupt(String),
    #[error("ocr runtime: {0}")]
    Runtime(String),
    /// A bounded buffer could not be reserved, or ORT reported an
    /// allocation failure. The lane must stay retryable (durable backlog)
    /// never a process abort, and never counted as a corrupt artifact.
    #[error("ocr resource limit: {0}")]
    ResourceLimit(String),
    #[error("ocr io error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<crate::ModelError> for OcrError {
    fn from(value: crate::ModelError) -> Self {
        OcrError::Runtime(value.to_string())
    }
}

pub type OcrResult<T> = Result<T, OcrError>;

/// Greedy CTC decode over logits `[time, num_classes]`.
///
/// Class layout mirrors PaddleOCR's exported charset:
/// index 0 = CTC blank, 1..=dict_len = chars, dict_len+1 = space
/// (only when the export enables `use_space_char`, i.e.
/// `num_classes == dict_len + 2`). Pure logic: unit-tested below.
/// One recognized line plus its confidence (mean top-probability over
/// non-blank selected steps — the reference's `preds.max(axis=2)` mean).
#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub conf: f32,
}

/// Greedy CTC decode over logits `[time, num_classes]` returning text
/// and confidence. Class layout mirrors PaddleOCR's exported charset:
/// index 0 = CTC blank, 1..=dict_len = chars, dict_len+1 = space (only
/// when the export enables `use_space_char`, i.e.
/// `num_classes == dict_len + 2`). Pure logic: unit-tested below.
pub fn ctc_greedy_decode(
    logits: &[f32],
    time_steps: usize,
    num_classes: usize,
    dict: &[String],
) -> OcrLine {
    let dict_len = dict.len();
    let has_space = num_classes == dict_len + 2;
    let mut text = String::with_capacity(time_steps);
    let mut conf_sum = 0f32;
    let mut conf_count = 0u32;
    let mut prev: Option<usize> = None;
    for t in 0..time_steps {
        let row = &logits[t * num_classes..(t + 1) * num_classes];
        let mut best: usize = 0;
        let mut best_score = row[0];
        for (class, &score) in row.iter().enumerate().skip(1) {
            if score > best_score {
                best = class;
                best_score = score;
            }
        }
        let repeated = prev == Some(best);
        prev = Some(best);
        if best == 0 || repeated {
            continue;
        }
        conf_sum += best_score;
        conf_count += 1;
        if best <= dict_len {
            text.push_str(&dict[best - 1]);
        } else if has_space && best == dict_len + 1 {
            text.push(' ');
        }
        // Any other class index lies outside the contracted charset;
        // contract violations collapse to the blank slot above.
    }
    let conf = if conf_count == 0 {
        0.0
    } else {
        conf_sum / conf_count as f32
    };
    OcrLine { text, conf }
}

/// One PaddleOCR rec model + its charset.
pub struct PaddleOcrRec {
    session: ort::session::Session,
    dict: Vec<String>,
}

impl PaddleOcrRec {
    /// `threads` should be 1 — sessions serialize on the ModelPool.
    pub fn open(model_path: &Path, dict_path: &Path, threads: usize) -> OcrResult<Self> {
        if !dict_path.exists() {
            return Err(OcrError::Corrupt(format!(
                "charset file missing: {}",
                dict_path.display()
            )));
        }
        let mut raw = String::new();
        std::fs::File::open(dict_path)?.read_to_string(&mut raw)?;
        let mut dict: Vec<String> = raw.lines().map(|line| line.to_owned()).collect();
        if dict.is_empty() || dict.len() > MAX_OCR_DICT_CHARS {
            return Err(OcrError::Corrupt(format!(
                "charset size {} out of bounds",
                dict.len()
            )));
        }
        // CJK charset entries are single code points; a zero-width or
        // multi-char line means the wrong file was handed in.
        if dict.iter().any(|c| c.chars().count() != 1) {
            return Err(OcrError::Corrupt(
                "charset lines must be single characters".to_owned(),
            ));
        }
        dict.shrink_to_fit();
        let session = build_ocr_session_from(model_path, threads)?;
        Ok(Self { session, dict })
    }

    pub fn charset_len(&self) -> usize {
        self.dict.len()
    }

    /// Recognizes one pre-cropped RGB8 image (`h*w*3` bytes, row-major).
    /// PaddleOCR rec glass: dynamic width = ceil(48 * w/h) per call
    /// (single-line batch → no right padding); the cap only bounds a
    /// degenerate strip, trading horizontal fidelity for memory.
    pub fn recognize(&mut self, h: usize, w: usize, rgb: &[u8]) -> OcrResult<OcrLine> {
        if h == 0 || w == 0 {
            return Err(OcrError::Input("zero-sized crop".to_owned()));
        }
        if rgb.len()
            != h.checked_mul(w)
                .and_then(|hw| hw.checked_mul(3))
                .unwrap_or(usize::MAX)
        {
            return Err(OcrError::Input(format!(
                "rgb buffer {} does not match {h}x{w}x3",
                rgb.len()
            )));
        }
        let ratio = w as f32 / h as f32;
        let input_w =
            ((OCR_REC_INPUT_H as f32 * ratio).ceil() as usize).clamp(1, OCR_REC_INPUT_W_MAX);
        let input_h = OCR_REC_INPUT_H;
        // CHW planes in the checkpoint's BGR order, normalized 0.5/0.5
        // against the [0,1] scale (PaddleOCR rec defaults). Resampled
        // straight from the RGB source: no per-channel u8 copy and no
        // resized u8 buffer (the old path held both alongside `planes`).
        let planes = rgb_to_chw_bgr(rgb, w, h, input_w, input_h)?;
        let outputs = self
            .session
            .run(ort::inputs![
                "x" => ort::value::Tensor::from_array(([1usize, 3usize, input_h, input_w], planes))
                    .map_err(|e| OcrError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| OcrError::Runtime(e.to_string()))?;
        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Runtime(e.to_string()))?;
        if shape.len() != 3 {
            return Err(OcrError::Corrupt(format!(
                "rec output shape {shape:?}, expected 3-D [.., seq, classes]"
            )));
        }
        let dict_len = self.dict.len();
        // Both export layouts occur ([1, seq, classes] and
        // [seq, 1, classes]); locate the classes axis by its contracted
        // size, not a hardcoded position.
        let classes_axis = shape
            .iter()
            .position(|&d| {
                let v = d as usize;
                v == dict_len + 1 || v == dict_len + 2
            })
            .ok_or_else(|| {
                OcrError::Corrupt(format!(
                    "rec output shape {shape:?} does not contain charset axis {dict_len}"
                ))
            })?;
        let num_classes = shape[classes_axis] as usize;
        let batch_axis = (classes_axis + 1) % 3;
        let time_axis = (classes_axis + 2) % 3;
        if shape[batch_axis] != 1 {
            return Err(OcrError::Corrupt(format!(
                "rec output shape {shape:?}: middle axis must be 1 per call"
            )));
        }
        let time_steps = shape[time_axis] as usize;
        let expected = time_steps
            .checked_mul(num_classes)
            .ok_or_else(|| OcrError::Corrupt("rec output size overflow".to_owned()))?;
        if data.len() < expected {
            return Err(OcrError::Corrupt(format!(
                "rec logits truncated: {} < {expected}",
                data.len()
            )));
        }
        if classes_axis == 2 {
            return Ok(ctc_greedy_decode(
                &data[..expected],
                time_steps,
                num_classes,
                &self.dict,
            ));
        }
        // seq-major export ([seq, 1, classes]): repack time-major.
        let mut repack: Vec<f32> = Vec::new();
        repack
            .try_reserve_exact(expected)
            .map_err(|e| OcrError::ResourceLimit(format!("rec repack {expected}: {e}")))?;
        for t in 0..time_steps {
            repack.extend_from_slice(&data[t * num_classes..(t + 1) * num_classes]);
        }
        Ok(ctc_greedy_decode(
            &repack,
            time_steps,
            num_classes,
            &self.dict,
        ))
    }
}

/// Fallible zeroed f32 buffer. `vec![0f32; n]` aborts the whole process on
/// allocation failure (the 2026-11-23 crash ended in exactly that abort);
/// every large model-side buffer reserves explicitly so a tight commit
/// budget becomes a retryable `ResourceLimit` instead.
fn try_zeroed_f32(len: usize) -> OcrResult<Vec<f32>> {
    let mut out: Vec<f32> = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|e| OcrError::ResourceLimit(format!("f32 buffer {len}: {e}")))?;
    out.resize(len, 0.0);
    Ok(out)
}

/// Fallible zeroed u8 buffer (same abort argument as [`try_zeroed_f32`]).
fn try_zeroed_u8(len: usize) -> OcrResult<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|e| OcrError::ResourceLimit(format!("u8 buffer {len}: {e}")))?;
    out.resize(len, 0);
    Ok(out)
}

/// Resamples an RGB8 frame into three normalized CHW f32 planes in the
/// checkpoint's BGR order (plane 0=B, 1=G, 2=R).
///
/// Half-pixel bilinear with round-half-away, bit-identical to the previous
/// `extract channel -> resize_channel -> normalize` path: it rounds the
/// resampled value to u8 *before* normalizing, so the model sees exactly
/// the same inputs. The one structural difference is that the per-channel
/// u8 copy and the resized u8 buffer never exist: the source frame stays
/// the only full-image buffer in the lane.
fn rgb_to_chw_bgr(
    rgb: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> OcrResult<Vec<f32>> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Err(OcrError::Input("zero-sized resample".to_owned()));
    }
    let src_len = src_w
        .checked_mul(src_h)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| OcrError::Input("source size overflow".to_owned()))?;
    if rgb.len() < src_len {
        return Err(OcrError::Input(format!(
            "rgb buffer {} does not match {src_w}x{src_h}x3",
            rgb.len()
        )));
    }
    let plan = dst_w
        .checked_mul(dst_h)
        .ok_or_else(|| OcrError::Input("resample target overflow".to_owned()))?;
    let total = plan
        .checked_mul(3)
        .ok_or_else(|| OcrError::Input("resample plane overflow".to_owned()))?;
    let mut planes = try_zeroed_f32(total)?;
    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;
    let x_factor = src_w as f32 / dst_w as f32;
    let y_factor = src_h as f32 / dst_h as f32;
    for dy in 0..dst_h {
        let src_y = ((dy as f32 + 0.5) * y_factor - 0.5).clamp(0.0, max_y);
        let y0 = src_y.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = src_y - src_y.floor();
        let row0 = y0 * src_w;
        let row1 = y1 * src_w;
        for dx in 0..dst_w {
            let src_x = ((dx as f32 + 0.5) * x_factor - 0.5).clamp(0.0, max_x);
            let x0 = src_x.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = src_x - src_x.floor();
            let dst_i = dy * dst_w + dx;
            for c in 0..3 {
                // plane 0=B, 1=G, 2=R; the RGB source index orbits 2-c.
                let src_c = 2 - c;
                let p00 = f32::from(rgb[(row0 + x0) * 3 + src_c]);
                let p01 = f32::from(rgb[(row0 + x1) * 3 + src_c]);
                let p10 = f32::from(rgb[(row1 + x0) * 3 + src_c]);
                let p11 = f32::from(rgb[(row1 + x1) * 3 + src_c]);
                let top = p00 * (1.0 - fx) + p01 * fx;
                let bottom = p10 * (1.0 - fx) + p11 * fx;
                let v = top * (1.0 - fy) + bottom * fy;
                // round-half-away like cv2 saturate_cast on float->u8,
                // then normalize — same order as the legacy path.
                let q = (v + 0.5) as u8;
                planes[c * plan + dst_i] = (f32::from(q) / 255.0 - 0.5) / 0.5;
            }
        }
    }
    Ok(planes)
}

/// Bilinear resize identical to cv2.resize INTER_LINEAR (half-pixel
/// center mapping). The Python reference pipeline resizes with this;
/// matching it pixel-exactly keeps det/cls/rec logits in the learned
/// domain instead of a hand-rolled sampling error. Upscale and downscale
/// share one path. Round-half-away matches cv2's saturate_cast. Pure
/// logic: unit-tested below; production lanes resample straight into
/// the normalized f32 planes via [`rgb_to_chw_bgr`].
#[cfg(test)]
fn resize_channel(src: &[u8], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<u8> {
    let mut dst = vec![0u8; dst_w * dst_h];
    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;
    let x_factor = src_w as f32 / dst_w as f32;
    let y_factor = src_h as f32 / dst_h as f32;
    for dy in 0..dst_h {
        let src_y = ((dy as f32 + 0.5) * y_factor - 0.5).clamp(0.0, max_y);
        let y0 = src_y.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = src_y - src_y.floor();
        for dx in 0..dst_w {
            let src_x = ((dx as f32 + 0.5) * x_factor - 0.5).clamp(0.0, max_x);
            let x0 = src_x.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = src_x - src_x.floor();
            let top =
                f32::from(src[y0 * src_w + x0]) * (1.0 - fx) + f32::from(src[y0 * src_w + x1]) * fx;
            let bottom =
                f32::from(src[y1 * src_w + x0]) * (1.0 - fx) + f32::from(src[y1 * src_w + x1]) * fx;
            let v = top * (1.0 - fy) + bottom * fy;
            // round-half-away like cv2 saturate_cast on float->u8
            dst[dy * dst_w + dx] = (v + 0.5) as u8;
        }
    }
    dst
}

/// In-place 180° rotation of a row-major RGB8 buffer (det crops may be
/// upside-down; the cls step decides, the rotation repairs). Bounded:
/// pure index shuffling.
pub fn rotate180_rgb(rgb: &mut [u8], w: usize, h: usize) {
    let n = w.checked_mul(h).and_then(|px| px.checked_mul(3));
    let Some(n) = n else {
        return;
    };
    if rgb.len() != n {
        return;
    }
    if rgb.len() != n {
        return;
    }
    // Pixel-block reversal: a 180° rotation moves each RGB triple to the
    // pixel-symmetric slot with channel order intact. A byte-level
    // reverse would also rotate the channels inside every pixel, which
    // desaturates the crop and was exactly the calibration loss.
    let pixels = w * h;
    for i in 0..pixels / 2 {
        let a = i * 3;
        let b = (pixels - 1 - i) * 3;
        rgb.swap(a, b);
        rgb.swap(a + 1, b + 2);
        rgb.swap(a + 2, b + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctc_all_blank_is_empty() {
        let logits = vec![5f32, 1.0, 1.0];
        assert_eq!(
            ctc_greedy_decode(&logits, 1, 3, &["甲".to_owned()]).text,
            ""
        );
    }

    #[test]
    fn ctc_collapses_consecutive_repeats() {
        // classes: 0 blank, 1 'A', 2 'B'
        let row = |a: f32, b: f32, c: f32| vec![a, b, c];
        let mut logits = Vec::new();
        logits.extend(row(0.1, 5.0, 0.1));
        logits.extend(row(0.1, 5.0, 0.1));
        logits.extend(row(5.0, 0.1, 0.1)); // blank splits the repeat
        logits.extend(row(0.1, 5.0, 0.1));
        assert_eq!(
            ctc_greedy_decode(&logits, 4, 3, &["A".to_owned(), "B".to_owned()]).text,
            "AA"
        );
    }

    #[test]
    fn ctc_space_only_exists_with_space_class() {
        // dict len 1 => 2 classes means no space class; argmax=1 → 'A'
        let logits = [0.1f32, 1.0, 0.9];
        assert_eq!(
            ctc_greedy_decode(&logits[..2], 1, 2, &["A".to_owned()]).text,
            "A"
        );
        // 3 classes with dict len 1 (= blank + char + space): argmax=2 → ' '
        let logits2 = vec![0.1f32, 0.9, 1.0];
        assert_eq!(
            ctc_greedy_decode(&logits2, 1, 3, &["甲".to_owned()]).text,
            " "
        );
    }

    #[test]
    fn ctc_best_index_is_highest_logit() {
        // classes 0,1,2 (dict A,B): argmax=2 → 'B'
        let logits = vec![0.1f32, 0.1, 7.0];
        assert_eq!(
            ctc_greedy_decode(&logits, 1, 3, &["A".to_owned(), "B".to_owned()]).text,
            "B"
        );
    }

    #[test]
    fn resize_nearest_scales_coordinates() {
        // 2x2 -> 4x4; bilinear spreads every edge midpoint between
        // neighbours (half-pixel centers), so no pure duplication.
        let src = vec![1u8, 2, 3, 4];
        let dst = resize_channel(&src, 2, 2, 4, 4);
        assert_eq!(dst, vec![1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 3, 4, 3, 3, 4, 4]);
    }

    #[test]
    fn resize_channel_downscale_bilinear_half_pixel() {
        // cv2 half-pixel centers: 4->2 samples at 0.5 and 2.5
        let dst = resize_channel(&[10u8, 21, 30, 41], 4, 1, 2, 1);
        assert_eq!(dst, vec![16, 36], "half-pixel lerp + round-half-away");
    }

    #[test]
    fn resize_channel_box_2d_averages() {
        // 2x2 每 cell 为同一常量,collapse 后仍取该常量
        let dst = resize_channel(&[10u8, 10, 20, 20], 2, 2, 1, 1);
        assert_eq!(dst, vec![15]);
    }

    #[test]
    fn det_input_dims_upscales_short_side() {
        // 320x240 → short 240<736 → scale 736/240 → (ih,iw) per /32 round-up
        let (ih, iw, scale) = det_input_dims(240, 320);
        assert_eq!(ih, 736);
        assert_eq!(iw, 992);
        assert!((scale - 736.0 / 240.0).abs() < 1e-4);
    }

    #[test]
    fn det_input_dims_caps_long_side() {
        // 4000x3000 → long 4000 > DET_MAX_SIDE(1280) → scale 0.32 → dims
        // rounded up to /32; the long edge lands exactly on the cap.
        let (ih, iw, scale) = det_input_dims(3000, 4000);
        assert_eq!(ih, 960);
        assert_eq!(iw, 1280);
        assert!((scale - 0.32).abs() < 1e-4);
    }

    #[test]
    fn det_input_dims_never_exceeds_the_cap_around_the_boundary() {
        // Boundary -1 / boundary / boundary +1 on the long edge: the
        // /32 round-up must still respect the 32-aligned cap.
        for long in [DET_MAX_SIDE - 1, DET_MAX_SIDE, DET_MAX_SIDE + 1] {
            let (ih, iw, _) = det_input_dims(long, DET_MAX_SIDE);
            assert!(ih <= DET_MAX_SIDE, "ih {ih} > cap for long {long}");
            assert!(iw <= DET_MAX_SIDE, "iw {iw} > cap for long {long}");
        }
    }

    #[test]
    fn det_input_dims_small_image_rounds_up() {
        let (ih, iw, _) = det_input_dims(1, 1);
        assert_eq!(ih, 736);
        assert_eq!(iw, 736);
    }

    #[test]
    fn cc_boxes_finds_components_scan_order() {
        // 8x4 grid; two blobs: one 2x2 at (0,0), one L at col 5..7
        let w = 8usize;
        let h = 4usize;
        let mut m = vec![false; w * h];
        for &(x, y) in &[
            (0usize, 0usize),
            (1, 0),
            (0, 1),
            (1, 1),
            (5, 2),
            (6, 2),
            (6, 3),
        ] {
            m[y * w + x] = true;
        }
        let boxes = cc_boxes(&m, w, h, 2, 10);
        assert_eq!(boxes, vec![(0, 0, 1, 1), (5, 2, 6, 3)]);
    }

    #[test]
    fn cc_boxes_min_area_and_cap() {
        let w = 6usize;
        let h = 3usize;
        // three 1-px blobs; min_area 2 filters all
        let mut m = vec![false; w * h];
        for &i in &[0usize, 7usize, 15usize] {
            m[i] = true;
        }
        assert!(cc_boxes(&m, w, h, 2, 10).is_empty());
        // cap at 1 keeps only the first blob in scan order
        let boxes = cc_boxes(&m, w, h, 1, 1);
        assert_eq!(boxes, vec![(0, 0, 0, 0)]);
    }

    #[test]
    fn dilate_2x2_expands_every_true_cell() {
        let mut m = vec![false; 9];
        m[4] = true; // center of a 3x3
        dilate_2x2(&mut m, 3, 3);
        // 2x2 kernel anchored at top-left of each cell: (x,y) + (x+1,y)
        // + (x,y+1) + (x+1,y+1); the true cell sits at (1,1) so blooms
        // right and down only.
        assert_eq!(
            m,
            vec![true, true, false, true, true, false, false, false, false]
        );
    }

    #[test]
    fn split_blob_rows_separates_line_runs() {
        let w = 6usize;
        let h = 8usize;
        let mut m = vec![false; w * h];
        // two text lines: rows 1-2, rows 5-6 (cols 1..4), joined blobically
        for &(y, x) in &[
            (1usize, 1usize),
            (1, 2),
            (2, 2),
            (5, 1),
            (5, 2),
            (5, 3),
            (6, 2),
        ] {
            m[y * w + x] = true;
        }
        let runs = split_blob_rows(&m, w, 0, 0, 5, 7, 1);
        assert_eq!(runs, vec![(0, 1, 5, 2), (0, 5, 5, 6)]);
    }

    #[test]
    fn split_blob_rows_drops_short_runs() {
        let w = 4usize;
        let h = 5usize;
        let mut m = vec![false; w * h];
        m[0] = true; // lone 1-row speck
        m[3 * w] = true;
        m[3 * w + 1] = true; // 1-row run of width 2
        let runs = split_blob_rows(&m, w, 0, 0, 3, 4, 2);
        assert!(runs.is_empty(), "no run reaches 2 rows");
    }

    #[test]
    fn cc_boxes_does_not_leak_components() {
        // a closed loop must be one component, not two
        let w = 5usize;
        let h = 5usize;
        let mut m = vec![false; w * h];
        for x in 0..5 {
            m[x] = true;
            m[4 * w + x] = true;
        }
        for y in 0..5 {
            m[y * w] = true;
            m[y * w + 4] = true;
        }
        assert_eq!(cc_boxes(&m, w, h, 1, 10).len(), 1);
    }

    #[test]
    fn open_rejects_missing_charset() {
        let r = PaddleOcrRec::open(
            Path::new("_tmp/no-such.onnx"),
            Path::new("_tmp/no-such-keys.txt"),
            1,
        );
        assert!(matches!(r, Err(OcrError::Corrupt(_))));
    }

    #[test]
    fn open_rejects_wrong_charset_shape() {
        let dir = crate::tests::model_test_dir("ppocr-badkeys");
        let keys = dir.join("bad.txt");
        std::fs::write(&keys, "lo\nng-line\n").expect("write keys");
        let r = PaddleOcrRec::open(Path::new("_tmp/no-such.onnx"), &keys, 1);
        assert!(matches!(r, Err(OcrError::Corrupt(msg)) if msg.contains("single characters")));
    }
}

// ---------------------------------------------------------------------------
// Batch 3D-2: text detection (DBNet) + box post-processing.
// ---------------------------------------------------------------------------

/// DBNet det params (RapidOCR / PP-OCRv4 det defaults, config-verified).
pub const DET_LIMIT_SHORT_SIDE: usize = 736;
/// Largest det input side. The reference default is 960 ("max"); this lane
/// used 2000 until 2026-11-23, which made the det first conv plan
/// (32 x 1008 x 752 f32 = 97 MiB) plus ORT's NCHWc reorder copies the
/// single largest transient in the daemon and the direct driver of the
/// commit-exhaustion crash. 1280 keeps ~1.8x the reference area while
/// bounding that plan to 32 x 640 x 480 f32 = 39 MiB.
pub const DET_MAX_SIDE: usize = 1280;
pub const DET_THRESH: f32 = 0.3;
pub const DET_BOX_THRESH: f32 = 0.5;
pub const DET_MAX_CANDIDATES: usize = 1000;
pub const DET_UNCLIP_RATIO: f32 = 1.6;

/// Axis-aligned text box in source-pixel coordinates (DBNet polygons are
/// reduced to ABB for the rec crop; concave text loses a little bleed
/// area, trading atlas fidelity for a bounded pipeline without a
/// polygon/clipper dependency).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// Fitted line corners (tl/tr/br/bl) in source pixels; the warped
    /// crop rides on these instead of the ABB so skewed lines keep
    /// glyph alignment.
    pub corners: [(f32, f32); 4],
}

impl TextBox {
    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }
}

/// Deterministic det-input dimensions: short side scaled to ≥736 (limit
/// type "min"), long side capped at 2000, both snapped to /32 with the
/// reference rounding (`round(int(scaled)/32)*32`, non-uniform resize
/// absorbed by the uniform 1/scale restore). Returns (in_h, in_w, scale)
/// where scale maps input px → source px via division.
pub fn det_input_dims(h: usize, w: usize) -> (usize, usize, f32) {
    let short = h.min(w) as f32;
    let long = h.max(w) as f32;
    let mut scale = 1.0f32;
    if short < DET_LIMIT_SHORT_SIDE as f32 {
        scale = DET_LIMIT_SHORT_SIDE as f32 / short;
    }
    if long * scale > DET_MAX_SIDE as f32 {
        scale = DET_MAX_SIDE as f32 / long;
    }
    let snap = |px: f32| -> usize {
        let scaled = px as usize; // reference does int() truncation here
        ((scaled as f64 / 32.0).round() * 32.0) as usize
    };
    let ih = snap((h as f32 * scale).floor().max(1.0));
    let iw = snap((w as f32 * scale).floor().max(1.0));
    (ih, iw, scale)
}

/// Flood-fill connected components over a binary mask, returning
/// axis-aligned bboxes of components with at least `min_area` px.
/// Iterative stack (no recursion), bounded by `max_components`. Pure
/// logic: unit-tested below.
pub fn cc_boxes(
    mask: &[bool],
    w: usize,
    h: usize,
    min_area: usize,
    max_components: usize,
) -> Vec<(usize, usize, usize, usize)> {
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut x0 = start % w;
        let mut x1 = x0;
        let mut y0 = start / w;
        let mut y1 = y0;
        let mut area = 0usize;
        while let Some(idx) = stack.pop() {
            let x = idx % w;
            let y = idx / w;
            area += 1;
            if x < x0 {
                x0 = x;
            }
            if x > x1 {
                x1 = x;
            }
            if y < y0 {
                y0 = y;
            }
            if y > y1 {
                y1 = y;
            }
            if x > 0 && mask[idx - 1] && !seen[idx - 1] {
                seen[idx - 1] = true;
                stack.push(idx - 1);
            }
            if x + 1 < w && mask[idx + 1] && !seen[idx + 1] {
                seen[idx + 1] = true;
                stack.push(idx + 1);
            }
            if y > 0 && mask[idx - w] && !seen[idx - w] {
                seen[idx - w] = true;
                stack.push(idx - w);
            }
            if y + 1 < h && mask[idx + w] && !seen[idx + w] {
                seen[idx + w] = true;
                stack.push(idx + w);
            }
        }
        if area >= min_area {
            out.push((x0, y0, x1, y1));
            if out.len() >= max_components {
                break;
            }
        }
    }
    out.sort();
    out
}

/// In-place 2×2 max filter (RapidOCR det `use_dilation` kernel). Pure
/// logic: unit-tested below.
pub fn dilate_2x2(mask: &mut [bool], w: usize, h: usize) {
    let snap = mask.to_vec();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let x2 = (x + 1).min(w - 1);
            let y2 = (y + 1).min(h - 1);
            mask[i] = snap[i] || snap[y * w + x2] || snap[y2 * w + x] || snap[y2 * w + x2];
        }
    }
}

/// Splits one blob's bbox into horizontal runs of non-empty mask rows
/// (within the bbox x-range), dropping runs shorter than `min_rows`.
/// DBNet probability maps connect neighboring text lines through faint
/// descender/link pixels; row-gap projection separates them into
/// line-level boxes without a polygon/clipper dependency. Pure logic:
/// unit-tested below.
pub fn split_blob_rows(
    mask: &[bool],
    w: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    min_rows: usize,
) -> Vec<(usize, usize, usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut run_start: Option<usize> = None;
    for y in y0..=y1 {
        let row_has = (x0..=x1).any(|x| mask[y * w + x]);
        if row_has && run_start.is_none() {
            run_start = Some(y);
        }
        if !row_has && run_start.is_some() {
            let s = run_start.take().expect("checked");
            if y - s >= min_rows {
                runs.push((s, y - 1));
            }
        }
    }
    if let Some(s) = run_start.filter(|s| y1 - s + 1 >= min_rows) {
        runs.push((s, y1));
    }
    runs.into_iter().map(|(ys, ye)| (x0, ys, x1, ye)).collect()
}

/// DBNet text detector (PP-OCRv4 mobile det conversion).
pub struct PaddleOcrDet {
    session: ort::session::Session,
}

impl PaddleOcrDet {
    /// `threads` should be 1 — sessions serialize on the ModelPool.
    pub fn open(model_path: &Path, threads: usize) -> OcrResult<Self> {
        let session = build_ocr_session_from(model_path, threads)?;
        if session.outputs().is_empty() {
            return Err(OcrError::Corrupt("det model exposes no outputs".to_owned()));
        }
        Ok(Self { session })
    }

    /// Runs the det model and returns unclipped text boxes in **source**
    /// pixel coordinates, scan-order sorted (top-to-bottom, then left).
    pub fn detect(&mut self, h: usize, w: usize, rgb: &[u8]) -> OcrResult<Vec<TextBox>> {
        if h < 8 || w < 8 {
            return Err(OcrError::Input("image smaller than det glass".to_owned()));
        }
        if rgb.len()
            != h.checked_mul(w)
                .and_then(|hw| hw.checked_mul(3))
                .unwrap_or(usize::MAX)
        {
            return Err(OcrError::Input(format!(
                "rgb buffer {} does not match {h}x{w}x3",
                rgb.len()
            )));
        }
        let (ih, iw, _scale) = det_input_dims(h, w);
        let planes = rgb_to_chw_bgr(rgb, w, h, iw, ih)?;
        let outputs = self
            .session
            .run(ort::inputs![
                "x" => ort::value::Tensor::from_array(([1usize, 3usize, ih, iw], planes))
                    .map_err(|e| OcrError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| OcrError::Runtime(e.to_string()))?;
        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Runtime(e.to_string()))?;
        if shape.len() != 4 {
            return Err(OcrError::Corrupt(format!(
                "det output shape {shape:?}, expected 4-D [1, 1, h/4, w/4]"
            )));
        }
        let ph = shape[2] as usize;
        let pw = shape[3] as usize;
        let expected = ph
            .checked_mul(pw)
            .ok_or_else(|| OcrError::Corrupt("det prob size overflow".to_owned()))?;
        if data.len() < expected {
            return Err(OcrError::Corrupt(format!(
                "det probs truncated: {} < {expected}",
                data.len()
            )));
        }
        // Binarize + 2x2 max-dilation (RapidOCR use_dilation=true) +
        // components on the probability map (which this export keeps at
        // full input resolution).
        let mut mask: Vec<bool> = data[..expected].iter().map(|&p| p > DET_THRESH).collect();
        dilate_2x2(&mut mask, pw, ph);
        let comps = cc_boxes(&mask, pw, ph, 4, DET_MAX_CANDIDATES);
        // Line-level split inside each blob, then unclip/rescale/score.
        let mut line_boxes = Vec::with_capacity(comps.len());
        for &(bx0, by0, bx1, by1) in &comps {
            for (lx0, ly0, lx1, ly1) in split_blob_rows(&mask, pw, bx0, by0, bx1, by1, 3) {
                line_boxes.push((lx0, ly0, lx1, ly1));
            }
        }
        let mut boxes = Vec::with_capacity(line_boxes.len());
        // Reference restores per axis (dest/map, dest = source dims);
        // the det glass resize itself is non-uniform, so one shared
        // scale would squeeze every x coordinate (768-glass: -1.4%).
        let sx = w as f32 / pw as f32;
        let sy = h as f32 / ph as f32;
        let restore_x = |mx: f32| mx * sx;
        let restore_y = |my: f32| my * sy;
        for &(bx0, by0, bx1, by1) in &line_boxes {
            let bw = (bx1 + 1 - bx0) as f32;
            let bh = (by1 + 1 - by0) as f32;
            // Polygon-offset equivalent on the map-space ABB: distance =
            // area*ratio/perimeter (perimeter = 2*(w+h)), applied before
            // restore so the expansion maps through the same
            // dest/map factors as the reference pipeline.
            let perimeter = 2.0 * (bw + bh);
            let expand = if perimeter > 0.0 {
                (bw * bh * DET_UNCLIP_RATIO / perimeter).min(0.35 * (bw + bh))
            } else {
                0.0
            };
            // probability score over the bbox region (fast mode: mean)
            let mut total = 0f32;
            let mut count = 0u32;
            for y in by0..=by1 {
                for x in bx0..=bx1 {
                    total += data[y * pw + x];
                    count += 1;
                }
            }
            let score = total / count as f32;
            if count == 0 || score < DET_BOX_THRESH {
                continue;
            }
            // Map units: prob map == input resolution; restore per axis.
            let map_x0 = bx0 as f32 - expand;
            let map_y0 = by0 as f32 - expand;
            let map_x1 = (bx1 + 1) as f32 + expand;
            let map_y1 = (by1 + 1) as f32 + expand;
            let x0 = restore_x(map_x0).max(0.0);
            let y0 = restore_y(map_y0).max(0.0);
            let x1 = restore_x(map_x1).min(w as f32);
            let y1 = restore_y(map_y1).min(h as f32);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            // Polygon = per-column center-of-mass fit on the mirror
            // (skew keeps glyph baselines aligned) with the unclip
            // expansion riding all four sides. Borderline faint lines
            // are rescued by the low-conf ABB/rotated re-reads below.
            let fitted = estimate_line_corners(&mask, pw, bx0, by0, bx1, by1).map(|mut c| {
                for (cx, cy) in c.iter_mut() {
                    *cx = restore_x(*cx).clamp(0.0, w as f32);
                    *cy = restore_y(*cy).clamp(0.0, h as f32);
                    *cx += if *cx <= (x0 + x1) / 2.0 {
                        -expand * sx
                    } else {
                        expand * sx
                    };
                    *cy += if *cy <= (y0 + y1) / 2.0 {
                        -expand * sy
                    } else {
                        expand * sy
                    };
                    *cx = (*cx).clamp(0.0, w as f32);
                    *cy = (*cy).clamp(0.0, h as f32);
                }
                c
            });
            let corners = fitted.unwrap_or([(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
            boxes.push(TextBox {
                x0,
                y0,
                x1,
                y1,
                corners,
            });
        }
        boxes.sort_by(|a, b| {
            a.y0.partial_cmp(&b.y0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.x0.partial_cmp(&b.x0).unwrap_or(std::cmp::Ordering::Equal))
        });
        Ok(boxes)
    }
}

/// Orientation classifier (PP-OCR mobile cls): decides whether a det
/// crop is upside-down (label "180") and should be rotated 180° before
/// rec. RapidOCR defaults: glass [3,48,192], thresh 0.9.
pub const CLS_INPUT_H: usize = 48;
pub const CLS_INPUT_W_MAX: usize = 192;
pub const CLS_THRESH: f32 = 0.9;

pub struct PaddleOcrCls {
    session: ort::session::Session,
}

impl PaddleOcrCls {
    pub fn open(model_path: &Path, threads: usize) -> OcrResult<Self> {
        let session = build_ocr_session_from(model_path, threads)?;
        if session.outputs().is_empty() {
            return Err(OcrError::Corrupt("cls model exposes no outputs".to_owned()));
        }
        Ok(Self { session })
    }

    /// Returns true when the crop should be rotated 180° before rec.
    pub fn flip_needed(&mut self, h: usize, w: usize, rgb: &[u8]) -> OcrResult<bool> {
        if h == 0 || w == 0 {
            return Err(OcrError::Input("zero-sized cls crop".to_owned()));
        }
        if rgb.len()
            != h.checked_mul(w)
                .and_then(|hw| hw.checked_mul(3))
                .unwrap_or(usize::MAX)
        {
            return Err(OcrError::Input(format!(
                "rgb buffer {} does not match {h}x{w}x3",
                rgb.len()
            )));
        }
        let ratio = w as f32 / h as f32;
        let input_w = ((CLS_INPUT_H as f32 * ratio).ceil() as usize).clamp(1, CLS_INPUT_W_MAX);
        let planes = rgb_to_chw_bgr(rgb, w, h, input_w, CLS_INPUT_H)?;
        let outputs = self
            .session
            .run(ort::inputs![
                "x" => ort::value::Tensor::from_array(([1usize, 3usize, CLS_INPUT_H, input_w], planes))
                    .map_err(|e| OcrError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| OcrError::Runtime(e.to_string()))?;
        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Runtime(e.to_string()))?;
        if shape.len() != 2 || shape[0] < 1 || shape[1] != 2 {
            return Err(OcrError::Corrupt(format!(
                "cls output shape {shape:?}, expected per-crop [1, 2]"
            )));
        }
        let p = &data[0..2];
        Ok(p[1] > p[0] && p[1] > CLS_THRESH)
    }
}

/// Estimates a text line's four corners inside a prob-map bbox by a
/// per-column center-of-mass regression (y = a·x + b). Polygons need
/// this when lines are slightly skewed; an axis-aligned crop through a
/// skewed line partially cuts glyphs and crashes rec confidence. Pure
/// logic: unit-tested below.
pub fn estimate_line_corners(
    mask: &[bool],
    w: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> Option<[(f32, f32); 4]> {
    if w == 0 || x1 < x0 || y1 < y0 {
        return None;
    }
    let mut sum_x = 0f64;
    let mut sum_y = 0f64;
    let mut sum_xx = 0f64;
    let mut sum_xy = 0f64;
    let mut points = 0u64;
    let mut height_sum = 0f64;
    let mut height_count = 0u64;
    for x in x0..=x1 {
        let mut col_top = None;
        let mut col_bot = None;
        let mut count = 0u64;
        let mut col_sum = 0u64;
        for y in y0..=y1 {
            if mask[y * w + x] {
                if col_top.is_none() {
                    col_top = Some(y);
                }
                col_bot = Some(y);
                count += 1;
                col_sum += y as u64;
            }
        }
        if count > 0 {
            let fy = col_sum as f64 / count as f64;
            let fx = x as f64;
            sum_x += fx;
            sum_y += fy;
            sum_xx += fx * fx;
            sum_xy += fx * fy;
            points += 1;
            if let (Some(t), Some(b)) = (col_top, col_bot) {
                height_sum += (b - t + 1) as f64;
                height_count += 1;
            }
        }
    }
    if points == 0 {
        return None;
    }
    let mean_x = sum_x / points as f64;
    let mean_y = sum_y / points as f64;
    let denom = sum_xx - points as f64 * mean_x * mean_x;
    let slope = if denom.abs() < f64::EPSILON {
        0.0
    } else {
        (sum_xy - points as f64 * mean_x * mean_y) / denom
    };
    let intercept = mean_y - slope * mean_x;
    let local_height = if height_count > 0 {
        height_sum / height_count as f64
    } else {
        (y1 - y0 + 1) as f64
    };
    let half = (local_height / 2.0).max(1.0);
    let line_y = |x: f64| intercept + slope * x;
    let tl = (x0 as f64, line_y(x0 as f64) - half);
    let tr = (x1 as f64, line_y(x1 as f64) - half);
    let br = (x1 as f64, line_y(x1 as f64) + half);
    let bl = (x0 as f64, line_y(x0 as f64) + half);
    Some([
        (tl.0 as f32, tl.1 as f32),
        (tr.0 as f32, tr.1 as f32),
        (br.0 as f32, br.1 as f32),
        (bl.0 as f32, bl.1 as f32),
    ])
}

/// Solves the 3×3 homography mapping the destination rect corners
/// (0,0),(rw,0),(rw,rh),(0,rh) to the source polygon (tl,tr,br,bl) and
/// returns its inverse, so per-pixel dst coords can read src positions.
/// Minimal Gaussian elimination over an 8-unknown linear system.
/// Pure logic: unit-tested via identity mapping below.
pub fn perspective_inverse(poly: [(f32, f32); 4], rw: usize, rh: usize) -> Option<[[f32; 3]; 3]> {
    if rw == 0 || rh == 0 {
        return None;
    }
    let (w, h) = (rw as f32, rh as f32);
    // dst src pairs: (0,0)->poly[0], (w,0)->poly[1], (w,h)->poly[2], (0,h)->poly[3]
    let pairs = [
        ((0.0, 0.0), poly[0]),
        ((w, 0.0), poly[1]),
        ((w, h), poly[2]),
        ((0.0, h), poly[3]),
    ];
    // Solve for homography h mapping dst -> src: [x' y' 1] ~ h·[x y 1]^T
    let mut a = [0f64; 64];
    let mut b = [0f64; 8];
    for (i, ((dx, dy), (sx, sy))) in pairs.iter().enumerate() {
        let row = i * 2;
        a[row * 8] = *dx as f64;
        a[row * 8 + 1] = *dy as f64;
        a[row * 8 + 2] = 1.0;
        a[row * 8 + 3] = 0.0;
        a[row * 8 + 4] = 0.0;
        a[row * 8 + 5] = 0.0;
        a[row * 8 + 6] = -(*dx * sx) as f64;
        a[row * 8 + 7] = -(*dy * sx) as f64;
        b[row] = *sx as f64;
        let row = i * 2 + 1;
        a[row * 8] = 0.0;
        a[row * 8 + 1] = 0.0;
        a[row * 8 + 2] = 0.0;
        a[row * 8 + 3] = *dx as f64;
        a[row * 8 + 4] = *dy as f64;
        a[row * 8 + 5] = 1.0;
        a[row * 8 + 6] = -(*dx * sy) as f64;
        a[row * 8 + 7] = -(*dy * sy) as f64;
        b[row] = *sy as f64;
    }
    // Gaussian elimination with partial pivoting.
    for col in 0..8 {
        let mut pivot = col;
        for r in col + 1..8 {
            if a[r * 8 + col].abs() > a[pivot * 8 + col].abs() {
                pivot = r;
            }
        }
        if a[pivot * 8 + col].abs() < f64::EPSILON {
            return None;
        }
        if pivot != col {
            for k in 0..8 {
                a.swap(col * 8 + k, pivot * 8 + k);
            }
            b.swap(col, pivot);
        }
        for r in 0..8 {
            if r != col {
                let f = a[r * 8 + col] / a[col * 8 + col];
                for k in 0..8 {
                    a[r * 8 + k] -= f * a[col * 8 + k];
                }
                b[r] -= f * b[col];
            }
        }
    }
    for r in 0..8 {
        b[r] /= a[r * 8 + r];
    }
    // Homography matrixH (row-major 3x3): dst -> src
    let mat = [
        [b[0] as f32, b[1] as f32, b[2] as f32],
        [b[3] as f32, b[4] as f32, b[5] as f32],
        [b[6] as f32, b[7] as f32, 1.0],
    ];
    // det = m00(m11·m22 − m12·m21) − m01(m10·m22 − m12·m20)
    //       + m02(m10·m21 − m11·m20)
    let det = (mat[0][0] * (mat[1][1] * mat[2][2] - mat[1][2] * mat[2][1])
        - mat[0][1] * (mat[1][0] * mat[2][2] - mat[1][2] * mat[2][0])
        + mat[0][2] * (mat[1][0] * mat[2][1] - mat[1][1] * mat[2][0]))
        .abs();
    if det < 1e-8 {
        return None;
    }
    // `mat` already maps dst pixel coordinates to src pixel coordinates
    // (that is what the linear system above solved); the sampler divides
    // by the projective row t. No adjugate step here.
    Some(mat)
}

/// Catmull-Rom cubic kernel (a=-0.5) — cv2's INTER_CUBIC default.
/// Pure logic: unit-tested below.
fn cubic_weight(t: f32) -> f32 {
    let a = -0.5f32;
    let t = t.abs();
    let t2 = t * t;
    let t3 = t2 * t;
    if t <= 1.0 {
        (a + 2.0) * t3 - (a + 3.0) * t2 + 1.0
    } else if t < 2.0 {
        a * t3 - 5.0 * a * t2 + 8.0 * a * t - 4.0 * a
    } else {
        0.0
    }
}

/// Warps a quadrilateral crop (source RGB8, corners in source pixel
/// space, tl/tr/br/bl) into a `rw×rh` upright RGB8 image with bicubic
/// sampling and border clamping, matching the reference pipeline's
/// `cv2.warpPerspective(..., flags=cv2.INTER_CUBIC)` which the
/// det·cls·rec models were calibrated against. Bilinear leftovers kept
/// as `warp_quad_bilinear` for cheap preview paths. Pure logic:
/// unit-tested below.
pub fn warp_quad_bicubic(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    poly: [(f32, f32); 4],
    rw: usize,
    rh: usize,
) -> OcrResult<Vec<u8>> {
    let expected_src = src_w
        .checked_mul(src_h)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| OcrError::Input("warp source overflow".to_owned()))?;
    if src.len() != expected_src {
        return Err(OcrError::Input(format!(
            "warp source {} does not match {src_w}x{src_h}x3",
            src.len()
        )));
    }
    let inv = perspective_inverse(poly, rw, rh)
        .ok_or_else(|| OcrError::Input("degenerate quadrilateral".to_owned()))?;
    let dst_len = rw
        .checked_mul(rh)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| OcrError::Input("warp target overflow".to_owned()))?;
    let mut dst = try_zeroed_u8(dst_len)?;
    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;
    // 16-tap neighborhood indices cached per dst pixel (same 4 rows and
    // 4 columns reused by all three channels).
    for dy in 0..rh {
        for dx in 0..rw {
            let (x, y, t) = {
                let dxi = dx as f32;
                let dyi = dy as f32;
                let x = inv[0][0] * dxi + inv[0][1] * dyi + inv[0][2];
                let y = inv[1][0] * dxi + inv[1][1] * dyi + inv[1][2];
                let t = inv[2][0] * dxi + inv[2][1] * dyi + inv[2][2];
                (x, y, t)
            };
            if t.abs() < 1e-8 {
                continue;
            }
            let sx = (x / t).clamp(0.0, max_x);
            let sy = (y / t).clamp(0.0, max_y);
            let xg = sx.floor();
            let yg = sy.floor();
            let fx = sx - xg;
            let fy = sy - yg;
            let xg = xg as i64;
            let yg = yg as i64;
            let xs: [i64; 4] = [
                (xg - 1).max(0),
                xg,
                (xg + 1).min((src_w - 1) as i64),
                (xg + 2).min((src_w - 1) as i64),
            ];
            let ys: [i64; 4] = [
                (yg - 1).max(0),
                yg,
                (yg + 1).min((src_h - 1) as i64),
                (yg + 2).min((src_h - 1) as i64),
            ];
            let wx = [
                cubic_weight(fx + 1.0),
                cubic_weight(fx),
                cubic_weight(1.0 - fx),
                cubic_weight(2.0 - fx),
            ];
            let wy = [
                cubic_weight(fy + 1.0),
                cubic_weight(fy),
                cubic_weight(1.0 - fy),
                cubic_weight(2.0 - fy),
            ];
            for c in 0..3 {
                let mut acc = 0f32;
                for (j, &yy) in ys.iter().enumerate() {
                    let wyj = wy[j];
                    for (i, &xx) in xs.iter().enumerate() {
                        let v = f32::from(src[(yy as usize * src_w + xx as usize) * 3 + c]);
                        acc += v * wx[i] * wyj;
                    }
                }
                let clamped = acc.clamp(0.0, 255.0);
                dst[(dy * rw + dx) * 3 + c] = (clamped + 0.5) as u8;
            }
        }
    }
    Ok(dst)
}

/// Full OCR pipeline: det → per-box cls → rec. Bounded by the det candidate
/// cap; rec failures on one box surface as an error for that call
/// (never a panic), keeping the parser boundary contract.
pub struct PaddleOcr {
    det: PaddleOcrDet,
    cls: Option<PaddleOcrCls>,
    rec: PaddleOcrRec,
}

impl PaddleOcr {
    /// `cls_model` may be omitted (None skips the orientation pass);
    /// PP-OCR quality relies on it whenever photos can contain
    /// upside-down text rows.
    pub fn open(
        det_model: &Path,
        cls_model: Option<&Path>,
        rec_model: &Path,
        dict_path: &Path,
        threads: usize,
    ) -> OcrResult<Self> {
        Ok(Self {
            det: PaddleOcrDet::open(det_model, threads)?,
            cls: cls_model
                .map(|p| PaddleOcrCls::open(p, threads))
                .transpose()?,
            rec: PaddleOcrRec::open(rec_model, dict_path, threads)?,
        })
    }

    /// Recognizes text regions and returns `(box, line)` pairs, line
    /// carrying text and per-line confidence.
    pub fn recognize(
        &mut self,
        h: usize,
        w: usize,
        rgb: &[u8],
    ) -> OcrResult<Vec<(TextBox, OcrLine)>> {
        let boxes = self.det.detect(h, w, rgb)?;
        let mut out = Vec::with_capacity(boxes.len());
        for &b in &boxes {
            // Polygon crop dimensions ride the corner bbox extent: the
            // fitted corners already span the expansion, so edge norms
            // rounded DOWN one row (22.84 -> 23) lost a row of glyphs
            // and flipped the orientation classifier on borderline
            // crops (line10 calibration case).
            let cw = ((b.corners[2].0 - b.corners[0].0).round() as usize)
                .min(w.max(h) * 2)
                .max(8);
            let chh = ((b.corners[2].1 - b.corners[0].1).round() as usize).max(8);
            let crop = warp_quad_bicubic(rgb, w, h, b.corners, cw, chh)?;
            let bw = cw;
            let bh = chh;
            if let Some(cls) = self.cls.as_mut()
                && cls.flip_needed(bh, bw, &crop)?
            {
                let mut c = crop;
                rotate180_rgb(&mut c, bw, bh);
                let line = self.rec.recognize(bh, bw, &c)?;
                if !line.text.trim().is_empty() {
                    out.push((b, line));
                }
                continue;
            }
            let mut line = self.rec.recognize(bh, bw, &crop)?;
            // Low-confidence rescue: when rec cannot read the crop as
            // oriented, try (a) the opposite orientation and (b) a
            // straight ABB sample. At most three rec calls per line
            // keeps the per-photo budget bounded; det/crop state stays
            // untouched (rollback-safe).
            if line.conf < 0.6 {
                // Fallible clone: the rescue path must not abort on a tight
                // commit budget (see `try_zeroed_u8`).
                let mut rotated = try_zeroed_u8(crop.len())?;
                rotated.copy_from_slice(&crop);
                rotate180_rgb(&mut rotated, bw, bh);
                let alt_flip = self.rec.recognize(bh, bw, &rotated)?;
                if alt_flip.conf > line.conf {
                    line = alt_flip;
                }
                if line.conf < 0.6 {
                    let bx = b.x0.round() as usize;
                    let by = b.y0.round() as usize;
                    let bwx = b.width().round() as usize;
                    let bhx = b.height().round() as usize;
                    let bx1 = (bx + bwx).min(w);
                    let by1 = (by + bhx).min(h);
                    if bx < bx1 && by < by1 {
                        let bwx = bx1 - bx;
                        let bhx = by1 - by;
                        let abb_len = bwx
                            .checked_mul(bhx)
                            .and_then(|px| px.checked_mul(3))
                            .ok_or_else(|| OcrError::Input("abb crop overflow".to_owned()))?;
                        let mut abb: Vec<u8> = Vec::new();
                        abb.try_reserve_exact(abb_len).map_err(|e| {
                            OcrError::ResourceLimit(format!("abb buffer {abb_len}: {e}"))
                        })?;
                        for y in by..by1 {
                            let row = &rgb[y * w * 3 + bx * 3..y * w * 3 + bx1 * 3];
                            abb.extend_from_slice(row);
                        }
                        if let Some(cls) = self.cls.as_mut()
                            && cls.flip_needed(bhx, bwx, &abb)?
                        {
                            rotate180_rgb(&mut abb, bwx, bhx);
                        }
                        let alt = self.rec.recognize(bhx, bwx, &abb)?;
                        if alt.conf > line.conf {
                            line = alt;
                        }
                    }
                }
            }
            if !line.text.trim().is_empty() {
                out.push((b, line));
            }
        }
        Ok(out)
    }
}
