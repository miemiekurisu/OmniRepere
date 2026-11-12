//! Per-file segment byte-range sidecar (PR-4): maps every indexed content
//! segment id to the byte window its text occupies inside the object's
//! joined TextStore body. Query-time preview can then read exactly one
//! segment instead of re-parsing the file or returning the body prefix.
//!
//! Format (versioned, little-endian, hard caps everywhere):
//!
//! ```text
//! magic "PSGM" (4) | version u8 (1) | body_len u64 | count u32
//! per entry: seg_id u64 | ordinal u32 | offset u64 | len u32
//!            | label_len u16 | label bytes (UTF-8)
//! ```
//!
//! A corrupt block is an `Err`, never a panic; callers degrade to the
//! reparse/prefix preview path and never fail the IPC frame.

use std::collections::HashSet;
use std::io::{Cursor, Read};

use crate::indexer::MAX_SEGMENTS_PER_FILE;

const MAGIC: &[u8; 4] = b"PSGM";
const VERSION: u8 = 1;
/// Hierarchical labels (page, sheet, section) are bounded at
/// every lane; the codec enforces the same ceiling so a corrupt length can
/// never mint a huge string.
pub const MAX_LABEL_BYTES: usize = 256;
/// Header + worst-case 4096 entries fits comfortably; a corrupt length
/// prefix is rejected before any allocation.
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

/// Decoded map for one object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentMap {
    /// Total joined-body length the offsets refer to.
    pub body_len: u64,
    pub entries: Vec<SegmentEntry>,
}

impl SegmentMap {
    /// Bounded linear lookup: maps hold at most
    /// [`MAX_SEGMENTS_PER_FILE`] entries, so a scan stays trivial.
    #[must_use]
    pub fn find(&self, seg_id: u64) -> Option<&SegmentEntry> {
        self.entries.iter().find(|entry| entry.seg_id == seg_id)
    }
}

/// Encodes one object's map. Entries beyond [`MAX_SEGMENTS_PER_FILE`] are
/// dropped and labels are truncated at a UTF-8 boundary to
/// [`MAX_LABEL_BYTES`]; the encoder therefore always emits a block the
/// decoder accepts (bounded, front-most entries win).
#[must_use]
pub fn encode(map: &SegmentMap) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        map.entries
            .len()
            .saturating_mul(40)
            .saturating_add(17)
            .min(MAX_BLOCK_BYTES),
    );
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&map.body_len.to_le_bytes());
    let count_at = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut count: u32 = 0;
    // Sizing invariant: the entry count and label length are capped below, so
    // the largest emittable block is 4+1+8+4 + MAX_SEGMENTS_PER_FILE *
    // (26 + MAX_LABEL_BYTES) ≈ 1.1 MiB, always inside MAX_BLOCK_BYTES. The
    // decoder still enforces that ceiling on untrusted input.
    for entry in map.entries.iter().take(MAX_SEGMENTS_PER_FILE) {
        let label = clamp_label(&entry.label);
        out.extend_from_slice(&entry.seg_id.to_le_bytes());
        out.extend_from_slice(&entry.ordinal.to_le_bytes());
        out.extend_from_slice(&entry.offset.to_le_bytes());
        out.extend_from_slice(&entry.len.to_le_bytes());
        out.extend_from_slice(&u16::try_from(label.len()).unwrap_or(u16::MAX).to_le_bytes());
        out.extend_from_slice(label);
        count += 1;
    }
    out[count_at..count_at + 4].copy_from_slice(&count.to_le_bytes());
    out
}

fn clamp_label(label: &str) -> &[u8] {
    let mut end = label.len().min(MAX_LABEL_BYTES);
    while end > 0 && !label.is_char_boundary(end) {
        end -= 1;
    }
    &label.as_bytes()[..end]
}

/// Decodes a segment map. Every shape error is an `Err`; the caller treats
/// it as "no map" and falls back to the bounded reparse / prefix path.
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
    let mut version = [0u8; 1];
    cur.read_exact(&mut version)
        .map_err(|_| "truncated segment map".to_owned())?;
    if version[0] != VERSION {
        return Err(format!("segment map unsupported version {}", version[0]));
    }
    let body_len = read_u64(&mut cur)?;
    let count = read_u32(&mut cur)?;
    if count as usize > MAX_SEGMENTS_PER_FILE {
        return Err(format!("segment map count {count} exceeds cap"));
    }
    let mut entries = Vec::with_capacity(count as usize);
    let mut seen: HashSet<u64> = HashSet::with_capacity(count as usize);
    let mut prev_end: u64 = 0;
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
        entries.push(SegmentEntry {
            seg_id,
            ordinal,
            offset,
            len,
            label,
        });
    }
    Ok(SegmentMap { body_len, entries })
}

fn read_u32(cur: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated segment map".to_owned())?;
    Ok(u32::from_le_bytes(buf))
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
        }
    }

    #[test]
    fn encode_decode_round_trips() {
        let map = sample();
        assert_eq!(decode(&encode(&map)), Ok(map));
    }

    #[test]
    fn empty_map_round_trips() {
        let map = SegmentMap {
            body_len: 0,
            entries: Vec::new(),
        };
        assert_eq!(decode(&encode(&map)), Ok(map));
    }

    #[test]
    fn worst_case_block_stays_inside_the_decoder_ceiling() {
        // 4096 entries with a full-length label is the largest block `encode`
        // can emit; if it ever exceeded MAX_BLOCK_BYTES the decoder would
        // reject our own output, so this guards the sizing invariant.
        let entries: Vec<SegmentEntry> = (0..MAX_SEGMENTS_PER_FILE as u64)
            .map(|seg_id| SegmentEntry {
                seg_id,
                ordinal: seg_id as u32,
                offset: seg_id * 1_000,
                len: 1_000,
                label: "段".repeat(MAX_LABEL_BYTES),
            })
            .collect();
        let map = SegmentMap {
            body_len: MAX_SEGMENTS_PER_FILE as u64 * 1_000,
            entries,
        };
        let block = encode(&map);
        assert!(block.len() <= MAX_BLOCK_BYTES);
        let decoded = decode(&block).expect("decoder accepts our own worst case");
        assert_eq!(decoded.entries.len(), MAX_SEGMENTS_PER_FILE);
    }

    #[test]
    fn find_is_by_segment_id() {
        let map = sample();
        assert_eq!(map.find(9).map(|entry| entry.offset), Some(6));
        assert!(map.find(8).is_none());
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
        };
        let decoded = decode(&encode(&map)).expect("decoded");
        assert!(decoded.entries[0].label.len() <= MAX_LABEL_BYTES);
        assert!(decoded.entries[0].label.chars().all(|ch| ch == '段'));
    }

    #[test]
    fn entry_count_is_capped() {
        let entries = (0..(MAX_SEGMENTS_PER_FILE + 10))
            .map(|i| SegmentEntry {
                seg_id: i as u64,
                ordinal: (i % MAX_SEGMENTS_PER_FILE) as u32,
                offset: 0,
                len: 0,
                label: String::new(),
            })
            .collect();
        let map = SegmentMap {
            body_len: 0,
            entries,
        };
        assert_eq!(
            decode(&encode(&map)).unwrap().entries.len(),
            MAX_SEGMENTS_PER_FILE
        );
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
        for cut in [0usize, 4, 5, 13, bytes.len() - 1] {
            assert!(decode(&bytes[..cut]).is_err(), "cut {cut}");
        }
    }

    #[test]
    fn truncated_entry_fields_are_rejected() {
        let bytes = encode(&sample());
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
    fn invalid_utf8_label_is_rejected() {
        let mut bytes = encode(&sample());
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
        let mut bytes = encode(&sample());
        bytes[13..17]
            .copy_from_slice(&(u32::try_from(MAX_SEGMENTS_PER_FILE + 1).unwrap()).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn range_past_body_is_rejected() {
        let mut bytes = encode(&sample());
        // Second entry's offset lives after the 17-byte header and the
        // 26-byte first entry; point it past body_len instead of rewriting
        // the whole block.
        let first = 17 + 8 + 4 + 8 + 4 + 2 + 6;
        bytes[first + 12..first + 20].copy_from_slice(&13u64.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn overlapping_or_unordered_ranges_are_rejected() {
        let mut bytes = encode(&sample());
        let first = 17 + 8 + 4 + 8 + 4 + 2 + 6;
        bytes[first + 12..first + 20].copy_from_slice(&1u64.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn duplicate_seg_ids_are_rejected() {
        let mut bytes = encode(&sample());
        let first = 17 + 8 + 4 + 8 + 4 + 2 + 6;
        bytes[first..first + 8].copy_from_slice(&7u64.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn ordinal_over_cap_is_rejected() {
        let mut bytes = encode(&sample());
        bytes[17 + 8..17 + 12]
            .copy_from_slice(&(u32::try_from(MAX_SEGMENTS_PER_FILE).unwrap()).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn label_over_cap_is_rejected() {
        let mut bytes = encode(&sample());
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
        };
        assert!(decode(&encode(&map)).is_err());
    }
}
