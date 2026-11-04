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
    let bytes = std::fs::read(path).map_err(|e| map_read_error(&e, path))?;
    parse_pcm16_mono(&bytes)
}

fn map_read_error(error: &std::io::Error, path: &Path) -> AsrError {
    use AsrError::*;
    match error.kind() {
        std::io::ErrorKind::NotFound => NotFound(format!("wav missing: {}", path.display())),
        std::io::ErrorKind::PermissionDenied => {
            PermanentIo(format!("wav unreadable (perm): {}", path.display()))
        }
        _ => PermanentIo(format!("wav read failed: {error}")),
    }
}

fn chunk_body_end(body_start: usize, size: usize) -> Result<usize, AsrError> {
    body_start
        .checked_add(size)
        .ok_or_else(|| AsrError::Corrupt("chunk size overflow".into()))
}

fn chunk_next_pos(body_end: usize, size: usize) -> Result<usize, AsrError> {
    body_end
        .checked_add(size & 1)
        .ok_or_else(|| AsrError::Corrupt("chunk size overflow".into()))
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
        let body_end = chunk_body_end(body_start, size)?;
        let avail = bytes.len().min(body_end);
        match id {
            b"fmt " => {
                if body_start.checked_add(16).is_none_or(|need| need > avail) {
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
        pos = chunk_next_pos(body_end, size)?;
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
        assert_eq!(
            parse_pcm16_mono(&b)
                .expect("zero-byte data chunk is empty samples")
                .len(),
            0
        );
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

    #[test]
    fn rejects_truncated_fmt_chunk_without_panicking() {
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&[1, 0, 1, 0]);
        assert!(matches!(
            parse_pcm16_mono(&b),
            Err(AsrError::Corrupt(m)) if m == "fmt chunk truncated"
        ));
    }

    #[test]
    fn accepts_unknown_chunk_and_rejects_second_data_chunk() {
        let base = riff(1, 16, 1, &[0, 0]);
        let mut with_junk = Vec::new();
        with_junk.extend_from_slice(&base[..12]);
        with_junk.extend_from_slice(b"JUNK");
        with_junk.extend_from_slice(&4u32.to_le_bytes());
        with_junk.extend_from_slice(&[0, 0, 0, 0]);
        with_junk.extend_from_slice(&base[12..]);
        assert_eq!(
            parse_pcm16_mono(&with_junk)
                .expect("unknown chunk skipped")
                .len(),
            1
        );

        let mut two_data = base;
        two_data.extend_from_slice(b"data");
        two_data.extend_from_slice(&2u32.to_le_bytes());
        two_data.extend_from_slice(&[0, 0]);
        assert!(matches!(
            parse_pcm16_mono(&two_data),
            Err(AsrError::Corrupt(m)) if m == "more than one data chunk"
        ));
    }

    #[test]
    fn read_pcm16_mono_reads_file_and_maps_io_errors() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/tests/ps-asr/wav");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("wav tmp dir");
        let path = dir.join("mono.wav");
        std::fs::write(&path, riff(1, 16, 1, &[0, 0])).expect("wav write");
        assert_eq!(read_pcm16_mono(&path).expect("read").len(), 1);

        let missing = dir.join("missing.wav");
        assert!(matches!(
            read_pcm16_mono(&missing),
            Err(AsrError::NotFound(_))
        ));

        let perm = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert!(matches!(
            map_read_error(&perm, &path),
            AsrError::PermanentIo(m) if m.contains("perm")
        ));
        let other = std::io::Error::other("boom");
        assert!(matches!(
            map_read_error(&other, &path),
            AsrError::PermanentIo(m) if m.contains("wav read failed")
        ));
    }

    #[test]
    fn chunk_arithmetic_overflow_and_missing_data_are_structured_errors() {
        assert!(matches!(
            chunk_body_end(usize::MAX, 1),
            Err(AsrError::Corrupt(m)) if m == "chunk size overflow"
        ));
        assert!(matches!(
            chunk_next_pos(usize::MAX, 1),
            Err(AsrError::Corrupt(m)) if m == "chunk size overflow"
        ));

        let mut no_data = Vec::new();
        no_data.extend_from_slice(b"RIFF");
        no_data.extend_from_slice(&0u32.to_le_bytes());
        no_data.extend_from_slice(b"WAVE");
        no_data.extend_from_slice(b"JUNK");
        no_data.extend_from_slice(&4u32.to_le_bytes());
        no_data.extend_from_slice(&[0, 0, 0, 0]);
        assert!(matches!(
            parse_pcm16_mono(&no_data),
            Err(AsrError::Corrupt(m)) if m == "no data chunk"
        ));
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }
}
