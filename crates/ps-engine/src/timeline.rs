//! Bounded per-file media timeline sidecar (doc §40.2/§40.3): for each
//! video/audio object one compact binary block maps content-segment ids to
//! their scene start seconds + labels + bounded text. Written at index time
//! next to the TextStore body; read at query time to surface "最佳命中
//! hh:mm:ss" and the expandable matched-scene list. Old files without a
//! block degrade honestly (no timeline line), and a corrupt block degrades
//! to `None` — never a panic, never a query failure.

use std::io::{Cursor, Read};

/// One timed content segment (subtitle scene or ASR window).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineRow {
    /// The content-doc id this row annotates (`seg_doc_id(parent, seg_no)`).
    pub seg_id: u64,
    /// Scene start second inside the media timeline.
    pub start_s: u32,
    /// Hierarchical label (`scene-3`) or empty for flat ASR windows.
    pub label: String,
    /// Bounded scene text (subtitle dialogue / ASR transcript window).
    pub text: String,
}

/// Per-file cap: the block can never carry more rows than the segment cap
/// (each row is one segment), so `MAX_ROWS` keeps the decoder's allocation
/// bounded even for a corrupt length prefix.
pub const MAX_ROWS: usize = 4_096;
/// Cap per text field: subtitle/ASR window text is bounded at the lane
/// already; the codec enforces the same ceiling so a corrupt length can
/// never mint a huge string.
pub const MAX_TEXT_BYTES: usize = 4_096;
/// Hard cap for the whole encoded block (rows × worst-case row), used to
/// reject an absurd length prefix before allocating. Sized so a real
/// two-hour movie's subtitle scenes (≈150 scenes × ≈500 chars of dialogue
/// text) fit intact; the encoder also truncates rows to this byte budget,
/// so `decode(encode(rows))` always succeeds.
pub const MAX_BLOCK_BYTES: usize = 1024 * 1024;

/// Encodes one media object's timeline block. `rows.len()` is capped by
/// [`MAX_ROWS`] and the encoded size by [`MAX_BLOCK_BYTES`]; oversize text
/// fields are truncated to [`MAX_TEXT_BYTES`]. The lane caps segments
/// anyway; the byte-budget truncation keeps the invariant
/// `decode(encode(rows))` always succeeds (front-most rows win).
#[must_use]
pub fn encode(rows: &[TimelineRow]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len().saturating_mul(48).min(MAX_BLOCK_BYTES));
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut count: u32 = 0;
    for row in rows.iter().take(MAX_ROWS) {
        let label = row.label.as_bytes();
        let text = row.text.as_bytes();
        let label_len = label.len().min(MAX_TEXT_BYTES);
        let text_len = text.len().min(MAX_TEXT_BYTES);
        let needed = 8 + 4 + 2 + label_len + 2 + text_len;
        if out.len().saturating_add(needed) > MAX_BLOCK_BYTES {
            break;
        }
        out.extend_from_slice(&row.seg_id.to_le_bytes());
        out.extend_from_slice(&row.start_s.to_le_bytes());
        out.extend_from_slice(&(label_len as u16).to_le_bytes());
        out.extend_from_slice(&label[..label_len]);
        out.extend_from_slice(&(text_len as u16).to_le_bytes());
        out.extend_from_slice(&text[..text_len]);
        count += 1;
    }
    out[..4].copy_from_slice(&count.to_le_bytes());
    out
}

/// Decodes a timeline block; `Err` on any corrupt shape (bad length prefix,
/// truncated payload, oversized field). The caller degrades to `None`.
pub fn decode(bytes: &[u8]) -> Result<Vec<TimelineRow>, String> {
    if bytes.len() > MAX_BLOCK_BYTES {
        return Err("timeline block exceeds hard cap".to_owned());
    }
    let mut cur = Cursor::new(bytes);
    let row_count = read_u32(&mut cur)?;
    if row_count as usize > MAX_ROWS {
        return Err(format!("timeline row count {row_count} exceeds cap"));
    }
    let mut rows = Vec::with_capacity(row_count as usize);
    for _ in 0..row_count {
        let seg_id = read_u64(&mut cur)?;
        let start_s = read_u32(&mut cur)?;
        let label = read_len_string(&mut cur)?;
        let text = read_len_string(&mut cur)?;
        rows.push(TimelineRow {
            seg_id,
            start_s,
            label,
            text,
        });
    }
    Ok(rows)
}

fn read_u32(cur: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated timeline block".to_owned())?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64(cur: &mut Cursor<&[u8]>) -> Result<u64, String> {
    let mut buf = [0u8; 8];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated timeline block".to_owned())?;
    Ok(u64::from_le_bytes(buf))
}

fn read_len_string(cur: &mut Cursor<&[u8]>) -> Result<String, String> {
    let mut buf = [0u8; 2];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated timeline block".to_owned())?;
    let len = usize::from(u16::from_le_bytes(buf));
    if len > MAX_TEXT_BYTES {
        return Err(format!("timeline field length {len} exceeds cap"));
    }
    let mut bytes = vec![0u8; len];
    cur.read_exact(&mut bytes)
        .map_err(|_| "truncated timeline block".to_owned())?;
    String::from_utf8(bytes).map_err(|e| format!("timeline text not utf-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<TimelineRow> {
        vec![
            TimelineRow {
                seg_id: 7,
                start_s: 78,
                label: "scene-1".into(),
                text: "第一幕对白".into(),
            },
            TimelineRow {
                seg_id: 9,
                start_s: 3_340,
                label: String::new(),
                text: "纯ASR窗口".into(),
            },
        ]
    }

    #[test]
    fn encode_decode_roundtrips_bounded_rows() {
        let rows = sample();
        let bytes = encode(&rows);
        assert!(bytes.len() <= MAX_BLOCK_BYTES);
        assert_eq!(decode(&bytes).unwrap(), rows);
    }

    #[test]
    fn encode_truncates_over_cap_rows() {
        let rows: Vec<TimelineRow> = (0..(MAX_ROWS + 10))
            .map(|i| TimelineRow {
                seg_id: i as u64,
                start_s: 0,
                label: String::new(),
                text: String::new(),
            })
            .collect();
        let bytes = encode(&rows);
        assert!(bytes.len() <= MAX_BLOCK_BYTES);
        let decoded = decode(&bytes).unwrap();
        assert_eq!(
            decoded.len(),
            MAX_ROWS,
            "minimal rows fit under the byte cap"
        );
    }

    #[test]
    fn encode_truncates_oversize_text_fields() {
        let rows = vec![TimelineRow {
            seg_id: 1,
            start_s: 0,
            label: "l".repeat(MAX_TEXT_BYTES * 2),
            text: "t".repeat(MAX_TEXT_BYTES * 3),
        }];
        let bytes = encode(&rows);
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].label.len(), MAX_TEXT_BYTES);
        assert_eq!(decoded[0].text.len(), MAX_TEXT_BYTES);
    }

    #[test]
    fn encode_drops_tail_rows_when_byte_budget_exhausted() {
        // Rows that individually fit but together exceed the block cap:
        // the encoder stops before the cap so decode never fails, and the
        // front-most rows win.
        let big = "x".repeat(MAX_TEXT_BYTES);
        let rows: Vec<TimelineRow> = (0..1_000)
            .map(|i| TimelineRow {
                seg_id: i,
                start_s: i as u32,
                label: big.clone(),
                text: big.clone(),
            })
            .collect();
        let bytes = encode(&rows);
        assert!(bytes.len() <= MAX_BLOCK_BYTES);
        let decoded = decode(&bytes).unwrap();
        assert!(!decoded.is_empty(), "front-most rows fit first");
        assert!(
            decoded.len() < rows.len(),
            "tail rows dropped by byte budget"
        );
        assert_eq!(decoded[0].seg_id, 0, "front-most row kept first");
        assert_eq!(
            decoded[decoded.len() - 1].seg_id as usize,
            decoded.len() - 1
        );
    }

    #[test]
    fn empty_block_decodes_empty() {
        let bytes = encode(&[]);
        assert!(decode(&bytes).unwrap().is_empty());
    }

    #[test]
    fn corrupt_blocks_error_not_panic() {
        assert!(decode(&[]).is_err());
        assert!(decode(&[0xff, 0xff, 0xff, 0xff]).is_err());
        let mut truncated = encode(&sample());
        truncated.truncate(truncated.len() - 1);
        assert!(decode(&truncated).is_err());
        let mut absurd_len = vec![0u8; 4];
        absurd_len.copy_from_slice(&(MAX_ROWS as u32 + 1).to_le_bytes());
        assert!(decode(&absurd_len).is_err());
        let mut bad_field = encode(&sample());
        // Blast the first label length to a huge value: decoder must reject.
        let offset = 4 + 8 + 4;
        bad_field[offset] = 0xff;
        bad_field[offset + 1] = 0xff;
        assert!(decode(&bad_field).is_err());
    }
}
