//! Batch 2C photo metrics (authority doc §29 phase 2): header-grade
//! metadata (dimensions, EXIF orientation/make/model), DCT perceptual
//! hash, sharpness and exposure. Bounded decode: the pixel-plane work only
//! runs for files that fit the caps; header metadata never decodes.
//!
//! Thumbnail persistence (§29.1 bounded LRU preview cache) is a preview
//! plane concern — the identity-plane fingerprint here stores only the
//! fixed-size digests/metrics.

use image::imageops::{FilterType, resize, thumbnail};
use image::{ColorType, DynamicImage, GrayImage, ImageDecoder, ImageFormat, RgbImage};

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
/// decode hands its buffer to [`RgbImage`] directly (move, not clone). Photos
/// decode one at a time in the photo lane, so this is a per-upsert ceiling, not
/// a steady-state cost; [`PHOTO_DECODE_WORST_BYTES_PER_PIXEL`] carries the
/// larger progressive-JPEG figure the admission check budgets for.
/// Files above the cap keep header-grade metadata and are counted in
/// `photo_decode_refused`.
pub const PHOTO_DECODE_MAX_PIXELS: u64 = 24_000_000;
/// Refuse header dimensions above these on either axis. Checked before any
/// width*height math, so pathological aspect ratios never reach the product.
pub const PHOTO_DECODE_MAX_AXIS: u32 = 8_192;

/// Hard cap on the encoded size of a JPEG handed to the decoder.
///
/// `image` 0.25's `JpegDecoder::new` reads the **entire** encoded stream into
/// a `Vec` with an infallible `read_to_end` before any header is available,
/// and `image::Limits` does not cover that buffer. That made the encoded file
/// the one allocation in this lane that grew with untrusted file size and
/// could abort the process (`handle_alloc_error`) instead of deferring.
/// Refusing above this cap bounds it; the PNG decoder streams and needs no
/// encoded cap. 64 MiB matches `CONTENT_MAX_FILE_BYTES_CEILING` in the engine
/// and is several times the largest realistic 24 MP JPEG.
pub const PHOTO_DECODE_MAX_JPEG_BYTES: u64 = 64 * 1024 * 1024;

/// Worst-case transient bytes per decoded pixel, the ceiling
/// [`decode_admission`] proves against the OS commit headroom. The terms are
/// the decoder's own output and scratch plus the RGB plane this crate builds:
///
/// * PNG RGBA16: 8 B/px decoded plane + 3 B/px RGB target = 11;
/// * progressive JPEG (SOF2): 3 B/px output + the decoder's progressive
///   coefficient planes, which `zune-jpeg` sizes at 2 B/px per component
///   (6 B/px for 4:4:4 RGB) + the 3 B/px RGB target = 12.
///
/// 11 counted only the plane pair. The progressive-JPEG scratch is real memory
/// the decoder allocates *before* it writes pixels, so 11 under-reserved
/// exactly the format that allocates the most. 12 is the honest bound and only
/// raises the admission requirement.
pub const PHOTO_DECODE_WORST_BYTES_PER_PIXEL: u64 = 12;
/// Decoder-side buffering that is not proportional to the pixel count
/// (zlib window, row buffers, the encoded file held by the JPEG decoder).
pub const PHOTO_DECODE_FIXED_OVERHEAD: u64 = 8 * 1024 * 1024;
/// Commit headroom that must remain untouched after a decode's predicted need.
/// This is the buffer against the check-to-allocation race (another process
/// committing memory in between); it is not slack the decode may consume.
pub const PHOTO_DECODE_COMMIT_RESERVE: u64 = 512 * 1024 * 1024;

/// Result of asking whether one decode may start right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeAdmission {
    /// Enough commit headroom. `max_alloc` is the hard decoder ceiling passed
    /// to [`image::Limits`], so the decode itself refuses to grow past the
    /// budget that was proven available.
    Run { max_alloc: u64 },
    /// The system cannot commit this decode right now. This is a *deferral*:
    /// the file keeps its header-grade metadata and must be retried later, it
    /// is never counted as corrupt or as exceeding the policy caps.
    ResourceLimit { need: u64, available: u64 },
}

/// Pure admission check: predicted transient bytes for one decode versus the
/// commit headroom the OS reports. `None` (platform cannot answer) admits the
/// decode, because an unknown signal must not silently disable a lane; the
/// image crate's own `max_alloc` ceiling still applies.
#[must_use]
pub fn decode_admission(
    header: PhotoHeader,
    encoded_bytes: u64,
    commit_available: Option<u64>,
) -> DecodeAdmission {
    let pixels = u64::from(header.width).saturating_mul(u64::from(header.height));
    let planes = pixels.saturating_mul(PHOTO_DECODE_WORST_BYTES_PER_PIXEL);
    let need = planes
        .saturating_add(encoded_bytes)
        .saturating_add(PHOTO_DECODE_FIXED_OVERHEAD);
    let Some(available) = commit_available else {
        return DecodeAdmission::Run { max_alloc: need };
    };
    if available < need.saturating_add(PHOTO_DECODE_COMMIT_RESERVE) {
        return DecodeAdmission::ResourceLimit { need, available };
    }
    DecodeAdmission::Run { max_alloc: need }
}

/// Encoded file length, or 0 when the metadata call fails (the admission then
/// errs small by one file size; the pixel term dominates it).
fn encoded_len(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// True when the payload is a JPEG above [`PHOTO_DECODE_MAX_JPEG_BYTES`].
/// Only JPEG needs this: `JpegDecoder::new` materializes the whole encoded
/// stream, while the PNG decoder reads it incrementally.
fn jpeg_encoded_refused(format: Option<image::ImageFormat>, encoded: u64) -> bool {
    matches!(format, Some(image::ImageFormat::Jpeg)) && encoded > PHOTO_DECODE_MAX_JPEG_BYTES
}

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

/// Cheap luma summary used where a full metric pass would be waste: a video
/// cover only needs to know whether a frame carries any visible picture.
/// `lit_percent` is the share of sampled pixels at or above
/// [`FRAME_LIT_LUMA`], so a black lead-in scores zero while a letterboxed
/// scene still scores by its picture area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameBrightness {
    pub mean: u8,
    pub lit_percent: u8,
}

/// Luma at or above which a sample counts as "lit" for
/// [`PhotoFrame::brightness_summary`]. 24 is above video black/letterbox
/// noise but below ordinary shadow detail.
pub const FRAME_LIT_LUMA: u8 = 24;
/// Cap on samples inspected by the summary; independent of decoded size.
const BRIGHTNESS_SAMPLES: usize = 4096;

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
    /// Decoded-plane policies exceeded. `cause` records which policy fired so
    /// zero-size, axis, area and layout refusals are distinguishable in logs.
    TooLarge {
        pixels: u64,
        cause: DecodeRefusal,
    },
    /// Encoded container above [`PHOTO_DECODE_MAX_JPEG_BYTES`]. Policy
    /// refusal: never retried and never reported as corrupt.
    EncodedTooLarge(u64),
    /// The system cannot commit this decode right now. Retryable: the file is
    /// deferred, never refused, and never reported as corrupt.
    ResourceLimit {
        need: u64,
        available: u64,
    },
    /// A constructive step failed (re-encode etc.) with a structured cause.
    Encode(String),
}

/// Why a decode was refused by the size policy. Diagnostic only: every
/// variant is a permanent refusal, never a retryable deferral.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeRefusal {
    /// One dimension is zero; not a decodable photo plane.
    ZeroDimension { width: u32, height: u32 },
    /// Width or height exceeds the single-axis cap.
    AxisExceeded {
        width: u32,
        height: u32,
        max_axis: u32,
    },
    /// Total pixel count exceeds the area cap.
    AreaExceeded { pixels: u64, max_pixels: u64 },
    /// `pixels * 3` (or its usize conversion) does not fit the address space.
    PlaneOverflow { pixels: u64 },
}

impl core::fmt::Display for PhotoError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PhotoError::Io(e) => write!(f, "photo io: {e}"),
            PhotoError::Unsupported => write!(f, "unsupported photo container"),
            PhotoError::Skipped => write!(f, "photo decode skipped by policy"),
            PhotoError::TooLarge { cause, .. } => match cause {
                DecodeRefusal::ZeroDimension { width, height } => {
                    write!(f, "photo decode refused: zero-sized image {width}x{height}")
                }
                DecodeRefusal::AxisExceeded {
                    width,
                    height,
                    max_axis,
                } => write!(
                    f,
                    "photo decode refused: {width}x{height} exceeds {max_axis}px axis policy"
                ),
                DecodeRefusal::AreaExceeded { pixels, max_pixels } => write!(
                    f,
                    "photo decode refused: {pixels} pixels above policy limit {max_pixels}"
                ),
                DecodeRefusal::PlaneOverflow { pixels } => write!(
                    f,
                    "photo decode refused: RGB plane layout overflows at {pixels} pixels"
                ),
            },
            PhotoError::EncodedTooLarge(bytes) => {
                write!(
                    f,
                    "photo decode refused: {bytes} encoded bytes above policy"
                )
            }
            PhotoError::ResourceLimit { need, available } => write!(
                f,
                "photo decode deferred: needs {need} bytes, commit headroom {available}"
            ),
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
    Ok(photo_metrics_of(&DynamicImage::ImageRgb8(img), header))
}

fn decode_refusal_for(
    header: PhotoHeader,
    max_pixels: u64,
    max_axis: u32,
) -> Option<DecodeRefusal> {
    if header.width == 0 || header.height == 0 {
        return Some(DecodeRefusal::ZeroDimension {
            width: header.width,
            height: header.height,
        });
    }
    if header.width > max_axis || header.height > max_axis {
        return Some(DecodeRefusal::AxisExceeded {
            width: header.width,
            height: header.height,
            max_axis,
        });
    }
    // u32 * u32 always fits u64: (2^32 - 1)^2 < u64::MAX.
    let pixels = u64::from(header.width) * u64::from(header.height);
    if pixels > max_pixels {
        return Some(DecodeRefusal::AreaExceeded { pixels, max_pixels });
    }
    None
}

fn decode_policy_refusal(header: PhotoHeader) -> Option<DecodeRefusal> {
    decode_refusal_for(header, PHOTO_DECODE_MAX_PIXELS, PHOTO_DECODE_MAX_AXIS)
}

fn too_large(header: PhotoHeader, cause: DecodeRefusal) -> PhotoError {
    PhotoError::TooLarge {
        pixels: u64::from(header.width) * u64::from(header.height),
        cause,
    }
}

/// Default policy: the global photo caps. Caller-specific caps (video
/// keyframes, PDF page scans) can only be *tighter*, never looser.
fn decode_policy_refused(header: PhotoHeader) -> bool {
    decode_policy_refusal(header).is_some()
}

fn decode_image_for_header(
    path: &std::path::Path,
    header: PhotoHeader,
) -> Result<RgbImage, PhotoError> {
    let encoded = encoded_len(path);
    let mut reader = image::ImageReader::open(path)
        .map_err(PhotoError::Io)?
        .with_guessed_format()
        .map_err(|_| PhotoError::Unsupported)?;
    // Ordering is the point: the encoded-size refusal must happen before
    // admission and, above all, before `into_decoder`, because the JPEG
    // decoder's `read_to_end` is the unbounded infallible allocation this
    // check exists to prevent.
    if jpeg_encoded_refused(reader.format(), encoded) {
        return Err(PhotoError::EncodedTooLarge(encoded));
    }
    let commit = ps_exec::governor::read_commit_available();
    let max_alloc = match decode_admission(header, encoded, commit) {
        DecodeAdmission::Run { max_alloc } => max_alloc,
        DecodeAdmission::ResourceLimit { need, available } => {
            return Err(PhotoError::ResourceLimit { need, available });
        }
    };
    // `Limits` is `#[non_exhaustive]`: start from the default and override the
    // three fields this lane cares about (strict axis caps + proven budget).
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(PHOTO_DECODE_MAX_AXIS);
    limits.max_image_height = Some(PHOTO_DECODE_MAX_AXIS);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    decode_with_limits(reader, max_alloc, commit)
}

/// Applies the proven budget to an already-configured reader and returns the
/// decoded RGB8 plane. Split out so the budget behaviour is testable without
/// faking the OS commit signal: the caller has already checked admission, this
/// function guarantees every allocation the decode makes is either fallibly
/// reserved or bounded by that budget.
fn decode_with_limits(
    reader: image::ImageReader<std::io::BufReader<std::fs::File>>,
    max_alloc: u64,
    commit: Option<u64>,
) -> Result<RgbImage, PhotoError> {
    decode_plane_from_reader(
        reader,
        PHOTO_DECODE_MAX_PIXELS,
        PHOTO_DECODE_MAX_AXIS,
        max_alloc,
        commit,
    )
}

/// Decode one image through an already-limited reader into an RGB8 plane whose
/// pixel buffer this crate owns and reserves fallibly.
///
/// # Why this exists
/// `image::ImageReader::decode` finishes in `DynamicImage::from_decoder`, whose
/// pixel buffer is `vec![0; total_bytes]` — infallible. `image::Limits` only
/// *reserves* that size against a counter; the allocation itself still calls
/// `handle_alloc_error` when the OS cannot commit it, which aborts the process
/// (measured 2026-11-23 19:19:43: `memory allocation of 17978112 bytes failed`
/// — the full-res RGB plane of a 2448x2448 photo — followed by
/// `personal-indexd exited with exit code: 0xc0000409`). The same decode is
/// performed here with the buffer owned by us:
///
/// 1. the format's decoder is built from the reader (the caller's `Limits` are
///    applied by `into_decoder`);
/// 2. the decoder header is checked against the lane caps *and* the proven
///    commit budget before any pixel memory is requested;
/// 3. the pixel buffer is `try_reserve_exact`ed, so a starved commit budget
///    becomes the retryable `PhotoError::ResourceLimit` instead of an abort;
/// 4. the decoder writes straight into that buffer, and the RGB plane is built
///    with a second fallible reservation ([`plane_to_rgb8_fallible`]).
///
/// # Errors
/// `TooLarge` for policy refusals, `ResourceLimit` when the decoder's own
/// buffer exceeds the proven budget or the reservation fails, `Unsupported`
/// for junk payloads.
fn decode_plane_from_reader<R: std::io::BufRead + std::io::Seek>(
    reader: image::ImageReader<R>,
    max_pixels: u64,
    max_axis: u32,
    max_alloc: u64,
    commit: Option<u64>,
) -> Result<RgbImage, PhotoError> {
    // Aggregate charge FIRST. The per-call admission above proved this decode's
    // need against ONE OS reading; on its own that lets two lanes each prove
    // the same headroom and consume it twice. The ledger compares the sum of
    // every in-flight decode against that reading, so the process-wide peak is
    // what was proven, not each lane's private view of it.
    //
    // It must be taken before `into_decoder`: that call is where the JPEG
    // adapter materialises the whole encoded stream (`read_to_end`) and walks
    // the APP segments. Charging afterwards would leave the payload copy and
    // the header walk inside the exact unproven window this ledger exists to
    // close. The guard is held until the RGB copy at the end of this function,
    // so payload + decoder buffers + output plane are covered together.
    let _decode_budget = ps_exec::governor::try_charge_decode_budget(max_alloc, commit).ok_or(
        PhotoError::ResourceLimit {
            need: max_alloc,
            available: commit.unwrap_or(0),
        },
    )?;
    let decoder = match reader.into_decoder() {
        Ok(decoder) => decoder,
        // `image`'s JPEG adapter copies the payload with `read_to_end`, which
        // is fallible in Rust 1.98 and reports allocation failure as
        // `IoError(ErrorKind::OutOfMemory)`. That is commit exhaustion, not a
        // corrupt file: it must defer and be retried, never be recorded as a
        // permanent `Unsupported` parse failure.
        Err(image::ImageError::IoError(error))
            if error.kind() == std::io::ErrorKind::OutOfMemory =>
        {
            return Err(PhotoError::ResourceLimit {
                need: max_alloc,
                available: commit.unwrap_or(0),
            });
        }
        Err(image::ImageError::Limits(_)) => {
            return Err(PhotoError::ResourceLimit {
                need: max_alloc,
                available: commit.unwrap_or(0),
            });
        }
        Err(_) => return Err(PhotoError::Unsupported),
    };
    let (width, height) = decoder.dimensions();
    let header = PhotoHeader {
        width,
        height,
        ..PhotoHeader::default()
    };
    if let Some(cause) = decode_refusal_for(header, max_pixels, max_axis) {
        return Err(too_large(header, cause));
    }
    // u32 * u32 always fits u64; the policy above already proved it nonzero.
    let pixels = u64::from(width) * u64::from(height);
    let color = decoder.color_type();
    let total = decoder.total_bytes();
    // The decoder's own buffer has to fit the proven budget. Checking it here
    // (not inside the allocator) is what turns an exhausted commit budget into
    // a retryable deferral. `need` reports the proven budget rather than
    // `total_bytes()`: for formats whose header cannot be trusted before the
    // first decode (JPEG only checks dimensions in `set_limits`), the honest
    // statement is "this decode was refused because the budget is `max_alloc`".
    if total > max_alloc {
        return Err(PhotoError::ResourceLimit {
            need: max_alloc,
            available: commit.unwrap_or(0),
        });
    }
    let len = usize::try_from(total).map_err(|_| PhotoError::TooLarge {
        pixels,
        cause: DecodeRefusal::PlaneOverflow { pixels },
    })?;
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| PhotoError::ResourceLimit {
            need: total,
            available: commit.unwrap_or(0),
        })?;
    buf.resize(len, 0);
    match decoder.read_image(&mut buf) {
        Ok(()) => {}
        Err(image::ImageError::Limits(_)) => {
            return Err(PhotoError::ResourceLimit {
                need: total,
                available: commit.unwrap_or(0),
            });
        }
        // Same reasoning as `into_decoder` above: a fallible payload read that
        // hit commit exhaustion is a deferral, not corruption.
        Err(image::ImageError::IoError(error))
            if error.kind() == std::io::ErrorKind::OutOfMemory =>
        {
            return Err(PhotoError::ResourceLimit {
                need: total,
                available: commit.unwrap_or(0),
            });
        }
        Err(_) => return Err(PhotoError::Unsupported),
    }
    plane_to_rgb8_fallible(width, height, color, buf, commit)
}

/// Convert a decoder-owned plane into RGB8, never allocating infallibly.
///
/// The decoder writes native-endian samples (the trait guarantees this), so
/// 16-bit and 32-bit layouts are read with `from_ne_bytes` and scaled exactly
/// like `image::FromPrimitive` (`(v + 128) / 257` for `u16`, clamped-and-rounded
/// for `f32`, which also maps NaN to white).
///
/// The RGB8 case hands the decoder's own buffer over — no copy, no second
/// allocation. Every other layout reserves the target with
/// `try_reserve_exact`, charging the still-live source plane, so commit
/// exhaustion is a retryable `ResourceLimit`.
fn plane_to_rgb8_fallible(
    width: u32,
    height: u32,
    color: ColorType,
    buf: Vec<u8>,
    commit: Option<u64>,
) -> Result<RgbImage, PhotoError> {
    let (bytes, len) = rgb8_plane_layout(width, height)?;
    let expected = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(u64::from(color.bytes_per_pixel()));
    if u64::try_from(buf.len()).unwrap_or(u64::MAX) != expected {
        return Err(PhotoError::Unsupported);
    }
    if color == ColorType::Rgb8 {
        return RgbImage::from_raw(width, height, buf).ok_or(PhotoError::Unsupported);
    }
    let need = bytes.saturating_add(expected);
    if let Some(available) = commit
        && available < need.saturating_add(PHOTO_DECODE_COMMIT_RESERVE)
    {
        return Err(PhotoError::ResourceLimit { need, available });
    }
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| PhotoError::ResourceLimit {
            need,
            available: commit.unwrap_or(0),
        })?;
    match color {
        ColorType::L8 => {
            for &gray in &buf {
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        ColorType::La8 => {
            for px in buf.as_chunks::<2>().0 {
                let gray = px[0];
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        ColorType::Rgba8 => {
            for px in buf.as_chunks::<4>().0 {
                out.extend_from_slice(&px[..3]);
            }
        }
        ColorType::L16 => {
            for px in buf.as_chunks::<2>().0 {
                let gray = u16_to_u8_component(u16::from_ne_bytes([px[0], px[1]]));
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        ColorType::La16 => {
            for px in buf.as_chunks::<4>().0 {
                let gray = u16_to_u8_component(u16::from_ne_bytes([px[0], px[1]]));
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        ColorType::Rgb16 => {
            for px in buf.as_chunks::<6>().0 {
                out.extend_from_slice(&[
                    u16_to_u8_component(u16::from_ne_bytes([px[0], px[1]])),
                    u16_to_u8_component(u16::from_ne_bytes([px[2], px[3]])),
                    u16_to_u8_component(u16::from_ne_bytes([px[4], px[5]])),
                ]);
            }
        }
        ColorType::Rgba16 => {
            for px in buf.as_chunks::<8>().0 {
                out.extend_from_slice(&[
                    u16_to_u8_component(u16::from_ne_bytes([px[0], px[1]])),
                    u16_to_u8_component(u16::from_ne_bytes([px[2], px[3]])),
                    u16_to_u8_component(u16::from_ne_bytes([px[4], px[5]])),
                ]);
            }
        }
        ColorType::Rgb32F => {
            for px in buf.as_chunks::<12>().0 {
                out.extend_from_slice(&[
                    f32_to_u8_component(f32::from_ne_bytes([px[0], px[1], px[2], px[3]])),
                    f32_to_u8_component(f32::from_ne_bytes([px[4], px[5], px[6], px[7]])),
                    f32_to_u8_component(f32::from_ne_bytes([px[8], px[9], px[10], px[11]])),
                ]);
            }
        }
        ColorType::Rgba32F => {
            for px in buf.as_chunks::<16>().0 {
                out.extend_from_slice(&[
                    f32_to_u8_component(f32::from_ne_bytes([px[0], px[1], px[2], px[3]])),
                    f32_to_u8_component(f32::from_ne_bytes([px[4], px[5], px[6], px[7]])),
                    f32_to_u8_component(f32::from_ne_bytes([px[8], px[9], px[10], px[11]])),
                ]);
            }
        }
        // `ColorType` is `#[non_exhaustive]`: an upstream layout must never
        // reach an unchecked conversion.
        _ => return Err(PhotoError::Unsupported),
    }
    if out.len() != len {
        return Err(PhotoError::Unsupported);
    }
    RgbImage::from_raw(width, height, out).ok_or(PhotoError::Unsupported)
}

/// Bytes of the source plane still alive while [`rgb8_plane`] builds the RGB
/// plane. Coarse by design: it only sizes the commit check, never a decode
/// decision, and it is an upper bound for every `DynamicImage` variant.
fn source_plane_bytes(img: &DynamicImage) -> u64 {
    let pixels = u64::from(img.width()).saturating_mul(u64::from(img.height()));
    let per_pixel: u64 = match img {
        DynamicImage::ImageLuma8(_) => 1,
        DynamicImage::ImageLumaA8(_) => 2,
        DynamicImage::ImageRgb8(_) => 3,
        DynamicImage::ImageRgba8(_) => 4,
        DynamicImage::ImageLuma16(_) => 2,
        DynamicImage::ImageLumaA16(_) => 4,
        DynamicImage::ImageRgb16(_) => 6,
        DynamicImage::ImageRgba16(_) => 8,
        DynamicImage::ImageRgb32F(_) => 12,
        DynamicImage::ImageRgba32F(_) => 16,
        // `DynamicImage` is `#[non_exhaustive]`: assume the widest known
        // layout so an upstream addition can only err towards deferring.
        _ => 16,
    };
    pixels.saturating_mul(per_pixel)
}

/// Component conversion identical to `image::FromPrimitive<u16> for u8`:
/// rounded scaling `round(c * 255 / 65535)`, not truncation.
#[inline]
fn u16_to_u8_component(value: u16) -> u8 {
    ((u32::from(value) + 128) / 257) as u8
}

/// Component conversion identical to `image::FromPrimitive<f32> for u8`:
/// clamp into 0..=1 (NaN maps to white, as the crate does), scale, round.
#[inline]
fn f32_to_u8_component(value: f32) -> u8 {
    // NaN fails `< 1.0`, so it takes the upper branch and maps to white
    // exactly as the crate's `FromPrimitive<f32> for u8` does.
    let clamped = if value < 1.0 { value.max(0.0) } else { 1.0 };
    (clamped * u8::MAX as f32).round() as u8
}

/// Checked `w*h*3` layout for the RGB plane. Split out from the conversion so
/// the overflow and zero-dimension rejections are testable without asking the
/// allocator for a multi-exabyte image.
fn rgb8_plane_layout(width: u32, height: u32) -> Result<(u64, usize), PhotoError> {
    // A zero-axis image is not a photo plane: reject it on every layout,
    // including the zero-copy RGB8 one, so the public API has one answer.
    if width == 0 || height == 0 {
        return Err(PhotoError::Unsupported);
    }
    // u32 * u32 always fits u64; the *3 term is the only overflow risk.
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    let bytes = pixels.checked_mul(3).ok_or(PhotoError::TooLarge {
        pixels,
        cause: DecodeRefusal::PlaneOverflow { pixels },
    })?;
    let len = usize::try_from(bytes).map_err(|_| PhotoError::TooLarge {
        pixels,
        cause: DecodeRefusal::PlaneOverflow { pixels },
    })?;
    Ok((bytes, len))
}

/// The one bounded place where a decoded image becomes a flat 3 B/px RGB
/// plane.
///
/// `DynamicImage::into_rgb8` / `to_rgb8` allocate the target plane with
/// `ImageBuffer::new` (`vec![0; w*h*3]`), which `image::Limits` does not
/// cover: the decoder's `max_alloc` ceiling is spent on the decode itself. A
/// commit check taken before the decode therefore says nothing about this
/// second allocation, and on a machine without commit headroom the allocator
/// aborts the process instead of returning an error. This function closes
/// that window:
///
/// 1. an RGB8 input is moved, never copied;
/// 2. every other layout re-reads commit availability immediately before the
///    allocation, counting the source plane as still live;
/// 3. the target is reserved with `Vec::try_reserve_exact`, so an exhausted
///    commit budget becomes `PhotoError::ResourceLimit` (retryable) instead of
///    `handle_alloc_error`.
///
/// # Errors
/// `TooLarge` when `w*h*3` does not fit the address space; `ResourceLimit`
/// when the OS commit headroom cannot cover the conversion right now.
pub fn rgb8_plane(img: DynamicImage) -> Result<RgbImage, PhotoError> {
    rgb8_plane_with_commit(img, ps_exec::governor::read_commit_available())
}

/// Commit signal injected by the caller so the deferral path is testable
/// without faking OS state.
fn rgb8_plane_with_commit(img: DynamicImage, commit: Option<u64>) -> Result<RgbImage, PhotoError> {
    let width = img.width();
    let height = img.height();
    let (bytes, len) = rgb8_plane_layout(width, height)?;
    // Zero-copy first: an RGB8 input is moved, never copied, so this path
    // allocates nothing. Charging it against the commit budget would turn a
    // healthy machine into a false `ResourceLimit`, and the point of the gate
    // is to precede an allocation that actually happens.
    let img = match img {
        DynamicImage::ImageRgb8(direct) => return Ok(direct),
        other => other,
    };
    let need = bytes.saturating_add(source_plane_bytes(&img));
    match commit {
        Some(available) if available < need.saturating_add(PHOTO_DECODE_COMMIT_RESERVE) => {
            return Err(PhotoError::ResourceLimit { need, available });
        }
        _ => {}
    }
    let mut out: Vec<u8> = Vec::new();
    match img {
        // Unreachable: the zero-copy arm above returned before this match.
        // Kept as a typed rejection rather than a panic so a future refactor
        // cannot smuggle a copy in behind the commit gate.
        DynamicImage::ImageRgb8(_) => return Err(PhotoError::Unsupported),
        DynamicImage::ImageRgba8(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                out.extend_from_slice(&px.0[..3]);
            }
        }
        DynamicImage::ImageLuma8(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let gray = px.0[0];
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        DynamicImage::ImageLumaA8(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let gray = px.0[0];
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        DynamicImage::ImageRgb16(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let c = px.0;
                out.extend_from_slice(&[
                    u16_to_u8_component(c[0]),
                    u16_to_u8_component(c[1]),
                    u16_to_u8_component(c[2]),
                ]);
            }
        }
        DynamicImage::ImageRgba16(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let c = px.0;
                out.extend_from_slice(&[
                    u16_to_u8_component(c[0]),
                    u16_to_u8_component(c[1]),
                    u16_to_u8_component(c[2]),
                ]);
            }
        }
        DynamicImage::ImageLuma16(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let gray = u16_to_u8_component(px.0[0]);
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        DynamicImage::ImageLumaA16(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let gray = u16_to_u8_component(px.0[0]);
                out.extend_from_slice(&[gray, gray, gray]);
            }
        }
        DynamicImage::ImageRgb32F(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let c = px.0;
                out.extend_from_slice(&[
                    f32_to_u8_component(c[0]),
                    f32_to_u8_component(c[1]),
                    f32_to_u8_component(c[2]),
                ]);
            }
        }
        DynamicImage::ImageRgba32F(buf) => {
            out.try_reserve_exact(len)
                .map_err(|_| PhotoError::ResourceLimit {
                    need,
                    available: commit.unwrap_or(0),
                })?;
            for px in buf.pixels() {
                let c = px.0;
                out.extend_from_slice(&[
                    f32_to_u8_component(c[0]),
                    f32_to_u8_component(c[1]),
                    f32_to_u8_component(c[2]),
                ]);
            }
        }
        // `DynamicImage` is `#[non_exhaustive]`; a layout added upstream must
        // not silently reach an unguarded conversion.
        _ => return Err(PhotoError::Unsupported),
    }
    if out.len() != len {
        return Err(PhotoError::Unsupported);
    }
    RgbImage::from_raw(width, height, out).ok_or(PhotoError::Unsupported)
}

/// Fallible owned copy of an already-validated RGB8 plane.
///
/// Used where a borrowed slice must become an owned [`RgbImage`] (JPEG
/// encode input, ≤512-axis luma conversion). The reservation is checked, so
/// commit exhaustion is a typed `ResourceLimit` instead of the allocator
/// abort that `slice::to_vec()` would produce.
fn rgb_plane_copy(width: u32, height: u32, rgb: &[u8]) -> Result<RgbImage, PhotoError> {
    rgb_plane_copy_with_commit(
        width,
        height,
        rgb,
        ps_exec::governor::read_commit_available(),
    )
}

/// Commit signal injected so the deferral boundary is testable without
/// faking OS state.
fn rgb_plane_copy_with_commit(
    width: u32,
    height: u32,
    rgb: &[u8],
    commit: Option<u64>,
) -> Result<RgbImage, PhotoError> {
    let (bytes, len) = rgb8_plane_layout(width, height)?;
    if u64::try_from(rgb.len()).unwrap_or(u64::MAX) != bytes {
        return Err(PhotoError::Unsupported);
    }
    // The borrowed source slice stays live while the target is built, so the
    // admission charge is twice the plane, on top of the same reserve
    // `rgb8_plane` uses. Without this the copy would be the allocation that
    // meets an exhausted commit budget and aborts.
    let need = bytes.saturating_mul(2);
    if let Some(available) = commit
        && available < need.saturating_add(PHOTO_DECODE_COMMIT_RESERVE)
    {
        return Err(PhotoError::ResourceLimit { need, available });
    }
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| PhotoError::ResourceLimit {
            need,
            available: commit.unwrap_or(0),
        })?;
    out.extend_from_slice(rgb);
    RgbImage::from_raw(width, height, out).ok_or(PhotoError::Unsupported)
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

/// Zero-copy `GenericImageView` over a flat RGB8 plane. The image crate
/// only ever reads pixels through `get_pixel`, so a borrowed view yields a
/// bit-identical thumbnail to an owned `RgbImage` with the same pixels.
struct RgbSliceView<'a> {
    width: u32,
    height: u32,
    data: &'a [u8],
}

impl image::GenericImageView for RgbSliceView<'_> {
    type Pixel = image::Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        // Callers clamp to these dimensions; the layout guard in
        // `phash_of_rgb` proves the slice covers every clamped offset.
        let offset = (y as usize * self.width as usize + x as usize) * 3;
        image::Rgb([
            self.data[offset],
            self.data[offset + 1],
            self.data[offset + 2],
        ])
    }
}

/// Aspect-preserving fit into a `max_side` square, bit-identical to the
/// private `image::math::resize_dimensions(.., fill = false)` used by
/// `DynamicImage::thumbnail`: both axes are scaled by the smaller of the two
/// ratios, rounded, and clamped to at least one pixel.
fn aspect_fit(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    if width == 0 || height == 0 || max_side == 0 {
        return (1, 1);
    }
    let wratio = f64::from(max_side) / f64::from(width);
    let hratio = f64::from(max_side) / f64::from(height);
    let ratio = f64::min(wratio, hratio);
    let fit = |side: u32| -> u32 {
        let scaled = (f64::from(side) * ratio).round();
        if scaled < 1.0 {
            1
        } else {
            scaled.min(f64::from(u32::MAX)) as u32
        }
    };
    (fit(width), fit(height))
}
/// Borrowing twin of [`phash_of_image`]: same thumbnail chain, no full-plane
/// copy. The only allocation is the <=512-axis intermediate, so a 24 MP
/// frame pays ~0.8 MiB instead of a 72 MiB plane clone.
fn phash_of_rgb(width: u32, height: u32, rgb: &[u8]) -> u64 {
    let expected = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(3);
    if width == 0 || height == 0 || u64::try_from(rgb.len()).unwrap_or(u64::MAX) != expected {
        // Layout invariant violated: no identity evidence beats a panic.
        return 0;
    }
    let view = RgbSliceView {
        width,
        height,
        data: rgb,
    };
    let gray = if width > 512 || height > 512 {
        // Same aspect-preserving step as `DynamicImage::thumbnail`, then the
        // same luma conversion as `gray_small_of`.
        let (tw, th) = aspect_fit(width, height, 512);
        let thumb = image::imageops::thumbnail(&view, tw, th);
        DynamicImage::ImageRgb8(thumb).to_luma8()
    } else {
        // <=512 axis: the whole plane is at most 768 KiB, so an owned copy
        // keeps the exact `to_luma8` semantics without the full-size one.
        // The copy is reserved fallibly: on commit exhaustion the identity
        // summary is dropped (`0`), never the process.
        match rgb_plane_copy(width, height, rgb) {
            Ok(owned) => DynamicImage::ImageRgb8(owned).to_luma8(),
            Err(_) => return 0,
        }
    };
    dct_phash(&thumbnail(&gray, 32, 32))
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
    if let Some(cause) = decode_policy_refusal(header) {
        return Err(too_large(header, cause));
    }
    // `decode_image_for_header` reserves the pixel buffer fallibly and hands
    // back an RGB8 plane: an exhausted commit budget is a retryable
    // `ResourceLimit`, never an allocator abort.
    let rgb = decode_image_for_header(path, header)?;
    Ok((rgb.width(), rgb.height(), rgb.into_raw()))
}

/// Bounded RGB8 decode of an encoded image already resident in memory (PDF
/// page scans). Twin of [`photo_rgb_frame`] for byte slices: the header is
/// probed first, the same axis/area caps and the same commit admission run,
/// and the plane conversion goes through [`rgb8_plane`] so a starved commit
/// budget becomes `ResourceLimit` (retryable) instead of an allocator abort.
/// Errors surface as `PhotoError`; this function never panics on payload.
pub fn rgb_plane_from_encoded(bytes: &[u8]) -> Result<RgbImage, PhotoError> {
    rgb_plane_from_encoded_with_policy(bytes, PHOTO_DECODE_MAX_PIXELS, PHOTO_DECODE_MAX_AXIS)
}

/// Caller-policy twin of [`rgb_plane_from_encoded`]: video keyframes and PDF
/// page scans may only *tighten* the axis/area caps, never loosen them. The
/// decode itself is the same audited path (header probe -> policy -> commit
/// admission -> image::Limits -> fallible-reserve plane), so every in-memory
/// lane shares one bounded implementation.
///
/// # Errors
/// TooLarge when the header exceeds max_pixels/max_axis (policy refusal,
/// permanent); ResourceLimit when the commit headroom cannot carry the
/// decode right now (retryable deferral); Unsupported for junk payloads.
pub fn rgb_plane_from_encoded_with_policy(
    bytes: &[u8],
    max_pixels: u64,
    max_axis: u32,
) -> Result<RgbImage, PhotoError> {
    rgb_plane_from_encoded_policy_with_commit(
        bytes,
        max_pixels,
        max_axis,
        ps_exec::governor::read_commit_available(),
    )
}

/// Commit signal injected so the deferral path is testable without faking OS
/// state.
#[cfg(test)]
fn rgb_plane_from_encoded_with_commit(
    bytes: &[u8],
    commit: Option<u64>,
) -> Result<RgbImage, PhotoError> {
    rgb_plane_from_encoded_policy_with_commit(
        bytes,
        PHOTO_DECODE_MAX_PIXELS,
        PHOTO_DECODE_MAX_AXIS,
        commit,
    )
}

fn rgb_plane_from_encoded_policy_with_commit(
    bytes: &[u8],
    max_pixels: u64,
    max_axis: u32,
    commit: Option<u64>,
) -> Result<RgbImage, PhotoError> {
    if bytes.is_empty() {
        return Err(PhotoError::Unsupported);
    }
    let encoded_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let header_reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| PhotoError::Unsupported)?;
    // Same policy as the file path: the in-memory JPEG payload is copied
    // again by `JpegDecoder::new`, so it is refused before that copy.
    if jpeg_encoded_refused(header_reader.format(), encoded_len) {
        return Err(PhotoError::EncodedTooLarge(encoded_len));
    }
    let header = header_reader
        .into_dimensions()
        .map(|(width, height)| PhotoHeader {
            width,
            height,
            ..PhotoHeader::default()
        })
        .map_err(|_| PhotoError::Unsupported)?;
    if let Some(cause) = decode_refusal_for(header, max_pixels, max_axis) {
        return Err(too_large(header, cause));
    }
    let max_alloc = match decode_admission(header, encoded_len, commit) {
        DecodeAdmission::Run { max_alloc } => max_alloc,
        DecodeAdmission::ResourceLimit { need, available } => {
            return Err(PhotoError::ResourceLimit { need, available });
        }
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| PhotoError::Unsupported)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_axis);
    limits.max_image_height = Some(max_axis);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    decode_plane_from_reader(reader, max_pixels, max_axis, max_alloc, commit)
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
        if let Some(cause) = decode_policy_refusal(header) {
            return Err(too_large(header, cause));
        }
        // Bounded decode (commit-checked, fallible): see
        // `decode_plane_from_reader`.
        let rgb = decode_image_for_header(path, header)?;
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

    /// Allocation-free brightness summary over evenly spaced pixels.
    ///
    /// Sampling is capped at [`BRIGHTNESS_SAMPLES`], so this is O(4096) even
    /// for a maximum-size decode and never copies the RGB plane. The luma
    /// weights sum to 256, keeping the intermediate inside `u32`.
    #[must_use]
    pub fn brightness_summary(&self) -> FrameBrightness {
        // `from_parts`/`decode` prove rgb.len() == w*h*3 and w,h > 0.
        let pixels = self.rgb.len() / 3;
        if pixels == 0 {
            return FrameBrightness::default();
        }
        // Ceiling division keeps the sample count at or below the cap even
        // just under a multiple of it (floor division would scan 8191 pixels).
        let step = pixels.div_ceil(BRIGHTNESS_SAMPLES);
        let mut sum: u64 = 0;
        let mut lit: u64 = 0;
        let mut count: u64 = 0;
        let mut index = 0usize;
        while index < pixels {
            let offset = index * 3;
            let r = u64::from(self.rgb[offset]);
            let g = u64::from(self.rgb[offset + 1]);
            let b = u64::from(self.rgb[offset + 2]);
            let luma = ((77 * r + 150 * g + 29 * b) >> 8) as u8;
            sum = sum.saturating_add(u64::from(luma));
            if luma >= FRAME_LIT_LUMA {
                lit = lit.saturating_add(1);
            }
            count = count.saturating_add(1);
            index = index.saturating_add(step);
        }
        // count is at least one because pixels >= 1.
        let mean = u8::try_from(sum / count).unwrap_or(255);
        let lit_percent = u8::try_from(lit.saturating_mul(100) / count).unwrap_or(100);
        FrameBrightness { mean, lit_percent }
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
    /// pipeline and the pHash tail from ONE decode). No full-plane copy is
    /// made: frames above a 512 px axis are view-resized into a 512-bounded
    /// thumbnail from the borrowed slice, and smaller frames copy at most
    /// `512 * 512 * 3` bytes before luma reduction. Never a second decode.
    #[must_use]
    pub fn phash(&self) -> u64 {
        phash_of_rgb(self.width, self.height, &self.rgb)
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

/// Hard cap on the re-encode thumbnail long edge. The encoder output is a
/// multiple of this squared, so an uncontrolled `max_side` from a caller or
/// config would reintroduce an unbounded allocation behind a bounded-looking
/// API. `L2_JPEG_MAX_SIDE` (384) and the settings window (<=1024) sit under it.
pub const FRAME_JPEG_MAX_SIDE: u32 = 1024;

/// Bounded JPEG re-encode of a decoded frame for model consumers (L2
/// DeepVision input, #70A): thumbnail to `max_side` on the long edge
/// (aspect preserved via `imageops::thumbnail`, already the project's
/// downscale primitive) then JPEG at `quality` (1..=100, clamped).
///
/// The frame plane is BORROWED through [`RgbSliceView`]: the resize reads
/// the decoded plane in place, so a 24 MP frame no longer materialises a
/// second full-resolution `to_vec()` copy (72 MiB) before the thumbnail.
/// That copy was the same infallible-allocation class that aborted the
/// daemon at `2448×2448×3 = 17,978,112` bytes. The only owned buffers are
/// the thumbnail (at most `FRAME_JPEG_MAX_SIDE² × 3` = 3 MiB) and the JPEG
/// bytes; the thumbnail path proves the commit budget before the crate's
/// internal infallible allocation, and the pass-through branch reserves
/// fallibly.
pub fn frame_jpeg_bounded(
    frame: &PhotoFrame,
    max_side: u32,
    quality: u8,
) -> Result<Vec<u8>, PhotoError> {
    let quality = quality.clamp(1, 100);
    let max_side = max_side.clamp(1, FRAME_JPEG_MAX_SIDE);
    let (w, h) = (frame.width(), frame.height());
    let view = RgbSliceView {
        width: w,
        height: h,
        data: frame.rgb(),
    };
    // Downscale only: a frame already within the cap re-encodes as-is
    // (no upscale — model inputs never get enlarged).
    let thumb = if w.max(h) <= max_side {
        rgb_plane_copy(w, h, frame.rgb())?
    } else {
        let scale = f64::from(max_side) / f64::from(w.max(h));
        let tw = ((f64::from(w) * scale).round() as u32).max(1);
        let th = ((f64::from(h) * scale).round() as u32).max(1);
        // `imageops::thumbnail` allocates its output internally and cannot
        // report failure, so the commit budget is proven here, before the
        // call; the source plane stays borrowed and is counted as live.
        let (thumb_bytes, _) = rgb8_plane_layout(tw, th)?;
        let source_bytes = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(3);
        let need = thumb_bytes.saturating_add(source_bytes);
        match ps_exec::governor::read_commit_available() {
            Some(available) if available < need.saturating_add(PHOTO_DECODE_COMMIT_RESERVE) => {
                return Err(PhotoError::ResourceLimit { need, available });
            }
            _ => {}
        }
        thumbnail(&view, tw, th)
    };
    // JPEG output stays within a small multiple of the plane it encodes;
    // both dimensions are capped above.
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

    /// Serializes cases that assert on the process-wide decode ledger.
    static DECODE_LEDGER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    fn brightness_summary_ignores_black_leadins_and_keeps_threshold_edges() {
        let solid = |width: u32, height: u32, level: u8| {
            let rgb = vec![level; usize::try_from(width * height * 3).expect("frame bytes")];
            PhotoFrame::from_parts(width, height, rgb).expect("frame")
        };
        assert_eq!(
            solid(8, 8, 0).brightness_summary(),
            FrameBrightness {
                mean: 0,
                lit_percent: 0
            }
        );
        assert_eq!(
            solid(8, 8, 255).brightness_summary(),
            FrameBrightness {
                mean: 255,
                lit_percent: 100
            }
        );
        // The lit threshold is inclusive: 23 is shadow, 24 is picture.
        assert_eq!(
            solid(8, 8, FRAME_LIT_LUMA - 1)
                .brightness_summary()
                .lit_percent,
            0
        );
        assert_eq!(
            solid(8, 8, FRAME_LIT_LUMA).brightness_summary().lit_percent,
            100
        );
        // Top half white, bottom half black: mean ~127 and half the samples lit.
        let mut half = vec![0u8; 8 * 8 * 3];
        for row in 0..4 {
            for column in 0..8 {
                let offset = (row * 8 + column) * 3;
                half[offset..offset + 3].fill(255);
            }
        }
        let half = PhotoFrame::from_parts(8, 8, half).expect("half frame");
        let summary = half.brightness_summary();
        assert!((127..=128).contains(&summary.mean), "mean {}", summary.mean);
        assert_eq!(summary.lit_percent, 50);
        // Large frames are sampled, not scanned: 128x64 = 8192 pixels with
        // step 2 yields 4096 samples and the same all-black answer.
        assert_eq!(
            solid(128, 64, 0).brightness_summary(),
            FrameBrightness::default()
        );
    }

    #[test]
    fn brightness_summary_of_an_invalid_empty_layout_is_zero() {
        // Defensive branch: public constructors reject this, but the
        // summary must still answer without indexing an empty plane.
        let empty = PhotoFrame {
            header: PhotoHeader::default(),
            width: 0,
            height: 0,
            rgb: Vec::new(),
        };
        assert_eq!(empty.brightness_summary(), FrameBrightness::default());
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
    fn decode_refusal_reports_the_actual_cause() {
        let header = |width: u32, height: u32| PhotoHeader {
            width,
            height,
            ..PhotoHeader::default()
        };
        let cap = PHOTO_DECODE_MAX_PIXELS;
        let axis = PHOTO_DECODE_MAX_AXIS;

        assert_eq!(
            decode_refusal_for(header(0, 10), cap, axis),
            Some(DecodeRefusal::ZeroDimension {
                width: 0,
                height: 10
            })
        );
        assert_eq!(
            decode_refusal_for(header(10, 0), cap, axis),
            Some(DecodeRefusal::ZeroDimension {
                width: 10,
                height: 0
            })
        );

        // Axis cap: boundary and boundary + 1 on both axes.
        assert_eq!(decode_refusal_for(header(axis, 1), cap, axis), None);
        assert_eq!(
            decode_refusal_for(header(axis + 1, 1), cap, axis),
            Some(DecodeRefusal::AxisExceeded {
                width: axis + 1,
                height: 1,
                max_axis: axis
            })
        );
        assert_eq!(
            decode_refusal_for(header(1, axis + 1), cap, axis),
            Some(DecodeRefusal::AxisExceeded {
                width: 1,
                height: axis + 1,
                max_axis: axis
            })
        );

        // Area cap: boundary is accepted, boundary + 1 is refused.
        assert_eq!(decode_refusal_for(header(6_000, 4_000), cap, axis), None);
        assert_eq!(
            decode_refusal_for(header(6_000, 4_001), cap, axis),
            Some(DecodeRefusal::AreaExceeded {
                pixels: 24_006_000,
                max_pixels: 24_000_000
            })
        );

        // Each cause renders its own message instead of the old shared one.
        assert_eq!(
            too_large(
                header(0, 9_000),
                DecodeRefusal::ZeroDimension {
                    width: 0,
                    height: 9_000
                }
            )
            .to_string(),
            "photo decode refused: zero-sized image 0x9000"
        );
        assert_eq!(
            too_large(
                header(axis + 1, 1),
                DecodeRefusal::AxisExceeded {
                    width: axis + 1,
                    height: 1,
                    max_axis: axis
                }
            )
            .to_string(),
            "photo decode refused: 8193x1 exceeds 8192px axis policy"
        );
        assert_eq!(
            PhotoError::TooLarge {
                pixels: 24_006_000,
                cause: DecodeRefusal::AreaExceeded {
                    pixels: 24_006_000,
                    max_pixels: 24_000_000
                }
            }
            .to_string(),
            "photo decode refused: 24006000 pixels above policy limit 24000000"
        );
        assert_eq!(
            PhotoError::TooLarge {
                pixels: 1,
                cause: DecodeRefusal::PlaneOverflow { pixels: 1 }
            }
            .to_string(),
            "photo decode refused: RGB plane layout overflows at 1 pixels"
        );
    }

    fn admission_need(width: u32, height: u32, encoded: u64) -> u64 {
        u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(PHOTO_DECODE_WORST_BYTES_PER_PIXEL)
            .saturating_add(encoded)
            .saturating_add(PHOTO_DECODE_FIXED_OVERHEAD)
    }

    #[test]
    fn decode_admission_unknown_commit_admits_with_the_predicted_budget() {
        // Unknown signal must not disable the photo lane, and the returned
        // ceiling is exactly the predicted transient need.
        let header = PhotoHeader {
            width: 6_000,
            height: 4_000,
            ..PhotoHeader::default()
        };
        let need = admission_need(6_000, 4_000, 1_000_000);
        assert_eq!(need, 288_000_000 + 1_000_000 + PHOTO_DECODE_FIXED_OVERHEAD);
        assert_eq!(
            decode_admission(header, 1_000_000, None),
            DecodeAdmission::Run { max_alloc: need }
        );
    }

    #[test]
    fn decode_admission_boundaries_use_the_reserve_exactly() {
        let header = PhotoHeader {
            width: 6_000,
            height: 4_000,
            ..PhotoHeader::default()
        };
        let need = admission_need(6_000, 4_000, 1_000_000);
        let required = need + PHOTO_DECODE_COMMIT_RESERVE;
        // Boundary - 1: defer.
        assert_eq!(
            decode_admission(header, 1_000_000, Some(required - 1)),
            DecodeAdmission::ResourceLimit {
                need,
                available: required - 1
            }
        );
        // Boundary: admit (the reserve must stay *untouched*, so equality is
        // the smallest admitting state).
        assert_eq!(
            decode_admission(header, 1_000_000, Some(required)),
            DecodeAdmission::Run { max_alloc: need }
        );
        // Boundary + 1: admit.
        assert_eq!(
            decode_admission(header, 1_000_000, Some(required + 1)),
            DecodeAdmission::Run { max_alloc: need }
        );
    }

    #[test]
    fn decode_admission_minimum_header_and_zero_encoded_length() {
        let header = PhotoHeader {
            width: 1,
            height: 1,
            ..PhotoHeader::default()
        };
        let need = 12 + PHOTO_DECODE_FIXED_OVERHEAD;
        assert_eq!(
            decode_admission(header, 0, Some(need + PHOTO_DECODE_COMMIT_RESERVE - 1)),
            DecodeAdmission::ResourceLimit {
                need,
                available: need + PHOTO_DECODE_COMMIT_RESERVE - 1
            }
        );
        assert_eq!(
            decode_admission(header, 0, Some(need + PHOTO_DECODE_COMMIT_RESERVE)),
            DecodeAdmission::Run { max_alloc: need }
        );
    }

    #[test]
    fn decode_admission_extreme_header_saturates_instead_of_wrapping() {
        // u32::MAX^2 * 11 overflows u64; saturating math must land on "cannot
        // commit", never on a wrapped small number that looks affordable.
        let header = PhotoHeader {
            width: u32::MAX,
            height: u32::MAX,
            ..PhotoHeader::default()
        };
        // Saturation, never wrap: the reported need is u64::MAX, not a small
        // number, so any realistic headroom must defer.
        assert_eq!(
            decode_admission(header, u64::MAX, Some(1_000_000)),
            DecodeAdmission::ResourceLimit {
                need: u64::MAX,
                available: 1_000_000
            }
        );
        assert_eq!(
            decode_admission(header, u64::MAX, Some(0)),
            DecodeAdmission::ResourceLimit {
                need: u64::MAX,
                available: 0
            }
        );
        assert_eq!(
            decode_admission(header, u64::MAX, None),
            DecodeAdmission::Run {
                max_alloc: u64::MAX
            }
        );
    }

    #[test]
    fn resource_limit_error_renders_structured_cause() {
        let e = PhotoError::ResourceLimit {
            need: 273_388_608,
            available: 1_073_741_824,
        };
        let text = e.to_string();
        assert!(text.contains("deferred"), "{text}");
        assert!(text.contains("273388608"), "{text}");
        assert!(text.contains("1073741824"), "{text}");
    }

    #[test]
    fn jpeg_encoded_cap_is_jpeg_only_and_inclusive_at_the_boundary() {
        assert!(!jpeg_encoded_refused(
            Some(image::ImageFormat::Jpeg),
            PHOTO_DECODE_MAX_JPEG_BYTES - 1
        ));
        assert!(!jpeg_encoded_refused(
            Some(image::ImageFormat::Jpeg),
            PHOTO_DECODE_MAX_JPEG_BYTES
        ));
        assert!(jpeg_encoded_refused(
            Some(image::ImageFormat::Jpeg),
            PHOTO_DECODE_MAX_JPEG_BYTES + 1
        ));
        assert!(jpeg_encoded_refused(
            Some(image::ImageFormat::Jpeg),
            u64::MAX
        ));
        // Streaming decoders must never be refused for encoded size.
        assert!(!jpeg_encoded_refused(
            Some(image::ImageFormat::Png),
            u64::MAX
        ));
        assert!(!jpeg_encoded_refused(None, u64::MAX));
    }

    #[test]
    fn oversized_encoded_jpeg_is_refused_before_the_stream_is_read() {
        use std::io::Write;
        let dir = tmp_dir("jpeg-encoded-cap");
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("huge.jpg");
        let mut file = std::fs::File::create(&path).expect("create");
        file.write_all(&[0xFF, 0xD8, 0xFF, 0xE0]).expect("magic");
        // Sparse tail: only the physical length matters, the refusal happens
        // before any decoder reads the stream into memory.
        file.set_len(PHOTO_DECODE_MAX_JPEG_BYTES + 1)
            .expect("sparse length");
        drop(file);
        let header = PhotoHeader {
            width: 64,
            height: 64,
            ..PhotoHeader::default()
        };
        let err = decode_image_for_header(&path, header).expect_err("oversized encoded jpeg");
        assert!(matches!(
            err,
            PhotoError::EncodedTooLarge(n) if n == PHOTO_DECODE_MAX_JPEG_BYTES + 1
        ));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decoder_budget_of_one_byte_defers_instead_of_aborting() {
        // Real decode path with an artificially proven budget of 1 byte: the
        // reader's pre-allocation `reserve` must reject it as a *retryable*
        // ResourceLimit before the image plane is ever requested.
        let dir = tmp_dir("admission-budget");
        let path = dir.join("budget.jpg");
        let mut rgb = RgbImage::new(8, 8);
        for px in rgb.pixels_mut() {
            *px = image::Rgb([1, 2, 3]);
        }
        rgb.save_with_format(&path, ImageFormat::Jpeg).unwrap();
        let mut reader = image::ImageReader::open(&path)
            .expect("open")
            .with_guessed_format()
            .expect("guess");
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(PHOTO_DECODE_MAX_AXIS);
        limits.max_image_height = Some(PHOTO_DECODE_MAX_AXIS);
        limits.max_alloc = Some(1);
        reader.limits(limits);
        match decode_with_limits(reader, 1, Some(0)) {
            Err(PhotoError::ResourceLimit { need, available }) => {
                assert_eq!(need, 1);
                assert_eq!(available, 0);
            }
            other => panic!("budget rejection must be ResourceLimit, got {other:?}"),
        }
    }

    #[test]
    fn payload_read_out_of_memory_is_a_retryable_resource_limit() {
        // The JPEG adapter copies the payload with `read_to_end`. When commit
        // exhaustion makes that copy fail, the reader reports
        // `ErrorKind::OutOfMemory`; the decode must defer for retry, never be
        // recorded as a permanent `Unsupported` parse failure.
        struct OomReader;
        impl std::io::Read for OomReader {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from(std::io::ErrorKind::OutOfMemory))
            }
        }
        impl std::io::BufRead for OomReader {
            fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
                Err(std::io::Error::from(std::io::ErrorKind::OutOfMemory))
            }
            fn consume(&mut self, _amount: usize) {}
        }
        impl std::io::Seek for OomReader {
            fn seek(&mut self, _pos: std::io::SeekFrom) -> std::io::Result<u64> {
                Ok(0)
            }
        }
        let _ledger = DECODE_LEDGER_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reader = image::ImageReader::with_format(OomReader, ImageFormat::Jpeg);
        let err = decode_plane_from_reader(
            reader,
            PHOTO_DECODE_MAX_PIXELS,
            PHOTO_DECODE_MAX_AXIS,
            64 * 1024,
            None,
        )
        .expect_err("the payload copy could not be allocated");
        match err {
            PhotoError::ResourceLimit { need, available } => {
                assert_eq!(need, 64 * 1024);
                assert_eq!(available, 0);
            }
            other => panic!("commit exhaustion must defer, got {other:?}"),
        }
    }

    #[test]
    fn extended_xmp_declared_size_cannot_drive_the_decode_budget() {
        // Upstream zune-jpeg buffered every Extended-XMP segment and then
        // reserved `Vec::with_capacity(total_size)`, where `total_size` is a
        // 32-bit field *declared inside* the segment. A 4 GiB declaration must
        // allocate nothing and must not change a single decoded pixel: the
        // vendored patch validates the descriptor and skips the payload.
        let _ledger = DECODE_LEDGER_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tmp_dir("extended-xmp");
        let base = write_jpeg(&dir, "base.jpg", |x, y| {
            [
                (x * 5 % 256) as u8,
                (y * 7 % 256) as u8,
                ((x + y) * 3 % 256) as u8,
            ]
        });
        let original = std::fs::read(&base).expect("read base");
        assert_eq!(&original[..2], &[0xFF, 0xD8], "JPEG starts with SOI");

        const PREFIX: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
        let mut payload = Vec::new();
        // 33-byte namespace prefix, then the descriptor upstream parsed.
        payload.extend_from_slice(PREFIX);
        payload.extend_from_slice(b"0123456789abcdef0123456789abcdef");
        payload.extend_from_slice(&u32::MAX.to_be_bytes());
        payload.extend_from_slice(&0u32.to_be_bytes());
        payload.extend_from_slice(b"<x:xmpmeta/>");
        let segment_len = u16::try_from(payload.len() + 2).expect("APP1 length fits u16");

        let mut spliced = Vec::with_capacity(original.len() + payload.len() + 4);
        spliced.extend_from_slice(&original[..2]);
        spliced.extend_from_slice(&[0xFF, 0xE1]);
        spliced.extend_from_slice(&segment_len.to_be_bytes());
        spliced.extend_from_slice(&payload);
        spliced.extend_from_slice(&original[2..]);
        let target = dir.join("extended-xmp.jpg");
        std::fs::write(&target, &spliced).expect("write spliced jpeg");

        let header = photo_header(&base).expect("base header");
        let budget = admission_need(header.width, header.height, encoded_len(&base));
        let reference = decode_with_limits(
            image::ImageReader::open(&base)
                .expect("open base")
                .with_guessed_format()
                .expect("guess base format"),
            budget,
            None,
        )
        .expect("base jpeg decodes");

        let spliced_header = photo_header(&target).expect("spliced header still parses");
        assert_eq!(spliced_header.width, header.width);
        assert_eq!(spliced_header.height, header.height);
        let decoded = decode_with_limits(
            image::ImageReader::open(&target)
                .expect("open spliced")
                .with_guessed_format()
                .expect("guess spliced format"),
            budget,
            None,
        )
        .expect("extended-xmp jpeg decodes within the same proven budget");
        assert_eq!(decoded.dimensions(), reference.dimensions());
        assert_eq!(
            decoded.as_raw(),
            reference.as_raw(),
            "declared extended-xmp size must not change decoded pixels"
        );
    }

    #[test]
    fn starved_commit_reports_the_predicted_need() {
        let header = PhotoHeader {
            width: 8,
            height: 8,
            ..PhotoHeader::default()
        };
        let need = admission_need(8, 8, 0);
        assert_eq!(
            decode_admission(header, 0, Some(need)),
            DecodeAdmission::ResourceLimit {
                need,
                available: need
            }
        );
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
            Err(PhotoError::TooLarge { .. })
        ));
        let zero = dir.join("zero.png");
        let mut zbytes = bytes;
        zbytes[16..20].copy_from_slice(&0u32.to_be_bytes());
        std::fs::write(&zero, &zbytes).unwrap();
        assert!(matches!(
            photo_rgb_frame(&zero),
            Err(PhotoError::TooLarge {
                cause: DecodeRefusal::ZeroDimension { .. },
                ..
            })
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
            Err(PhotoError::TooLarge {
                cause: DecodeRefusal::AxisExceeded { .. },
                ..
            })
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
            PhotoError::TooLarge {
                pixels: 42,
                cause: DecodeRefusal::AreaExceeded {
                    pixels: 42,
                    max_pixels: 24_000_000,
                },
            }
            .to_string(),
            "photo decode refused: 42 pixels above policy limit 24000000"
        );
        assert_eq!(
            PhotoError::Encode("bad jpeg".into()).to_string(),
            "photo encode failed: bad jpeg"
        );
    }

    fn rgb_plane_3x2() -> RgbImage {
        let mut buf = RgbImage::new(3, 2);
        for (x, y, px) in buf.enumerate_pixels_mut() {
            *px = image::Rgb([
                u8::try_from(x * 40).unwrap(),
                7,
                u8::try_from(y * 90).unwrap(),
            ]);
        }
        buf
    }

    #[test]
    fn rgb8_plane_moves_rgb8_buffer_without_reallocation() {
        let buf = rgb_plane_3x2();
        let ptr = buf.as_raw().as_ptr();
        let expected = buf.clone();
        let out = rgb8_plane_with_commit(DynamicImage::ImageRgb8(buf), None)
            .expect("rgb8 input converts");
        assert_eq!(
            out.as_raw().as_ptr(),
            ptr,
            "the RGB8 plane is moved, never copied"
        );
        assert_eq!(out, expected);
        assert_eq!(out.as_raw().len(), 3 * 2 * 3);
    }

    #[test]
    fn rgb8_plane_matches_crate_conversion_for_every_known_layout() {
        let (w, h) = (2u32, 3u32);
        let n = usize::try_from(w * h).expect("plane fits usize");
        let u8s = |i: usize| u8::try_from((i * 40) % 256).unwrap();
        let u16s = |i: usize| u16::try_from((i * 9701) % 65536).unwrap();
        let f32s = [
            f32::NEG_INFINITY,
            -1.0,
            0.0,
            0.5,
            1.0 - f32::EPSILON,
            2.0,
            f32::INFINITY,
            f32::NAN,
        ];
        let f = |i: usize| f32s[i % f32s.len()];

        let cases: Vec<DynamicImage> = vec![
            DynamicImage::ImageLuma8(
                image::ImageBuffer::from_raw(w, h, (0..n).map(u8s).collect()).expect("luma8"),
            ),
            DynamicImage::ImageLumaA8(
                image::ImageBuffer::from_raw(
                    w,
                    h,
                    (0..n).flat_map(|i| [u8s(i), u8s(i + 5)]).collect(),
                )
                .expect("luma-a8"),
            ),
            DynamicImage::ImageRgba8(
                image::ImageBuffer::from_raw(
                    w,
                    h,
                    (0..n)
                        .flat_map(|i| [u8s(i), u8s(i + 1), u8s(i + 2), u8s(i + 3)])
                        .collect(),
                )
                .expect("rgba8"),
            ),
            DynamicImage::ImageLuma16(
                image::ImageBuffer::from_raw(w, h, (0..n).map(u16s).collect()).expect("luma16"),
            ),
            DynamicImage::ImageLumaA16(
                image::ImageBuffer::from_raw(
                    w,
                    h,
                    (0..n).flat_map(|i| [u16s(i), u16s(i + 9)]).collect(),
                )
                .expect("luma-a16"),
            ),
            DynamicImage::ImageRgb16(
                image::ImageBuffer::from_raw(
                    w,
                    h,
                    (0..n)
                        .flat_map(|i| [u16s(i), u16s(i + 3), u16s(i + 6)])
                        .collect(),
                )
                .expect("rgb16"),
            ),
            DynamicImage::ImageRgba16(
                image::ImageBuffer::from_raw(
                    w,
                    h,
                    (0..n)
                        .flat_map(|i| [u16s(i), u16s(i + 2), u16s(i + 4), u16s(i + 8)])
                        .collect(),
                )
                .expect("rgba16"),
            ),
            DynamicImage::ImageRgb32F(
                image::ImageBuffer::from_raw(
                    w,
                    h,
                    (0..n).flat_map(|i| [f(i), f(i + 1), f(i + 2)]).collect(),
                )
                .expect("rgb32f"),
            ),
            DynamicImage::ImageRgba32F(
                image::ImageBuffer::from_raw(
                    w,
                    h,
                    (0..n)
                        .flat_map(|i| [f(i), f(i + 1), f(i + 2), f(i + 3)])
                        .collect(),
                )
                .expect("rgba32f"),
            ),
        ];

        for img in cases {
            // `into_rgb8` is the crate behaviour this plane must reproduce;
            // its allocation is the thing we replaced, not its semantics.
            let oracle = img.clone().into_rgb8();
            let out = rgb8_plane_with_commit(img, None).expect("conversion runs");
            assert_eq!(out.dimensions(), (w, h));
            assert_eq!(out.as_raw(), oracle.as_raw());
        }
    }

    #[test]
    fn rgb8_plane_rejects_zero_axis_on_every_layout() {
        let empty_rgb = DynamicImage::ImageRgb8(RgbImage::new(0, 2));
        assert!(matches!(
            rgb8_plane_with_commit(empty_rgb, None),
            Err(PhotoError::Unsupported)
        ));
        let empty_rgba = DynamicImage::ImageRgba8(image::RgbaImage::new(2, 0));
        assert!(matches!(
            rgb8_plane_with_commit(empty_rgba, None),
            Err(PhotoError::Unsupported)
        ));
    }

    #[test]
    fn rgb8_plane_layout_rejects_zero_and_overflow() {
        assert!(matches!(
            rgb8_plane_layout(0, 5),
            Err(PhotoError::Unsupported)
        ));
        assert!(matches!(
            rgb8_plane_layout(5, 0),
            Err(PhotoError::Unsupported)
        ));
        assert!(matches!(
            rgb8_plane_layout(u32::MAX, u32::MAX),
            Err(PhotoError::TooLarge {
                cause: DecodeRefusal::PlaneOverflow { .. },
                ..
            })
        ));

        // Minimum: one pixel is three bytes, and it is a usable layout.
        assert_eq!(rgb8_plane_layout(1, 1).expect("one pixel"), (3, 3));

        // The exact plane the abort happened on: 2448x2448x3 = 17,978,112 B.
        let (bytes, len) = rgb8_plane_layout(2448, 2448).expect("24MP layout");
        assert_eq!(bytes, 17_978_112);
        assert_eq!(u64::try_from(len).expect("len fits u64"), bytes);

        // Boundary around pixels*3 <= u64::MAX: 2,479,700,524^2 sits below
        // the limit, 2,479,700,525^2 above it.
        #[cfg(target_pointer_width = "64")]
        {
            let s = 2_479_700_524u32;
            let below = rgb8_plane_layout(s, s).expect("boundary - 1 stays inside u64");
            assert_eq!(below.0, 6_148_914_688_725_874_576u64 * 3);
            let at_edge = rgb8_plane_layout(s, s + 1).expect("boundary stays inside u64");
            assert_eq!(at_edge.0, 6_148_914_691_205_575_100u64 * 3);
            assert!(matches!(
                rgb8_plane_layout(s + 1, s + 1),
                Err(PhotoError::TooLarge {
                    cause: DecodeRefusal::PlaneOverflow { .. },
                    ..
                })
            ));
        }
    }

    #[test]
    fn rgb8_plane_zero_copy_is_never_deferred() {
        // An RGB8 plane is moved, not copied: no allocation, so no gate.
        // Zero commit headroom must still yield the plane, not a false alarm.
        let plane = rgb_plane_3x2();
        let want = plane.as_raw().clone();
        match rgb8_plane_with_commit(DynamicImage::ImageRgb8(plane), Some(0)) {
            Ok(out) => assert_eq!(out.as_raw(), &want),
            other => panic!("zero-copy plane must not be deferred, got {other:?}"),
        }
    }

    #[test]
    fn rgb_plane_copy_commit_gate_boundaries() {
        // 3x2 plane = 18 B; the copy keeps source and target live, need = 36 B.
        let plane = rgb_plane_3x2();
        let bytes = 3 * 2 * 3;
        let need = bytes * 2;
        let reserve = PHOTO_DECODE_COMMIT_RESERVE;

        let short = need + reserve - 1;
        match rgb_plane_copy_with_commit(3, 2, plane.as_raw(), Some(short)) {
            Err(PhotoError::ResourceLimit {
                need: reported_need,
                available,
            }) => {
                assert_eq!(reported_need, need);
                assert_eq!(available, short);
            }
            other => panic!("expected ResourceLimit below the reserve, got {other:?}"),
        }

        let exact = need + reserve;
        assert!(rgb_plane_copy_with_commit(3, 2, plane.as_raw(), Some(exact)).is_ok());
        assert!(rgb_plane_copy_with_commit(3, 2, plane.as_raw(), None).is_ok());

        // A slice that cannot fill the layout is rejected before any gate.
        assert!(matches!(
            rgb_plane_copy_with_commit(3, 2, &plane.as_raw()[..17], Some(u64::MAX)),
            Err(PhotoError::Unsupported)
        ));
    }

    #[test]
    fn rgb8_plane_commit_gate_boundaries() {
        // Converting layouts still allocate the target plane: RGBA8 3x2
        // copies 18 B out of a still-live 24 B source.
        let bytes = 3 * 2 * 3;
        let need = bytes + 3 * 2 * 4;
        let reserve = PHOTO_DECODE_COMMIT_RESERVE;

        let short = need + reserve - 1;
        match rgb8_plane_with_commit(
            DynamicImage::ImageRgba8(image::RgbaImage::new(3, 2)),
            Some(short),
        ) {
            Err(PhotoError::ResourceLimit {
                need: reported_need,
                available,
            }) => {
                assert_eq!(reported_need, need);
                assert_eq!(available, short);
            }
            other => panic!("expected ResourceLimit below the reserve, got {other:?}"),
        }

        let exact = need + reserve;
        assert!(
            rgb8_plane_with_commit(
                DynamicImage::ImageRgba8(image::RgbaImage::new(3, 2)),
                Some(exact)
            )
            .is_ok()
        );
        assert!(
            rgb8_plane_with_commit(DynamicImage::ImageRgba8(image::RgbaImage::new(3, 2)), None)
                .is_ok()
        );
    }

    #[test]
    fn source_plane_bytes_is_the_bound_for_every_layout() {
        let (w, h) = (3u32, 4u32);
        let plane = u64::from(w) * u64::from(h);
        let expected = [
            (DynamicImage::ImageLuma8(image::GrayImage::new(w, h)), plane),
            (
                DynamicImage::ImageLumaA8(image::GrayAlphaImage::new(w, h)),
                plane * 2,
            ),
            (DynamicImage::ImageRgb8(RgbImage::new(w, h)), plane * 3),
            (
                DynamicImage::ImageRgba8(image::RgbaImage::new(w, h)),
                plane * 4,
            ),
            (
                DynamicImage::ImageLuma16(image::ImageBuffer::new(w, h)),
                plane * 2,
            ),
            (
                DynamicImage::ImageLumaA16(image::ImageBuffer::new(w, h)),
                plane * 4,
            ),
            (
                DynamicImage::ImageRgb16(image::ImageBuffer::new(w, h)),
                plane * 6,
            ),
            (
                DynamicImage::ImageRgba16(image::ImageBuffer::new(w, h)),
                plane * 8,
            ),
            (
                DynamicImage::ImageRgb32F(image::ImageBuffer::new(w, h)),
                plane * 12,
            ),
            (
                DynamicImage::ImageRgba32F(image::ImageBuffer::new(w, h)),
                plane * 16,
            ),
        ];
        for (img, want) in expected {
            assert_eq!(source_plane_bytes(&img), want);
        }
    }

    #[test]
    fn u16_to_u8_component_matches_crate_for_every_value() {
        let data: Vec<u16> = (0..=u16::MAX).collect();
        let plane = image::ImageBuffer::from_raw(256, 256, data).expect("luma16 plane");
        let oracle = DynamicImage::ImageLuma16(plane).into_rgb8();
        for v in 0..=u16::MAX {
            let expected = oracle.as_raw()[usize::from(v) * 3];
            assert_eq!(u16_to_u8_component(v), expected, "value {v}");
        }
        // Rounding starts at 129 and saturates at 65,535.
        assert_eq!(u16_to_u8_component(0), 0);
        assert_eq!(u16_to_u8_component(128), 0);
        assert_eq!(u16_to_u8_component(129), 1);
        assert_eq!(u16_to_u8_component(32_767), 127);
        assert_eq!(u16_to_u8_component(32_895), 128);
        assert_eq!(u16_to_u8_component(u16::MAX), 255);
    }

    #[test]
    fn f32_to_u8_component_matches_crate_including_nan_and_infinity() {
        let values = [
            f32::NEG_INFINITY,
            -1.0,
            -0.0,
            0.0,
            0.5,
            1.0 - f32::EPSILON,
            1.0,
            1.5,
            f32::INFINITY,
            f32::NAN,
        ];
        let mut data = Vec::with_capacity(values.len() * 3);
        for v in values {
            data.extend_from_slice(&[v, v, v]);
        }
        let w = u32::try_from(values.len()).expect("ten samples");
        let plane = image::ImageBuffer::from_raw(w, 1, data).expect("rgb32f plane");
        let oracle = DynamicImage::ImageRgb32F(plane).into_rgb8();
        for (i, v) in values.iter().enumerate() {
            assert_eq!(f32_to_u8_component(*v), oracle.as_raw()[i * 3], "value {v}");
        }
        assert_eq!(f32_to_u8_component(f32::NAN), 255, "NaN maps to white");
        assert_eq!(f32_to_u8_component(f32::INFINITY), 255);
        assert_eq!(f32_to_u8_component(f32::NEG_INFINITY), 0);
        assert_eq!(f32_to_u8_component(-1.0), 0);
    }

    /// Encodes a small RGB raster in memory so the byte-slice decode path is
    /// exercised with a real container, not a synthetic header.
    fn encoded_png(width: u32, height: u32) -> Vec<u8> {
        let plane = image::RgbImage::from_pixel(width, height, image::Rgb([7, 8, 9]));
        let mut out = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(plane)
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("encode png");
        out.into_inner()
    }

    #[test]
    fn rgb_plane_from_encoded_decodes_a_real_container() {
        let bytes = encoded_png(4, 3);
        let plane = rgb_plane_from_encoded_with_commit(&bytes, None).expect("decode");
        assert_eq!((plane.width(), plane.height()), (4, 3));
        assert_eq!(plane.get_pixel(3, 2).0, [7, 8, 9]);
    }

    #[test]
    fn rgb_plane_from_encoded_rejects_empty_and_garbage() {
        assert!(matches!(
            rgb_plane_from_encoded_with_commit(&[], None),
            Err(PhotoError::Unsupported)
        ));
        assert!(matches!(
            rgb_plane_from_encoded_with_commit(b"not an image at all", None),
            Err(PhotoError::Unsupported)
        ));
        // Truncated container: the header probe succeeds, the decode does not.
        let bytes = encoded_png(8, 8);
        let truncated = &bytes[..bytes.len() / 2];
        assert!(matches!(
            rgb_plane_from_encoded_with_commit(truncated, None),
            Err(PhotoError::Unsupported)
        ));
    }

    #[test]
    fn rgb_plane_from_encoded_defers_under_commit_pressure_with_exact_need() {
        let bytes = encoded_png(4, 3);
        let header = PhotoHeader {
            width: 4,
            height: 3,
            ..PhotoHeader::default()
        };
        let need =
            match decode_admission(header, u64::try_from(bytes.len()).expect("small png"), None) {
                DecodeAdmission::Run { max_alloc } => max_alloc,
                DecodeAdmission::ResourceLimit { .. } => panic!("unknown commit must admit"),
            };
        let starved = need + PHOTO_DECODE_COMMIT_RESERVE - 1;
        match rgb_plane_from_encoded_with_commit(&bytes, Some(starved)) {
            Err(PhotoError::ResourceLimit { need: n, available }) => {
                assert_eq!((n, available), (need, starved));
            }
            other => panic!("expected deferral, got {other:?}"),
        }
        // Boundary point: exactly the required headroom is admitted. This is
        // asserted on the pure admission function, not through the decode,
        // because the aggregate ledger is process-wide and sibling tests that
        // decode concurrently hold transient charges: an exact-boundary
        // end-to-end assertion would be a race, not a property of the code.
        assert!(matches!(
            decode_admission(
                header,
                u64::try_from(bytes.len()).expect("small png"),
                Some(need + PHOTO_DECODE_COMMIT_RESERVE)
            ),
            DecodeAdmission::Run { .. }
        ));
        // And the decode itself succeeds when the ledger cannot veto it
        // (unknown commit charges unconditionally).
        let plane =
            rgb_plane_from_encoded_with_commit(&bytes, None).expect("decode with no pressure");
        assert_eq!(plane.dimensions(), (4, 3));
    }

    /// The decode ledger is process-wide; this case proves the wiring between
    /// a charged lane and a refusal inside the real decode path. It reads no
    /// wall clock and tolerates concurrent charges from sibling tests: the
    /// refusal is caused by the exact headroom reading, and the control run
    /// uses an unknown commit so it can never be refused.
    #[test]
    fn charged_decode_budget_refuses_a_second_lane_on_the_same_headroom() {
        let _serial = DECODE_LEDGER_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let bytes = encoded_png(4, 3);
        let header = PhotoHeader {
            width: 4,
            height: 3,
            ..PhotoHeader::default()
        };
        let need =
            match decode_admission(header, u64::try_from(bytes.len()).expect("small png"), None) {
                DecodeAdmission::Run { max_alloc } => max_alloc,
                DecodeAdmission::ResourceLimit { .. } => panic!("unknown commit must admit"),
            };
        let held = ps_exec::governor::try_charge_decode_budget(need, Some(1 << 40))
            .expect("room to charge the first lane");
        // A second decode that proves its own need against this exact reading
        // would consume the reserve twice; the aggregate ledger refuses it.
        match rgb_plane_from_encoded_with_commit(
            &bytes,
            Some(need.saturating_add(PHOTO_DECODE_COMMIT_RESERVE)),
        ) {
            Err(PhotoError::ResourceLimit { need: reported, .. }) => assert_eq!(reported, need),
            other => panic!("aggregate ledger must refuse the second lane, got {other:?}"),
        }
        drop(held);
        // Control: the same payload decodes once the charge is discharged
        // (unknown commit can never be vetoed).
        let plane =
            rgb_plane_from_encoded_with_commit(&bytes, None).expect("decode after discharge");
        assert_eq!(plane.dimensions(), (4, 3));
    }
}
