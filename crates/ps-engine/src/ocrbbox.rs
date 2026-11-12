//! Per-object OCR bounding-box sidecar (PR-5.2): keeps the pixel geometry
//! the OCR plane already computed, so a hit preview can point at the lines
//! that produced the text instead of re-running OCR at preview time.
//!
//! Format (versioned, little-endian, hard caps everywhere):
//!
//! ```text
//! magic "PSBB" (4) | version u8 (1) | flags u8 (1) | count u16 (2)
//! per box: seg_id u64 | ordinal u16 | image_w u32 | image_h u32
//!          | x0 i32 | y0 i32 | x1 i32 | y1 i32
//! ```
//!
//! One box is one admitted OCR line: `seg_id` is the content-segment id the
//! line was joined into (`seg_doc_id(object, segment ordinal)`) and
//! `ordinal` is the line's 0-based position inside that segment. Box
//! coordinates are quantized source pixels, `0 <= x0 < x1 <= image_w` and
//! `0 <= y0 < y1 <= image_h`. Flag bit 0 marks a block the encoder had to
//! truncate (per-segment or per-object cap).
//!
//! A corrupt or oversized block is an `Err`, never a panic. Callers treat
//! `Err` and "block absent" identically: the preview shows the matched text
//! without an overlay rather than failing the request.

use std::collections::HashMap;

const MAGIC: &[u8; 4] = b"PSBB";
const VERSION: u8 = 1;
const FLAG_TRUNCATED: u8 = 0b0000_0001;
/// magic + version + flags + count.
const HEADER_BYTES: usize = 8;
/// seg_id 8 + ordinal 2 + image_w 4 + image_h 4 + four i32 corners.
const ENTRY_BYTES: usize = 34;

/// One image or scanned page never contributes more than this many lines to
/// a preview overlay: 200 boxes is already more than a page of text and
/// keeps one page's worth of geometry around 7 KiB.
pub const MAX_LINES_PER_SEGMENT: usize = 200;
/// Whole-object ceiling. Sized so a fully packed block stays inside
/// [`MAX_BLOCK_BYTES`] with room to spare (1500 * 34 + 8 = 51_008).
pub const MAX_BOXES_PER_OBJECT: usize = 1_500;
/// Decoder refuses anything larger before it allocates.
pub const MAX_BLOCK_BYTES: usize = 64 * 1024;

/// One quantized OCR line box inside one content segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrBox {
    /// Content-segment id the line text was joined into.
    pub seg_id: u64,
    /// 0-based line position inside that segment.
    pub ordinal: u16,
    /// Source image width in pixels, never zero.
    pub image_w: u32,
    /// Source image height in pixels, never zero.
    pub image_h: u32,
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// Decoded geometry for one object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OcrBboxBlock {
    /// The encoder hit a cap; the block still describes the boxes it kept,
    /// front-most lines first, so a preview never highlights nothing.
    pub truncated: bool,
    pub boxes: Vec<OcrBox>,
}

impl OcrBboxBlock {
    /// Bounded linear filter: an object holds at most
    /// [`MAX_BOXES_PER_OBJECT`] boxes, so a scan stays trivial.
    #[must_use]
    pub fn for_segment(&self, seg_id: u64) -> Vec<OcrBox> {
        self.boxes
            .iter()
            .copied()
            .filter(|box_| box_.seg_id == seg_id)
            .collect()
    }

    /// True when nothing can be overlaid at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }
}

/// Quantizes one OCR coordinate to source pixels. Non-finite input (the
/// model can emit NaN on a degenerate crop) becomes 0 rather than a cast
/// that would saturate to an edge and paint a bogus box; values outside the
/// image are clamped, because the runtime occasionally reports a corner one
/// pixel past the decoded frame.
#[must_use]
pub fn quantize(value: f32, max: u32) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let ceiling = i32::try_from(max).unwrap_or(i32::MAX);
    let rounded = f64::from(value).round();
    if rounded <= 0.0 {
        0
    } else if rounded >= f64::from(max) {
        ceiling
    } else if rounded >= f64::from(i32::MAX) {
        i32::MAX
    } else {
        // `rounded` is finite, positive and below i32::MAX, so the cast is exact.
        rounded as i32
    }
}

/// Builds the normalized form the encoder emits: a box with an unknown image
/// size is rejected; corners outside the image are clamped to its edge so a
/// one-pixel overshoot from the runtime still yields a usable rectangle.
#[must_use]
fn normalize(box_: OcrBox) -> Option<OcrBox> {
    if box_.image_w == 0 || box_.image_h == 0 {
        return None;
    }
    let width = i32::try_from(box_.image_w).unwrap_or(i32::MAX);
    let height = i32::try_from(box_.image_h).unwrap_or(i32::MAX);
    let x0 = box_.x0.clamp(0, width);
    let y0 = box_.y0.clamp(0, height);
    let x1 = box_.x1.clamp(0, width);
    let y1 = box_.y1.clamp(0, height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(OcrBox {
        x0,
        y0,
        x1,
        y1,
        ..box_
    })
}

/// Encodes one object's boxes. Entries beyond [`MAX_LINES_PER_SEGMENT`] per
/// segment, beyond [`MAX_BOXES_PER_OBJECT`], beyond [`MAX_BLOCK_BYTES`], or
/// with an ordinal the decoder would reject (out of range or duplicated
/// inside a segment) are dropped and the truncated flag is set, so the
/// encoder always emits a block the decoder accepts.
#[must_use]
pub fn encode(block: &OcrBboxBlock) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        block
            .boxes
            .len()
            .saturating_mul(ENTRY_BYTES)
            .saturating_add(HEADER_BYTES)
            .min(MAX_BLOCK_BYTES),
    );
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(0);
    out.extend_from_slice(&0u16.to_le_bytes());
    let mut per_segment: HashMap<u64, usize> = HashMap::new();
    let mut seen_lines: HashMap<(u64, u16), ()> = HashMap::new();
    let mut count: u16 = 0;
    let mut truncated = false;
    for candidate in &block.boxes {
        if out.len().saturating_add(ENTRY_BYTES) > MAX_BLOCK_BYTES
            || usize::from(count) >= MAX_BOXES_PER_OBJECT
        {
            truncated = true;
            break;
        }
        let Some(box_) = normalize(*candidate) else {
            continue;
        };
        let seen = per_segment.entry(box_.seg_id).or_insert(0usize);
        if usize::from(box_.ordinal) >= MAX_LINES_PER_SEGMENT
            || *seen >= MAX_LINES_PER_SEGMENT
            || seen_lines.insert((box_.seg_id, box_.ordinal), ()).is_some()
        {
            truncated = true;
            continue;
        }
        *seen += 1;
        out.extend_from_slice(&box_.seg_id.to_le_bytes());
        out.extend_from_slice(&box_.ordinal.to_le_bytes());
        out.extend_from_slice(&box_.image_w.to_le_bytes());
        out.extend_from_slice(&box_.image_h.to_le_bytes());
        out.extend_from_slice(&box_.x0.to_le_bytes());
        out.extend_from_slice(&box_.y0.to_le_bytes());
        out.extend_from_slice(&box_.x1.to_le_bytes());
        out.extend_from_slice(&box_.y1.to_le_bytes());
        count += 1;
    }
    if truncated || block.truncated {
        out[5] = FLAG_TRUNCATED;
    }
    out[6..8].copy_from_slice(&count.to_le_bytes());
    out
}

/// Reads one little-endian `i32` at `at`.
fn read_i32(bytes: &[u8], at: usize) -> Result<i32, String> {
    let slice = bytes
        .get(at..at.saturating_add(4))
        .ok_or_else(|| "ocr bbox truncated entry".to_owned())?;
    let mut raw = [0u8; 4];
    raw.copy_from_slice(slice);
    Ok(i32::from_le_bytes(raw))
}

/// Reads one little-endian `u32` at `at`.
fn read_u32(bytes: &[u8], at: usize) -> Result<u32, String> {
    let slice = bytes
        .get(at..at.saturating_add(4))
        .ok_or_else(|| "ocr bbox truncated entry".to_owned())?;
    let mut raw = [0u8; 4];
    raw.copy_from_slice(slice);
    Ok(u32::from_le_bytes(raw))
}

/// Reads one little-endian `u16` at `at`.
fn read_u16(bytes: &[u8], at: usize) -> Result<u16, String> {
    let slice = bytes
        .get(at..at.saturating_add(2))
        .ok_or_else(|| "ocr bbox truncated entry".to_owned())?;
    let mut raw = [0u8; 2];
    raw.copy_from_slice(slice);
    Ok(u16::from_le_bytes(raw))
}

/// Reads one little-endian `u64` at `at`.
fn read_u64(bytes: &[u8], at: usize) -> Result<u64, String> {
    let slice = bytes
        .get(at..at.saturating_add(8))
        .ok_or_else(|| "ocr bbox truncated entry".to_owned())?;
    let mut raw = [0u8; 8];
    raw.copy_from_slice(slice);
    Ok(u64::from_le_bytes(raw))
}

/// Decodes a block. Every shape error is an `Err`; the caller shows the
/// preview text without an overlay.
pub fn decode(bytes: &[u8]) -> Result<OcrBboxBlock, String> {
    if bytes.len() > MAX_BLOCK_BYTES {
        return Err("ocr bbox exceeds hard cap".to_owned());
    }
    if bytes.len() < HEADER_BYTES {
        return Err("truncated ocr bbox".to_owned());
    }
    if &bytes[0..4] != MAGIC {
        return Err("ocr bbox bad magic".to_owned());
    }
    if bytes[4] != VERSION {
        return Err(format!("ocr bbox unsupported version {}", bytes[4]));
    }
    let truncated = bytes[5] & FLAG_TRUNCATED != 0;
    let count = usize::from(read_u16(bytes, 6)?);
    if count > MAX_BOXES_PER_OBJECT {
        return Err("ocr bbox count over cap".to_owned());
    }
    let needed = count
        .saturating_mul(ENTRY_BYTES)
        .saturating_add(HEADER_BYTES);
    if bytes.len() != needed {
        return Err("ocr bbox length mismatch".to_owned());
    }
    let mut boxes: Vec<OcrBox> = Vec::with_capacity(count);
    let mut per_segment: HashMap<u64, usize> = HashMap::new();
    let mut seen: HashMap<(u64, u16), ()> = HashMap::with_capacity(count);
    for index in 0..count {
        let at = HEADER_BYTES + index * ENTRY_BYTES;
        let seg_id = read_u64(bytes, at)?;
        let ordinal = read_u16(bytes, at + 8)?;
        let image_w = read_u32(bytes, at + 10)?;
        let image_h = read_u32(bytes, at + 14)?;
        let x0 = read_i32(bytes, at + 18)?;
        let y0 = read_i32(bytes, at + 22)?;
        let x1 = read_i32(bytes, at + 26)?;
        let y1 = read_i32(bytes, at + 30)?;
        if image_w == 0 || image_h == 0 {
            return Err("ocr bbox image size is zero".to_owned());
        }
        let width = i32::try_from(image_w).unwrap_or(i32::MAX);
        let height = i32::try_from(image_h).unwrap_or(i32::MAX);
        if x0 < 0 || y0 < 0 || x0 >= x1 || y0 >= y1 || x1 > width || y1 > height {
            return Err("ocr bbox entry is out of image".to_owned());
        }
        if usize::from(ordinal) >= MAX_LINES_PER_SEGMENT {
            return Err("ocr bbox ordinal over cap".to_owned());
        }
        let lines = per_segment.entry(seg_id).or_insert(0usize);
        *lines += 1;
        if *lines > MAX_LINES_PER_SEGMENT {
            return Err("ocr bbox lines per segment over cap".to_owned());
        }
        if seen.insert((seg_id, ordinal), ()).is_some() {
            return Err("ocr bbox duplicate line".to_owned());
        }
        boxes.push(OcrBox {
            seg_id,
            ordinal,
            image_w,
            image_h,
            x0,
            y0,
            x1,
            y1,
        });
    }
    Ok(OcrBboxBlock { truncated, boxes })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn sample() -> OcrBboxBlock {
        OcrBboxBlock {
            truncated: false,
            boxes: vec![
                OcrBox {
                    seg_id: 7,
                    ordinal: 0,
                    image_w: 1200,
                    image_h: 1600,
                    x0: 10,
                    y0: 20,
                    x1: 300,
                    y1: 60,
                },
                OcrBox {
                    seg_id: 7,
                    ordinal: 1,
                    image_w: 1200,
                    image_h: 1600,
                    x0: 10,
                    y0: 80,
                    x1: 420,
                    y1: 120,
                },
                OcrBox {
                    seg_id: 9,
                    ordinal: 0,
                    image_w: 800,
                    image_h: 600,
                    x0: 5,
                    y0: 5,
                    x1: 60,
                    y1: 30,
                },
            ],
        }
    }

    #[test]
    fn roundtrip_preserves_every_box() {
        let block = sample();
        assert_eq!(decode(&encode(&block)).expect("decoded"), block);
    }

    #[test]
    fn empty_block_roundtrips_to_empty() {
        let block = OcrBboxBlock::default();
        let decoded = decode(&encode(&block)).expect("decoded");
        assert!(decoded.is_empty());
        assert!(!decoded.truncated);
    }

    #[test]
    fn truncated_flag_survives_a_roundtrip() {
        let block = OcrBboxBlock {
            truncated: true,
            boxes: sample().boxes,
        };
        assert!(decode(&encode(&block)).expect("decoded").truncated);
    }

    #[test]
    fn for_segment_returns_only_that_segments_lines() {
        let decoded = decode(&encode(&sample())).expect("decoded");
        let lines = decoded.for_segment(7);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|box_| box_.seg_id == 7));
        assert!(decoded.for_segment(11).is_empty());
    }

    #[test]
    fn unknown_image_size_is_dropped() {
        let block = OcrBboxBlock {
            truncated: false,
            boxes: vec![OcrBox {
                seg_id: 1,
                ordinal: 0,
                image_w: 0,
                image_h: 100,
                x0: 0,
                y0: 0,
                x1: 10,
                y1: 10,
            }],
        };
        assert!(decode(&encode(&block)).expect("decoded").is_empty());
    }

    #[test]
    fn empty_span_is_dropped() {
        let block = OcrBboxBlock {
            truncated: false,
            boxes: vec![OcrBox {
                seg_id: 1,
                ordinal: 0,
                image_w: 100,
                image_h: 100,
                x0: 50,
                y0: 10,
                x1: 50,
                y1: 10,
            }],
        };
        assert!(decode(&encode(&block)).expect("decoded").is_empty());
    }

    #[test]
    fn corners_outside_the_image_are_clamped_not_dropped() {
        let block = OcrBboxBlock {
            truncated: false,
            boxes: vec![OcrBox {
                seg_id: 1,
                ordinal: 0,
                image_w: 100,
                image_h: 100,
                x0: -4,
                y0: -4,
                x1: 400,
                y1: 400,
            }],
        };
        let decoded = decode(&encode(&block)).expect("decoded");
        assert_eq!(decoded.boxes.len(), 1);
        assert_eq!(
            (
                decoded.boxes[0].x0,
                decoded.boxes[0].y0,
                decoded.boxes[0].x1,
                decoded.boxes[0].y1
            ),
            (0, 0, 100, 100)
        );
    }

    #[test]
    fn per_segment_cap_truncates_and_flags() {
        let boxes = (0..(MAX_LINES_PER_SEGMENT + 25))
            .map(|i| OcrBox {
                seg_id: 3,
                ordinal: u16::try_from(i).expect("ordinal"),
                image_w: 1000,
                image_h: 1000,
                x0: 0,
                y0: i32::try_from(i).expect("y"),
                x1: 10,
                y1: i32::try_from(i).expect("y") + 1,
            })
            .collect();
        let block = OcrBboxBlock {
            truncated: false,
            boxes,
        };
        let decoded = decode(&encode(&block)).expect("decoded");
        assert_eq!(decoded.boxes.len(), MAX_LINES_PER_SEGMENT);
        assert!(decoded.truncated);
    }

    #[test]
    fn out_of_range_and_duplicate_ordinals_are_dropped_on_encode() {
        let block = OcrBboxBlock {
            truncated: false,
            boxes: vec![
                OcrBox {
                    seg_id: 1,
                    ordinal: 0,
                    image_w: 100,
                    image_h: 100,
                    x0: 0,
                    y0: 0,
                    x1: 10,
                    y1: 10,
                },
                OcrBox {
                    seg_id: 1,
                    ordinal: 0,
                    image_w: 100,
                    image_h: 100,
                    x0: 0,
                    y0: 20,
                    x1: 10,
                    y1: 30,
                },
                OcrBox {
                    seg_id: 1,
                    ordinal: 300,
                    image_w: 100,
                    image_h: 100,
                    x0: 0,
                    y0: 40,
                    x1: 10,
                    y1: 50,
                },
            ],
        };
        let decoded = decode(&encode(&block)).expect("decoded");
        assert_eq!(decoded.boxes.len(), 1);
        assert!(decoded.truncated);
    }

    #[test]
    fn object_cap_truncates_and_flags() {
        let boxes = (0..(MAX_BOXES_PER_OBJECT + 5))
            .map(|i| OcrBox {
                seg_id: u64::try_from(i).expect("seg"),
                ordinal: 0,
                image_w: 100,
                image_h: 100,
                x0: 0,
                y0: 0,
                x1: 10,
                y1: 10,
            })
            .collect();
        let block = OcrBboxBlock {
            truncated: false,
            boxes,
        };
        let decoded = decode(&encode(&block)).expect("decoded");
        assert_eq!(decoded.boxes.len(), MAX_BOXES_PER_OBJECT);
        assert!(decoded.truncated);
    }

    #[test]
    fn encoded_block_never_exceeds_the_hard_cap() {
        let boxes = (0..(MAX_BOXES_PER_OBJECT + 5))
            .map(|i| OcrBox {
                seg_id: u64::try_from(i).expect("seg"),
                ordinal: 0,
                image_w: 40_000,
                image_h: 40_000,
                x0: 0,
                y0: 0,
                x1: 39_999,
                y1: 39_999,
            })
            .collect();
        let bytes = encode(&OcrBboxBlock {
            truncated: false,
            boxes,
        });
        assert!(bytes.len() <= MAX_BLOCK_BYTES);
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut bytes = encode(&sample());
        bytes[0] = b'X';
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn bad_version_is_rejected() {
        let mut bytes = encode(&sample());
        bytes[4] = 9;
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn truncated_block_is_rejected() {
        let bytes = encode(&sample());
        for cut in [0usize, 4, 7, bytes.len() - 1] {
            assert!(decode(&bytes[..cut]).is_err(), "cut {cut}");
        }
    }

    #[test]
    fn trailing_bytes_are_rejected() {
        let mut bytes = encode(&sample());
        bytes.push(0);
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn oversize_block_is_rejected_before_parsing() {
        assert!(decode(&vec![0u8; MAX_BLOCK_BYTES + 1]).is_err());
    }

    #[test]
    fn count_over_cap_is_rejected() {
        let mut bytes = encode(&sample());
        let over = u16::try_from(MAX_BOXES_PER_OBJECT + 1).expect("count");
        bytes[6..8].copy_from_slice(&over.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn zero_image_size_entry_is_rejected() {
        let mut bytes = encode(&sample());
        bytes[HEADER_BYTES + 10..HEADER_BYTES + 14].copy_from_slice(&0u32.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn inverted_box_is_rejected() {
        let mut bytes = encode(&sample());
        let at = HEADER_BYTES + 18;
        bytes[at..at + 4].copy_from_slice(&300i32.to_le_bytes());
        bytes[at + 8..at + 12].copy_from_slice(&10i32.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn negative_corner_is_rejected() {
        let mut bytes = encode(&sample());
        let at = HEADER_BYTES + 22;
        bytes[at..at + 4].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn corner_past_the_image_is_rejected() {
        let mut bytes = encode(&sample());
        let at = HEADER_BYTES + 30;
        bytes[at..at + 4].copy_from_slice(&(1700i32).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn ordinal_over_cap_is_rejected() {
        let mut bytes = encode(&sample());
        let at = HEADER_BYTES + 8;
        bytes[at..at + 2].copy_from_slice(
            &u16::try_from(MAX_LINES_PER_SEGMENT)
                .expect("ordinal")
                .to_le_bytes(),
        );
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn duplicate_line_is_rejected() {
        let mut bytes = encode(&sample());
        let second_ordinal = HEADER_BYTES + ENTRY_BYTES + 8;
        bytes[second_ordinal..second_ordinal + 2].copy_from_slice(&0u16.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn quantize_clamps_and_never_saturates_on_nan() {
        assert_eq!(quantize(f32::NAN, 100), 0);
        assert_eq!(quantize(f32::INFINITY, 100), 0);
        assert_eq!(quantize(-3.4, 100), 0);
        assert_eq!(quantize(12.6, 100), 13);
        assert_eq!(quantize(140.0, 100), 100);
        assert_eq!(quantize(0.0, 0), 0);
        // Large frames take the f64 path and stay exact at the ceiling.
        assert_eq!(quantize(4095.4, 4096), 4095);
        assert_eq!(quantize(4096.0, 4096), 4096);
        assert_eq!(quantize(1e9, u32::MAX), 1_000_000_000);
    }

    fn normalized_box() -> impl Strategy<Value = OcrBox> {
        (
            0u64..4,
            0u16..u16::try_from(MAX_LINES_PER_SEGMENT).expect("fits in u16"),
            1u32..5000,
            1u32..5000,
            0f32..1f32,
            0f32..1f32,
        )
            .prop_map(|(seg_id, ordinal, image_w, image_h, fx, fy)| {
                let width = i32::try_from(image_w).unwrap_or(1);
                let height = i32::try_from(image_h).unwrap_or(1);
                let x0 = ((fx * f32::from(u16::MAX)).round() as i32).clamp(0, width - 1);
                let y0 = ((fy * f32::from(u16::MAX)).round() as i32).clamp(0, height - 1);
                OcrBox {
                    seg_id,
                    ordinal,
                    image_w,
                    image_h,
                    x0,
                    y0,
                    x1: width,
                    y1: height,
                }
            })
    }

    proptest! {
        #[test]
        fn encode_decode_is_stable_for_normalized_blocks(
            boxes in prop::collection::vec(normalized_box(), 0..40),
        ) {
            // Duplicate (seg_id, ordinal) pairs are rejected by the decoder, so
            // the generator is de-duplicated the same way the indexer does it.
            let mut seen = HashMap::new();
            let unique: Vec<OcrBox> = boxes
                .into_iter()
                .filter(|box_| seen.insert((box_.seg_id, box_.ordinal), ()).is_none())
                .collect();
            let block = OcrBboxBlock { truncated: false, boxes: unique.clone() };
            let decoded = decode(&encode(&block)).expect("decoded");
            prop_assert_eq!(decoded.boxes, unique);
            prop_assert!(!decoded.truncated);
        }

        #[test]
        fn decode_never_panics_on_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
            let _ = decode(&bytes);
        }
    }
}
