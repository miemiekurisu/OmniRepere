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

use crate::build_session_from;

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
pub fn ctc_greedy_decode(
    logits: &[f32],
    time_steps: usize,
    num_classes: usize,
    dict: &[String],
) -> String {
    let dict_len = dict.len();
    let has_space = num_classes == dict_len + 2;
    let mut text = String::with_capacity(time_steps);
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
        if best <= dict_len {
            text.push_str(&dict[best - 1]);
        } else if has_space && best == dict_len + 1 {
            text.push(' ');
        }
        // Any other class index lies outside the contracted charset;
        // contract violations collapse to the blank slot above.
    }
    text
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
        let session = build_session_from(model_path, threads)?;
        Ok(Self { session, dict })
    }

    pub fn charset_len(&self) -> usize {
        self.dict.len()
    }

    /// Recognizes one pre-cropped RGB8 image (`h*w*3` bytes, row-major).
    /// PaddleOCR rec glass: dynamic width = ceil(48 * w/h) per call
    /// (single-line batch → no right padding); the cap only bounds a
    /// degenerate strip, trading horizontal fidelity for memory.
    pub fn recognize(&mut self, h: usize, w: usize, rgb: &[u8]) -> OcrResult<String> {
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
        let plan = input_w
            .checked_mul(input_h)
            .ok_or_else(|| OcrError::Input("crop too large".to_owned()))?;
        // CHW planes in the checkpoint's BGR order, normalized 0.5/0.5
        // against the [0,1] scale (PaddleOCR rec defaults).
        let mut planes = vec![0f32; 3 * plan];
        for c in 0..3 {
            // plane 0=B, 1=G, 2=R; the RGB source index orbits 2-c.
            let src_off = 2 - c;
            let mut src_c = Vec::with_capacity(h * w);
            src_c.extend(rgb.iter().skip(src_off).step_by(3).copied());
            let resized = resize_channel(&src_c, w, h, input_w, input_h);
            for (i, &v) in resized.iter().enumerate() {
                planes[c * plan + i] = (f32::from(v) / 255.0 - 0.5) / 0.5;
            }
        }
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
        #[cfg(any(test, debug_assertions))]
        eprintln!(
            "ocr debug: shape={shape:?} data_len={} input_w={input_w}",
            data.len()
        );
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
        let mut repack = Vec::with_capacity(expected);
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

/// Area-average downscale / min-pick upscale for one channel. Prev
/// nearest row-skip collapsed small text at the ~11x reductions photos
/// see here; the box filter keeps per-cell energy like cv2 INTER_AREA.
/// Pure logic: unit-tested below.
fn resize_channel(src: &[u8], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<u8> {
    let mut dst = vec![0u8; dst_w * dst_h];
    if dst_w >= src_w && dst_h >= src_h {
        // Upscale path: nearest sample against the reciprocal scale.
        for dy in 0..dst_h {
            let sy = (dy * src_h / dst_h).min(src_h - 1);
            for dx in 0..dst_w {
                let sx = (dx * src_w / dst_w).min(src_w - 1);
                dst[dy * dst_w + dx] = src[sy * src_w + sx];
            }
        }
        return dst;
    }
    for dy in 0..dst_h {
        let y0 = dy * src_h / dst_h;
        let y1 = ((dy + 1) * src_h / dst_h).clamp(y0 + 1, src_h);
        for dx in 0..dst_w {
            let x0 = dx * src_w / dst_w;
            let x1 = ((dx + 1) * src_w / dst_w).clamp(x0 + 1, src_w);
            let mut total = 0u32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    total += u32::from(src[sy * src_w + sx]);
                }
            }
            let cnt = (y1 - y0) * (x1 - x0);
            dst[dy * dst_w + dx] = (total / cnt.max(1) as u32) as u8;
        }
    }
    dst
}

/// In-place 180° rotation of a row-major RGB8 buffer (det crops may be
/// upside-down; the cls step decides, the rotation repairs). Bounded:
/// pure index shuffling.
pub fn rotate180_rgb(rgb: &mut [u8], w: usize, h: usize) {
    let n = w * h * 3;
    if rgb.len() != n {
        return;
    }
    rgb[..n / 2].reverse();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctc_all_blank_is_empty() {
        let logits = vec![5f32, 1.0, 1.0];
        assert_eq!(ctc_greedy_decode(&logits, 1, 3, &["甲".to_owned()]), "");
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
            ctc_greedy_decode(&logits, 4, 3, &["A".to_owned(), "B".to_owned()]),
            "AA"
        );
    }

    #[test]
    fn ctc_space_only_exists_with_space_class() {
        // dict len 1 => 2 classes means no space class; argmax=1 → 'A'
        let logits = [0.1f32, 1.0, 0.9];
        assert_eq!(
            ctc_greedy_decode(&logits[..2], 1, 2, &["A".to_owned()]),
            "A"
        );
        // 3 classes with dict len 1 (= blank + char + space): argmax=2 → ' '
        let logits2 = vec![0.1f32, 0.9, 1.0];
        assert_eq!(ctc_greedy_decode(&logits2, 1, 3, &["甲".to_owned()]), " ");
    }

    #[test]
    fn ctc_best_index_is_highest_logit() {
        // classes 0,1,2 (dict A,B): argmax=2 → 'B'
        let logits = vec![0.1f32, 0.1, 7.0];
        assert_eq!(
            ctc_greedy_decode(&logits, 1, 3, &["A".to_owned(), "B".to_owned()]),
            "B"
        );
    }

    #[test]
    fn resize_nearest_scales_coordinates() {
        // 2x2 -> 4x4 duplicates each source cell
        let src = vec![1u8, 2, 3, 4];
        let dst = resize_channel(&src, 2, 2, 4, 4);
        assert_eq!(dst, vec![1, 1, 2, 2, 1, 1, 2, 2, 3, 3, 4, 4, 3, 3, 4, 4]);
    }

    #[test]
    fn resize_channel_downscale_averages_boxes() {
        // 4x1 -> 2x1 averages each half (integer floor)
        let dst = resize_channel(&[10u8, 21, 30, 41], 4, 1, 2, 1);
        assert_eq!(dst, vec![15, 35]);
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
        // 4000x3000 → long 4000>2000 → scale 0.5 → dims rounded to /32
        let (ih, iw, scale) = det_input_dims(3000, 4000);
        assert_eq!(ih, 1504);
        assert_eq!(iw, 2016);
        assert!((scale - 0.5).abs() < 1e-4);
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
pub const DET_MAX_SIDE: usize = 2000;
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
/// type "min"), long side capped at 2000, both rounded up to /32 so the
/// model's downsampling divides exactly. Returns (in_h, in_w, scale)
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
    let mut ih = ((h as f32 * scale).ceil() as usize).max(1);
    let mut iw = ((w as f32 * scale).ceil() as usize).max(1);
    ih = ih.div_ceil(32) * 32;
    iw = iw.div_ceil(32) * 32;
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
        let session = build_session_from(model_path, threads)?;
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
        let (ih, iw, scale) = det_input_dims(h, w);
        let plan = ih
            .checked_mul(iw)
            .ok_or_else(|| OcrError::Input("image too large".to_owned()))?;
        let mut planes = vec![0f32; 3 * plan];
        for c in 0..3 {
            let src_off = 2 - c;
            let mut src_c = Vec::with_capacity(h * w);
            src_c.extend(rgb.iter().skip(src_off).step_by(3).copied());
            let resized = resize_channel(&src_c, w, h, iw, ih);
            for (i, &v) in resized.iter().enumerate() {
                planes[c * plan + i] = (f32::from(v) / 255.0 - 0.5) / 0.5;
            }
        }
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
        for &(bx0, by0, bx1, by1) in &line_boxes {
            let bw = (bx1 + 1 - bx0) as f32;
            let bh = (by1 + 1 - by0) as f32;
            // Polygon-offset equivalent on an ABB: distance =
            // area*ratio/perimeter (perimeter = 2*(w+h)).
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
            #[cfg(any(test, debug_assertions))]
            eprintln!("ocr debug: line_box prob-map=({bx0},{by0},{bx1},{by1}) score={score:.3}");
            if count == 0 || score < DET_BOX_THRESH {
                #[cfg(any(test, debug_assertions))]
                eprintln!("ocr debug: box rejected at y-map {by0}");
                continue;
            }
            // Map units: prob map == input resolution; source = map/scale.
            let map_to_src = 1.0 / scale;
            let expand_src = expand * map_to_src;
            let x0 = (bx0 as f32 * map_to_src - expand_src).max(0.0);
            let y0 = (by0 as f32 * map_to_src - expand_src).max(0.0);
            let x1 = ((bx1 + 1) as f32 * map_to_src + expand_src).min(w as f32);
            let y1 = ((by1 + 1) as f32 * map_to_src + expand_src).min(h as f32);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            boxes.push(TextBox { x0, y0, x1, y1 });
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
        let session = build_session_from(model_path, threads)?;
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
        let plan = input_w
            .checked_mul(CLS_INPUT_H)
            .ok_or_else(|| OcrError::Input("cls crop too large".to_owned()))?;
        let mut planes = vec![0f32; 3 * plan];
        for c in 0..3 {
            let src_off = 2 - c;
            let mut src_c = Vec::with_capacity(h * w);
            src_c.extend(rgb.iter().skip(src_off).step_by(3).copied());
            let resized = resize_channel(&src_c, w, h, input_w, CLS_INPUT_H);
            for (i, &v) in resized.iter().enumerate() {
                planes[c * plan + i] = (f32::from(v) / 255.0 - 0.5) / 0.5;
            }
        }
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
        let flipped = p[1] > p[0] && p[1] > CLS_THRESH;
        Ok(flipped)
    }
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

    /// Recognizes text regions and returns `(box, text)` pairs.
    pub fn recognize(
        &mut self,
        h: usize,
        w: usize,
        rgb: &[u8],
    ) -> OcrResult<Vec<(TextBox, String)>> {
        let boxes = self.det.detect(h, w, rgb)?;
        let mut out = Vec::with_capacity(boxes.len());
        for &b in &boxes {
            let bx = b.x0.round() as usize;
            let by = b.y0.round() as usize;
            let bw = b.width().round() as usize;
            let bh = b.height().round() as usize;
            let bx1 = (bx + bw).min(w);
            let by1 = (by + bh).min(h);
            if bx >= bx1 || by >= by1 {
                continue;
            }
            let bw = bx1 - bx;
            let bh = by1 - by;
            let mut crop = Vec::with_capacity(bw * bh * 3);
            for y in by..by1 {
                let row = &rgb[y * w * 3 + bx * 3..y * w * 3 + bx1 * 3];
                crop.extend_from_slice(row);
            }
            if let Some(cls) = self.cls.as_mut()
                && cls.flip_needed(bh, bw, &crop)?
            {
                rotate180_rgb(&mut crop, bw, bh);
            }
            let text = self.rec.recognize(bh, bw, &crop)?;
            if !text.trim().is_empty() {
                out.push((b, text));
            }
        }
        Ok(out)
    }
}
