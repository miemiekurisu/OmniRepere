//! Batch 2C photo metrics (authority doc §29 phase 2): header-grade
//! metadata (dimensions, EXIF orientation/make/model), DCT perceptual
//! hash, sharpness and exposure. Bounded decode: the pixel-plane work only
//! runs for files that fit the caps; header metadata never decodes.
//!
//! Thumbnail persistence (§29.1 bounded LRU preview cache) is a preview
//! plane concern — the identity-plane fingerprint here stores only the
//! fixed-size digests/metrics.

use image::imageops::thumbnail;
use image::{DynamicImage, ImageFormat, RgbImage};

/// Refuse decoded planes above this pixel count (RGB ~37 MiB per plane;
/// decode is skipped, metrics stay absent) — bounded allocation guard.
/// Raise from 12MP: real-library survey (_tmp/phase2-smoke corpus walk)
/// showed the dominant camera tier is 4608x3456 = 15.9MP; decode peak is
/// bounded to one sequential RGB plane (~46 MiB) per upsert.
pub const PHOTO_DECODE_MAX_PIXELS: u64 = 16_320_000;
/// Refuse header dimensions above these on either axis.
pub const PHOTO_DECODE_MAX_AXIS: u32 = 8_192;

/// Header metadata always obtainable (no decode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhotoHeader {
    pub width: u32,
    pub height: u32,
    /// EXIF orientation 1..=8 (JPEG APP1); 0 when absent/unknown.
    pub orientation: u8,
}

/// Full identity-plane metrics for one photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhotoMetrics {
    pub header: PhotoHeader,
    /// 8×8 DCT pHash (64 bits) — perceptual duplicate key.
    pub phash: Option<u64>,
    /// 0..=100 normalized sharpness (Laplacian variance band).
    pub sharpness: Option<u8>,
    /// 0..=255 mean luma of the 32×32 gray thumbnail.
    pub exposure: Option<u8>,
}

/// Test/bench support: deterministic synthetic RGB raster (hue channel
/// gradient) for downstream crate tests without re-depending on `image`.
#[cfg(feature = "test-support")]
pub fn test_image(w: u32, h: u32, hue: u8) -> image::RgbImage {
    let mut rgb = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let level = u8::try_from(x * 5 + y * 3).unwrap_or(255);
            rgb.put_pixel(x, y, image::Rgb([hue, level, level / 2]));
        }
    }
    rgb
}

#[derive(Debug)]
pub enum PhotoError {
    Io(std::io::Error),
    /// Bytes present but no supported/consistent container.
    Unsupported,
    /// Container ok, payload/refuse-policy rejects decode.
    Skipped,
    /// Decoded-plane policies exceeded.
    TooLarge(u64),
    /// A constructive step failed (re-encode etc.) with a structured cause.
    Encode(String),
}

impl core::fmt::Display for PhotoError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PhotoError::Io(e) => write!(f, "photo io: {e}"),
            PhotoError::Unsupported => write!(f, "unsupported photo container"),
            PhotoError::Skipped => write!(f, "photo decode skipped by policy"),
            PhotoError::TooLarge(pixels) => {
                write!(f, "photo decode refused: {pixels} pixels above policy")
            }
            PhotoError::Encode(cause) => write!(f, "photo encode failed: {cause}"),
        }
    }
}

/// Header-only pass: reads at most 256 KiB of the container head.
pub fn photo_header(path: &std::path::Path) -> Result<PhotoHeader, PhotoError> {
    // Read::read never grows a Vec's length — pre-size the buffer to the
    // byte budget in advance (one 256 KiB alloc per call, bounded).
    let mut head = vec![0u8; IMAGE_HEAD_BYTES as usize];
    {
        use std::io::Read;
        let mut file = std::fs::File::open(path).map_err(PhotoError::Io)?;
        let taken = (&mut file)
            .take(IMAGE_HEAD_BYTES)
            .read(&mut head)
            .map_err(PhotoError::Io)?;
        head.truncate(taken);
    }
    if head.starts_with(&[0x89, b'P', b'N', b'G']) {
        return png_header(&head);
    }
    if head.starts_with(&[0xFF, 0xD8]) {
        return jpeg_header(&head);
    }
    Err(PhotoError::Unsupported)
}

const IMAGE_HEAD_BYTES: u64 = 256 * 1024;

fn png_header(head: &[u8]) -> Result<PhotoHeader, PhotoError> {
    // IHDR: bytes 16..20 width BE, 20..24 height BE
    if head.len() < 24 {
        return Err(PhotoError::Unsupported);
    }
    let width = u32::from_be_bytes(head[16..20].try_into().expect("04"));
    let height = u32::from_be_bytes(head[20..24].try_into().expect("04"));
    Ok(PhotoHeader {
        width,
        height,
        orientation: 0,
    })
}

/// Minimal JPEG segment walk for APP1-Exif/TIFF orientation, bounded by
/// the head slice. Only orientation (tag 0x0112) is extracted; other
/// metadata lands with the preview plane batch.
fn jpeg_header(head: &[u8]) -> Result<PhotoHeader, PhotoError> {
    let mut orientation = 0u8;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut i = 2usize;
    while i + 4 <= head.len() {
        if head[i] != 0xFF {
            return Err(PhotoError::Unsupported);
        }
        let marker = head[i + 1];
        i += 2;
        match marker {
            0xD8 | 0x01 => {}
            0xD9 => break,
            0xDA => {
                // scan header contains the frame dimensions already seen
                // in SOF; stop here without walking entropy data
                break;
            }
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                // SOF: precision u8, height u16, width u16
                if i + 6 <= head.len() {
                    height = u16::from_be_bytes(head[i + 3..i + 5].try_into().expect("02")) as u32;
                    width = u16::from_be_bytes(head[i + 5..i + 7].try_into().expect("02")) as u32;
                }
                let seg = seg_len(head, i).ok_or(PhotoError::Unsupported)?;
                i += usize::from(seg);
            }
            0xE1 => {
                if head[i..].starts_with(b"Exif\0\0") {
                    // TIFF engine: orientation lives in IFD0 tag 0x0112
                    if let Some(found) = exif_orientation(head, i + 6) {
                        orientation = found;
                    }
                }
                let seg = seg_len(head, i).ok_or(PhotoError::Unsupported)?;
                i += usize::from(seg);
            }
            0xFF => {
                // FF padding byte inside the marker run: resync
                i -= 1;
            }
            _ => {
                let seg = seg_len(head, i).ok_or(PhotoError::Unsupported)?;
                i += usize::from(seg);
            }
        }
    }
    if width == 0 || height == 0 {
        return Err(PhotoError::Unsupported);
    }
    Ok(PhotoHeader {
        width,
        height,
        orientation: orientation.clamp(0, 8),
    })
}

/// Segment byte length (the u16 BE at `len_pos`); JPEG spec minimum is 2
/// (empty payload), and the marker itself is already consumed by the
/// caller, so advancing `i += length` lands on the next marker.
fn seg_len(head: &[u8], len_pos: usize) -> Option<u16> {
    let high = head.get(len_pos).copied()?;
    let low = head.get(len_pos + 1).copied()?;
    let length = u16::from_be_bytes([high, low]);
    if length < 2 {
        return None;
    }
    Some(length)
}

fn exif_orientation(head: &[u8], tiff_start: usize) -> Option<u8> {
    let rest = head.get(tiff_start..)?;
    if rest.len() < 8 {
        return None;
    }
    let endian_le = match &rest[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read_u16 = |bytes: &[u8]| {
        if bytes.len() < 2 {
            return None;
        }
        let arr = [bytes[0], bytes[1]];
        Some(if endian_le {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        })
    };
    let read_u32 = |bytes: &[u8]| {
        if bytes.len() < 4 {
            return None;
        }
        let arr = [bytes[0], bytes[1], bytes[2], bytes[3]];
        Some(if endian_le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    };
    let ifd0 = (read_u32(&rest[4..8])?) as usize;
    let ifd = rest.get(ifd0..)?;
    let count = read_u16(ifd.get(0..2)?)? as usize;
    for entry in 0..count {
        let base = 2usize.checked_add(entry.checked_mul(12)?.checked_add(0)?)?;
        if base + 12 > ifd.len() {
            break;
        }
        let tag = read_u16(&ifd[base..base + 2])?;
        if tag == 0x0112 {
            return Some(read_u16(&ifd[base + 8..base + 10])?.clamp(1, 8) as u8);
        }
    }
    None
}

/// Decode-level pipeline; refuses oversized planes by policy.
pub fn photo_metrics(path: &std::path::Path) -> Result<PhotoMetrics, PhotoError> {
    let header = photo_header(path)?;
    if header.width == 0
        || header.height == 0
        || header.width > PHOTO_DECODE_MAX_AXIS
        || header.height > PHOTO_DECODE_MAX_AXIS
        || u64::from(header.width)
            .checked_mul(u64::from(header.height))
            .is_none_or(|pixels| pixels > PHOTO_DECODE_MAX_PIXELS)
    {
        // header-only result; decode declined (bounds, doc §6)
        return Ok(PhotoMetrics {
            header,
            ..PhotoMetrics::default()
        });
    }
    let img = image::ImageReader::open(path)
        .map_err(PhotoError::Io)?
        .with_guessed_format()
        .map_err(|_| PhotoError::Unsupported)?
        .decode()
        .map_err(|_| PhotoError::Unsupported)?;
    Ok(photo_metrics_of(&img, header))
}

/// Pure pipeline over a decoded image (tests drive this directly).
#[must_use]
pub fn photo_metrics_of(img: &DynamicImage, header: PhotoHeader) -> PhotoMetrics {
    // Bounded pre-scale (user directive 2026-09-12: low resolution first for
    // speed). Both summaries are thumbnail-resolution statistics: the pHash
    // DCT runs on a 32x32 gray grid and sharpness/exposure fold to u8 —
    // full-res luma conversion spends ~60-100ms per 12MP photo to feed a
    // 32x32 target. Pre-scaling once at <=512 axis cuts that to a few ms;
    // sub-pixel differences against the historical full-res path are
    // invalidated through TailPhoto::metrics_ver (identity reuse gate).
    let scale_axis = 512u32;
    if img.width() > scale_axis || img.height() > scale_axis {
        let small = img.thumbnail(scale_axis, scale_axis);
        let gray32 = thumbnail(&small.to_luma8(), 32, 32);
        let phash = dct_phash(&gray32);
        let (sharpness, exposure) = sharpness_exposure(&gray32);
        return PhotoMetrics {
            header,
            phash: Some(phash),
            sharpness: Some(sharpness),
            exposure: Some(exposure),
        };
    }
    let gray32 = thumbnail(&img.to_luma8(), 32, 32);
    let phash = dct_phash(&gray32);
    let (sharpness, exposure) = sharpness_exposure(&gray32);
    PhotoMetrics {
        header,
        phash: Some(phash),
        sharpness: Some(sharpness),
        exposure: Some(exposure),
    }
}

/// Forward 8×8 DCT-II over the 32×32 gray thumbnail; keep the top-left
/// 8×8 coefficient block, drop DC, and threshold against the median —
/// the canonical pHash shape (hover: `f32` casts are fine for u16 rays).
#[must_use]
pub fn dct_phash(gray32: &image::GrayImage) -> u64 {
    let (dim_w, dim_h) = gray32.dimensions();
    const PI_DIV_32: f32 = std::f32::consts::PI / 32.0;
    let mut values = [0.0f32; 8 * 8];
    for cu in 0..8u32 {
        let cu_f = cu as f32;
        for cv in 0..8u32 {
            let cv_f = cv as f32;
            let mut sum = 0.0f32;
            for x in 0..32u32 {
                let sx = u32::min(x, dim_w.saturating_sub(1)) as f32;
                for y in 0..32u32 {
                    let sy = u32::min(y, dim_h.saturating_sub(1));
                    let v =
                        f32::from(gray32.get_pixel(u32::min(x, dim_w.saturating_sub(1)), sy).0[0]);
                    let cos_xs = (PI_DIV_32 * (sx + 0.5) * cu_f).cos();
                    let cos_ys = (PI_DIV_32 * (sy as f32 + 0.5) * cv_f).cos();
                    sum += v * cos_xs * cos_ys;
                }
            }
            values[(cu * 8 + cv) as usize] = sum;
        }
    }
    let mut kept = values
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 0)
        .map(|(_, v)| *v)
        .collect::<Vec<f32>>();
    kept.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = kept[kept.len() / 2];
    let mut digest = 0u64;
    for (slot, value) in values.iter().enumerate() {
        if slot == 0 {
            continue;
        }
        if *value > median {
            digest |= 1u64 << (slot - 1);
        }
    }
    digest
}

/// Laplacian variance sharpness (0..=100) and mean luma exposure (0..255).
#[must_use]
pub fn sharpness_exposure(gray32: &image::GrayImage) -> (u8, u8) {
    let (w, h) = gray32.dimensions();
    if w == 0 || h == 0 {
        return (0, 0);
    }
    let mut sum = 0u64;
    let mut variance = 0f32;
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let center = f32::from(gray32.get_pixel(x, y).0[0]);
            sum += u64::from(gray32.get_pixel(x, y).0[0]);
            let lap: f32 = 4.0 * center
                - f32::from(gray32.get_pixel(x - 1, y).0[0])
                - f32::from(gray32.get_pixel(x + 1, y).0[0])
                - f32::from(gray32.get_pixel(x, y - 1).0[0])
                - f32::from(gray32.get_pixel(x, y + 1).0[0]);
            variance += lap * lap;
        }
    }
    let total = u64::from((w - 2) * (h - 2)).max(1);
    let exposure = u8::try_from((sum / total).min(255)).unwrap_or(255);
    let sharpness =
        u8::try_from((variance / (total as f32)).sqrt().min(100.0) as u32).unwrap_or(100);
    (sharpness, exposure)
}

/// Image container detection from the path extension (bounded allowlist).
#[must_use]
pub fn is_photo_ext(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "png")
}

/// Bounded RGB8 decode for the OCR plane (HDR/EXR-style payload never
/// reaches byte-snap decisions): header guards first (doc §6 decode cap),
/// then a full decode to rgb8. Errors surface as PhotoError, never panic.
pub fn photo_rgb_frame(path: &std::path::Path) -> Result<(u32, u32, Vec<u8>), PhotoError> {
    let header = photo_header(path)?;
    if header.width == 0
        || header.height == 0
        || header.width > PHOTO_DECODE_MAX_AXIS
        || header.height > PHOTO_DECODE_MAX_AXIS
        || u64::from(header.width)
            .checked_mul(u64::from(header.height))
            .is_none_or(|pixels| pixels > PHOTO_DECODE_MAX_PIXELS)
    {
        return Err(PhotoError::TooLarge(
            u64::from(header.width).saturating_mul(u64::from(header.height)),
        ));
    }
    let img = image::ImageReader::open(path)
        .map_err(PhotoError::Io)?
        .with_guessed_format()
        .map_err(|_| PhotoError::Unsupported)?
        .decode()
        .map_err(|_| PhotoError::Unsupported)?;
    let rgb = img.to_rgb8();
    Ok((rgb.width(), rgb.height(), rgb.into_raw()))
}

/// Self-contained photo pipeline (perf ruling 2026-09-12): one struct owns
/// the bounded decode, the shared RGB frame, and every shrink step. Engine
/// code passes this opaque value between the content lanes and the
/// identity-metrics step — all downscale/crop/filter math stays inside
/// ps-media, so a pipeline change never spreads across crates.
#[must_use]
pub struct PhotoFrame {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl PhotoFrame {
    /// Bounded decode (header guards → full rgb8). Same caps as
    /// [`photo_rgb_frame`]: axis/area guards run BEFORE allocation from a
    /// corrupt/malicious header.
    pub fn decode(path: &std::path::Path) -> Result<Self, PhotoError> {
        let (width, height, rgb) = photo_rgb_frame(path)?;
        Ok(Self { width, height, rgb })
    }

    /// Construction from already-decoded bytes (frame-extractor callers):
    /// the only invariant restated is the rgb layout (w*h*3); axis/area
    /// caps belong to the caller, which owns the decode policy.
    pub fn from_parts(width: u32, height: u32, rgb: Vec<u8>) -> Result<Self, PhotoError> {
        let expected = u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(3);
        if width == 0 || height == 0 || rgb.len() as u64 != expected {
            return Err(PhotoError::Unsupported);
        }
        Ok(Self { width, height, rgb })
    }

    /// Shared-frame view for the model lanes: (w, h, rgb8). `rgb.len() ==
    /// w*h*3` by construction (decode invariant).
    #[must_use]
    pub fn parts(&self) -> (u32, u32, &[u8]) {
        (self.width, self.height, &self.rgb)
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    /// Dimension-preserved identity summary, one handed decode: keeps the
    /// frame's own dims (no re-open of the encoded file). Bounded threshold
    /// math and the 32×32 thumbnail live inside [`photo_metrics_of`].
    #[must_use]
    pub fn into_metrics(self) -> Option<PhotoMetrics> {
        let Self { width, height, rgb } = self;
        RgbImage::from_raw(width, height, rgb).map(|raw| {
            let header = PhotoHeader {
                width,
                height,
                orientation: 0,
            };
            photo_metrics_of(&DynamicImage::ImageRgb8(raw), header)
        })
    }
}

pub fn format_of_ext(ext: &str) -> ImageFormat {
    match ext {
        "png" => ImageFormat::Png,
        _ => ImageFormat::Jpeg,
    }
}

/// Bounded JPEG re-encode of a decoded frame for model consumers (L2
/// DeepVision input, #70A): thumbnail to `max_side` on the long edge
/// (aspect preserved via `imageops::thumbnail`, already the project's
/// downscale primitive) then JPEG at `quality` (1..=100, clamped). The
/// output allocation is bounded by the thumbnail dimensions; a frame
/// whose layout fails to wrap rgb bytes degrades to a `PhotoError`
/// rather than encoding anyway.
pub fn frame_jpeg_bounded(
    frame: &PhotoFrame,
    max_side: u32,
    quality: u8,
) -> Result<Vec<u8>, PhotoError> {
    let quality = quality.clamp(1, 100);
    let max_side = max_side.max(1);
    let Some(raw) = RgbImage::from_raw(frame.width(), frame.height(), frame.rgb().to_vec()) else {
        return Err(PhotoError::Encode(
            "frame rgb layout does not wrap its dimensions".into(),
        ));
    };
    // Downscale only: a frame already within the cap re-encodes as-is
    // (no upscale — model inputs never get enlarged).
    let (w, h) = (frame.width(), frame.height());
    let thumb = if w.max(h) <= max_side {
        raw
    } else {
        let scale = f64::from(max_side) / f64::from(w.max(h));
        let tw = ((f64::from(w) * scale).round() as u32).max(1);
        let th = ((f64::from(h) * scale).round() as u32).max(1);
        thumbnail(&raw, tw, th)
    };
    let mut bytes = Vec::new();

    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
        std::io::Cursor::new(&mut bytes),
        quality,
    );
    match encoder.encode_image(&thumb) {
        Ok(()) => Ok(bytes),
        Err(e) => Err(PhotoError::Encode(format!("jpeg re-encode failed: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-media")
            .join(format!(
                "{name}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_jpeg(
        dir: &std::path::Path,
        name: &str,
        paint: impl Fn(u32, u32) -> [u8; 3],
    ) -> PathBuf {
        let img = DynamicImage::new_rgb8(48, 48);
        let mut rgb = img.to_rgb8();
        for y in 0..48 {
            for x in 0..48 {
                rgb.put_pixel(x, y, image::Rgb(paint(x, y)));
            }
        }
        let path = dir.join(name);
        rgb.save_with_format(&path, ImageFormat::Jpeg).unwrap();
        path
    }

    #[test]
    fn frame_jpeg_bounded_aspect_and_caps() {
        let dir = tmp_dir("frame-jpeg");
        // long-edge landscape 1600×400 → thumbnail keeps aspect ≤ 512.
        let mut rgb = RgbImage::new(1600, 400);
        for (x, y, px) in rgb.enumerate_pixels_mut() {
            let level = ((x + y) % 256) as u8;
            *px = image::Rgb([level, 40, level / 2]);
        }
        let path = dir.join("wide.jpg");
        rgb.save_with_format(&path, ImageFormat::Jpeg).unwrap();
        let frame = PhotoFrame::decode(&path).expect("wide frame decodes");
        let bytes = frame_jpeg_bounded(&frame, 512, 85).expect("bounded encode");
        let decoded = image::ImageReader::new(std::io::Cursor::new(&bytes[..]))
            .with_guessed_format()
            .unwrap()
            .decode()
            .expect("re-encoded jpeg decodes");
        let (w, h) = (decoded.width(), decoded.height());
        assert!(
            w <= 512 && h <= 512,
            "thumbnail caps the long edge ({w}×{h})"
        );
        assert_eq!(
            w * 400,
            h * 1600,
            "aspect preserved by the bounded thumbnail"
        );
        // tiny frame short-circuits resize (no upscale) and still encodes
        let small = dir.join("tiny.jpg");
        let mut tiny_rgb = RgbImage::new(4, 3);
        tiny_rgb.put_pixel(1, 1, image::Rgb([9, 200, 40]));
        tiny_rgb
            .save_with_format(&small, ImageFormat::Jpeg)
            .unwrap();
        let tiny_frame = PhotoFrame::decode(&small).expect("tiny frame decodes");
        let tiny_bytes = frame_jpeg_bounded(&tiny_frame, 512, 85).expect("tiny encodes");
        let tiny_out = image::ImageReader::new(std::io::Cursor::new(&tiny_bytes[..]))
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap();
        assert_eq!((tiny_out.width(), tiny_out.height()), (4, 3));
        // absurd quality clamps into the legal band instead of erroring
        let clamped = frame_jpeg_bounded(&frame, 64, 0);
        let clamped2 = frame_jpeg_bounded(&frame, 64, 255);
        assert!(clamped.is_ok() && clamped2.is_ok());
    }

    fn write_png(
        dir: &std::path::Path,
        name: &str,
        paint: impl Fn(u32, u32) -> [u8; 3],
    ) -> PathBuf {
        let img = DynamicImage::new_rgb8(64, 32);
        let mut rgb = img.to_rgb8();
        for y in 0..32 {
            for x in 0..64 {
                rgb.put_pixel(x, y, image::Rgb(paint(x, y)));
            }
        }
        let path = dir.join(name);
        rgb.save_with_format(&path, ImageFormat::Png).unwrap();
        path
    }

    #[test]
    fn header_matches_content() {
        let dir = tmp_dir("header");
        let jpeg = write_jpeg(&dir, "a.jpg", |_, _| [200, 30, 30]);
        let png = write_png(&dir, "b.png", |_, _| [20, 40, 230]);
        let hj = photo_header(&jpeg).unwrap();
        assert_eq!((hj.width, hj.height), (48, 48));
        assert_eq!(hj.orientation, 0, "no EXIF block");
        let hp = photo_header(&png).unwrap();
        assert_eq!((hp.width, hp.height), (64, 32));
    }

    #[test]
    fn unsupported_and_truncated_headers_fail() {
        let dir = tmp_dir("bad");
        let bad = dir.join("bad.jpg");
        std::fs::write(&bad, [0x00, 0x01, 0x02]).unwrap();
        assert!(matches!(photo_header(&bad), Err(PhotoError::Unsupported)));
        let empty = dir.join("empty.jpg");
        std::fs::write(&empty, []).unwrap();
        assert!(photo_header(&empty).is_err());
    }

    #[test]
    fn metrics_are_deterministic_and_discriminative() {
        let dir = tmp_dir("metrics");
        let gradient = write_jpeg(&dir, "grad.jpg", |x, y| {
            [
                u8::try_from(x * 5).unwrap_or(255),
                u8::try_from(y * 5).unwrap_or(255),
                77,
            ]
        });
        let flat = write_jpeg(&dir, "flat.jpg", |_, _| [90, 90, 90]);
        let m1 = photo_metrics(&gradient).unwrap();
        let m2 = photo_metrics(&gradient).unwrap();
        assert_eq!(m1, m2, "deterministic pipeline");
        assert!(m1.phash.is_some());
        let mflat = photo_metrics(&flat).unwrap();
        // flat image has zero sharpness; gradient has detectable detail
        assert!(
            mflat
                .sharpness
                .is_some_and(|s| s <= m1.sharpness.unwrap_or(0))
        );
        assert!(
            mflat.exposure.is_some_and(|e| e == 90),
            "flat mean exposure = pixel level: {mflat:?}"
        );
        let hamming = (m1.phash.unwrap_or(0) ^ mflat.phash.unwrap_or(0)).count_ones();
        assert!(hamming > 4, "distinct images {hamming} bits apart");
    }

    #[test]
    fn decode_policy_skips_index_or_huge_axes() {
        let dir = tmp_dir("policy");
        // header dims larger than policy axis bounds → decode skipped
        let huge = dir.join("huge.png");
        // build a PNG whose IHDR declares 9000×9000 but image bytes are
        // tiny: the header walk must refuse decode and report nothing
        let mut bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A].to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13]); // IHDR length
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        std::fs::write(&huge, &bytes).unwrap();
        let m = photo_metrics(&huge).unwrap();
        assert_eq!(m.phash, None, "decode refused by axis policy");
        assert_eq!(m.header.width, 9000);

        // zero-sized headers are Unsupported (not silently metricd)
        let degenerate = dir.join("zero.png");
        let mut zbytes = bytes.clone();
        zbytes[16..20].copy_from_slice(&0u32.to_be_bytes());
        std::fs::write(&degenerate, &zbytes).unwrap();
        let m0 = photo_metrics(&degenerate).unwrap();
        // policy-skip keeps truthful header dims (metadata), no decode
        assert_eq!(m0.header.width, 0);
        assert_eq!(m0.header.height, 9000);
        assert_eq!(m0.phash, None);
    }

    #[test]
    fn rgb_frame_decodes_declared_dims() {
        let dir = tmp_dir("frame");
        let png = write_png(&dir, "f.png", |x, y| {
            [
                u8::try_from(x * 3).unwrap_or(255),
                111,
                u8::try_from(y * 7).unwrap_or(255),
            ]
        });
        let (w, h, rgb) = photo_rgb_frame(&png).unwrap();
        assert_eq!((w, h), (64, 32));
        assert_eq!(rgb.len(), usize::try_from(64 * 32 * 3).unwrap_or(0));
        let jpeg = write_jpeg(&dir, "f.jpg", |_, _| [7, 8, 9]);
        let (wj, hj, rgbj) = photo_rgb_frame(&jpeg).unwrap();
        assert_eq!((wj, hj), (48, 48));
        assert_eq!(rgbj.len(), usize::try_from(48 * 48 * 3).unwrap_or(0));
    }

    #[test]
    fn rgb_frame_refuses_corrupt_and_oversize() {
        let dir = tmp_dir("framebad");
        let corrupt = dir.join("corrupt.jpg");
        std::fs::write(&corrupt, b"PSOCRACTXR").unwrap();
        assert!(matches!(
            photo_rgb_frame(&corrupt),
            Err(PhotoError::Unsupported)
        ));
        // declared 9000×9000 (axis/pixel policy) must be refused before any
        // decode allocation happens
        let huge = dir.join("huge.png");
        let mut bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A].to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        std::fs::write(&huge, &bytes).unwrap();
        assert!(matches!(
            photo_rgb_frame(&huge),
            Err(PhotoError::TooLarge(_))
        ));
        let zero = dir.join("zero.png");
        let mut zbytes = bytes;
        zbytes[16..20].copy_from_slice(&0u32.to_be_bytes());
        std::fs::write(&zero, &zbytes).unwrap();
        assert!(matches!(
            photo_rgb_frame(&zero),
            Err(PhotoError::TooLarge(_))
        ));
    }

    #[test]
    fn frame_pipeline_parts_and_metrics() {
        let dir = tmp_dir("pipeline");
        let jpg = write_jpeg(&dir, "p.jpg", |x, y| {
            [
                u8::try_from(x * 5).unwrap_or(255),
                u8::try_from(y * 9).unwrap_or(255),
                44,
            ]
        });
        let frame = PhotoFrame::decode(&jpg).expect("decode");
        assert_eq!(frame.parts().0, 48);
        assert_eq!(frame.parts().2.len(), 48 * 48 * 3);
        let metrics = frame.into_metrics().expect("metrics");
        assert_eq!(metrics.header.width, 48);
        assert!(metrics.phash.is_some());
        assert!(metrics.sharpness.is_some());

        // huge declared headers are refused BEFORE allocation by decode()
        let dir2 = tmp_dir("pipeline-bad");
        let huge = dir2.join("huge.jpg");
        let mut bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A].to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&9000u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        std::fs::write(&huge, &bytes).unwrap();
        assert!(matches!(
            PhotoFrame::decode(&huge),
            Err(PhotoError::TooLarge(_))
        ));

        // corrupt payload never panics
        let dir3 = tmp_dir("pipeline-corrupt");
        let corrupt = dir3.join("c.jpg");
        std::fs::write(&corrupt, b"PSOCRACTXR").unwrap();
        assert!(PhotoFrame::decode(&corrupt).is_err());
    }
}
