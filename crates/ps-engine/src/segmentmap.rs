//! Per-file segment byte-range sidecar (PR-4): maps every indexed content
//! segment id to the byte window its text occupies inside the object's
//! joined TextStore body. Query-time preview can then read exactly one
//! segment instead of re-parsing the file or returning the body prefix.
//!
//! PR-5.2 adds an optional source-pixel geometry overlay per entry so a
//! photo / scanned-PDF OCR hit can highlight the matched lines without
//! re-running OCR. Only lanes that measured their geometry carry one; every
//! other file keeps the version-1 block, so old readers stay compatible and
//! text-only files pay no overlay bytes.
//!
//! Format (versioned, little-endian, hard caps everywhere):
//!
//! ```text
//! magic "PSGM" (4) | version u8 | body_len u64 | count u32
//! v1 entry: seg_id u64 | ordinal u32 | offset u64 | len u32
//!           | label_len u16 | label bytes (UTF-8)
//! v2 entry: v1 entry | has_geometry u8
//!           | [image_w u32 | image_h u32 | line_count u16
//!              | line_count * (x0 i32 | y0 i32 | x1 i32 | y1 i32)]
//! ```
//!
//! `encode` never emits a block its own decoder rejects: labels are clamped
//! on a UTF-8 boundary, box counts are budgeted per object, and invalid
//! boxes degrade the entry to text-only. A corrupt block is an `Err`, never
//! a panic; callers degrade to the reparse/prefix preview path and never
//! fail the IPC frame.

use std::collections::HashSet;
use std::io::{Cursor, Read};

use crate::indexer::MAX_SEGMENTS_PER_FILE;

const MAGIC: &[u8; 4] = b"PSGM";
/// Entries only: the PR-4 block every stored map already uses.
const VERSION_TEXT: u8 = 1;
/// Adds the optional per-entry geometry overlay (PR-5.2).
const VERSION_GEOMETRY: u8 = 2;
/// Hierarchical labels (page, sheet, section) are bounded at
/// every lane; the codec enforces the same ceiling so a corrupt length can
/// never mint a huge string.
pub const MAX_LABEL_BYTES: usize = 256;
/// Mirrors [`crate::ocrbbox`]: one segment never carries more lines than a
/// single OCR text block may.
pub const MAX_LINES_PER_SEGMENT: usize = 200;
/// Whole-object box budget: a corrupt block cannot ask for more rectangles
/// than one preview frame could ever highlight.
pub const MAX_BOXES_PER_OBJECT: usize = 1500;
/// Decoded image side ceiling. Real photos stay far below this; the cap
/// exists so a corrupt `u32` cannot define an unbounded coordinate space.
pub const MAX_IMAGE_SIDE: u32 = 65_535;
/// Header + worst-case 4096 entries with full labels and the whole box
/// budget fit comfortably; a corrupt length prefix is rejected before any
/// allocation.
pub const MAX_BLOCK_BYTES: usize = 2 * 1024 * 1024;

/// One indexed segment's location inside the joined body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentEntry {
    /// `segment_id` as indexed.
    pub seg_id: u64,
    /// 0-based position in the lane order.
    pub ordinal: u32,
    /// Byte offset of the segment text in the joined body.
    pub offset: u64,
    /// Segment text length in bytes (the `\n` separator is not included).
    pub len: u32,
    /// Hierarchical label (page or sheet marker), empty for flat lanes.
    pub label: String,
}

/// One source-pixel line rectangle (PR-5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentLineBox {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// Geometry of one OCR segment: the decoded image size the boxes were
/// measured in plus the rectangles of the segment's lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentGeometry {
    pub image_w: u32,
    pub image_h: u32,
    pub lines: Vec<SegmentLineBox>,
}

/// Decoded map for one object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentMap {
    /// Total joined-body length the offsets refer to.
    pub body_len: u64,
    pub entries: Vec<SegmentEntry>,
    /// Parallel to `entries`: the overlay of the entry at the same index,
    /// or `None` for a text-only entry.
    pub geometry: Vec<Option<SegmentGeometry>>,
}

impl SegmentMap {
    /// Bounded linear lookup: maps hold at most
    /// [`MAX_SEGMENTS_PER_FILE`] entries, so a scan stays trivial.
    #[must_use]
    pub fn find(&self, seg_id: u64) -> Option<&SegmentEntry> {
        self.entries.iter().find(|entry| entry.seg_id == seg_id)
    }

    /// Overlay of `seg_id`, or `None` when the entry has no geometry.
    #[must_use]
    pub fn find_geometry(&self, seg_id: u64) -> Option<&SegmentGeometry> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.seg_id == seg_id)?;
        self.geometry.get(index).and_then(Option::as_ref)
    }
}

/// Encodes one object's map. Entries beyond [`MAX_SEGMENTS_PER_FILE`] are
/// dropped and labels are truncated at a UTF-8 boundary to
/// [`MAX_LABEL_BYTES`]; the encoder therefore always emits a block the
/// decoder accepts (bounded, front-most entries win).
///
/// Returns `None` only when the caller declared a geometry vector that is
/// not parallel to `entries` — writing that block would produce one the
/// decoder must reject, so it is refused instead.
#[must_use]
pub fn encode(map: &SegmentMap) -> Option<Vec<u8>> {
    if map.geometry.len() != map.entries.len() {
        return None;
    }
    let keep = map.entries.len().min(MAX_SEGMENTS_PER_FILE);
    let entries = &map.entries[..keep];
    let geometry = &map.geometry[..keep];
    let version = if geometry.iter().any(Option::is_some) {
        VERSION_GEOMETRY
    } else {
        VERSION_TEXT
    };
    let mut out = Vec::with_capacity(
        17usize
            .saturating_add(keep.saturating_mul(26 + MAX_LABEL_BYTES + 13))
            .saturating_add(MAX_BOXES_PER_OBJECT.saturating_mul(16))
            .min(MAX_BLOCK_BYTES),
    );
    out.extend_from_slice(MAGIC);
    out.push(version);
    out.extend_from_slice(&map.body_len.to_le_bytes());
    let count_at = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut count: u32 = 0;
    let mut box_budget = MAX_BOXES_PER_OBJECT;
    // Sizing invariant: the entry count, label length and box budget are all
    // capped above, so the largest emittable block is
    //   header 17 + 4096 * (26 + 256 + 1) + 1500 * (12 + 16) ~= 1.21 MiB,
    // always inside MAX_BLOCK_BYTES. The decoder still enforces the ceiling
    // on untrusted input.
    for (entry, geometry) in entries.iter().zip(geometry.iter()) {
        let label = clamp_label(&entry.label);
        out.extend_from_slice(&entry.seg_id.to_le_bytes());
        out.extend_from_slice(&entry.ordinal.to_le_bytes());
        out.extend_from_slice(&entry.offset.to_le_bytes());
        out.extend_from_slice(&entry.len.to_le_bytes());
        out.extend_from_slice(&u16::try_from(label.len()).unwrap_or(u16::MAX).to_le_bytes());
        out.extend_from_slice(label);
        if version == VERSION_GEOMETRY {
            match geometry
                .as_ref()
                .and_then(|block| sanitize_geometry(block, box_budget))
            {
                Some(block) => {
                    out.push(1);
                    out.extend_from_slice(&block.image_w.to_le_bytes());
                    out.extend_from_slice(&block.image_h.to_le_bytes());
                    let line_count = u16::try_from(block.lines.len()).unwrap_or(u16::MAX);
                    out.extend_from_slice(&line_count.to_le_bytes());
                    for line in &block.lines {
                        out.extend_from_slice(&line.x0.to_le_bytes());
                        out.extend_from_slice(&line.y0.to_le_bytes());
                        out.extend_from_slice(&line.x1.to_le_bytes());
                        out.extend_from_slice(&line.y1.to_le_bytes());
                    }
                    box_budget -= block.lines.len();
                }
                None => out.push(0),
            }
        }
        count += 1;
    }
    out[count_at..count_at + 4].copy_from_slice(&count.to_le_bytes());
    Some(out)
}

/// Drops boxes the decoder would reject and enforces the per-segment and
/// per-object line budgets. A block that loses every box degrades to
/// text-only instead of failing the whole map.
fn sanitize_geometry(geometry: &SegmentGeometry, box_budget: usize) -> Option<SegmentGeometry> {
    if geometry.image_w == 0
        || geometry.image_h == 0
        || geometry.image_w > MAX_IMAGE_SIDE
        || geometry.image_h > MAX_IMAGE_SIDE
    {
        return None;
    }
    let max_lines = geometry
        .lines
        .len()
        .min(MAX_LINES_PER_SEGMENT)
        .min(box_budget);
    let mut lines = Vec::with_capacity(max_lines);
    lines.extend(
        geometry
            .lines
            .iter()
            .filter(|line| {
                line.x0 >= 0
                    && line.y0 >= 0
                    && line.x1 >= line.x0
                    && line.y1 >= line.y0
                    && i64::from(line.x1) <= i64::from(geometry.image_w)
                    && i64::from(line.y1) <= i64::from(geometry.image_h)
            })
            .take(max_lines)
            .copied(),
    );
    if lines.is_empty() {
        return None;
    }
    Some(SegmentGeometry {
        image_w: geometry.image_w,
        image_h: geometry.image_h,
        lines,
    })
}

fn clamp_label(label: &str) -> &[u8] {
    let mut end = label.len().min(MAX_LABEL_BYTES);
    while end > 0 && !label.is_char_boundary(end) {
        end -= 1;
    }
    &label.as_bytes()[..end]
}

/// Decodes a v1 or v2 segment map. Every shape error is an `Err`; the
/// caller treats it as "no map" and falls back to the bounded reparse /
/// prefix path. A v1 block decodes with a parallel all-`None` geometry, so
/// maps written before PR-5.2 keep serving text previews unchanged.
pub fn decode(bytes: &[u8]) -> Result<SegmentMap, String> {
    if bytes.len() > MAX_BLOCK_BYTES {
        return Err("segment map exceeds hard cap".to_owned());
    }
    let mut cur = Cursor::new(bytes);
    let mut magic = [0u8; 4];
    cur.read_exact(&mut magic)
        .map_err(|_| "truncated segment map".to_owned())?;
    if &magic != MAGIC {
        return Err("segment map bad magic".to_owned());
    }
    let version = read_u8(&mut cur)?;
    if version != VERSION_TEXT && version != VERSION_GEOMETRY {
        return Err(format!("segment map unsupported version {version}"));
    }
    let body_len = read_u64(&mut cur)?;
    let count = read_u32(&mut cur)?;
    if count as usize > MAX_SEGMENTS_PER_FILE {
        return Err(format!("segment map count {count} exceeds cap"));
    }
    let mut entries = Vec::with_capacity(count as usize);
    let mut geometry = Vec::with_capacity(count as usize);
    let mut seen: HashSet<u64> = HashSet::with_capacity(count as usize);
    let mut prev_end: u64 = 0;
    let mut total_boxes: usize = 0;
    for _ in 0..count {
        let seg_id = read_u64(&mut cur)?;
        let ordinal = read_u32(&mut cur)?;
        let offset = read_u64(&mut cur)?;
        let len = read_u32(&mut cur)?;
        let label = read_label(&mut cur)?;
        if ordinal as usize >= MAX_SEGMENTS_PER_FILE {
            return Err(format!("segment map ordinal {ordinal} exceeds cap"));
        }
        let end = offset
            .checked_add(u64::from(len))
            .ok_or_else(|| "segment map range overflow".to_owned())?;
        if end > body_len {
            return Err(format!(
                "segment map range {offset}..{end} past body length {body_len}"
            ));
        }
        if offset < prev_end {
            return Err("segment map ranges overlap or are unordered".to_owned());
        }
        prev_end = end;
        if !seen.insert(seg_id) {
            return Err(format!("segment map duplicate seg id {seg_id}"));
        }
        let overlay = if version == VERSION_GEOMETRY {
            match read_u8(&mut cur)? {
                0 => None,
                1 => Some(read_geometry(&mut cur, &mut total_boxes)?),
                flag => return Err(format!("segment map geometry flag {flag} invalid")),
            }
        } else {
            None
        };
        entries.push(SegmentEntry {
            seg_id,
            ordinal,
            offset,
            len,
            label,
        });
        geometry.push(overlay);
    }
    if cur.position() != bytes.len() as u64 {
        return Err("segment map has trailing bytes".to_owned());
    }
    Ok(SegmentMap {
        body_len,
        entries,
        geometry,
    })
}

fn read_geometry(
    cur: &mut Cursor<&[u8]>,
    total_boxes: &mut usize,
) -> Result<SegmentGeometry, String> {
    let image_w = read_u32(cur)?;
    let image_h = read_u32(cur)?;
    if image_w == 0 || image_h == 0 || image_w > MAX_IMAGE_SIDE || image_h > MAX_IMAGE_SIDE {
        return Err(format!(
            "segment map image {image_w}x{image_h} outside 1..={MAX_IMAGE_SIDE}"
        ));
    }
    let mut buf = [0u8; 2];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated segment map".to_owned())?;
    let count = usize::from(u16::from_le_bytes(buf));
    if count > MAX_LINES_PER_SEGMENT {
        return Err(format!("segment map line count {count} exceeds cap"));
    }
    if total_boxes.saturating_add(count) > MAX_BOXES_PER_OBJECT {
        return Err(format!(
            "segment map object box count exceeds {MAX_BOXES_PER_OBJECT}"
        ));
    }
    let mut lines = Vec::with_capacity(count);
    for _ in 0..count {
        let x0 = read_i32(cur)?;
        let y0 = read_i32(cur)?;
        let x1 = read_i32(cur)?;
        let y1 = read_i32(cur)?;
        if x0 < 0 || y0 < 0 || x1 < x0 || y1 < y0 {
            return Err(format!("segment map box {x0},{y0},{x1},{y1} is inverted"));
        }
        if i64::from(x1) > i64::from(image_w) || i64::from(y1) > i64::from(image_h) {
            return Err(format!(
                "segment map box {x0},{y0},{x1},{y1} outside {image_w}x{image_h}"
            ));
        }
        lines.push(SegmentLineBox { x0, y0, x1, y1 });
    }
    *total_boxes += count;
    Ok(SegmentGeometry {
        image_w,
        image_h,
        lines,
    })
}

fn read_u8(cur: &mut Cursor<&[u8]>) -> Result<u8, String> {
    let mut buf = [0u8; 1];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated segment map".to_owned())?;
    Ok(buf[0])
}

fn read_u32(cur: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated segment map".to_owned())?;
    Ok(u32::from_le_bytes(buf))
}

fn read_i32(cur: &mut Cursor<&[u8]>) -> Result<i32, String> {
    let mut buf = [0u8; 4];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated segment map".to_owned())?;
    Ok(i32::from_le_bytes(buf))
}

fn read_u64(cur: &mut Cursor<&[u8]>) -> Result<u64, String> {
    let mut buf = [0u8; 8];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated segment map".to_owned())?;
    Ok(u64::from_le_bytes(buf))
}

fn read_label(cur: &mut Cursor<&[u8]>) -> Result<String, String> {
    let mut buf = [0u8; 2];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated segment map".to_owned())?;
    let len = usize::from(u16::from_le_bytes(buf));
    if len > MAX_LABEL_BYTES {
        return Err(format!("segment map label length {len} exceeds cap"));
    }
    let mut bytes = vec![0u8; len];
    cur.read_exact(&mut bytes)
        .map_err(|_| "truncated segment map".to_owned())?;
    String::from_utf8(bytes).map_err(|_| "segment map label is not UTF-8".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    type RawGeometry = Option<(u32, u32, Vec<SegmentLineBox>)>;
    type RawEntry<'a> = (u64, u32, u64, u32, &'a str, RawGeometry);

    fn sample() -> SegmentMap {
        SegmentMap {
            body_len: 13,
            entries: vec![
                SegmentEntry {
                    seg_id: 7,
                    ordinal: 0,
                    offset: 0,
                    len: 5,
                    label: "page-1".to_owned(),
                },
                SegmentEntry {
                    seg_id: 9,
                    ordinal: 1,
                    offset: 6,
                    len: 6,
                    label: String::new(),
                },
            ],
            geometry: vec![None, None],
        }
    }

    fn sample_with_geometry() -> SegmentMap {
        let mut map = sample();
        map.geometry[0] = Some(SegmentGeometry {
            image_w: 640,
            image_h: 480,
            lines: vec![
                SegmentLineBox {
                    x0: 10,
                    y0: 20,
                    x1: 100,
                    y1: 40,
                },
                SegmentLineBox {
                    x0: 5,
                    y0: 40,
                    x1: 300,
                    y1: 60,
                },
            ],
        });
        map
    }

    /// Byte offset of the first v2 entry's geometry flag: header (17) plus
    /// the entry's fixed body (26) and `page-1` label (6).
    const FIRST_FLAG_AT: usize = 17 + 26 + 6;

    fn raw_v2_block(body_len: u64, entries: &[RawEntry<'_>]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(VERSION_GEOMETRY);
        out.extend_from_slice(&body_len.to_le_bytes());
        out.extend_from_slice(
            &u32::try_from(entries.len())
                .expect("test block fits u32")
                .to_le_bytes(),
        );
        for (seg_id, ordinal, offset, len, label, geometry) in entries {
            out.extend_from_slice(&seg_id.to_le_bytes());
            out.extend_from_slice(&ordinal.to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            let label = label.as_bytes();
            out.extend_from_slice(
                &u16::try_from(label.len())
                    .expect("test label fits u16")
                    .to_le_bytes(),
            );
            out.extend_from_slice(label);
            match geometry {
                Some((image_w, image_h, lines)) => {
                    out.push(1);
                    out.extend_from_slice(&image_w.to_le_bytes());
                    out.extend_from_slice(&image_h.to_le_bytes());
                    out.extend_from_slice(
                        &u16::try_from(lines.len())
                            .expect("test line count fits u16")
                            .to_le_bytes(),
                    );
                    for line in lines {
                        for value in [line.x0, line.y0, line.x1, line.y1] {
                            out.extend_from_slice(&value.to_le_bytes());
                        }
                    }
                }
                None => out.push(0),
            }
        }
        out
    }

    fn full_lines(count: usize) -> Vec<SegmentLineBox> {
        (0..count)
            .map(|index| SegmentLineBox {
                x0: 0,
                y0: i32::try_from(index).expect("test index fits i32"),
                x1: 10,
                y1: i32::try_from(index + 1).expect("test index fits i32"),
            })
            .collect()
    }

    #[test]
    fn text_only_map_round_trips_as_version_one() {
        let map = sample();
        let block = encode(&map).expect("parallel geometry");
        assert_eq!(block[4], VERSION_TEXT);
        assert_eq!(decode(&block), Ok(map));
    }

    #[test]
    fn geometry_map_round_trips_as_version_two() {
        let map = sample_with_geometry();
        let block = encode(&map).expect("parallel geometry");
        assert_eq!(block[4], VERSION_GEOMETRY);
        assert_eq!(decode(&block), Ok(map));
    }

    #[test]
    fn version_one_block_decodes_with_empty_geometry() {
        let map = sample();
        let decoded = decode(&encode(&map).expect("parallel geometry")).expect("decoded");
        assert_eq!(decoded.geometry, vec![None, None]);
    }

    #[test]
    fn non_parallel_geometry_is_refused() {
        let mut map = sample();
        map.geometry.pop();
        assert_eq!(encode(&map), None);
    }

    #[test]
    fn empty_map_round_trips() {
        let map = SegmentMap {
            body_len: 0,
            entries: Vec::new(),
            geometry: Vec::new(),
        };
        assert_eq!(decode(&encode(&map).expect("parallel geometry")), Ok(map));
    }

    #[test]
    fn worst_case_block_stays_inside_the_decoder_ceiling() {
        // Full labels plus the whole box budget is the largest block
        // `encode` can emit; if it ever exceeded MAX_BLOCK_BYTES the decoder
        // would reject our own output, so this guards the sizing invariant.
        let lines = full_lines(MAX_LINES_PER_SEGMENT);
        let entries: Vec<SegmentEntry> = (0..MAX_SEGMENTS_PER_FILE as u64)
            .map(|seg_id| SegmentEntry {
                seg_id,
                ordinal: seg_id as u32,
                offset: seg_id * 1_000,
                len: 1_000,
                label: "段".repeat(MAX_LABEL_BYTES),
            })
            .collect();
        let geometry: Vec<Option<SegmentGeometry>> = (0..MAX_SEGMENTS_PER_FILE)
            .map(|_| {
                Some(SegmentGeometry {
                    image_w: MAX_IMAGE_SIDE,
                    image_h: MAX_IMAGE_SIDE,
                    lines: lines.clone(),
                })
            })
            .collect();
        let map = SegmentMap {
            body_len: MAX_SEGMENTS_PER_FILE as u64 * 1_000,
            entries,
            geometry,
        };
        let block = encode(&map).expect("parallel geometry");
        assert!(block.len() <= MAX_BLOCK_BYTES);
        let decoded = decode(&block).expect("decoder accepts our own worst case");
        assert_eq!(decoded.entries.len(), MAX_SEGMENTS_PER_FILE);
        assert_eq!(decoded.geometry.len(), MAX_SEGMENTS_PER_FILE);
        let boxes: usize = decoded
            .geometry
            .iter()
            .flatten()
            .map(|block| block.lines.len())
            .sum();
        assert_eq!(boxes, MAX_BOXES_PER_OBJECT);
    }

    #[test]
    fn find_is_by_segment_id() {
        let map = sample();
        assert_eq!(map.find(9).map(|entry| entry.offset), Some(6));
        assert!(map.find(8).is_none());
    }

    #[test]
    fn find_geometry_is_by_segment_id() {
        let map = sample_with_geometry();
        assert_eq!(
            map.find_geometry(7).map(|geometry| geometry.lines.len()),
            Some(2)
        );
        assert!(map.find_geometry(9).is_none());
        assert!(map.find_geometry(8).is_none());
    }

    #[test]
    fn labels_are_truncated_on_a_char_boundary() {
        let map = SegmentMap {
            body_len: 1,
            entries: vec![SegmentEntry {
                seg_id: 1,
                ordinal: 0,
                offset: 0,
                len: 1,
                label: "段".repeat(200),
            }],
            geometry: vec![None],
        };
        let decoded = decode(&encode(&map).expect("parallel geometry")).expect("decoded");
        assert!(decoded.entries[0].label.len() <= MAX_LABEL_BYTES);
        assert!(decoded.entries[0].label.chars().all(|ch| ch == '段'));
    }

    #[test]
    fn entry_count_is_capped_with_parallel_geometry() {
        let count = MAX_SEGMENTS_PER_FILE + 10;
        let entries = (0..count)
            .map(|i| SegmentEntry {
                seg_id: i as u64,
                ordinal: (i % MAX_SEGMENTS_PER_FILE) as u32,
                offset: 0,
                len: 0,
                label: String::new(),
            })
            .collect();
        let geometry = (0..count)
            .map(|_| {
                Some(SegmentGeometry {
                    image_w: 8,
                    image_h: 8,
                    lines: vec![SegmentLineBox {
                        x0: 0,
                        y0: 0,
                        x1: 4,
                        y1: 4,
                    }],
                })
            })
            .collect();
        let map = SegmentMap {
            body_len: 0,
            entries,
            geometry,
        };
        let decoded = decode(&encode(&map).expect("parallel geometry")).expect("decoded");
        assert_eq!(decoded.entries.len(), MAX_SEGMENTS_PER_FILE);
        assert_eq!(decoded.geometry.len(), MAX_SEGMENTS_PER_FILE);
    }

    #[test]
    fn encoder_drops_boxes_the_decoder_would_reject() {
        let mut map = sample();
        map.geometry[0] = Some(SegmentGeometry {
            image_w: 100,
            image_h: 100,
            lines: vec![
                SegmentLineBox {
                    x0: -1,
                    y0: 0,
                    x1: 10,
                    y1: 10,
                },
                SegmentLineBox {
                    x0: 0,
                    y0: 0,
                    x1: 101,
                    y1: 10,
                },
                SegmentLineBox {
                    x0: 20,
                    y0: 20,
                    x1: 10,
                    y1: 30,
                },
                SegmentLineBox {
                    x0: 1,
                    y0: 1,
                    x1: 9,
                    y1: 9,
                },
            ],
        });
        let decoded = decode(&encode(&map).expect("parallel geometry")).expect("decoded");
        let geometry = decoded.find_geometry(7).expect("kept the valid box");
        assert_eq!(
            geometry.lines,
            vec![SegmentLineBox {
                x0: 1,
                y0: 1,
                x1: 9,
                y1: 9
            }]
        );
    }

    #[test]
    fn encoder_degrades_when_no_box_survives_or_size_is_unknown() {
        for geometry in [
            SegmentGeometry {
                image_w: 0,
                image_h: 10,
                lines: vec![SegmentLineBox {
                    x0: 0,
                    y0: 0,
                    x1: 1,
                    y1: 1,
                }],
            },
            SegmentGeometry {
                image_w: 10,
                image_h: 10,
                lines: vec![SegmentLineBox {
                    x0: 5,
                    y0: 5,
                    x1: 4,
                    y1: 4,
                }],
            },
        ] {
            let mut map = sample();
            map.geometry[0] = Some(geometry);
            let block = encode(&map).expect("parallel geometry");
            assert_eq!(block[4], VERSION_GEOMETRY);
            let decoded = decode(&block).expect("decoded");
            assert!(decoded.find_geometry(7).is_none());
        }
    }

    #[test]
    fn line_budget_is_shared_across_the_object() {
        let lines = full_lines(MAX_LINES_PER_SEGMENT);
        let count = MAX_BOXES_PER_OBJECT / MAX_LINES_PER_SEGMENT + 2;
        let entries = (0..count)
            .map(|i| SegmentEntry {
                seg_id: i as u64,
                ordinal: i as u32,
                offset: 0,
                len: 0,
                label: String::new(),
            })
            .collect();
        let geometry = (0..count)
            .map(|_| {
                Some(SegmentGeometry {
                    image_w: MAX_IMAGE_SIDE,
                    image_h: MAX_IMAGE_SIDE,
                    lines: lines.clone(),
                })
            })
            .collect();
        let map = SegmentMap {
            body_len: 0,
            entries,
            geometry,
        };
        let decoded = decode(&encode(&map).expect("parallel geometry")).expect("decoded");
        let boxes: usize = decoded
            .geometry
            .iter()
            .flatten()
            .map(|block| block.lines.len())
            .sum();
        assert_eq!(boxes, MAX_BOXES_PER_OBJECT);
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        bytes[0] = b'X';
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn bad_version_is_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        bytes[4] = 9;
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn truncated_block_is_rejected() {
        let bytes = encode(&sample()).expect("parallel geometry");
        for cut in [0usize, 4, 5, 13, bytes.len() - 1] {
            assert!(decode(&bytes[..cut]).is_err(), "cut {cut}");
        }
    }

    #[test]
    fn truncated_entry_fields_are_rejected() {
        let bytes = encode(&sample()).expect("parallel geometry");
        // Stop inside every field of the first entry so each
        // `read_u64`/`read_u32`/`read_label` error path is exercised.
        for cut in [
            17 + 1,
            17 + 8 + 1,
            17 + 8 + 4 + 1,
            17 + 8 + 4 + 8 + 1,
            17 + 8 + 4 + 8 + 4 + 1,
            17 + 8 + 4 + 8 + 4 + 2 + 3,
        ] {
            assert!(decode(&bytes[..cut]).is_err(), "cut {cut}");
        }
    }

    #[test]
    fn truncated_geometry_is_rejected() {
        let bytes = encode(&sample_with_geometry()).expect("parallel geometry");
        for cut in [
            FIRST_FLAG_AT + 1,
            FIRST_FLAG_AT + 1 + 4,
            FIRST_FLAG_AT + 1 + 8,
            FIRST_FLAG_AT + 1 + 10,
            FIRST_FLAG_AT + 1 + 10 + 4,
            FIRST_FLAG_AT + 1 + 10 + 16,
        ] {
            assert!(decode(&bytes[..cut]).is_err(), "cut {cut}");
        }
    }

    #[test]
    fn invalid_utf8_label_is_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        // First entry label bytes start after the 17-byte header and the
        // 26-byte fixed entry body.
        bytes[17 + 26] = 0xFF;
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn oversize_block_is_rejected_before_parsing() {
        assert!(decode(&vec![0u8; MAX_BLOCK_BYTES + 1]).is_err());
    }

    #[test]
    fn count_over_cap_is_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        bytes[13..17]
            .copy_from_slice(&(u32::try_from(MAX_SEGMENTS_PER_FILE + 1).unwrap()).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn range_past_body_is_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        // Second entry's offset lives after the 17-byte header and the
        // 26-byte first entry; point it past body_len instead of rewriting
        // the whole block.
        let first = 17 + 8 + 4 + 8 + 4 + 2 + 6;
        bytes[first + 12..first + 20].copy_from_slice(&13u64.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn overlapping_or_unordered_ranges_are_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        let first = 17 + 8 + 4 + 8 + 4 + 2 + 6;
        bytes[first + 12..first + 20].copy_from_slice(&1u64.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn duplicate_seg_ids_are_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        let first = 17 + 8 + 4 + 8 + 4 + 2 + 6;
        bytes[first..first + 8].copy_from_slice(&7u64.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn ordinal_over_cap_is_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        bytes[17 + 8..17 + 12]
            .copy_from_slice(&(u32::try_from(MAX_SEGMENTS_PER_FILE).unwrap()).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn label_over_cap_is_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        // First label length field sits after seg_id/ordinal/offset/len.
        bytes[17 + 24..17 + 26].copy_from_slice(&(u16::MAX).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn range_arithmetic_overflow_is_rejected() {
        let map = SegmentMap {
            body_len: u64::MAX,
            entries: vec![SegmentEntry {
                seg_id: 1,
                ordinal: 0,
                offset: u64::MAX - 1,
                len: 4,
                label: String::new(),
            }],
            geometry: vec![None],
        };
        assert!(decode(&encode(&map).expect("parallel geometry")).is_err());
    }

    #[test]
    fn invalid_geometry_flag_is_rejected() {
        let mut bytes = encode(&sample_with_geometry()).expect("parallel geometry");
        bytes[FIRST_FLAG_AT] = 2;
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn zero_image_side_is_rejected() {
        let mut bytes = encode(&sample_with_geometry()).expect("parallel geometry");
        bytes[FIRST_FLAG_AT + 1..FIRST_FLAG_AT + 5].copy_from_slice(&0u32.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn image_side_over_cap_is_rejected() {
        let mut bytes = encode(&sample_with_geometry()).expect("parallel geometry");
        bytes[FIRST_FLAG_AT + 1..FIRST_FLAG_AT + 5]
            .copy_from_slice(&(MAX_IMAGE_SIDE + 1).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn line_count_over_cap_is_rejected() {
        let bytes = raw_v2_block(
            0,
            &[(
                1,
                0,
                0,
                0,
                "",
                Some((10, 10, full_lines(MAX_LINES_PER_SEGMENT + 1))),
            )],
        );
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn object_box_budget_is_enforced_on_decode() {
        // 8 * 200 = 1600 boxes, one over the object budget.
        let lines = full_lines(MAX_LINES_PER_SEGMENT);
        let entries: Vec<RawEntry<'_>> = (0..8)
            .map(|i| {
                (
                    i as u64,
                    i as u32,
                    0,
                    0,
                    "",
                    Some((MAX_IMAGE_SIDE, MAX_IMAGE_SIDE, lines.clone())),
                )
            })
            .collect();
        let bytes = raw_v2_block(0, &entries);
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn inverted_box_is_rejected() {
        let bytes = raw_v2_block(
            0,
            &[(
                1,
                0,
                0,
                0,
                "",
                Some((
                    10,
                    10,
                    vec![SegmentLineBox {
                        x0: 5,
                        y0: 5,
                        x1: 4,
                        y1: 6,
                    }],
                )),
            )],
        );
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn box_outside_image_is_rejected() {
        let bytes = raw_v2_block(
            0,
            &[(
                1,
                0,
                0,
                0,
                "",
                Some((
                    10,
                    10,
                    vec![SegmentLineBox {
                        x0: 0,
                        y0: 0,
                        x1: 11,
                        y1: 10,
                    }],
                )),
            )],
        );
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn trailing_bytes_are_rejected() {
        let mut bytes = encode(&sample()).expect("parallel geometry");
        bytes.push(0);
        assert!(decode(&bytes).is_err());
    }
}
