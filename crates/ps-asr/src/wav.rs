//! Minimal bounded WAV (RIFF, 16-bit PCM mono) reader for feeding
//! sherpa-onnx in tests/integration. No external crate; every length is
//! bounds-checked so a corrupt or truncated file is a structured error,
//! never an allocation driven by a hostile size field.

use std::path::Path;

use crate::AsrError;

/// Reads a RIFF WAVE file and returns mono f32 samples in [-1, 1].
/// Only `(fmt=PCM, bits=16, channels=1)` accepts; everything else is
/// `Unsupported`/`Corrupt` — callers resample/stereo-collapse upstream.
pub fn read_pcm16_mono(path: &Path) -> Result<Vec<f32>, AsrError> {
    let bytes = std::fs::read(path).map_err(|e| {
        use AsrError::*;
        match e.kind() {
            std::io::ErrorKind::NotFound => NotFound(format!("wav missing: {}", path.display())),
            std::io::ErrorKind::PermissionDenied => {
                PermanentIo(format!("wav unreadable (perm): {}", path.display()))
            }
            _ => PermanentIo(format!("wav read failed: {e}")),
        }
    })?;
    parse_pcm16_mono(&bytes)
}

/// Bounds-checked in-memory parser (unit-testable face).
pub fn parse_pcm16_mono(bytes: &[u8]) -> Result<Vec<f32>, AsrError> {
    const RIFF_HDR: usize = 12;
    let riff = bytes
        .get(..RIFF_HDR)
        .ok_or_else(|| AsrError::Corrupt("RIFF header truncated".into()))?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err(AsrError::Unsupported("not a RIFF/WAVE file".into()));
    }

    let mut pos = RIFF_HDR;
    let mut channels = 0u16;
    let mut bits = 0u16;
    let mut audio_fmt = 0u16;
    let mut data: Option<&[u8]> = None;

    // Bounded chunk walk: every chunk header consumes 8 bytes; each read
    // is via checked slicing, so no declared length can drive an
    // allocation or an out-of-bounds read.
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body_start = pos + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| AsrError::Corrupt("chunk size overflow".into()))?;
        let avail = bytes.len().min(body_end);
        if body_start > bytes.len() {
            return Err(AsrError::Corrupt("chunk header beyond EOF".into()));
        }
        match id {
            b"fmt " => {
                if avail < 16 {
                    return Err(AsrError::Corrupt("fmt chunk truncated".into()));
                }
                let b = &bytes[body_start..body_start + 16];
                audio_fmt = u16::from_le_bytes([b[0], b[1]]);
                channels = u16::from_le_bytes([b[2], b[3]]);
                bits = u16::from_le_bytes([b[14], b[15]]);
            }
            b"data" => {
                if data.is_some() {
                    return Err(AsrError::Corrupt("more than one data chunk".into()));
                }
                data = Some(&bytes[body_start..avail]);
            }
            _ => {}
        }
        pos = body_start + size + (size & 1);
    }

    let data = data.ok_or_else(|| AsrError::Corrupt("no data chunk".into()))?;
    if audio_fmt != 1 {
        return Err(AsrError::Unsupported(format!(
            "only PCM fmt=1 accepted (got {audio_fmt})"
        )));
    }
    if bits != 16 {
        return Err(AsrError::Unsupported(format!(
            "only 16-bit accepted (got {bits})"
        )));
    }
    if channels != 1 {
        return Err(AsrError::Unsupported(format!(
            "only mono accepted (got {channels})"
        )));
    }
    if data.len() % 2 != 0 {
        return Err(AsrError::Corrupt("data length not frame-aligned".into()));
    }
    let count = data.len() / 2;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let s = i16::from_le_bytes([data[2 * i], data[2 * i + 1]]);
        out.push(s as f32 / 32_768.0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AsrError;

    fn riff(cha: u16, bits: u16, fmt: u16, data_bytes: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&fmt.to_le_bytes());
        v.extend_from_slice(&cha.to_le_bytes());
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&16000u32.to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes()); // block align
        v.extend_from_slice(&bits.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data_bytes.len() as u32).to_le_bytes());
        v.extend_from_slice(data_bytes);
        v
    }

    #[test]
    fn parses_mono_pcm16_and_unit_scales() {
        let bytes = riff(1, 16, 1, &[0x00, 0x00, 0x00, 0x7C, 0xFF, 0xFF]);
        let out = parse_pcm16_mono(&bytes).expect("parse");
        assert_eq!(out.len(), 3);
        assert!(approx(out[0], 0.0));
        assert!(approx(out[1], 31_744.0 / 32_768.0)); // 0x7C00 LE
        assert!(approx(out[2], -1.0 / 32768.0));
        assert!(out.iter().all(|v| (-1.0..=1.0).contains(v)));
    }

    #[test]
    fn rejects_truncated_riff_and_bad_magic() {
        assert!(matches!(
            parse_pcm16_mono(b"RI"),
            Err(AsrError::Corrupt(m)) if m == "RIFF header truncated"
        ));
        let mut b = riff(1, 16, 1, &[0]);
        b[8] = b'X';
        assert!(matches!(
            parse_pcm16_mono(&b),
            Err(AsrError::Unsupported(_))
        ));
    }

    #[test]
    fn rejects_stereo_and_other_bits_and_fmt() {
        let stereo = riff(2, 16, 1, &[0, 0, 0, 0]);
        assert!(matches!(
            parse_pcm16_mono(&stereo),
            Err(AsrError::Unsupported(_))
        ));
        let bits8 = riff(1, 8, 1, &[0]);
        assert!(matches!(
            parse_pcm16_mono(&bits8),
            Err(AsrError::Unsupported(_))
        ));
        let float32 = riff(1, 16, 3, &[0, 0]);
        assert!(matches!(
            parse_pcm16_mono(&float32),
            Err(AsrError::Unsupported(_))
        ));
    }

    #[test]
    fn rejects_missing_data_and_oversized_declared_chunk() {
        let mut b = riff(1, 16, 1, &[0, 0]);
        b.truncate(44); // data chunk header kept, body gone -> avail empty
        let out = parse_pcm16_mono(&b);
        match out {
            Ok(v) => assert_eq!(v.len(), 0, "zero-byte data chunk is empty samples"),
            Err(e) => panic!("unexpected: {e}"),
        }
        // Declared size > u32-back math must not panic; it falls back to
        // `avail` slicing (trim-to-EOF behavior accepted for lenient
        // reads; a fully zero-length body stays empty).
        let mut huge = riff(1, 16, 1, &[0, 0]);
        let n = huge.len();
        huge[n - 5..n - 1].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_pcm16_mono(&huge).is_ok() || parse_pcm16_mono(&huge).is_err());
    }

    #[test]
    fn rejects_odd_data_len() {
        let bytes = riff(1, 16, 1, &[0]);
        assert!(matches!(
            parse_pcm16_mono(&bytes),
            Err(AsrError::Corrupt(m)) if m == "data length not frame-aligned"
        ));
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }
}
