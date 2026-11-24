//! 70A L1 look-once detector runtime (Batch 3F).
//!
//! Elected model per ADR-MODEL-005 §4c (user ruling 2026-09-11):
//! PicoDet-S-416 — the official PaddleDetection inference graph converted
//! to ONNX (`picodet_s_416.onnx`, Apache-2.0, 5.0 MB, 4.4 M params,
//! in-graph MultiClassNMS 0.5 + top-100).
//!
//! Contract (bench-verified against the official PaddleDetection
//! preprocess, ADR-MODEL-005 §4c):
//! - preproc: RGB squashed to 416x416 (aspect distortion), bicubic,
//!   /255, ImageNet mean/std ([0.485,0.456,0.406]/[0.229,0.224,0.225]).
//! - inputs: `image` f32 [1,3,416,416], `scale_factor` f32 [1,2] =
//!   [416/H_orig, 416/W_orig]; the graph DIVIDES (restores pixel space).
//! - outputs: `multiclass_nms3_0.tmp_0` f32 [rows,6] =
//!   [label, score, x1, y1, x2, y2] in ORIGINAL image pixels
//!   (padded rows carry score 0), `multiclass_nms3_0.tmp_2` [1].
//!
//! Bounded by construction: fixed 416 side, session serialized on the
//! ModelPool (1 intra thread), at most `PICO_DET_MAX_DETS` rows out.

use std::path::Path;

use crate::{ModelError, ModelResult, build_session_from};

/// Fixed graph input side (PicoDet-S-416 was exported at 416).
pub const PICO_DET_SIDE: usize = 416;

/// Graph posts at most this many rows (MultiClassNMS keep_top_k: 100).
pub const PICO_DET_MAX_DETS: usize = 100;

/// Default admission floor for the searchable concept plane (ADR-MODEL-005
/// §4c: bench P@0.35 improves monotonically from 0.25 to 0.35; 0.5 keeps
/// the panel's precision groove while recall rides the det-graph NMS 0.5
/// baseline). Engine config can override within [0,1].
pub const PICO_DET_MIN_SCORE: f32 = 0.5;

/// COCO-80 label names in label-index order. Order fixed by the official
/// PaddleDetection `infer_cfg.yml` `label_list` (matches the pycocotools
/// sorted-category order every A/B exporter used).
pub const PICO_DET_LABELS: [&str; 80] = [
    "person",
    "bicycle",
    "car",
    "motorcycle",
    "airplane",
    "bus",
    "train",
    "truck",
    "boat",
    "traffic light",
    "fire hydrant",
    "stop sign",
    "parking meter",
    "bench",
    "bird",
    "cat",
    "dog",
    "horse",
    "sheep",
    "cow",
    "elephant",
    "bear",
    "zebra",
    "giraffe",
    "backpack",
    "umbrella",
    "handbag",
    "tie",
    "suitcase",
    "frisbee",
    "skis",
    "snowboard",
    "sports ball",
    "kite",
    "baseball bat",
    "baseball glove",
    "skateboard",
    "surfboard",
    "tennis racket",
    "bottle",
    "wine glass",
    "cup",
    "fork",
    "knife",
    "spoon",
    "bowl",
    "banana",
    "apple",
    "sandwich",
    "orange",
    "broccoli",
    "carrot",
    "hot dog",
    "pizza",
    "donut",
    "cake",
    "chair",
    "couch",
    "potted plant",
    "bed",
    "dining table",
    "toilet",
    "tv",
    "laptop",
    "mouse",
    "remote",
    "keyboard",
    "cell phone",
    "microwave",
    "oven",
    "toaster",
    "sink",
    "refrigerator",
    "book",
    "clock",
    "vase",
    "scissors",
    "teddy bear",
    "hair drier",
    "toothbrush",
];

/// 中文 canonical aliases, same index order (Canonical Object Concept,
/// authority doc §70A: multilingual alias surface for L1 search).
pub const PICO_DET_LABELS_ZH: [&str; 80] = [
    "人",
    "自行车",
    "汽车",
    "摩托车",
    "飞机",
    "公交车",
    "火车",
    "卡车",
    "船",
    "红绿灯",
    "消防栓",
    "停止标志",
    "停车计费表",
    "长椅",
    "鸟",
    "猫",
    "狗",
    "马",
    "羊",
    "牛",
    "大象",
    "熊",
    "斑马",
    "长颈鹿",
    "背包",
    "雨伞",
    "手提包",
    "领带",
    "行李箱",
    "飞盘",
    "滑雪板",
    "单板滑雪",
    "运动球",
    "风筝",
    "棒球棒",
    "棒球手套",
    "滑板",
    "冲浪板",
    "网球拍",
    "瓶子",
    "红酒杯",
    "杯子",
    "叉子",
    "刀",
    "勺子",
    "碗",
    "香蕉",
    "苹果",
    "三明治",
    "橙子",
    "西兰花",
    "胡萝卜",
    "热狗",
    "披萨",
    "甜甜圈",
    "蛋糕",
    "椅子",
    "沙发",
    "盆栽",
    "床",
    "餐桌",
    "马桶",
    "电视",
    "笔记本电脑",
    "鼠标",
    "遥控器",
    "键盘",
    "手机",
    "微波炉",
    "烤箱",
    "烤面包机",
    "水槽",
    "冰箱",
    "书",
    "时钟",
    "花瓶",
    "剪刀",
    "泰迪熊",
    "吹风机",
    "牙刷",
];

/// One admitted detection (class + confidence + box, original pixel space).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Det {
    pub class: u8,
    pub score: f32,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Det {
    /// Ledger-side canonical slug (70A §5.1): lowercase en label with
    /// spaces and dashes folded to `_` (same shape as `concept_id`,
    /// without the prefix; the store keys concepts on this form).
    #[must_use]
    pub fn concept_slug(&self) -> String {
        let i = usize::from(self.class).min(PICO_DET_LABELS.len() - 1);
        PICO_DET_LABELS[i].to_lowercase().replace([' ', '-'], "_")
    }

    /// Canonical Object Concept id (authority doc §70A): `OBJ_<slug>` of the
    /// english label, e.g. `OBJ_traffic_light`.
    #[must_use]
    pub fn concept_id(&self) -> String {
        format!("OBJ_{}", self.concept_slug())
    }

    /// Searchable segment body: `en zh score` (score keeps ObjectInformation
    /// conf into the lexical plane; IDF is a later store-stage decision).
    #[must_use]
    pub fn concept_display(&self) -> String {
        let i = usize::from(self.class).min(PICO_DET_LABELS.len() - 1);
        format!(
            "{} {} {:.2}",
            PICO_DET_LABELS[i], PICO_DET_LABELS_ZH[i], self.score
        )
    }
}

/// Longest alias [`Det::concept_display`] can mint, in bytes: a two-word
/// english label, a four-hanzi chinese label, the separating spaces and the
/// always-four-byte score. 48 leaves slack and still sits far below any real
/// caption sentence, which lets callers skip the read entirely.
pub const MAX_CONCEPT_ALIAS_BYTES: usize = 48;

/// Upper bound for one line scanned by [`strip_concept_alias_triples`].
/// Caption sentences are far shorter; anything longer is returned untouched
/// (fail-open: callers read it as prose), so the scan stays bounded.
pub const MAX_ALIAS_SCAN_BYTES: usize = 4096;

/// Inverse of [`Det::concept_display`]: is `text` nothing but L1 detector
/// aliases (`cat 猫 0.52`, `traffic light 交通灯 0.87`)?
///
/// The photo lane writes these aliases into the same `body` field as the L2
/// VLM caption and tags both `SourceImageSemantic`, so a one-hanzi query
/// cannot separate "a detector labelled this" from "a caption describes
/// this" by the indexed fields alone. Callers use this to demote alias-only
/// rows: a 0.50-confidence label is real but weak evidence, never the
/// caption-strength signal that tag claims.
///
/// Fails closed to `false` (i.e. "prose") for empty text, for anything longer
/// than [`MAX_CONCEPT_ALIAS_BYTES`], and for any line that is not exactly
/// `english-label chinese-label d.dd` -- a VLM caption, mixed text and
/// garbage can therefore never be demoted by accident.
#[must_use]
pub fn is_concept_alias_line(text: &str) -> bool {
    if text.is_empty() || text.len() > MAX_CONCEPT_ALIAS_BYTES {
        return false;
    }
    let mut saw_line = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        saw_line = true;
        if !is_concept_alias_line_single(line) {
            return false;
        }
    }
    saw_line
}

/// Is ONE already-trimmed line exactly a L1 detector alias (`cat 猫 0.52`)?
///
/// Same shape test as [`alias_line`], exposed for callers that walk a mixed
/// segment line by line: the photo lane writes alias rows first and the VLM
/// caption after them, so a one-hanzi query has to tell the two apart inside
/// a single body. Empty input and anything longer than
/// [`MAX_CONCEPT_ALIAS_BYTES`] are `false`, i.e. "prose", so they can never
/// demote a real caption by themselves.
#[must_use]
pub fn is_concept_alias_line_single(line: &str) -> bool {
    !line.is_empty() && line.len() <= MAX_CONCEPT_ALIAS_BYTES && alias_line(line)
}

/// Remove every L1 detector alias triple from one line.
///
/// The photo lane writes detector aliases and the VLM caption into the same
/// `body` (and, in older indexes, into the same line), so a caller that needs
/// "does the *prose* mention this hanzi?" cannot rely on line boundaries.
/// This function scans at most [`MAX_ALIAS_SCAN_BYTES`] bytes and removes only
/// triples whose three parts are exact members of the alias vocabulary:
/// `PICO_DET_LABELS[i]`, `PICO_DET_LABELS_ZH[i]`, and a `d.dd` score. A
/// caption fragment such as `3 只猫 0.50` therefore stays untouched.
///
/// Returns `Some(cleaned)` only when at least one triple was removed and the
/// copied line (trimmed at both ends) fits `out`. `None` means "treat the
/// line as prose": empty input, a line over the scan bound, a too-small
/// output buffer, or no recognised triple. Fail-open is deliberate -- an
/// unreadable or oversized caption must never be demoted as alias noise.
#[must_use]
pub fn strip_concept_alias_triples<'o>(line: &str, out: &'o mut [u8]) -> Option<&'o str> {
    if line.is_empty() || line.len() > MAX_ALIAS_SCAN_BYTES || out.len() < line.len() {
        return None;
    }
    // One bit per input byte; bounded by the scan ceiling. Marking whole
    // token spans keeps every retained byte inside a valid UTF-8 boundary.
    let mut marked = [0u8; MAX_ALIAS_SCAN_BYTES / 8];
    let mut window: [(usize, usize); 5] = [(0, 0); 5];
    let mut count = 0usize;
    let mut removed = false;
    let mut token_start: Option<usize> = None;
    for (index, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if let Some(start) = token_start.take() {
                removed |=
                    push_alias_token(line, (start, index), &mut window, &mut count, &mut marked);
            }
        } else if token_start.is_none() {
            token_start = Some(index);
        }
    }
    if let Some(start) = token_start {
        removed |= push_alias_token(
            line,
            (start, line.len()),
            &mut window,
            &mut count,
            &mut marked,
        );
    }
    if !removed {
        return None;
    }
    let mut written = 0usize;
    for (index, byte) in line.bytes().enumerate() {
        if marked[index / 8] & (1u8 << (index % 8)) == 0 {
            out[written] = byte;
            written += 1;
        }
    }
    // The source is valid UTF-8 and only whole tokens were removed, so the
    // retained sequence is valid too; `ok()?` still fails open by contract.
    std::str::from_utf8(&out[..written]).ok().map(str::trim)
}

/// Append one whitespace-delimited token and, if it completes an alias
/// triple, mark the triple's bytes in `marked`.
fn push_alias_token(
    line: &str,
    token: (usize, usize),
    window: &mut [(usize, usize); 5],
    count: &mut usize,
    marked: &mut [u8],
) -> bool {
    if *count < window.len() {
        window[*count] = token;
        *count += 1;
    } else {
        window.rotate_left(1);
        window[window.len() - 1] = token;
    }
    if *count < 3 {
        return false;
    }
    let score = window[*count - 1];
    if !two_decimal_score(&line[score.0..score.1]) {
        return false;
    }
    let zh = window[*count - 2];
    let zh_text = &line[zh.0..zh.1];
    for (class, zh_label) in PICO_DET_LABELS_ZH.iter().enumerate() {
        if *zh_label != zh_text {
            continue;
        }
        let words = PICO_DET_LABELS[class].split_whitespace().count();
        if words == 0 || words > 3 || *count < words + 2 {
            continue;
        }
        let label_start = window[*count - 2 - words].0;
        if line[label_start..zh.0].trim() != PICO_DET_LABELS[class] {
            continue;
        }
        for position in label_start..score.1 {
            marked[position / 8] |= 1u8 << (position % 8);
        }
        return true;
    }
    false
}

/// One trimmed line of an alias body. `rsplitn` is allocation-free and its
/// missing tail degrades to `""` (which fails the shape test) instead of an
/// unreachable arm the coverage gate would have to excuse.
fn alias_line(line: &str) -> bool {
    let mut parts = line.rsplitn(3, ' ');
    if !two_decimal_score(parts.next().unwrap_or_default()) {
        return false;
    }
    if !is_cjk_run(parts.next().unwrap_or_default()) {
        return false;
    }
    let mut label_words = 0usize;
    let mut label_bytes = 0usize;
    for word in parts.next().unwrap_or_default().split_whitespace() {
        label_words += 1;
        label_bytes = label_bytes.saturating_add(word.len());
        if !word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return false;
        }
    }
    (1..=3).contains(&label_words) && label_bytes <= 24
}

fn is_cjk_run(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| matches!(c, '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'))
}

/// `{:.2}` of a confidence in `[0, 1]` renders exactly four bytes: `d.dd`.
fn two_decimal_score(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 4
        && bytes[0].is_ascii_digit()
        && bytes[1] == b'.'
        && bytes[2].is_ascii_digit()
        && bytes[3].is_ascii_digit()
}

/// PicoDet session wrapper (serialized use; open once per engine).
pub struct PicoDet {
    session: ort::session::Session,
}

impl PicoDet {
    /// `threads` should be 1 (ModelPool serialization, same as text-embed/OCR).
    pub fn open(model_path: &Path, threads: usize) -> ModelResult<Self> {
        Ok(Self {
            session: build_session_from(model_path, threads)?,
        })
    }

    /// Detect objects on a decoded RGB frame (w x h pixels, row-major,
    /// 3 bytes per pixel). `min_score` clamps to [0,1] here so the floor
    /// stays per-call config (the session is shared across roots; no
    /// shared, racy state). Returns admitted detections with boxes in
    /// original pixel space. Any runtime failure surfaces as an error;
    /// the caller degrades the photo lane, never the daemon.
    pub fn detect(&mut self, w: u32, h: u32, rgb: &[u8], min_score: f32) -> ModelResult<Vec<Det>> {
        let (chw, sf) = Self::preprocess(w, h, rgb, PICO_DET_SIDE)?;
        let steps = self
            .session
            .run(ort::inputs![
                "image" => ort::value::Tensor::from_array((
                    [1usize, 3, PICO_DET_SIDE, PICO_DET_SIDE],
                    chw
                ))
                .map_err(|e| ModelError::Runtime(e.to_string()))?,
                "scale_factor" => ort::value::Tensor::from_array(([1usize, 2], sf.to_vec()))
                    .map_err(|e| ModelError::Runtime(e.to_string()))?,
            ])
            .map_err(|e| ModelError::Runtime(e.to_string()))?;
        let (shape, data) = steps["multiclass_nms3_0.tmp_0"]
            .try_extract_tensor::<f32>()
            .map_err(|e| ModelError::Runtime(e.to_string()))?;
        // rows come from the declared shape [rows, 6] (dynamic top-N); a
        // shape-less fallback uses the buffer length. Either way, bounded
        // by PICO_DET_MAX_DETS rows in the graph's own NMS.
        let rows = shape.iter().rev().nth(1).copied().unwrap_or(0).max(0) as usize;
        let rows = rows.min(PICO_DET_MAX_DETS);
        Ok(Self::decode_rows(data, rows, w, h, min_score))
    }

    /// Pure preproc: squash-resize + normalize into CHW f32 layout, plus
    /// scale_factor = [416/H, 416/W] (the graph divides to restore pixel
    /// space; bench-verified semantics, ADR-MODEL-005 §4c).
    ///
    /// The decoded plane is sampled in place from the borrowed `rgb` slice
    /// ([`crate::resample::rgb_catmullrom_crop_chw`], the same Catmull-Rom
    /// math as before); no full-plane `to_vec()` and no aspect-ratio-sized
    /// resize grid exist. Live scratch = one `src_w * 4` f32 row plus the
    /// fixed 416·416·3 f32 destination, both reserved fallibly.
    pub(crate) fn preprocess(
        w: u32,
        h: u32,
        rgb: &[u8],
        side: usize,
    ) -> ModelResult<(Vec<f32>, [f32; 2])> {
        if w == 0 || h == 0 {
            return Err(ModelError::Unsupported("zero-size photo frame".into()));
        }
        let pixels = (h as usize)
            .checked_mul(w as usize)
            .and_then(|p| p.checked_mul(3))
            .ok_or_else(|| ModelError::Unsupported("photo frame size overflow".into()))?;
        if rgb.len() < pixels {
            return Err(ModelError::Unsupported(format!(
                "rgb frame truncation: {} bytes for {w}x{h}x3",
                rgb.len()
            )));
        }
        let side_u32 = u32::try_from(side)
            .ok()
            .filter(|s| *s > 0)
            .ok_or_else(|| ModelError::Unsupported(format!("det side {side} unsupported")))?;
        let plan = crate::resample::ResamplePlan {
            dst_w: side_u32,
            dst_h: side_u32,
            crop_x: 0,
            crop_y: 0,
            crop_w: side_u32,
            crop_h: side_u32,
            // /255 + ImageNet mean/std; RGB order (the official
            // PaddleDetection preprocess feeds the model RGB).
            mean: [0.485, 0.456, 0.406],
            std: [0.229, 0.224, 0.225],
        };
        let chw =
            crate::resample::rgb_catmullrom_crop_chw(&rgb[..pixels], w, h, &plan).map_err(|e| {
                match e {
                    crate::resample::ResampleError::Input(m) => ModelError::Unsupported(m),
                    crate::resample::ResampleError::ResourceLimit(m) => {
                        ModelError::ResourceLimit(m)
                    }
                }
            })?;
        let sf = [side as f32 / h as f32, side as f32 / w as f32];
        Ok((chw, sf))
    }

    /// Pure decode: [label, score, x1, y1, x2, y2] rows in ORIGINAL pixel
    /// space; padded/zero rows and non-finite fields rejected; label
    /// bounds-checked; `min_score` clamped to [0,1]; degenerate boxes
    /// (x0>=x1 swapped) sanitized then dropped when still empty.
    pub(crate) fn decode_rows(
        data: &[f32],
        rows: usize,
        w: u32,
        h: u32,
        min_score: f32,
    ) -> Vec<Det> {
        let min_score = min_score.clamp(0.0, 1.0);
        let wf = w as f32;
        let hf = h as f32;
        let mut dets = Vec::new();
        for row in data.as_chunks::<6>().0.iter().take(rows) {
            let &[label, score, x1, y1, x2, y2] = row;
            let ok = label.is_finite()
                && score.is_finite()
                && x1.is_finite()
                && y1.is_finite()
                && x2.is_finite()
                && y2.is_finite();
            if !ok {
                continue;
            }
            if score <= min_score {
                continue;
            }
            let class = usize::try_from(label as i64).unwrap_or(usize::MAX);
            if class >= PICO_DET_LABELS.len() {
                continue;
            }
            let class = u8::try_from(class).unwrap_or(0);
            let x0 = x1.min(x2).clamp(0.0, wf);
            let x_1 = x1.max(x2).clamp(0.0, wf);
            let y0 = y1.min(y2).clamp(0.0, hf);
            let y_1 = y1.max(y2).clamp(0.0, hf);
            if x_1 - x0 <= 0.0 || y_1 - y0 <= 0.0 {
                continue;
            }
            dets.push(Det {
                class,
                score,
                x0,
                y0,
                x1: x_1,
                y1: y_1,
            });
        }
        // Stable cross-platform contract: admitted dets come back sorted
        // by score descending. The graph's own NMS row order leaks runtime
        // numerics (Linux vs Windows ort ordering differed on the same
        // frame); every consumer must see the same order.
        dets.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.class.cmp(&b.class))
        });
        dets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, fill: [u8; 3]) -> (u32, u32, Vec<u8>) {
        (
            w,
            h,
            fill.iter()
                .copied()
                .cycle()
                .take(w as usize * h as usize * 3)
                .collect(),
        )
    }

    #[test]
    fn preprocess_zero_size_and_truncation_reject() {
        assert!(matches!(
            PicoDet::preprocess(0, 416, &[], 416),
            Err(ModelError::Unsupported(_))
        ));
        assert!(matches!(
            PicoDet::preprocess(416, 0, &[], 416),
            Err(ModelError::Unsupported(_))
        ));
        assert!(matches!(
            PicoDet::preprocess(2, 2, &[0u8; 4], 416),
            Err(ModelError::Unsupported(_))
        ));
    }

    #[test]
    fn preprocess_flat_frame_normalization_constants() {
        // 416x416 frame of one color: normalized plane hits the fixed value.
        let (w, h, rgb) = frame(416, 416, [255, 127, 0]);
        let (chw, sf) = PicoDet::preprocess(w, h, &rgb, 416).unwrap();
        assert_eq!(chw.len(), 3 * 416 * 416);
        let want = |v: u8, ch: usize| -> f32 {
            let m: [f32; 3] = [0.485, 0.456, 0.406];
            let s: [f32; 3] = [0.229, 0.224, 0.225];
            (f32::from(v) / 255.0 - m[ch]) / s[ch]
        };
        let got = chw[0];
        assert!(
            (got - want(255, 0)).abs() < 1e-4,
            "{got} vs {}",
            want(255, 0)
        );
        let got_g = chw[416 * 416];
        let got_b = chw[2 * 416 * 416];
        assert!((got_g - want(127, 1)).abs() < 1e-4);
        assert!((got_b - want(0, 2)).abs() < 1e-4);
        // squash with H == W keeps scale_factor == 1
        sf.iter()
            .for_each(|&f| assert!((f - 1.0).abs() < 1e-6, "{f}"));
    }

    #[test]
    fn preprocess_landscape_scale_factor_axes() {
        // 832 x 208 (4:1): scale factors must be [416/h, 416/w].
        let (w, h, rgb) = frame(832, 208, [10, 20, 30]);
        let (_, sf) = PicoDet::preprocess(w, h, &rgb, 416).unwrap();
        assert!((sf[0] - 416.0 / 208.0).abs() < 1e-6, "{sf:?}");
        assert!((sf[1] - 416.0 / 832.0).abs() < 1e-6, "{sf:?}");
    }

    #[test]
    fn decode_rows_filters_padding_bad_and_low() {
        // row pattern: [label, score, x1, y1, x2, y2]
        let mut data = vec![
            5.0f32,
            0.6,
            10.0,
            10.0,
            50.0,
            40.0, // valid, admitted
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0, // padding row -> dropped
            2.0,
            0.3,
            0.0,
            0.0,
            10.0,
            10.0, // below floor -> dropped
            99.0,
            0.9,
            0.0,
            0.0,
            1.0,
            1.0, // out-of-range label -> dropped
            3.0,
            f32::NAN,
            0.0,
            0.0,
            1.0,
            1.0, // NaN score -> dropped
            3.0,
            f32::INFINITY,
            0.0,
            0.0,
            1.0,
            1.0, // Inf score -> dropped
            4.0,
            0.8,
            60.0,
            20.0,
            55.0,
            45.0, // swapped box -> sanitized
            4.0,
            0.8,
            60.0,
            20.0,
            60.0,
            20.0, // degenerate zero box -> dropped
        ];
        let dets = PicoDet::decode_rows(&data, 8, 100, 60, PICO_DET_MIN_SCORE);
        assert_eq!(dets.len(), 2, "{dets:?}");
        // sorted score-descending: class 4 (0.8) first, class 5 (0.6) after
        assert_eq!(dets[0].class, 4);
        assert_eq!(dets[1].class, 5);
        assert!((dets[0].x0 - 55.0).abs() < 1e-6); // swap applied
        assert!((dets[1].x0 - 10.0).abs() < 1e-6);
        // clamp beyond frame
        data.clear();
        data.extend_from_slice(&[6.0f32, 0.9, f32::MIN, f32::MIN, f32::MAX, f32::MAX]);
        let dets = PicoDet::decode_rows(&data, 1, 10, 20, 0.5);
        assert_eq!(dets.len(), 1);
        assert_eq!((dets[0].x0, dets[0].x1), (0.0, 10.0));
        assert_eq!((dets[0].y0, dets[0].y1), (0.0, 20.0));
        // rows param caps decode (graph declares rows; buffer may exceed)
        let dets = PicoDet::decode_rows(&data, 0, 10, 20, 0.5);
        assert!(dets.is_empty());
    }

    #[test]
    fn decode_rows_sorts_score_descending_cross_platform() {
        // graph NMS row order leaks runtime numerics (Linux/Windows ort
        // differed on the same frame) — the runtime contract is a sorted
        // result regardless of row order.
        let data = [
            5.0f32, 0.60, 10.0, 10.0, 50.0, 40.0, // row 0: score 0.60
            3.0f32, 0.95, 2.0, 2.0, 9.0, 8.0, // row 1: winner first anyway
            5.0f32, 0.75, 60.0, 60.0, 90.0, 80.0, // row 2: middle
            7.0f32, 0.95, 30.0, 30.0, 70.0, 70.0, // row 3: ties row 1, class asc
            2.0f32, 0.30, 0.0, 0.0, 4.0, 4.0, // below 0.5 floor
        ];
        let dets = PicoDet::decode_rows(&data, 5, 100, 100, PICO_DET_MIN_SCORE);
        assert_eq!(dets.len(), 4, "{dets:?}");
        let classes: Vec<u8> = dets.iter().map(|d| d.class).collect();
        assert_eq!(classes, [3, 7, 5, 5], "{dets:?}");
        assert!(dets[0].score >= dets[1].score && dets[1].score >= dets[2].score);
        assert!((dets[0].score - 0.95).abs() < 1e-6);
        assert!((dets[2].score - 0.75).abs() < 1e-6);
        assert!((dets[3].score - 0.60).abs() < 1e-6);
    }

    #[test]
    fn score_floor_clamped_inside_decode() {
        let row = [5.0f32, 0.6, 10.0, 10.0, 50.0, 40.0];
        // clamped floors: -3 -> everything admits; 2 (above 1) -> nothing.
        assert_eq!(PicoDet::decode_rows(&row, 1, 100, 60, -3.0).len(), 1);
        assert!(PicoDet::decode_rows(&row, 1, 100, 60, 2.0).is_empty());
    }

    #[test]
    fn concept_ids_and_display() {
        let det = Det {
            class: 9,
            score: 0.83,
            x0: 0.0,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
        };
        assert_eq!(det.concept_id(), "OBJ_traffic_light");
        assert!(
            det.concept_display()
                .starts_with("traffic light 红绿灯 0.83")
        );
        let det = Det {
            class: 79,
            score: 0.5,
            x0: 0.0,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
        };
        assert_eq!(det.concept_id(), "OBJ_toothbrush");
    }

    /// Contract smoke against the real elected artifact: the COCO bench
    /// frame `000000000139.jpg` (its native-pipeline baseline was captured
    /// during the bake-off: top-3 rows at floor 0.5 are tv/chair/chair at
    /// ~0.903/0.690/0.684; ADR-MODEL-005 §4c). Skips when the artifact is
    /// absent (CI-clean).
    #[test]
    fn model_artifact_contract_smoke() {
        let artifact = std::path::Path::new("../../_tmp/downloads/det-bench/picodet_s_416.onnx");
        let Ok(mut det) = PicoDet::open(artifact, 1) else {
            eprintln!("skip: picodet artifact absent; contract smoke gated");
            return;
        };
        let img_path =
            std::path::Path::new("../../_tmp/downloads/det-bench/coco/val2017/000000000139.jpg");
        let Ok(img) = image::open(img_path) else {
            eprintln!("skip: bench frame absent; contract smoke gated");
            return;
        };
        let img = img.to_rgb8();
        let (w, h) = (img.width(), img.height());
        let dets = det.detect(w, h, img.as_raw(), PICO_DET_MIN_SCORE).unwrap();
        // Bench envelope: 3 dets above the default 0.5 floor; classes and
        // score ordering match the official-preprocess baseline within a
        // CatmullRom-vs-CUBIC resize tolerance.
        assert_eq!(dets.len(), 3, "{dets:?}");
        assert_eq!(dets[0].class, 62, "{dets:?}");
        assert_eq!(dets[1].class, 56, "{dets:?}");
        assert_eq!(dets[2].class, 56, "{dets:?}");
        let want_scores = [0.903, 0.690, 0.684];
        for (d, want) in dets.iter().zip(want_scores) {
            assert!((d.score - want).abs() < 0.05 * want, "{d:?} vs {want}");
            assert!(d.x0 < d.x1 && d.y0 < d.y1, "{d:?}");
            assert!(d.x1 <= w as f32 + 2.0 && d.y1 <= h as f32 + 2.0);
        }
        // Deterministic re-run: same input -> same output set.
        let again = det.detect(w, h, img.as_raw(), PICO_DET_MIN_SCORE).unwrap();
        assert_eq!(dets.len(), again.len());
        for (a, b) in dets.iter().zip(again.iter()) {
            assert_eq!(a.class, b.class);
            assert!((a.score - b.score).abs() < 1e-4);
        }
    }

    #[test]
    fn concept_alias_line_round_trips_every_label() {
        for class in 0..PICO_DET_LABELS.len() {
            for score in [0.5f32, 0.52, 0.99, 1.0] {
                let det = Det {
                    class: u8::try_from(class).unwrap(),
                    score,
                    x0: 0.0,
                    y0: 0.0,
                    x1: 1.0,
                    y1: 1.0,
                };
                let display = det.concept_display();
                assert!(
                    display.len() <= MAX_CONCEPT_ALIAS_BYTES,
                    "label {class} overflows the alias bound: {display:?}"
                );
                assert!(
                    is_concept_alias_line(&display),
                    "not recognised as an alias: {display:?}"
                );
            }
        }
    }

    #[test]
    fn single_alias_line_matches_the_multi_line_predicate() {
        for alias in [
            "cat 猫 0.52",
            "traffic light 交通灯 0.87",
            "cat-dog 猫 0.52",
        ] {
            assert!(is_concept_alias_line_single(alias), "{alias:?}");
            assert!(is_concept_alias_line(alias), "{alias:?}");
        }
        for prose in [
            "",
            "   ",
            "cat",
            "cat 0.52",
            "猫 0.52",
            "Cat 猫 0.52",
            "两只橘猫趴在窗台上。",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa cat 猫 0.52",
        ] {
            assert!(!is_concept_alias_line_single(prose), "{prose:?}");
            assert!(!is_concept_alias_line(prose), "{prose:?}");
        }
        // A multi-line body is not a single line: the whole-body predicate
        // still accepts it because both lines are aliases.
        assert!(!is_concept_alias_line_single("cat 猫 0.52\ndog 狗 0.57"));
        assert!(is_concept_alias_line("cat 猫 0.52\ndog 狗 0.57"));
    }

    #[test]
    fn concept_alias_line_rejects_prose_and_broken_shapes() {
        assert!(is_concept_alias_line("cat 猫 0.52"));
        assert!(is_concept_alias_line("  traffic light 交通灯 0.87  "));
        assert!(is_concept_alias_line("cat 猫 0.52\ndog 狗 0.57\n"));
        assert!(is_concept_alias_line("cat-dog 猫 0.52"));
        // A VLM caption is prose even when it is short.
        assert!(!is_concept_alias_line("两只橘猫趴在窗台上。"));
        assert!(!is_concept_alias_line("cat 猫 0.52\n两只橘猫趴在窗台上。"));
        // Shape and bound failures stay "prose" so callers never over-demote.
        assert!(!is_concept_alias_line(""));
        assert!(!is_concept_alias_line("   \n  "));
        assert!(!is_concept_alias_line("cat"));
        assert!(!is_concept_alias_line("cat 0.52"));
        assert!(!is_concept_alias_line("猫 0.52"));
        assert!(!is_concept_alias_line("cat 猫 52"));
        assert!(!is_concept_alias_line("cat 猫 0.5"));
        assert!(!is_concept_alias_line("cat 猫 0.521"));
        assert!(!is_concept_alias_line("Cat 猫 0.52"));
        assert!(!is_concept_alias_line("cat cat cat cat 猫 0.52"));
        assert!(!is_concept_alias_line(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa cat 猫 0.52"
        ));
    }

    fn stripped(line: &str) -> Option<String> {
        let mut out = [0u8; MAX_ALIAS_SCAN_BYTES];
        strip_concept_alias_triples(line, &mut out).map(str::to_owned)
    }

    #[test]
    fn strip_alias_triples_removes_table_labels_and_keeps_prose() {
        assert_eq!(stripped("person 人 0.95"), Some(String::new()));
        assert_eq!(stripped("person 人 0.95 dog 狗 0.50"), Some(String::new()));
        assert_eq!(stripped("traffic light 红绿灯 0.87"), Some(String::new()));
        assert_eq!(
            stripped("person 人 0.95 黑色小狗趴在沙发上"),
            Some("黑色小狗趴在沙发上".to_owned())
        );
        assert_eq!(
            stripped("hot dog 热狗 0.60 一只狗在桌边"),
            Some("一只狗在桌边".to_owned())
        );
        let prefixed =
            stripped("5 OnlyFans.com/mintp person 人 0.51 dog 狗 0.50 这是一张展示雕像的照片")
                .expect("triples removed");
        assert!(prefixed.starts_with("5 OnlyFans.com/mintp"), "{prefixed:?}");
        assert!(prefixed.contains("这是一张展示雕像的照片"), "{prefixed:?}");
        assert!(
            !prefixed.contains("0.51") && !prefixed.contains("dog"),
            "{prefixed:?}"
        );
    }

    #[test]
    fn strip_alias_triples_rejects_prose_shapes_and_bounds() {
        assert_eq!(stripped(""), None);
        assert_eq!(stripped("   "), None);
        assert_eq!(stripped("一只橘猫趴在窗台上"), None);
        // Shape-valid but not in the detector vocabulary: fail open.
        assert_eq!(stripped("3 只猫 0.50"), None);
        assert_eq!(stripped("person 人 0.5"), None);
        assert_eq!(stripped("person 人 0.521"), None);
        // Exactly at the scan ceiling still works; one byte past fails open.
        let base = "person 人 0.95 ";
        let at_limit = format!("{base}{}", "a".repeat(MAX_ALIAS_SCAN_BYTES - base.len()));
        assert_eq!(at_limit.len(), MAX_ALIAS_SCAN_BYTES);
        assert_eq!(
            stripped(&at_limit),
            Some("a".repeat(MAX_ALIAS_SCAN_BYTES - base.len()))
        );
        let past_limit = format!(
            "{base}{}",
            "a".repeat(MAX_ALIAS_SCAN_BYTES - base.len() + 1)
        );
        assert_eq!(stripped(&past_limit), None);
        let mut small = [0u8; 4];
        assert!(strip_concept_alias_triples("person 人 0.95", &mut small).is_none());
    }
}
