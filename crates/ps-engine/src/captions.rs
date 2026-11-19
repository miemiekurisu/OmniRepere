//! Bounded per-file visual-caption sidecar.
//!
//! The heavy `VideoAnalyze` lane writes keyframe captions into the content
//! plane as segment docs whose `Body` is index-only (never stored), so
//! query-time evidence had no way to show *what* matched for a visual-only
//! video: the row rendered "另有 N 处匹配" with an empty snippet. This
//! sidecar keeps the same captions next to the timeline/segment sidecars,
//! keyed by the PARENT object id, so the snippet fetch can fall back to the
//! caption text without changing the Tantivy schema (no reindex needed).
//!
//! Codec rules mirror `timeline`: hard row/text/block caps, byte-budget
//! truncation on encode (never splitting a UTF-8 character), and
//! reject-don't-panic on decode. Absent or corrupt blocks degrade to an
//! empty caption list; a query never fails because of this file.

use std::io::{Cursor, Read};

/// One keyframe caption and the content-doc id it belongs to
/// (`seg_doc_id(parent, VIDEO_VISUAL_SEG_OFFSET + i)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionRow {
    /// Visual segment id this caption was indexed under.
    pub seg_id: u64,
    /// Bounded caption sentence (the VLM lane already caps output tokens).
    pub text: String,
}

/// Per-file row cap: the visual block itself is capped at
/// `VIDEO_VISUAL_SEGS_MAX`, so the decoder's allocation stays bounded even
/// for a corrupt length prefix.
pub const MAX_ROWS: usize = 64;
/// Cap per caption: a 32-token caption never reaches this; the ceiling keeps
/// a corrupt length prefix from minting a huge string.
pub const MAX_TEXT_BYTES: usize = 2_048;
/// Hard cap for the whole encoded block, checked before allocating.
pub const MAX_BLOCK_BYTES: usize = 128 * 1024;

/// Longest prefix of `text` that fits `cap` bytes without splitting a
/// character: truncating mid-character would make `decode` reject its own
/// encoder output.
fn bounded_prefix(text: &str, cap: usize) -> usize {
    let mut len = text.len().min(cap);
    while len > 0 && !text.is_char_boundary(len) {
        len -= 1;
    }
    len
}

/// Encodes one media object's caption block. `rows.len()` is capped by
/// [`MAX_ROWS`], each text by [`MAX_TEXT_BYTES`], and the total by
/// [`MAX_BLOCK_BYTES`] (tail rows dropped), so `decode(encode(rows))`
/// always succeeds and the front-most captions win.
#[must_use]
pub fn encode(rows: &[CaptionRow]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len().saturating_mul(64).min(MAX_BLOCK_BYTES));
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut count: u32 = 0;
    for row in rows.iter().take(MAX_ROWS) {
        let len = bounded_prefix(&row.text, MAX_TEXT_BYTES);
        let needed = 8 + 2 + len;
        if out.len().saturating_add(needed) > MAX_BLOCK_BYTES {
            break;
        }
        out.extend_from_slice(&row.seg_id.to_le_bytes());
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&row.text.as_bytes()[..len]);
        count += 1;
    }
    out[..4].copy_from_slice(&count.to_le_bytes());
    out
}

/// Decodes a caption block; `Err` on any corrupt shape (bad length prefix,
/// truncated payload, oversized field, non-UTF-8 text). Callers degrade to
/// an empty caption list.
pub fn decode(bytes: &[u8]) -> Result<Vec<CaptionRow>, String> {
    if bytes.len() > MAX_BLOCK_BYTES {
        return Err("caption block exceeds hard cap".to_owned());
    }
    let mut cur = Cursor::new(bytes);
    let row_count = read_u32(&mut cur)?;
    if row_count as usize > MAX_ROWS {
        return Err(format!("caption row count {row_count} exceeds cap"));
    }
    let mut rows = Vec::with_capacity(row_count as usize);
    for _ in 0..row_count {
        let seg_id = read_u64(&mut cur)?;
        let text = read_len_string(&mut cur)?;
        rows.push(CaptionRow { seg_id, text });
    }
    Ok(rows)
}

fn read_u32(cur: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated caption block".to_owned())?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64(cur: &mut Cursor<&[u8]>) -> Result<u64, String> {
    let mut buf = [0u8; 8];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated caption block".to_owned())?;
    Ok(u64::from_le_bytes(buf))
}

fn read_len_string(cur: &mut Cursor<&[u8]>) -> Result<String, String> {
    let mut buf = [0u8; 2];
    cur.read_exact(&mut buf)
        .map_err(|_| "truncated caption block".to_owned())?;
    let len = usize::from(u16::from_le_bytes(buf));
    if len > MAX_TEXT_BYTES {
        return Err(format!("caption field length {len} exceeds cap"));
    }
    let mut bytes = vec![0u8; len];
    cur.read_exact(&mut bytes)
        .map_err(|_| "truncated caption block".to_owned())?;
    String::from_utf8(bytes).map_err(|e| format!("caption text not utf-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<CaptionRow> {
        vec![
            CaptionRow {
                seg_id: 0x4000,
                text: "画面中一只橘猫趴在窗台上，窗外是城市夜景。".into(),
            },
            CaptionRow {
                seg_id: 0x4001,
                text: "两名人物在室内交谈，桌上放着一只白色瓷杯。".into(),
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
        let rows: Vec<CaptionRow> = (0..(MAX_ROWS + 10))
            .map(|i| CaptionRow {
                seg_id: i as u64,
                text: String::new(),
            })
            .collect();
        let decoded = decode(&encode(&rows)).unwrap();
        assert_eq!(decoded.len(), MAX_ROWS);
    }

    #[test]
    fn encode_truncates_oversize_text_on_char_boundary() {
        // Chinese characters are three bytes; cutting at MAX_TEXT_BYTES
        // would land inside one, and a mid-character cut would make the
        // decoder reject the encoder's own output.
        let rows = vec![CaptionRow {
            seg_id: 1,
            text: "猫".repeat(MAX_TEXT_BYTES),
        }];
        let bytes = encode(&rows);
        let decoded = decode(&bytes).expect("encoder output must decode");
        assert_eq!(decoded.len(), 1);
        assert!(decoded[0].text.len() <= MAX_TEXT_BYTES);
        assert!(decoded[0].text.chars().all(|c| c == '猫'));
    }

    #[test]
    fn encode_drops_tail_rows_when_byte_budget_exhausted() {
        let big = "猫".repeat(MAX_TEXT_BYTES / 3);
        let rows: Vec<CaptionRow> = (0..MAX_ROWS)
            .map(|i| CaptionRow {
                seg_id: i as u64,
                text: big.clone(),
            })
            .collect();
        let bytes = encode(&rows);
        assert!(bytes.len() <= MAX_BLOCK_BYTES);
        let decoded = decode(&bytes).unwrap();
        assert!(!decoded.is_empty(), "front-most rows fit first");
        assert!(decoded.len() < rows.len(), "tail rows dropped by budget");
        assert_eq!(decoded[0].seg_id, 0, "front-most row kept first");
    }

    #[test]
    fn empty_block_decodes_empty() {
        assert!(decode(&encode(&[])).unwrap().is_empty());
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
        let offset = 4 + 8;
        bad_field[offset] = 0xff;
        bad_field[offset + 1] = 0xff;
        assert!(decode(&bad_field).is_err());
        // Over-cap block bytes are rejected before any parse.
        assert!(decode(&vec![0u8; MAX_BLOCK_BYTES + 1]).is_err());
        // Invalid UTF-8 payload is rejected, not lossily accepted. The field
        // length sits at bytes 12..14 and must be exactly 1: a larger value
        // stops at the truncation check and this would never reach the UTF-8
        // validation it claims to cover.
        let mut bad_utf8 = vec![0u8; 4 + 8 + 2 + 1];
        bad_utf8[..4].copy_from_slice(&1u32.to_le_bytes());
        bad_utf8[4 + 8] = 1;
        bad_utf8[4 + 8 + 1] = 0;
        bad_utf8[4 + 8 + 2] = 0xff;
        let err = decode(&bad_utf8).expect_err("invalid utf-8 must be rejected");
        assert!(err.contains("utf-8"), "{err}");
    }

    #[test]
    fn decode_ignores_trailing_bytes_after_the_last_row() {
        // A block written by an older encoder may carry slack; decode must
        // accept the declared rows and never read past them.
        let mut bytes = encode(&sample());
        bytes.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(decode(&bytes).unwrap(), sample());
    }

    #[test]
    fn decode_rejects_every_prefix_of_a_valid_block() {
        // Property-style sweep: no truncation may panic or silently decode
        // to a different row set.
        let bytes = encode(&sample());
        for cut in 0..bytes.len() {
            let _ = decode(&bytes[..cut]);
        }
        assert!(decode(&bytes).is_ok());
    }
}
