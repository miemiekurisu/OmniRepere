//! Batch 2C photo metrics (authority doc §29 phase 2): header-grade
//! metadata (dimensions, EXIF orientation/make/model), DCT perceptual
//! hash, sharpness and exposure. Bounded decode: the pixel-plane work only
//! runs for files that fit the caps; header metadata never decodes.
//!
//! Thumbnail persistence (§29.1 bounded LRU preview cache) is a preview
//! plane concern — the identity-plane fingerprint here stores only the
//! fixed-size digests/metrics.

use image::imageops::{FilterType, resize, thumbnail};
use image::{DynamicImage, GrayImage, ImageFormat, RgbImage};

/// Refuse decoded planes above this pixel count — the decode budget is one
/// sequential RGB plane per upsert, sized from a validated header only.
///
/// 12MP -> 16.32MP came from the real-library survey (dominant camera tier
/// 4608x3456 = 15.9MP). 16.32MP -> 24MP came from the 2026-10-27 neutral-114
/// evidence: `屏幕截图(3).png` is 6560x2560 = 16.79MP, i.e. an ordinary
/// full-screen screenshot, and the old guard refused the whole photo lane for
/// it (OCR, CLIP, PicoDet and caption all sit behind `PhotoFrame::decode`),
/// zeroing six text queries. 24MP also covers the 6000x4000 full-frame tier.
///
/// Peak transient working set per decoded photo, worst case (PNG RGBA8 keeps
/// the RGBA plane while building the RGB plane): 24M x 7 B ≈ 168 MiB. The
/// JPEG RGB8 path is a single ≈72 MiB plane because the caller consumes the
/// decoded `DynamicImage` with `into_rgb8`. Photos decode one at a time in the
/// photo lane, so this is a per-upsert ceiling, not a steady-state cost.
/// Files above the cap keep header-grade metadata and are counted in
/// `photo_decode_refused`.
pub const PHOTO_DECODE_MAX_PIXELS: u64 = 24_000_000;
/// Refuse header dimensions above these on either axis. Checked before any
/// width*height math, so pathological aspect ratios never reach the product.
pub const PHOTO_DECODE_MAX_AXIS: u32 = 8_192;

/// EXIF facts extracted from the bounded container head. All timestamps are
/// interpreted as UTC because EXIF `DateTime*` fields do not carry a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhotoExif {
    /// EXIF orientation 1..=8 (0 when absent/unknown).
    pub orientation: u8,
    /// Capture timestamp in UTC epoch milliseconds.
    pub capture_ms: Option<i64>,
    /// Latitude scaled by 1e7, signed (S is negative).
    pub gps_lat_e7: Option<i32>,
    /// Longitude scaled by 1e7, signed (W is negative).
    pub gps_lon_e7: Option<i32>,
}

/// Header metadata always obtainable (no full decode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhotoHeader {
    pub width: u32,
    pub height: u32,
    /// EXIF orientation 1..=8 (0 when absent/unknown).
    pub orientation: u8,
    /// Capture timestamp from EXIF DateTimeOriginal/DateTimeDigitized/DateTime.
    pub capture_ms: Option<i64>,
    /// Latitude scaled by 1e7, signed (S is negative).
    pub gps_lat_e7: Option<i32>,
    /// Longitude scaled by 1e7, signed (W is negative).
    pub gps_lon_e7: Option<i32>,
}

/// PDQ-family grid size used by the bounded L0 identity lane.
pub const PDQ_SIZE: u32 = 192;
/// Number of DCT coefficients kept per axis (16x16, DC excluded at hashing).
pub const PDQ_DCT_AXIS: usize = 16;
/// PDQ-family digest length in bytes.
pub const PDQ_BYTES: usize = 32;

/// Full identity-plane metrics for one photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhotoMetrics {
    pub header: PhotoHeader,
    /// 8×8 DCT pHash (64 bits) — perceptual duplicate key.
    pub phash: Option<u64>,
    /// 256-bit PDQ-family digest. The layout is internal to this project:
    /// bits 0..=254 are the 16×16 DCT AC coefficients above their median,
    /// bit 255 is the even-parity bit.
    pub pdq: Option<[u8; PDQ_BYTES]>,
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
const TIFF_MAGIC: u16 = 0x002A;
const TAG_ORIENTATION: u16 = 0x0112;
const TAG_DATETIME: u16 = 0x0132;
const TAG_EXIF_IFD: u16 = 0x8769;
const TAG_GPS_IFD: u16 = 0x8825;
const TAG_DATETIME_DIGITIZED: u16 = 0x9004;
const TAG_DATETIME_ORIGINAL: u16 = 0x9003;
const GPS_TAG_LAT_REF: u16 = 0x0001;
const GPS_TAG_LAT: u16 = 0x0002;
const GPS_TAG_LON_REF: u16 = 0x0003;
const GPS_TAG_LON: u16 = 0x0004;
const EXIF_IFD_MAX_ENTRIES: usize = 1_024;
const GPS_SCALE_E7: f64 = 10_000_000.0;

fn png_header(head: &[u8]) -> Result<PhotoHeader, PhotoError> {
    if head.len() < 24 {
        return Err(PhotoError::Unsupported);
    }
    let ihdr_len = u32::from_be_bytes(head[8..12].try_into().expect("04")) as usize;
    if head[12..16] != *b"IHDR" || ihdr_len < 13 || head.len() < 16 + ihdr_len {
        return Err(PhotoError::Unsupported);
    }
    let ihdr = &head[16..16 + ihdr_len];
    let width = u32::from_be_bytes(ihdr[0..4].try_into().expect("04"));
    let height = u32::from_be_bytes(ihdr[4..8].try_into().expect("04"));
    let exif = png_exif(head);
    Ok(PhotoHeader {
        width,
        height,
        orientation: exif.orientation,
        capture_ms: exif.capture_ms,
        gps_lat_e7: exif.gps_lat_e7,
        gps_lon_e7: exif.gps_lon_e7,
    })
}

/// Scan PNG ancillary chunks for the registered `eXIf` chunk. The head is
/// already bounded to 256 KiB, so malformed length fields only affect whether
/// metadata can be found; no allocation is made from them.
fn png_exif(head: &[u8]) -> PhotoExif {
    let mut pos = 8usize;
    while pos.checked_add(8).is_some_and(|x| x <= head.len()) {
        let Ok(size) = usize::try_from(u32::from_be_bytes(
            head[pos..pos + 4].try_into().expect("04"),
        )) else {
            return PhotoExif::default();
        };
        let typ = &head[pos + 4..pos + 8];
        let Some(data_end) = pos.checked_add(8).and_then(|x| x.checked_add(size)) else {
            return PhotoExif::default();
        };
        if data_end > head.len() {
            return PhotoExif::default();
        }
        if typ == b"eXIf" {
            return parse_exif_tiff(&head[data_end - size..data_end]);
        }
        if typ == b"IDAT" {
            return PhotoExif::default();
        }
        let Some(next) = data_end.checked_add(4) else {
            return PhotoExif::default();
        };
        pos = next;
    }
    PhotoExif::default()
}

/// Minimal JPEG segment walk for APP1-Exif/TIFF orientation, capture time
/// and GPS. Only the bounded head slice is inspected.
fn jpeg_header(head: &[u8]) -> Result<PhotoHeader, PhotoError> {
    let mut exif = PhotoExif::default();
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
                if i + 6 < head.len() {
                    height = u16::from_be_bytes(head[i + 3..i + 5].try_into().expect("02")) as u32;
                    width = u16::from_be_bytes(head[i + 5..i + 7].try_into().expect("02")) as u32;
                }
                let seg = seg_len(head, i).ok_or(PhotoError::Unsupported)?;
                i += usize::from(seg);
            }
            0xE1 => {
                let Some(payload) = i.checked_add(2) else {
                    return Err(PhotoError::Unsupported);
                };
                if head
                    .get(payload..)
                    .is_some_and(|rest| rest.starts_with(b"Exif\0\0"))
                {
                    let Some(tiff_start) = payload.checked_add(6) else {
                        return Err(PhotoError::Unsupported);
                    };
                    if let Some(tiff) = head.get(tiff_start..) {
                        merge_exif(&mut exif, parse_exif_tiff(tiff));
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
        orientation: exif.orientation.clamp(0, 8),
        capture_ms: exif.capture_ms,
        gps_lat_e7: exif.gps_lat_e7,
        gps_lon_e7: exif.gps_lon_e7,
    })
}

fn merge_exif(dst: &mut PhotoExif, src: PhotoExif) {
    if dst.orientation == 0 {
        dst.orientation = src.orientation;
    }
    if dst.capture_ms.is_none() {
        dst.capture_ms = src.capture_ms;
    }
    if dst.gps_lat_e7.is_none() {
        dst.gps_lat_e7 = src.gps_lat_e7;
    }
    if dst.gps_lon_e7.is_none() {
        dst.gps_lon_e7 = src.gps_lon_e7;
    }
}

fn parse_exif_tiff(tiff: &[u8]) -> PhotoExif {
    let Some(tiff) = Tiff::new(tiff) else {
        return PhotoExif::default();
    };
    let Some(ifd0) = tiff.first_ifd() else {
        return PhotoExif::default();
    };
    let orientation = tiff.orientation(ifd0).unwrap_or(0);
    let capture_ms = tiff
        .sub_ifd(ifd0, TAG_EXIF_IFD)
        .and_then(|exif_ifd| {
            tiff.datetime_ifd(exif_ifd)
                .or_else(|| tiff.datetime_ifd_with(exif_ifd, TAG_DATETIME_DIGITIZED))
        })
        .or_else(|| tiff.datetime_ifd_with(ifd0, TAG_DATETIME));
    let gps = tiff
        .sub_ifd(ifd0, TAG_GPS_IFD)
        .and_then(|gps_ifd| tiff.gps(gps_ifd));
    PhotoExif {
        orientation,
        capture_ms,
        gps_lat_e7: gps.map(|(lat, _)| lat),
        gps_lon_e7: gps.map(|(_, lon)| lon),
    }
}

#[derive(Debug, Clone, Copy)]
struct Tiff<'a> {
    bytes: &'a [u8],
    le: bool,
}

#[derive(Debug, Clone, Copy)]
struct TiffEntry {
    base: usize,
    value_type: u16,
    count: u32,
}

impl<'a> Tiff<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() < 8 {
            return None;
        }
        let le = match &bytes[0..2] {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        if Self::read_u16_at(bytes, le, 2)? != TIFF_MAGIC {
            return None;
        }
        Some(Self { bytes, le })
    }

    fn first_ifd(&self) -> Option<usize> {
        let offset = self.read_u32(4)? as usize;
        if offset < 8 || offset >= self.bytes.len() {
            return None;
        }
        Some(offset)
    }

    fn read_u16_at(bytes: &[u8], le: bool, offset: usize) -> Option<u16> {
        let raw = bytes.get(offset..offset.checked_add(2)?)?;
        let arr = <[u8; 2]>::try_from(raw).ok()?;
        Some(if le {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        })
    }

    fn read_u16(&self, offset: usize) -> Option<u16> {
        Self::read_u16_at(self.bytes, self.le, offset)
    }

    fn read_u32(&self, offset: usize) -> Option<u32> {
        read_u32_at(self.bytes, self.le, offset)
    }

    fn entry(&self, ifd: usize, tag: u16) -> Option<TiffEntry> {
        let count = self.read_u16(ifd)? as usize;
        if count > EXIF_IFD_MAX_ENTRIES {
            return None;
        }
        for index in 0..count {
            let base = 2usize.checked_add(index.checked_mul(12)?)?;
            if base.checked_add(12)? > self.bytes.len() {
                return None;
            }
            let entry_tag = self.read_u16(ifd.checked_add(base)?)?;
            if entry_tag != tag {
                continue;
            }
            let entry_base = ifd.checked_add(base)?;
            return Some(TiffEntry {
                base: entry_base,
                value_type: self.read_u16(entry_base.checked_add(2)?)?,
                count: self.read_u32(entry_base.checked_add(4)?)?,
            });
        }
        None
    }

    fn entry_value_u32(&self, ifd: usize, tag: u16) -> Option<u32> {
        let entry = self.entry(ifd, tag)?;
        if entry.value_type != 4 {
            return None;
        }
        self.read_u32(entry.base.checked_add(8)?)
    }

    fn orientation(&self, ifd: usize) -> Option<u8> {
        let entry = self.entry(ifd, TAG_ORIENTATION)?;
        if entry.value_type != 3 {
            return None;
        }
        self.read_u16(entry.base.checked_add(8)?)
            .map(|value| value.clamp(1, 8) as u8)
    }

    fn sub_ifd(&self, ifd: usize, tag: u16) -> Option<usize> {
        let offset = self.entry_value_u32(ifd, tag)? as usize;
        if offset < 8 || offset >= self.bytes.len() {
            return None;
        }
        Some(offset)
    }

    fn datetime_ifd(&self, ifd: usize) -> Option<i64> {
        self.datetime_ifd_with(ifd, TAG_DATETIME_ORIGINAL)
    }

    fn datetime_ifd_with(&self, ifd: usize, tag: u16) -> Option<i64> {
        let bytes = self.entry_bytes(ifd, tag)?;
        parse_exif_datetime(bytes)
    }

    fn entry_bytes(&self, ifd: usize, tag: u16) -> Option<&'a [u8]> {
        let entry = self.entry(ifd, tag)?;
        let size = tiff_type_size(entry.value_type)?;
        let len = usize::try_from(entry.count.checked_mul(size as u32)?).ok()?;
        let offset = if len <= 4 {
            entry.base.checked_add(8)?
        } else {
            let offset = self.read_u32(entry.base.checked_add(8)?)? as usize;
            if offset >= self.bytes.len() {
                return None;
            }
            offset
        };
        self.bytes.get(offset..offset.checked_add(len)?)
    }

    fn rationals(&self, ifd: usize, tag: u16, count: usize) -> Option<Vec<(u32, u32)>> {
        let bytes = self.entry_bytes(ifd, tag)?;
        let expected = count.checked_mul(8)?;
        if bytes.len() != expected {
            return None;
        }
        let mut out = Vec::with_capacity(count);
        for index in 0..count {
            let start = index.checked_mul(8)?;
            let num = read_u32_at(bytes, self.le, start)?;
            let den = read_u32_at(bytes, self.le, start.checked_add(4)?)?;
            if den == 0 {
                return None;
            }
            out.push((num, den));
        }
        Some(out)
    }

    fn gps(&self, ifd: usize) -> Option<(i32, i32)> {
        let lat_ref = self.gps_ref(ifd, GPS_TAG_LAT_REF).unwrap_or(b'N');
        let lon_ref = self.gps_ref(ifd, GPS_TAG_LON_REF).unwrap_or(b'E');
        if !matches!(lat_ref, b'N' | b'S') || !matches!(lon_ref, b'E' | b'W') {
            return None;
        }
        let lat = self.gps_decimal(ifd, GPS_TAG_LAT, 90.0)?;
        let lon = self.gps_decimal(ifd, GPS_TAG_LON, 180.0)?;
        let lat_e7 = scale_e7(if lat_ref == b'S' { -lat } else { lat })?;
        let lon_e7 = scale_e7(if lon_ref == b'W' { -lon } else { lon })?;
        Some((lat_e7, lon_e7))
    }

    fn gps_ref(&self, ifd: usize, tag: u16) -> Option<u8> {
        let bytes = self.entry_bytes(ifd, tag)?;
        bytes.first().copied().map(|b| b.to_ascii_uppercase())
    }

    fn gps_decimal(&self, ifd: usize, tag: u16, max_degrees: f64) -> Option<f64> {
        let parts = self.rationals(ifd, tag, 3)?;
        let mut total = 0.0f64;
        for (index, (num, den)) in parts.iter().enumerate() {
            let value = f64::from(*num) / f64::from(*den);
            if !value.is_finite() {
                return None;
            }
            match index {
                0 if value > max_degrees => return None,
                1 | 2 if value >= 60.0 => return None,
                _ => {}
            }
            let divisor = match index {
                0 => 1.0,
                1 => 60.0,
                _ => 3_600.0,
            };
            total += value / divisor;
        }
        if !total.is_finite() || total > max_degrees {
            return None;
        }
        Some(total)
    }
}

fn read_u32_at(bytes: &[u8], le: bool, offset: usize) -> Option<u32> {
    let raw = bytes.get(offset..offset.checked_add(4)?)?;
    let arr = <[u8; 4]>::try_from(raw).ok()?;
    Some(if le {
        u32::from_le_bytes(arr)
    } else {
        u32::from_be_bytes(arr)
    })
}

fn tiff_type_size(value_type: u16) -> Option<usize> {
    match value_type {
        1 | 2 | 6 | 7 => Some(1),
        3 => Some(2),
        4 | 9 | 11 => Some(4),
        5 | 10 | 12 => Some(8),
        _ => None,
    }
}

fn parse_exif_datetime(bytes: &[u8]) -> Option<i64> {
    let text = bytes
        .iter()
        .position(|b| *b == 0)
        .map_or(bytes, |end| &bytes[..end]);
    if text.len() < 19 {
        return None;
    }
    if text[4] != b':'
        || text[7] != b':'
        || text[10] != b' '
        || text[13] != b':'
        || text[16] != b':'
    {
        return None;
    }
    let year = parse_fixed_u32(&text[0..4])?;
    let month = parse_fixed_u32(&text[5..7])?;
    let day = parse_fixed_u32(&text[8..10])?;
    let hour = parse_fixed_u32(&text[11..13])?;
    let minute = parse_fixed_u32(&text[14..16])?;
    let second = parse_fixed_u32(&text[17..19])?;
    if !(1..=9999).contains(&year) || !valid_date(year, month, day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(i64::from(year), i64::from(month), i64::from(day))?;
    let seconds = days.checked_mul(86_400)?
        + i64::from(hour).checked_mul(3_600)?
        + i64::from(minute).checked_mul(60)?
        + i64::from(second);
    seconds.checked_mul(1_000)
}

fn parse_fixed_u32(bytes: &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for byte in bytes {
        let digit = byte.checked_sub(b'0')?;
        if digit > 9 {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(digit))?;
    }
    Some(value)
}

fn valid_date(year: u32, month: u32, day: u32) -> bool {
    if !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= max
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let year = year.checked_sub(if month <= 2 { 1 } else { 0 })?;
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era.checked_mul(400)?;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year =
        (153 * shifted_month + 2) / 5 + day.checked_sub(1)? + year_of_era.checked_mul(365)?;
    let day_of_era = day_of_year + year_of_era / 4 - year_of_era / 100;
    era.checked_mul(146_097)?
        .checked_add(day_of_era)?
        .checked_sub(719_468)
}

fn scale_e7(value: f64) -> Option<i32> {
    if !value.is_finite() {
        return None;
    }
    let scaled = (value * GPS_SCALE_E7).round();
    if scaled < f64::from(i32::MIN) || scaled > f64::from(i32::MAX) {
        return None;
    }
    Some(scaled as i32)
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

/// Decode-level pipeline; refuses oversized planes by policy.
pub fn photo_metrics(path: &std::path::Path) -> Result<PhotoMetrics, PhotoError> {
    let header = photo_header(path)?;
    if decode_policy_refused(header) {
        // header-only result; decode declined (bounds, doc §6)
        return Ok(PhotoMetrics {
            header,
            ..PhotoMetrics::default()
        });
    }
    let img = match decode_image_for_header(path, header) {
        Ok(img) => img,
        // Corrupt pixel payloads still have header-grade L0 facts. Keep the
        // metrics themselves absent rather than pretending they were computed.
        Err(PhotoError::Unsupported) => {
            return Ok(PhotoMetrics {
                header,
                ..PhotoMetrics::default()
            });
        }
        Err(e) => return Err(e),
    };
    Ok(photo_metrics_of(&img, header))
}

fn decode_policy_refused(header: PhotoHeader) -> bool {
    header.width == 0
        || header.height == 0
        || header.width > PHOTO_DECODE_MAX_AXIS
        || header.height > PHOTO_DECODE_MAX_AXIS
        || u64::from(header.width)
            .checked_mul(u64::from(header.height))
            .is_none_or(|pixels| pixels > PHOTO_DECODE_MAX_PIXELS)
}

fn decode_image_for_header(
    path: &std::path::Path,
    _header: PhotoHeader,
) -> Result<DynamicImage, PhotoError> {
    image::ImageReader::open(path)
        .map_err(PhotoError::Io)?
        .with_guessed_format()
        .map_err(|_| PhotoError::Unsupported)?
        .decode()
        .map_err(|_| PhotoError::Unsupported)
}

/// Bounded ≤512-axis luma pre-scale shared by the identity summaries.
fn gray_small_of(img: &DynamicImage) -> GrayImage {
    if img.width() > 512 || img.height() > 512 {
        img.thumbnail(512, 512).to_luma8()
    } else {
        img.to_luma8()
    }
}

/// DCT pHash alone: the 32×32 gray thumbnail and nothing else. Keyframe
/// lanes need identity evidence per frame but never the PDQ/sharpness/
/// exposure work of [`photo_metrics_of`].
fn phash_of_image(img: &DynamicImage) -> u64 {
    dct_phash(&thumbnail(&gray_small_of(img), 32, 32))
}

/// Pure pipeline over a decoded image (tests drive this directly).
#[must_use]
pub fn photo_metrics_of(img: &DynamicImage, header: PhotoHeader) -> PhotoMetrics {
    if img.width() == 0 || img.height() == 0 {
        return PhotoMetrics {
            header,
            ..PhotoMetrics::default()
        };
    }
    // Bounded pre-scale (user directive 2026-09-12: low resolution first for
    // speed). pHash uses a 32×32 gray thumbnail; PDQ uses a square 192×192
    // gray grid. Pre-scaling once at <=512 axis avoids a full-res luma
    // conversion feeding both fixed-size summaries.
    let gray_small = gray_small_of(img);
    let gray32 = thumbnail(&gray_small, 32, 32);
    let gray192 = resize(&gray_small, PDQ_SIZE, PDQ_SIZE, FilterType::Triangle);
    let phash = dct_phash(&gray32);
    let pdq = pdq_hash_gray(&gray192);
    let (sharpness, exposure) = sharpness_exposure(&gray32);
    PhotoMetrics {
        header,
        phash: Some(phash),
        pdq: Some(pdq),
        sharpness: Some(sharpness),
        exposure: Some(exposure),
    }
}

const PDQ_N: usize = PDQ_SIZE as usize;
const PDQ_K: usize = PDQ_DCT_AXIS;

struct PdqDctTable {
    cos: [[f32; PDQ_K]; PDQ_N],
}

#[allow(clippy::needless_range_loop)]
fn pdq_dct_table() -> &'static PdqDctTable {
    static TABLE: std::sync::OnceLock<PdqDctTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut cos = [[0.0f32; PDQ_K]; PDQ_N];
        for n in 0..PDQ_N {
            for k in 0..PDQ_K {
                cos[n][k] =
                    (std::f32::consts::PI / (PDQ_N as f32) * (n as f32 + 0.5) * (k as f32)).cos();
            }
        }
        PdqDctTable { cos }
    })
}

/// Compute the project's 256-bit PDQ-family digest from a 192×192 gray grid.
#[must_use]
#[allow(clippy::needless_range_loop)]
pub fn pdq_hash_gray(gray: &GrayImage) -> [u8; PDQ_BYTES] {
    let mut out = [0u8; PDQ_BYTES];
    if gray.width() != PDQ_SIZE || gray.height() != PDQ_SIZE {
        return out;
    }
    let table = pdq_dct_table();
    let mut row_coefs = [[0.0f32; PDQ_K]; PDQ_N];
    for y in 0..PDQ_N {
        for k in 0..PDQ_K {
            let mut sum = 0.0f32;
            for x in 0..PDQ_N {
                sum += f32::from(gray.get_pixel(x as u32, y as u32).0[0]) * table.cos[x][k];
            }
            row_coefs[y][k] = sum;
        }
    }
    let mut coeffs = [[0.0f32; PDQ_K]; PDQ_K];
    for k1 in 0..PDQ_K {
        for k2 in 0..PDQ_K {
            let mut sum = 0.0f32;
            for y in 0..PDQ_N {
                sum += row_coefs[y][k1] * table.cos[y][k2];
            }
            coeffs[k1][k2] = sum;
        }
    }

    let mut ac = [0.0f32; PDQ_K * PDQ_K - 1];
    let mut index = 0usize;
    for x in 0..PDQ_K {
        for y in 0..PDQ_K {
            if x == 0 && y == 0 {
                continue;
            }
            ac[index] = coeffs[x][y];
            index += 1;
        }
    }
    ac.sort_by(f32::total_cmp);
    let median = ac[ac.len() / 2];
    let mut index = 0usize;
    for x in 0..PDQ_K {
        for y in 0..PDQ_K {
            if x == 0 && y == 0 {
                continue;
            }
            if coeffs[x][y] > median {
                out[index / 8] |= 1u8 << (index % 8);
            }
            index += 1;
        }
    }
    let parity = out[..PDQ_BYTES - 1]
        .iter()
        .map(|byte| byte.count_ones())
        .sum::<u32>();
    if parity % 2 == 1 {
        out[PDQ_BYTES - 1] |= 0x80;
    }
    out
}

/// Hamming distance between two PDQ-family digests.
#[must_use]
pub fn pdq_hamming(left: &[u8; PDQ_BYTES], right: &[u8; PDQ_BYTES]) -> u32 {
    left.iter()
        .zip(right.iter())
        .map(|(a, b)| (a ^ b).count_ones())
        .sum()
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
    if decode_policy_refused(header) {
        return Err(PhotoError::TooLarge(
            u64::from(header.width).saturating_mul(u64::from(header.height)),
        ));
    }
    // `into_rgb8` consumes the decoded plane instead of cloning it: for the
    // RGB8 (JPEG) case the 24MP ceiling is one plane, not two.
    let rgb = decode_image_for_header(path, header)?.into_rgb8();
    Ok((rgb.width(), rgb.height(), rgb.into_raw()))
}

/// Self-contained photo pipeline (perf ruling 2026-09-12): one struct owns
/// the bounded decode, the shared RGB frame, and every shrink step. Engine
/// code passes this opaque value between the content lanes and the
/// identity-metrics step — all downscale/crop/filter math stays inside
/// ps-media, so a pipeline change never spreads across crates.
#[must_use]
pub struct PhotoFrame {
    header: PhotoHeader,
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl PhotoFrame {
    /// Bounded decode (header guards → full rgb8). Same caps as
    /// [`photo_rgb_frame`]: axis/area guards run BEFORE allocation from a
    /// corrupt/malicious header.
    pub fn decode(path: &std::path::Path) -> Result<Self, PhotoError> {
        let header = photo_header(path)?;
        if decode_policy_refused(header) {
            return Err(PhotoError::TooLarge(
                u64::from(header.width).saturating_mul(u64::from(header.height)),
            ));
        }
        // Consume the decoded plane (no clone): see `photo_rgb_frame`.
        let rgb = decode_image_for_header(path, header)?.into_rgb8();
        Ok(Self {
            header,
            width: rgb.width(),
            height: rgb.height(),
            rgb: rgb.into_raw(),
        })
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
        Ok(Self {
            header: PhotoHeader {
                width,
                height,
                ..PhotoHeader::default()
            },
            width,
            height,
            rgb,
        })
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
        RgbImage::from_raw(self.width, self.height, self.rgb)
            .map(|raw| photo_metrics_of(&DynamicImage::ImageRgb8(raw), self.header))
    }

    /// Identity-only summary over the SAME handed decode: the DCT pHash
    /// without PDQ/sharpness/exposure. Video keyframe lanes decode one frame
    /// once and need both the visual models and the identity tail, so this
    /// must not force a second JPEG decode.
    #[must_use]
    pub fn into_phash(self) -> u64 {
        // Invariant: both constructors refuse width/height == 0 and any
        // buffer whose length is not w*h*3, so `from_raw` cannot reject it.
        let raw = RgbImage::from_raw(self.width, self.height, self.rgb)
            .expect("PhotoFrame rgb layout invariant");
        phash_of_image(&DynamicImage::ImageRgb8(raw))
    }

    /// Borrowing variant of [`Self::into_phash`] for callers that still need
    /// the RGB plane afterwards (the video keyframe lane feeds the model
    /// pipeline and the pHash tail from ONE decode). The copy is bounded by
    /// the caller's decode policy: at most `PHOTO_DECODE_MAX_PIXELS * 3`
    /// bytes for the frame's lifetime, never a full-resolution re-decode.
    #[must_use]
    pub fn phash(&self) -> u64 {
        let raw = RgbImage::from_raw(self.width, self.height, self.rgb.clone())
            .expect("PhotoFrame rgb layout invariant");
        phash_of_image(&DynamicImage::ImageRgb8(raw))
    }
}

pub fn format_of_ext(ext: &str) -> ImageFormat {
    match ext {
        "png" => ImageFormat::Png,
        _ => ImageFormat::Jpeg,
    }
}

#[cfg(feature = "test-support")]
fn push_test_tiff_entry(out: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: [u8; 4]) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&value);
}

#[cfg(feature = "test-support")]
fn test_tiff_u32_at(offset: usize) -> [u8; 4] {
    u32::try_from(offset)
        .expect("test exif offsets fit u32")
        .to_le_bytes()
}

#[cfg(feature = "test-support")]
fn patch_test_u32(out: &mut [u8], offset: usize, value: usize) {
    out[offset..offset + 4].copy_from_slice(&test_tiff_u32_at(value));
}

#[cfg(feature = "test-support")]
fn test_gps_rational(deg: u32, min: u32, sec: u32) -> [u8; 24] {
    let mut out = [0u8; 24];
    let nums = [deg, min, sec];
    for (index, num) in nums.iter().enumerate() {
        let base = index * 8;
        out[base..base + 4].copy_from_slice(&num.to_le_bytes());
        out[base + 4..base + 8].copy_from_slice(&1u32.to_le_bytes());
    }
    out
}

/// Deterministic synthetic TIFF payload used by cross-crate tests: orientation
/// 6, DateTimeOriginal `2026:09:16 12:34:56`, GPS 31°02'30"S 121°30'0"W.
#[cfg(feature = "test-support")]
pub fn test_exif_tiff_bytes() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());

    let exif_ifd_start = 8 + 2 + 3 * 12 + 4;
    out.extend_from_slice(&3u16.to_le_bytes());
    push_test_tiff_entry(&mut out, TAG_ORIENTATION, 3, 1, [6, 0, 0, 0]);
    push_test_tiff_entry(
        &mut out,
        TAG_EXIF_IFD,
        4,
        1,
        test_tiff_u32_at(exif_ifd_start),
    );
    let gps_entry = out.len();
    push_test_tiff_entry(&mut out, TAG_GPS_IFD, 4, 1, [0, 0, 0, 0]);
    out.extend_from_slice(&0u32.to_le_bytes());

    assert_eq!(out.len(), exif_ifd_start);
    out.extend_from_slice(&1u16.to_le_bytes());
    let datetime_entry = out.len();
    push_test_tiff_entry(&mut out, TAG_DATETIME_ORIGINAL, 2, 20, [0, 0, 0, 0]);
    out.extend_from_slice(&0u32.to_le_bytes());
    let datetime_offset = out.len();
    patch_test_u32(&mut out, datetime_entry + 8, datetime_offset);
    out.extend_from_slice(b"2026:09:16 12:34:56\0");

    let gps_ifd_start = out.len();
    patch_test_u32(&mut out, gps_entry + 8, gps_ifd_start);
    out.extend_from_slice(&4u16.to_le_bytes());
    let data_start = gps_ifd_start + 2 + 4 * 12 + 4;
    let lat = data_start;
    let lon = lat + 24;
    push_test_tiff_entry(&mut out, GPS_TAG_LAT_REF, 2, 2, [b'S', 0, 0, 0]);
    push_test_tiff_entry(&mut out, GPS_TAG_LAT, 5, 3, test_tiff_u32_at(lat));
    push_test_tiff_entry(&mut out, GPS_TAG_LON_REF, 2, 2, [b'W', 0, 0, 0]);
    push_test_tiff_entry(&mut out, GPS_TAG_LON, 5, 3, test_tiff_u32_at(lon));
    out.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(out.len(), data_start);

    out.extend_from_slice(&test_gps_rational(31, 2, 30));
    out.extend_from_slice(&test_gps_rational(121, 30, 0));
    out
}

/// Minimal JPEG container carrying [`test_exif_tiff_bytes`] plus an SOF0
/// segment. Pixel entropy is intentionally absent: this fixture exercises
/// header-grade EXIF capture/GPS persistence without depending on a decoder.
#[cfg(feature = "test-support")]
pub fn test_exif_jpeg_bytes() -> Vec<u8> {
    let tiff = test_exif_tiff_bytes();
    let mut jpeg = vec![0xFF, 0xD8];
    jpeg.extend_from_slice(&[0xFF, 0xE1]);
    let segment_len = u16::try_from(tiff.len() + 8).expect("test exif fits segment");
    jpeg.extend_from_slice(&segment_len.to_be_bytes());
    jpeg.extend_from_slice(b"Exif\0\0");
    jpeg.extend_from_slice(&tiff);
    jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 8, 0, 12, 0, 20, 3]);
    jpeg.extend_from_slice(&[1, 17, 0, 2, 17, 0, 3, 17, 0]);
    jpeg.extend_from_slice(&[0xFF, 0xD9]);
    jpeg
}

#[cfg(feature = "test-support")]
pub fn test_photo_jpeg_bytes(side: u32, value: u8) -> Vec<u8> {
    let side = side.clamp(1, 64);
    let mut img = RgbImage::new(side, side);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = image::Rgb([
            value.wrapping_add(u8::try_from(x).unwrap_or(255)),
            value,
            value.wrapping_add(u8::try_from(y).unwrap_or(255)),
        ]);
    }
    let mut out = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::Cursor::new(&mut out), 95);
    encoder
        .encode_image(&img)
        .expect("test jpeg encoder accepts its deterministic fixture");
    out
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
    fn pdq_digest_is_deterministic_parity_bounded_and_discriminative() {
        let dir = tmp_dir("pdq");
        let gradient = write_jpeg(&dir, "grad-pdq.jpg", |x, y| {
            [
                u8::try_from(x * 5).unwrap_or(255),
                u8::try_from(y * 5).unwrap_or(255),
                77,
            ]
        });
        let flat = write_jpeg(&dir, "flat-pdq.jpg", |_, _| [90, 90, 90]);
        let checker = write_jpeg(&dir, "checker-pdq.jpg", |x, y| {
            let on = ((x / 6) + (y / 6)).is_multiple_of(2);
            if on { [230, 230, 230] } else { [25, 25, 25] }
        });
        let a1 = photo_metrics(&gradient).expect("gradient metrics");
        let a2 = photo_metrics(&gradient).expect("gradient metrics repeat");
        let b = photo_metrics(&flat).expect("flat metrics");
        let c = photo_metrics(&checker).expect("checker metrics");
        let pdq_a1 = a1.pdq.expect("pdq present");
        assert_eq!(pdq_a1, a2.pdq.expect("pdq present repeat"));
        let parity = pdq_a1.iter().map(|b| b.count_ones()).sum::<u32>();
        assert_eq!(parity % 2, 0, "PDQ uses an even-parity final bit");
        let distance = pdq_hamming(&pdq_a1, &b.pdq.expect("flat pdq"));
        assert!(distance <= PDQ_BYTES as u32 * 8);
        assert!(
            distance > 0 || pdq_a1 != b.pdq.unwrap(),
            "distinct images produce a measurable pdq difference"
        );
        let checker_distance = pdq_hamming(&c.pdq.expect("checker pdq"), &pdq_a1);
        assert!(checker_distance <= PDQ_BYTES as u32 * 8);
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
    fn decode_policy_boundaries_are_inclusive_and_exact() {
        let header = |width: u32, height: u32| PhotoHeader {
            width,
            height,
            ..PhotoHeader::default()
        };
        // Full-screen screenshot tier (the neutral-114 text-question fixture).
        assert_eq!(6560u64 * 2560u64, 16_793_600);
        assert!(!decode_policy_refused(header(6560, 2560)));
        // 24MP full-frame tier decodes; one row past the cap does not.
        assert_eq!(6_000u64 * 4_000u64, PHOTO_DECODE_MAX_PIXELS);
        assert!(!decode_policy_refused(header(6_000, 4_000)));
        assert!(decode_policy_refused(header(6_000, 4_001)));
        // The axis cap is inclusive on both axes (boundary and boundary + 1).
        assert!(!decode_policy_refused(header(PHOTO_DECODE_MAX_AXIS, 1)));
        assert!(!decode_policy_refused(header(1, PHOTO_DECODE_MAX_AXIS)));
        assert!(decode_policy_refused(header(PHOTO_DECODE_MAX_AXIS + 1, 1)));
        assert!(decode_policy_refused(header(1, PHOTO_DECODE_MAX_AXIS + 1)));
        // Degenerate headers are refused even though zero pixels is under cap.
        assert!(decode_policy_refused(header(0, 1)));
        assert!(decode_policy_refused(header(1, 0)));
        // u32 extremes trip the axis guard before any area multiplication.
        assert!(decode_policy_refused(header(u32::MAX, u32::MAX)));
    }

    #[test]
    fn screenshot_tier_above_the_old_cap_decodes() {
        // Regression for the neutral-114 text questions: the real 6560x2560
        // screenshot (16.79MP) was refused at the old 16.32MP cap, which
        // skipped OCR for the whole file. Solid colour keeps the encoded
        // bytes tiny; the decode itself is what this test exercises.
        let dir = tmp_dir("screenshot-tier");
        let path = dir.join("shot.jpg");
        let mut rgb = RgbImage::new(6560, 2560);
        for px in rgb.pixels_mut() {
            *px = image::Rgb([12, 34, 56]);
        }
        rgb.save_with_format(&path, ImageFormat::Jpeg)
            .expect("encode screenshot tier");
        drop(rgb);
        let frame = PhotoFrame::decode(&path).expect("16.79MP screenshot decodes");
        assert_eq!((frame.width(), frame.height()), (6560, 2560));
        assert_eq!(frame.rgb().len(), 6560 * 2560 * 3);
        let metrics = photo_metrics(&path).expect("metrics");
        assert!(
            metrics.phash.is_some(),
            "identity lane runs above the old cap"
        );
    }

    #[test]
    fn metrics_of_empty_image_is_zero_without_panic() {
        let empty = DynamicImage::new_rgb8(0, 0);
        let metrics = photo_metrics_of(
            &empty,
            PhotoHeader {
                width: 0,
                height: 0,
                ..PhotoHeader::default()
            },
        );
        assert_eq!(metrics.phash, None);
        assert_eq!(metrics.pdq, None);
    }

    #[test]
    fn jpeg_truncated_app1_exif_is_rejected_without_panic() {
        let dir = tmp_dir("exif-trunc");
        let path = dir.join("trunc.jpg");
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x02];
        bytes.extend_from_slice(b"Ex");
        std::fs::write(&path, bytes).expect("write truncated jpeg");
        assert!(matches!(photo_header(&path), Err(PhotoError::Unsupported)));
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

    #[test]
    fn frame_phash_matches_the_metrics_phash_on_one_decode() {
        let dir = tmp_dir("pipeline-phash");
        let jpg = write_jpeg(&dir, "p.jpg", |x, y| {
            [
                u8::try_from(x * 5).unwrap_or(255),
                u8::try_from(y * 9).unwrap_or(255),
                44,
            ]
        });
        // Borrowing variant (model lane + identity tail share one decode)
        // must agree with the owning metrics path exactly.
        let borrowed = PhotoFrame::decode(&jpg).expect("decode").phash();
        let metrics = PhotoFrame::decode(&jpg)
            .expect("decode")
            .into_metrics()
            .expect("metrics");
        assert_ne!(borrowed, 0);
        assert_eq!(metrics.phash, Some(borrowed));
        assert_eq!(
            PhotoFrame::decode(&jpg).expect("decode").into_phash(),
            borrowed
        );
    }

    fn push_tiff_entry(out: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: [u8; 4]) {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value);
    }

    fn u32_at(offset: usize) -> [u8; 4] {
        u32::try_from(offset)
            .expect("test exif offsets fit u32")
            .to_le_bytes()
    }

    fn patch_u32(out: &mut [u8], offset: usize, value: usize) {
        out[offset..offset + 4].copy_from_slice(&u32_at(value));
    }

    fn gps_rational(deg: u32, min: u32, sec: u32) -> [u8; 24] {
        let mut out = [0u8; 24];
        let nums = [deg, min, sec];
        for (index, num) in nums.iter().enumerate() {
            let base = index * 8;
            out[base..base + 4].copy_from_slice(&num.to_le_bytes());
            out[base + 4..base + 8].copy_from_slice(&1u32.to_le_bytes());
        }
        out
    }

    fn build_test_tiff() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());

        let exif_ifd_start = 8 + 2 + 3 * 12 + 4;
        out.extend_from_slice(&3u16.to_le_bytes());
        push_tiff_entry(&mut out, TAG_ORIENTATION, 3, 1, [6, 0, 0, 0]);
        let _exif_entry = out.len();
        push_tiff_entry(&mut out, TAG_EXIF_IFD, 4, 1, u32_at(exif_ifd_start));
        let gps_entry = out.len();
        push_tiff_entry(&mut out, TAG_GPS_IFD, 4, 1, [0, 0, 0, 0]);
        out.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(out.len(), exif_ifd_start);
        out.extend_from_slice(&1u16.to_le_bytes());
        let datetime_entry = out.len();
        push_tiff_entry(&mut out, TAG_DATETIME_ORIGINAL, 2, 20, [0, 0, 0, 0]);
        out.extend_from_slice(&0u32.to_le_bytes());
        let datetime_offset = out.len();
        patch_u32(&mut out, datetime_entry + 8, datetime_offset);
        out.extend_from_slice(b"2026:09:16 12:34:56\0");

        let gps_ifd_start = out.len();
        patch_u32(&mut out, gps_entry + 8, gps_ifd_start);
        out.extend_from_slice(&4u16.to_le_bytes());
        let data_start = gps_ifd_start + 2 + 4 * 12 + 4;
        let lat = data_start;
        let lon = lat + 24;
        push_tiff_entry(&mut out, GPS_TAG_LAT_REF, 2, 2, [b'S', 0, 0, 0]);
        push_tiff_entry(&mut out, GPS_TAG_LAT, 5, 3, u32_at(lat));
        push_tiff_entry(&mut out, GPS_TAG_LON_REF, 2, 2, [b'W', 0, 0, 0]);
        push_tiff_entry(&mut out, GPS_TAG_LON, 5, 3, u32_at(lon));
        out.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(out.len(), data_start);

        out.extend_from_slice(&gps_rational(31, 2, 30));
        out.extend_from_slice(&gps_rational(121, 30, 0));
        out
    }

    #[test]
    fn exif_parser_reads_orientation_datetime_and_gps() {
        let expected_capture = parse_exif_datetime(b"2026:09:16 12:34:56").expect("valid datetime");
        let parsed = parse_exif_tiff(&build_test_tiff());
        assert_eq!(parsed.orientation, 6);
        assert_eq!(parsed.capture_ms, Some(expected_capture));
        assert_eq!(parsed.gps_lat_e7, Some(-310_416_667));
        assert_eq!(parsed.gps_lon_e7, Some(-1215000000));
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    #[test]
    fn exif_parser_rejects_malformed_structures_without_panicking() {
        let mut first_ifd_bad = build_test_tiff();
        let bad_ifd = first_ifd_bad.len();
        patch_u32(&mut first_ifd_bad, 4, bad_ifd);
        assert_eq!(parse_exif_tiff(&first_ifd_bad), PhotoExif::default());

        let mut gps_bad = build_test_tiff();
        let gps_entry = 8 + 2 + 2 * 12;
        let bad_gps = gps_bad.len();
        patch_u32(&mut gps_bad, gps_entry + 8, bad_gps);
        assert_eq!(parse_exif_tiff(&gps_bad).gps_lat_e7, None);

        let mut bad_magic = build_test_tiff();
        bad_magic[2] = 41;
        assert_eq!(parse_exif_tiff(&bad_magic), PhotoExif::default());

        let mut bad_date = build_test_tiff();
        let date_start = find_subslice(&bad_date, b"2026:09:16").expect("test date");
        bad_date[date_start] = b'-';
        assert_eq!(parse_exif_tiff(&bad_date).capture_ms, None);
    }

    #[test]
    fn exif_datetime_parser_validates_common_bounds() {
        assert_eq!(parse_exif_datetime(b"1970:01:01 00:00:00"), Some(0));
        assert_eq!(
            parse_exif_datetime(b"2000:02:29 23:59:59"),
            Some(951_868_799_000)
        );
        assert!(parse_exif_datetime(b"2026-02-30 00:00:00").is_none());
        assert!(parse_exif_datetime(b"2026/09/16 12:34:56").is_none());
        assert!(parse_exif_datetime(b"2026:09:16 24:00:00").is_none());
    }

    #[test]
    fn photo_header_carries_tiff_datetime_and_gps_via_jpeg_container() {
        let dir = tmp_dir("exif-jpeg");
        let tiff = build_test_tiff();
        let mut jpeg = vec![0xFF, 0xD8];
        jpeg.extend_from_slice(&[0xFF, 0xE1]);
        let segment_len = u16::try_from(tiff.len() + 8).expect("test exif fits segment");
        jpeg.extend_from_slice(&segment_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 8, 0, 12, 0, 20, 3]);
        jpeg.extend_from_slice(&[1, 17, 0, 2, 17, 0, 3, 17, 0]);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        let path = dir.join("exif.jpg");
        std::fs::write(&path, jpeg).unwrap();
        let header = photo_header(&path).expect("jpeg header");
        assert_eq!((header.width, header.height), (20, 12));
        assert_eq!(header.orientation, 6);
        assert!(header.capture_ms.is_some());
        assert_eq!(header.gps_lat_e7, Some(-310_416_667));
    }

    #[test]
    fn photo_error_display_is_stable() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        assert_eq!(PhotoError::Io(io).to_string(), "photo io: gone");
        assert_eq!(
            PhotoError::Unsupported.to_string(),
            "unsupported photo container"
        );
        assert_eq!(
            PhotoError::Skipped.to_string(),
            "photo decode skipped by policy"
        );
        assert_eq!(
            PhotoError::TooLarge(42).to_string(),
            "photo decode refused: 42 pixels above policy"
        );
        assert_eq!(
            PhotoError::Encode("bad jpeg".into()).to_string(),
            "photo encode failed: bad jpeg"
        );
    }
}
