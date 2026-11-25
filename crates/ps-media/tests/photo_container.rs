//! Real-container coverage for the `ps-media` photo header lane.
//!
//! Every input here is a real byte buffer written to a real file under the
//! repository `_tmp` tree (AGENTS.md section 15) or produced by the real
//! `image` encoder: no mock container, no fake decoder (section 11).
//! Section 23 malformed/truncated/oversized-declared-length inputs are
//! crafted byte-for-byte so every rejection arm is exercised with the exact
//! defect it names.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, read_file, tmp_dir, write_file};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use ps_media::photo::{PhotoError, PhotoHeader, photo_header, photo_metrics};

// ---------------------------------------------------------------------------
// PNG fixtures
// ---------------------------------------------------------------------------

/// CRC-32 as PNG requires it (the decoder validates chunk CRCs, so a fixture
/// that is only supposed to be corrupt in ONE respect must still checksum).
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn png_signature() -> Vec<u8> {
    vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
}

/// Well-formed chunk: length, tag, data, CRC over tag+data.
fn png_chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let len = u32::try_from(data.len()).expect("fixture chunk fits u32");
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(tag);
    crc_input.extend_from_slice(data);
    let mut out = len.to_be_bytes().to_vec();
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

/// Chunk with a caller-controlled declared length and no CRC guarantee: the
/// oversized-declared-length vector from section 6.6.
fn png_raw_chunk(tag: &[u8; 4], declared: u32, data: &[u8]) -> Vec<u8> {
    let mut out = declared.to_be_bytes().to_vec();
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    out
}

fn png_ihdr_data(width: u32, height: u32, depth: u8, color: u8) -> Vec<u8> {
    let mut data = width.to_be_bytes().to_vec();
    data.extend_from_slice(&height.to_be_bytes());
    data.extend_from_slice(&[depth, color, 0, 0, 0]);
    data
}

fn png_ihdr(width: u32, height: u32, depth: u8, color: u8) -> Vec<u8> {
    png_chunk(b"IHDR", &png_ihdr_data(width, height, depth, color))
}

/// Concatenate byte parts into one buffer.
fn concat(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn photo_header_of(bytes: &[u8], name: &str) -> Result<PhotoHeader, PhotoError> {
    let dir = tmp_dir(name);
    let path = write_file(&dir.file("photo.bin"), bytes);
    let result = photo_header(&path);
    if result.is_err() {
        // Keep the offending container for post-mortem inspection.
        let kept = dir.path().join("kept.bin");
        write_file(&kept, bytes);
    }
    result
}

fn unsupported(bytes: &[u8], name: &str) {
    let dir = tmp_dir(name);
    let path = write_file(&dir.file("photo.bin"), bytes);
    let error = photo_header(&path).expect_err("malformed container must be refused");
    assert!(
        matches!(error, PhotoError::Unsupported),
        "expected Unsupported, got {error:?}"
    );
}

// ---------------------------------------------------------------------------
// TIFF/EXIF builder
// ---------------------------------------------------------------------------

/// Value field of a 12-byte TIFF entry.
#[derive(Clone)]
enum Value {
    /// Raw value bytes: inline when they fit the 4-byte field, heap otherwise.
    Bytes(Vec<u8>),
    /// Verbatim 4-byte value field — the "bogus pointer" vector.
    Raw([u8; 4]),
    /// Pointer to the EXIF sub-IFD built by [`TiffDoc`].
    ExifIfd,
    /// Pointer to the GPS sub-IFD built by [`TiffDoc`].
    GpsIfd,
}

#[derive(Clone)]
struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    value: Value,
}

impl Entry {
    fn bytes(tag: u16, kind: u16, data: Vec<u8>) -> Self {
        let count = u32::try_from(data.len()).expect("entry count fits u32");
        Self {
            tag,
            kind,
            count,
            value: Value::Bytes(data),
        }
    }

    /// `TAG_ORIENTATION` must be SHORT (kind 3) for the production parser.
    fn orientation(value: u16, le: bool) -> Self {
        let raw = if le {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        let mut field = [0u8; 4];
        field[..2].copy_from_slice(&raw);
        Self {
            tag: 0x0112,
            kind: 3,
            count: 1,
            value: Value::Raw(field),
        }
    }

    /// Orientation carrying a WRONG value type (the reject arm).
    fn orientation_wrong_type(le: bool) -> Self {
        let mut entry = Self::orientation(6, le);
        entry.kind = 4;
        entry
    }

    fn ascii(tag: u16, text: &str) -> Self {
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        Self::bytes(tag, 2, data)
    }

    /// DateTime value with an explicit string, no implicit NUL.
    fn datetime_raw(tag: u16, text: &str) -> Self {
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        let count = u32::try_from(data.len()).expect("entry count fits u32");
        Self {
            tag,
            kind: 2,
            count,
            value: Value::Bytes(data),
        }
    }

    fn rationals(tag: u16, parts: &[(u32, u32)], le: bool) -> Self {
        let mut data = Vec::with_capacity(parts.len() * 8);
        for (num, den) in parts {
            let num_bytes = if le {
                num.to_le_bytes()
            } else {
                num.to_be_bytes()
            };
            let den_bytes = if le {
                den.to_le_bytes()
            } else {
                den.to_be_bytes()
            };
            data.extend_from_slice(&num_bytes);
            data.extend_from_slice(&den_bytes);
        }
        let count = u32::try_from(parts.len()).expect("rational count fits u32");
        Self {
            tag,
            kind: 5,
            count,
            value: Value::Bytes(data),
        }
    }

    fn gps_ref(tag: u16, letter: u8) -> Self {
        Self::bytes(tag, 2, vec![letter, 0])
    }

    fn exif_ifd() -> Self {
        Self {
            tag: 0x8769,
            kind: 4,
            count: 1,
            value: Value::ExifIfd,
        }
    }

    fn gps_ifd() -> Self {
        Self {
            tag: 0x8825,
            kind: 4,
            count: 1,
            value: Value::GpsIfd,
        }
    }

    fn pointer(tag: u16, target: u32) -> Self {
        let kind = 4;
        Self {
            tag,
            kind,
            count: 1,
            value: Value::Raw(target.to_le_bytes()),
        }
    }
}

/// Two-pass TIFF writer: fixed IFD geometry first, heap blobs second.
#[derive(Clone)]
struct TiffDoc {
    le: bool,
    magic: u16,
    first_ifd: u32,
    ifd0: Vec<Entry>,
    ifd0_count: Option<u16>,
    exif: Option<Vec<Entry>>,
    gps: Option<Vec<Entry>>,
}

impl TiffDoc {
    fn new(le: bool) -> Self {
        Self {
            le,
            magic: 0x002A,
            first_ifd: 8,
            ifd0: Vec::new(),
            ifd0_count: None,
            exif: None,
            gps: None,
        }
    }

    fn u16b(&self, value: u16) -> [u8; 2] {
        if self.le {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    }

    fn u32b(&self, value: u32) -> [u8; 4] {
        if self.le {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    }

    fn build(&self) -> Vec<u8> {
        let ifd0_off = 8usize;
        let ifd0_len = 2 + 12 * self.ifd0.len() + 4;
        let exif_off = if self.exif.is_some() {
            ifd0_off + ifd0_len
        } else {
            0
        };
        let exif_len = self
            .exif
            .as_ref()
            .map_or(0, |entries| 2 + 12 * entries.len() + 4);
        let gps_off = if self.gps.is_some() {
            ifd0_off + ifd0_len + exif_len
        } else {
            0
        };
        let gps_len = self
            .gps
            .as_ref()
            .map_or(0, |entries| 2 + 12 * entries.len() + 4);
        let heap_start = ifd0_off + ifd0_len + exif_len + gps_len;

        let mut groups: Vec<&[Entry]> = vec![&self.ifd0];
        if let Some(entries) = &self.exif {
            groups.push(entries);
        }
        if let Some(entries) = &self.gps {
            groups.push(entries);
        }

        // Pass 1: lay out the heap blobs in deterministic entry order.
        let mut heap: Vec<u8> = Vec::new();
        let mut heap_offsets: Vec<u32> = Vec::new();
        for entries in &groups {
            for entry in *entries {
                if let Value::Bytes(data) = &entry.value
                    && data.len() > 4
                {
                    let offset = heap_start
                        .checked_add(heap.len())
                        .and_then(|value| u32::try_from(value).ok())
                        .expect("fixture heap fits u32");
                    heap_offsets.push(offset);
                    heap.extend_from_slice(data);
                }
            }
        }

        // Pass 2: header + IFDs + heap.
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(if self.le { b"II" } else { b"MM" });
        out.extend_from_slice(&self.u16b(self.magic));
        out.extend_from_slice(&self.u32b(self.first_ifd));
        let mut heap_index = 0usize;
        for (group_index, entries) in groups.iter().enumerate() {
            let count = if group_index == 0 {
                self.ifd0_count
                    .unwrap_or_else(|| u16::try_from(entries.len()).expect("ifd0 entries fit u16"))
            } else {
                u16::try_from(entries.len()).expect("sub-ifd entries fit u16")
            };
            out.extend_from_slice(&self.u16b(count));
            for entry in *entries {
                out.extend_from_slice(&self.u16b(entry.tag));
                out.extend_from_slice(&self.u16b(entry.kind));
                out.extend_from_slice(&self.u32b(entry.count));
                match &entry.value {
                    Value::Raw(field) => out.extend_from_slice(field),
                    Value::ExifIfd => {
                        let offset = u32::try_from(exif_off).expect("exif ifd offset fits u32");
                        out.extend_from_slice(&self.u32b(offset));
                    }
                    Value::GpsIfd => {
                        let offset = u32::try_from(gps_off).expect("gps ifd offset fits u32");
                        out.extend_from_slice(&self.u32b(offset));
                    }
                    Value::Bytes(data) if data.len() <= 4 => {
                        let mut field = [0u8; 4];
                        field[..data.len()].copy_from_slice(data);
                        out.extend_from_slice(&field);
                    }
                    Value::Bytes(_) => {
                        let offset = heap_offsets[heap_index];
                        heap_index += 1;
                        out.extend_from_slice(&self.u32b(offset));
                    }
                }
            }
            out.extend_from_slice(&self.u32b(0));
        }
        out.extend_from_slice(&heap);
        out
    }
}

// ---------------------------------------------------------------------------
// JPEG fixtures
// ---------------------------------------------------------------------------

/// Minimal but structurally valid JPEG: SOI, APP1-Exif(`tiff`), SOF0 with the
/// declared dimensions, SOS. `photo_header` must stop at SOS.
fn jpeg_with_app1(tiff: &[u8], width: u16, height: u16) -> Vec<u8> {
    let declared = 2u64
        .checked_add(6)
        .and_then(|value| value.checked_add(tiff.len() as u64))
        .expect("app1 length fits u64");
    let declared = u16::try_from(declared).expect("app1 segment fits u16");
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&declared.to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(tiff);
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x08, 0x08]);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.push(0);
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);
    out
}

/// Structurally valid JPEG without any EXIF segment.
fn jpeg_plain(width: u16, height: u16) -> Vec<u8> {
    jpeg_with_app1(b"", width, height)
}

fn real_jpeg(dir: &TempDir, width: u32, height: u32) -> PathBuf {
    let path = dir.file("real.jpg");
    synthetic_image(width, height)
        .save_with_format(&path, ImageFormat::Jpeg)
        .expect("real jpeg encoder must accept the synthetic raster");
    path
}

fn real_png(dir: &TempDir, width: u32, height: u32) -> PathBuf {
    let path = dir.file("real.png");
    synthetic_image(width, height)
        .save_with_format(&path, ImageFormat::Png)
        .expect("real png encoder must accept the synthetic raster");
    path
}

/// Deterministic gradient raster; distinct per channel so downstream plane
/// conversions cannot pass by accident.
fn synthetic_image(width: u32, height: u32) -> DynamicImage {
    let mut img = RgbaImage::new(width, height);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = Rgba([
            u8::try_from(x % 251).unwrap_or(255),
            u8::try_from(y % 249).unwrap_or(255),
            u8::try_from((x * 3 + y * 5) % 253).unwrap_or(255),
            255,
        ]);
    }
    DynamicImage::ImageRgba8(img)
}

/// Assert `photo_header` on a real file yields this exact header.
fn assert_header(path: &Path, expected: PhotoHeader) {
    let actual = photo_header(path).expect("header of a real container");
    assert_eq!(actual, expected);
}

const ORIENT_TAG: u16 = 0x0112;
const DATETIME_TAG: u16 = 0x0132;
const GPS_LAT_REF: u16 = 0x0001;
const GPS_LAT: u16 = 0x0002;
const GPS_LON_REF: u16 = 0x0003;
const GPS_LON: u16 = 0x0004;
const DATETIME_DIGITIZED: u16 = 0x9004;
const DATETIME_ORIGINAL: u16 = 0x9003;

// ---------------------------------------------------------------------------
// PNG containers
// ---------------------------------------------------------------------------

/// A PNG carrying a caller-supplied `eXIf` payload, so the EXIF parser receives
/// exactly the bytes under test (a JPEG APP1 tail would leak the following
/// segments into the TIFF slice).
fn png_with_exif(tiff: &[u8]) -> Vec<u8> {
    concat(&[
        &png_signature(),
        &png_ihdr(8, 8, 8, 6),
        &png_chunk(b"eXIf", tiff),
        &png_chunk(b"IEND", b""),
    ])
}

fn header_from_tiff(tiff: &[u8], name: &str) -> PhotoHeader {
    photo_header_of(&png_with_exif(tiff), name).expect("png container with an eXIf chunk")
}

fn plain_header(width: u32, height: u32) -> PhotoHeader {
    PhotoHeader {
        width,
        height,
        orientation: 0,
        capture_ms: None,
        gps_lat_e7: None,
        gps_lon_e7: None,
    }
}

#[test]
fn real_png_header_reports_raster_size_and_no_metadata() {
    let dir = tmp_dir("png-real");
    let path = real_png(&dir, 13, 7);
    assert_header(&path, plain_header(13, 7));

    let wide = real_png(&dir, 1024, 1);
    assert_header(&wide, plain_header(1024, 1));
}

#[test]
fn png_head_below_24_bytes_is_unsupported() {
    // Boundary-1 sweep: every head length below the 24-byte minimum.
    for extra in 0..16usize {
        let mut bytes = png_signature();
        bytes.extend(std::iter::repeat_n(0u8, extra));
        assert!(bytes.len() < 24, "fixture must stay below the minimum");
        unsupported(&bytes, &format!("png-short-{extra}"));
    }
}

#[test]
fn png_head_exactly_24_bytes_cannot_hold_an_ihdr_is_unsupported() {
    // Boundary point: the length guard passes, the IHDR extent guard refuses.
    let mut bytes = png_signature();
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&[0u8; 8]);
    assert_eq!(bytes.len(), 24);
    unsupported(&bytes, "png-24-bytes");
}

#[test]
fn png_head_at_29_bytes_with_one_full_ihdr_is_accepted() {
    // Boundary point: signature + chunk header + the 13 mandatory IHDR bytes is
    // the smallest head whose extent guard can succeed. The chunk walk then
    // walks off the end of the buffer and reports default metadata.
    let mut bytes = png_signature();
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&png_ihdr_data(37, 11, 8, 2));
    assert_eq!(bytes.len(), 29);
    let header = photo_header_of(&bytes, "png-29-bytes").expect("minimal png head parses");
    assert_eq!(header, plain_header(37, 11));

    // Boundary-1: one byte short of the IHDR payload the guard demands.
    let short = bytes[..28].to_vec();
    unsupported(&short, "png-28-bytes");
}

#[test]
fn png_wrong_ihdr_tag_is_unsupported() {
    let bytes = concat(&[
        &png_signature(),
        &png_chunk(b"IHDQ", &png_ihdr_data(8, 8, 8, 6)),
        &png_chunk(b"IEND", b""),
    ]);
    unsupported(&bytes, "png-bad-tag");
}

#[test]
fn png_ihdr_declared_below_minimal_length_is_unsupported() {
    // 12 bytes cannot hold width/height/depth/colour/compression/filter/interlace.
    for declared in 0u32..13 {
        let bytes = concat(&[
            &png_signature(),
            &png_raw_chunk(b"IHDR", declared, &png_ihdr_data(8, 8, 8, 6)),
        ]);
        unsupported(&bytes, &format!("png-ihdr-{declared}"));
    }
}

#[test]
fn png_ihdr_declared_above_available_head_is_unsupported() {
    // Oversized declared length: the head is only 256 KiB, so the extent guard
    // must refuse instead of trusting the length.
    for declared in [24u32, 4096, 0xFFFF_FFFE, 0xFFFF_FFFF] {
        let bytes = concat(&[
            &png_signature(),
            &png_raw_chunk(b"IHDR", declared, &png_ihdr_data(8, 8, 8, 6)),
        ]);
        unsupported(&bytes, &format!("png-ihdr-declared-{declared}"));
    }
}

#[test]
fn png_zero_dimensions_are_still_reported_by_the_header() {
    // The container states 0x0; that is a header fact, decode policy refuses it.
    let bytes = concat(&[&png_signature(), &png_ihdr(0, 0, 8, 6)]);
    let header = photo_header_of(&bytes, "png-zero").expect("dimensions are readable");
    assert_eq!(header, plain_header(0, 0));
}

#[test]
fn png_exif_chunk_reports_orientation_capture_and_gps() {
    let mut doc = TiffDoc::new(true);
    doc.ifd0 = vec![
        Entry::orientation(6, true),
        Entry::exif_ifd(),
        Entry::gps_ifd(),
    ];
    doc.exif = Some(vec![Entry::ascii(DATETIME_ORIGINAL, "2005:01:02 03:04:05")]);
    doc.gps = Some(vec![
        Entry::gps_ref(GPS_LAT_REF, b'N'),
        Entry::rationals(GPS_LAT, &[(34, 1), (5, 1), (3624, 100)], true),
        Entry::gps_ref(GPS_LON_REF, b'W'),
        Entry::rationals(GPS_LON, &[(118, 1), (14, 1), (12, 1)], true),
    ]);
    let header = header_from_tiff(&doc.build(), "png-exif-full");
    assert_eq!(
        header,
        PhotoHeader {
            width: 8,
            height: 8,
            orientation: 6,
            capture_ms: Some(1_104_635_045_000),
            gps_lat_e7: Some(340_934_000),
            gps_lon_e7: Some(-1_182_366_667),
        }
    );
}

#[test]
fn png_chunk_declaring_size_beyond_head_ends_the_scan() {
    // Oversized declared length in an ancillary chunk must not make the header
    // fail; metadata simply is not found.
    let mut doc = TiffDoc::new(true);
    doc.ifd0 = vec![Entry::orientation(8, true)];
    let tiff = doc.build();
    let bytes = concat(&[
        &png_signature(),
        &png_ihdr(8, 8, 8, 6),
        &png_raw_chunk(b"eXIf", 0xFFFF_FFFF, &tiff),
    ]);
    let header = photo_header_of(&bytes, "png-oversized-chunk").expect("header still parses");
    assert_eq!(header, plain_header(8, 8));
}

#[test]
fn png_exif_chunk_after_idat_is_not_read() {
    let mut doc = TiffDoc::new(true);
    doc.ifd0 = vec![Entry::orientation(3, true)];
    let bytes = concat(&[
        &png_signature(),
        &png_ihdr(8, 8, 8, 6),
        &png_chunk(b"IDAT", b"\x78\x9cgarbage"),
        &png_chunk(b"eXIf", &doc.build()),
        &png_chunk(b"IEND", b""),
    ]);
    let header = photo_header_of(&bytes, "png-exif-after-idat").expect("header still parses");
    assert_eq!(header, plain_header(8, 8));
}

#[test]
fn png_exif_chunk_with_empty_payload_is_ignored() {
    let bytes = concat(&[
        &png_signature(),
        &png_ihdr(8, 8, 8, 6),
        &png_chunk(b"eXIf", b""),
        &png_chunk(b"IDAT", b"\x00"),
    ]);
    let header = photo_header_of(&bytes, "png-empty-exif").expect("empty chunk is tolerated");
    assert_eq!(header, plain_header(8, 8));
}

#[test]
fn png_truncated_tiff_payload_is_ignored() {
    let mut doc = TiffDoc::new(true);
    doc.ifd0 = vec![Entry::orientation(5, true)];
    let mut tiff = doc.build();
    tiff.truncate(6);
    assert!(tiff.len() < 8);
    let header = header_from_tiff(&tiff, "png-truncated-tiff");
    assert_eq!(header, plain_header(8, 8));
}

#[test]
fn non_container_file_is_unsupported() {
    let dir = tmp_dir("not-a-photo");
    let path = write_file(&dir.file("notes.txt"), b"just a text file, not an image");
    let error = photo_header(&path).expect_err("text is not a photo container");
    assert!(matches!(error, PhotoError::Unsupported), "got {error:?}");
    let missing = dir.file("does-not-exist.png");
    let error = photo_header(&missing).expect_err("missing file must not be invented");
    assert!(matches!(error, PhotoError::Io(_)), "got {error:?}");
}

#[test]
fn corrupt_png_pixel_payload_keeps_header_and_drops_metrics() {
    // Section 23: container is structurally valid, pixel payload is not. The
    // header-grade facts survive, the metrics are simply absent.
    let dir = tmp_dir("png-corrupt-payload");
    let bytes = concat(&[
        &png_signature(),
        &png_ihdr(8, 8, 8, 6),
        &png_chunk(b"IDAT", b"\x00\x01\x02\x03not-deflate"),
        &png_chunk(b"IEND", b""),
    ]);
    let path = write_file(&dir.file("corrupt.png"), &bytes);
    assert_eq!(read_file(&path), bytes, "fixture must land byte-exact");
    let metrics = photo_metrics(&path).expect("corrupt payload declines metrics, not errors");
    assert_eq!(metrics.header, plain_header(8, 8));
    assert_eq!(metrics.phash, None);
    assert_eq!(metrics.pdq, None);
    assert_eq!(metrics.sharpness, None);
    assert_eq!(metrics.exposure, None);
}

// ---------------------------------------------------------------------------
// JPEG containers
// ---------------------------------------------------------------------------

/// Full-length SOF0 baseline segment: length, precision, height, width,
/// component count, then three component specifications.
fn jpeg_sof0(height: u16, width: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xC0];
    out.extend_from_slice(&[
        0x00,
        0x11,
        0x08,
        (height >> 8) as u8,
        height as u8,
        (width >> 8) as u8,
        width as u8,
        0x03,
        0x01,
        0x22,
        0x00,
        0x02,
        0x11,
        0x01,
        0x03,
        0x11,
        0x01,
    ]);
    out
}

fn jpeg_sos() -> Vec<u8> {
    let mut out = vec![0xFF, 0xDA];
    out.extend_from_slice(&[
        0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00,
    ]);
    out
}

fn jpeg_app0() -> Vec<u8> {
    let mut out = vec![0xFF, 0xE0, 0x00, 0x10];
    out.extend_from_slice(b"JFIF\0");
    out.extend_from_slice(&[0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00]);
    out
}

fn jpeg_frame(height: u16, width: u16) -> Vec<u8> {
    concat(&[
        &[0xFF, 0xD8],
        &jpeg_app0(),
        &jpeg_sof0(height, width),
        &jpeg_sos(),
    ])
}

fn jpeg_with_extra_app1(identifier: &[u8], payload: &[u8], height: u16, width: u16) -> Vec<u8> {
    let declared = u16::try_from(2usize + identifier.len() + payload.len())
        .expect("app1 fixture segment fits u16");
    concat(&[
        &[0xFF, 0xD8, 0xFF, 0xE1],
        &declared.to_be_bytes(),
        identifier,
        payload,
        &jpeg_frame(height, width)[2..],
    ])
}

#[test]
fn real_jpeg_header_reports_encoded_size_and_no_metadata() {
    let dir = tmp_dir("jpeg-real");
    let path = real_jpeg(&dir, 40, 24);
    assert_header(&path, plain_header(40, 24));

    // The minimal legal raster still has to carry readable dimensions.
    let tiny = real_jpeg(&dir, 1, 1);
    assert_header(&tiny, plain_header(1, 1));
}

#[test]
fn real_jpeg_bytes_start_and_end_with_the_real_markers() {
    let dir = tmp_dir("jpeg-real-markers");
    let path = real_jpeg(&dir, 16, 16);
    let bytes = read_file(&path);
    assert!(bytes.starts_with(&[0xFF, 0xD8]), "missing SOI");
    assert!(bytes.ends_with(&[0xFF, 0xD9]), "missing EOI");
}

#[test]
fn jpeg_without_app1_reports_frame_dimensions() {
    let header = photo_header_of(&jpeg_plain(20, 12), "jpeg-no-app1").expect("bare frame parses");
    assert_eq!(header, plain_header(20, 12));
}

#[test]
fn jpeg_app1_carries_orientation_capture_and_gps() {
    let mut doc = TiffDoc::new(false);
    doc.ifd0 = vec![
        Entry::orientation(8, false),
        Entry::exif_ifd(),
        Entry::gps_ifd(),
    ];
    doc.exif = Some(vec![Entry::ascii(DATETIME_ORIGINAL, "1970:01:01 00:00:00")]);
    doc.gps = Some(vec![
        Entry::gps_ref(GPS_LAT_REF, b's'),
        Entry::rationals(GPS_LAT, &[(34, 1), (5, 1), (36, 1)], false),
        Entry::gps_ref(GPS_LON_REF, b'w'),
        Entry::rationals(GPS_LON, &[(118, 1), (14, 1), (12, 1)], false),
    ]);
    let header =
        photo_header_of(&jpeg_with_app1(&doc.build(), 44, 33), "jpeg-exif-mm").expect("exif jpeg");
    assert_eq!(
        header,
        PhotoHeader {
            width: 44,
            height: 33,
            orientation: 8,
            capture_ms: Some(0),
            gps_lat_e7: Some(-340_933_333),
            gps_lon_e7: Some(-1_182_366_667),
        }
    );
}

#[test]
fn jpeg_xmp_app1_is_skipped() {
    // APP1 is also used for XMP; without the Exif identifier the payload is
    // not EXIF and must not be parsed as TIFF.
    let bytes = jpeg_with_extra_app1(
        b"http://ns.adobe.com/xap/1.0/\0",
        b"<x:xmpmeta xml:lang='x-packet-encoding'/>",
        24,
        40,
    );
    let header = photo_header_of(&bytes, "jpeg-xmp-app1").expect("xmp app1 is skipped");
    assert_eq!(header, plain_header(40, 24));
}

#[test]
fn jpeg_exif_app1_after_an_xmp_app1_is_still_found() {
    let mut doc = TiffDoc::new(true);
    doc.ifd0 = vec![Entry::orientation(3, true)];
    let exif = concat(&[b"Exif\0\0", &doc.build()]);
    let declared = u16::try_from(2usize + exif.len()).expect("exif app1 fits u16");
    let xmp = b"http://ns.adobe.com/xap/1.0/\0padding-padding";
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE1];
    let xmp_len = u16::try_from(2usize + xmp.len()).expect("xmp app1 fits u16");
    bytes.extend_from_slice(&xmp_len.to_be_bytes());
    bytes.extend_from_slice(xmp);
    bytes.extend_from_slice(&[0xFF, 0xE1]);
    bytes.extend_from_slice(&declared.to_be_bytes());
    bytes.extend_from_slice(&exif);
    bytes.extend_from_slice(&jpeg_frame(24, 40)[2..]);
    let header = photo_header_of(&bytes, "jpeg-xmp-then-exif").expect("second app1 is exif");
    assert_eq!((header.width, header.height), (40, 24));
    assert_eq!(header.orientation, 3);
}

#[test]
fn jpeg_sos_stops_the_segment_walk_before_entropy_data() {
    // Two non-marker bytes follow SOS. If the walker did not stop at SOS they
    // would be read as a malformed marker and the whole header would fail.
    let mut bytes = jpeg_frame(24, 40);
    bytes.extend_from_slice(&[0x00, 0x00, 0xFF, 0xD9]);
    let header = photo_header_of(&bytes, "jpeg-after-sos").expect("entropy data is not walked");
    assert_eq!(header, plain_header(40, 24));
}

#[test]
fn jpeg_ff_padding_resyncs_onto_the_next_marker() {
    let bytes = concat(&[
        &[0xFF, 0xD8, 0xFF, 0xFF],
        &[0xFF, 0xE0, 0x00, 0x04, b'x', b'y'],
        &jpeg_sof0(12, 16),
        &jpeg_sos(),
    ]);
    let header = photo_header_of(&bytes, "jpeg-ff-padding").expect("padding is tolerated");
    assert_eq!(header, plain_header(16, 12));
}

#[test]
fn jpeg_stand_alone_eoi_ends_the_walk() {
    // EOI with no preceding SOF: the walk stops cleanly and the missing frame
    // dimensions are then refused.
    unsupported(&[0xFF, 0xD8, 0xFF, 0xD9, 0x00, 0x00], "jpeg-eoi-only");
    // A RST/TMP marker followed by EOI exercises the skip arm as well.
    unsupported(
        &[0xFF, 0xD8, 0xFF, 0x01, 0xFF, 0xD9, 0x00, 0x00],
        "jpeg-tmp-then-eoi",
    );
}

#[test]
fn jpeg_first_segment_must_start_with_a_marker() {
    unsupported(&[0xFF, 0xD8, 0x00, 0x00, 0x00, 0x00], "jpeg-no-marker");
    unsupported(&[0xFF, 0xD8, b'P', b'N', b'G', 0x0A], "jpeg-text-garbage");
}

#[test]
fn jpeg_segment_length_below_spec_minimum_is_unsupported() {
    // A u16 length of 0 or 1 cannot even contain itself.
    for length in [0u16, 1] {
        let bytes = concat(&[&[0xFF, 0xD8, 0xFF, 0xE0], &length.to_be_bytes(), &[0x00]]);
        unsupported(&bytes, &format!("jpeg-seg-len-{length}"));
    }
}

#[test]
fn jpeg_sof_truncated_before_dimensions_is_unsupported() {
    // SOF0 whose payload stops before the width field: no dimensions are read,
    // so the header is refused instead of reporting a zero-sized photo.
    unsupported(
        &[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0A, 0x08, 0x00, 0x0C],
        "jpeg-sof-truncated",
    );
}

#[test]
fn jpeg_empty_and_header_only_files_are_unsupported() {
    unsupported(&[0xFF, 0xD8], "jpeg-soi-only");
    unsupported(&[0xFF, 0xD8, 0xFF], "jpeg-soi-partial-marker");
    unsupported(&[0xFF, 0xD8, 0xFF, 0xE0], "jpeg-soi-marker-only");
    unsupported(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00], "jpeg-soi-half-length");
}

// ---------------------------------------------------------------------------
// Parser-boundary robustness: seeded random inputs must never panic
// ---------------------------------------------------------------------------

/// Section 7/8: the JPEG and PNG head walkers take arbitrary bytes straight
/// from disk, so the whole input space has to be total. Every failure reports
/// the seed that produced it (AGENTS.md section 7 reproducibility).
#[test]
fn random_container_bytes_are_always_refused_or_accepted_never_a_panic() {
    const CASES: usize = 4_000;
    let mut rng = common::Rng::new(0x5DEE_CE66_2F14_280D);
    let dir = tmp_dir("random-containers");
    let mut accepted = 0usize;
    for case in 0..CASES {
        let prefix: &[u8] = match rng.below(3) {
            0 => &[0xFF, 0xD8],
            1 => &[0x89, b'P', b'N', b'G'],
            _ => &[0xFF, 0xD8, 0xFF, 0xE1],
        };
        let len = rng.below(48);
        let mut bytes = prefix.to_vec();
        for _ in 0..len {
            bytes.push(rng.byte());
        }
        let name = format!("random-container-{case}");
        let path = dir.file(&name);
        write_file(&path, &bytes);
        match photo_header(&path) {
            Ok(header) => {
                accepted += 1;
                if header.width == 0 || header.height == 0 {
                    common::fail_with_seed(
                        rng.seed,
                        &name,
                        "zero dimension escaped the container check",
                    );
                }
                assert!(
                    header.orientation <= 8,
                    "orientation {} out of the EXIF range",
                    header.orientation
                );
            }
            Err(PhotoError::Unsupported) => {}
            Err(other) => {
                write_file(&dir.file("offender.bin"), &bytes);
                let _ = accepted;
                common::fail_with_seed(
                    rng.seed,
                    &name,
                    &format!("unexpected error {other:?} for {} bytes", bytes.len()),
                );
            }
        }
    }
    // Stage 2: mutate *structurally valid* containers. Near-valid input is what
    // a corrupt camera file actually looks like, and it is the only way to walk
    // the accepting arms with random data as well.
    let mut mutations = 0usize;
    for case in 0..CASES {
        let base = match rng.below(3) {
            0 => jpeg_plain(20, 12),
            1 => jpeg_frame(24, 40),
            _ => concat(&[
                &png_signature(),
                &png_ihdr(8, 8, 8, 6),
                &png_chunk(b"IDAT", b"abc"),
            ]),
        };
        let mut bytes = base.clone();
        let edits = 1 + rng.below(3);
        for _ in 0..edits {
            let at = rng.below(bytes.len());
            bytes[at] = rng.byte();
        }
        if rng.below(4) == 0 {
            // Random truncation: the declared-length guards must survive it.
            let cut = rng.below(bytes.len());
            bytes.truncate(cut);
        }
        let name = format!("mutant-container-{case}");
        let path = dir.file(&name);
        write_file(&path, &bytes);
        match photo_header(&path) {
            Ok(header) => {
                mutations += 1;
                if header.width == 0 || header.height == 0 {
                    common::fail_with_seed(
                        rng.seed,
                        &name,
                        "zero dimension escaped the container check",
                    );
                }
                assert!(
                    header.orientation <= 8,
                    "orientation {} out of the EXIF range",
                    header.orientation
                );
            }
            Err(PhotoError::Unsupported) => {}
            Err(other) => {
                write_file(&dir.file("mutant-offender.bin"), &bytes);
                common::fail_with_seed(
                    rng.seed,
                    &name,
                    &format!("unexpected error {other:?} for {} bytes", bytes.len()),
                );
            }
        }
    }
    assert!(
        accepted == 0,
        "random heads should stay refused: {accepted}"
    );
    assert!(
        mutations * 2 > CASES,
        "mutated valid containers must mostly still yield a header, got {mutations}/{CASES}"
    );
}

// ---------------------------------------------------------------------------
// TIFF/EXIF structure: every rejection arm of the metadata walker
// ---------------------------------------------------------------------------

const EXIF_IFD_TAG: u16 = 0x8769;
const GPS_IFD_TAG: u16 = 0x8825;

/// Assemble a document without the `TiffDoc::new` defaults so tests can set
/// the deliberately broken header fields.
fn tiff_doc(
    le: bool,
    ifd0: Vec<Entry>,
    exif: Option<Vec<Entry>>,
    gps: Option<Vec<Entry>>,
) -> TiffDoc {
    TiffDoc {
        le,
        magic: 0x002A,
        first_ifd: 8,
        ifd0,
        ifd0_count: None,
        exif,
        gps,
    }
}

fn header_with(le: bool, doc: &TiffDoc) -> PhotoHeader {
    header_from_tiff(&doc.build(), if le { "tiff-le" } else { "tiff-be" })
}

/// Camera-shaped reference: orientation, EXIF sub-IFD with both capture stamps,
/// GPS sub-IFD with lower-case references (so the upper-casing is exercised).
fn reference_doc(le: bool) -> TiffDoc {
    tiff_doc(
        le,
        vec![
            Entry::orientation(6, le),
            Entry::exif_ifd(),
            Entry::gps_ifd(),
        ],
        Some(vec![
            Entry::datetime_raw(DATETIME_ORIGINAL, "2001:02:03 04:05:06"),
            Entry::datetime_raw(DATETIME_DIGITIZED, "2002:03:04 05:06:07"),
        ]),
        Some(vec![
            Entry::gps_ref(GPS_LAT_REF, b's'),
            Entry::gps_ref(GPS_LON_REF, b'w'),
            Entry::rationals(GPS_LAT, &[(34, 1), (5, 1), (36, 1)], le),
            Entry::rationals(GPS_LON, &[(118, 1), (14, 1), (12, 1)], le),
        ]),
    )
}

fn reference_header() -> PhotoHeader {
    PhotoHeader {
        width: 8,
        height: 8,
        orientation: 6,
        capture_ms: Some(981_173_106_000),
        gps_lat_e7: Some(-340_933_333),
        gps_lon_e7: Some(-1_182_366_667),
    }
}

#[test]
fn tiff_both_endiannesses_report_identical_metadata() {
    // Little-endian and big-endian TIFFs are the same file semantically; the
    // `MM` arm of the byte-order switch has to agree entry-for-entry.
    for le in [true, false] {
        assert_eq!(header_with(le, &reference_doc(le)), reference_header());
    }
}

#[test]
fn tiff_byte_order_mark_must_be_ii_or_mm() {
    let base = reference_doc(true).build();
    for bom in [b"QQ", b"ii", b"IM", b"MI", b"\0\0"] {
        let mut tiff = base.clone();
        tiff[0..2].copy_from_slice(bom);
        assert_eq!(
            header_from_tiff(&tiff, "tiff-bad-bom"),
            plain_header(8, 8),
            "byte order mark {bom:?} must be refused"
        );
    }
}

#[test]
fn tiff_magic_must_be_forty_two() {
    for le in [true, false] {
        for magic in [0x002Bu16, 0x0000, 0x0029, u16::MAX] {
            let mut doc = reference_doc(le);
            doc.magic = magic;
            assert_eq!(
                header_with(le, &doc),
                plain_header(8, 8),
                "magic {magic} must be refused"
            );
        }
    }
}

#[test]
fn tiff_shorter_than_the_eight_byte_header_is_ignored() {
    // Boundary sweep below the fixed header size.
    let base = reference_doc(true).build();
    for len in 0..8usize {
        assert_eq!(
            header_from_tiff(&base[..len], "tiff-short"),
            plain_header(8, 8),
            "{len} bytes is below the TIFF header minimum"
        );
    }
}

#[test]
fn tiff_first_ifd_pointer_must_land_inside_the_payload() {
    let base = reference_doc(true).build();
    let len = u32::try_from(base.len()).expect("fixture fits u32");
    for offset in [0u32, 4, 7, len, len + 1, u32::MAX] {
        let mut tiff = base.clone();
        tiff[4..8].copy_from_slice(&offset.to_le_bytes());
        assert_eq!(
            header_from_tiff(&tiff, "tiff-bad-first-ifd"),
            plain_header(8, 8),
            "first IFD offset {offset} is outside the payload"
        );
    }
    // Boundary: len-1 is *accepted* by the guard but holds no entry table, so
    // the walk must still degrade to a plain header instead of reading past it.
    let mut tiff = base.clone();
    tiff[4..8].copy_from_slice(&(len - 1).to_le_bytes());
    assert_eq!(
        header_from_tiff(&tiff, "tiff-first-ifd-last-byte"),
        plain_header(8, 8)
    );
}

#[test]
fn tiff_entry_count_above_the_hard_cap_is_refused() {
    // EXIF_IFD_MAX_ENTRIES = 1024, so 1025 must reject the whole IFD even
    // though orientation and DateTime are both present and well-formed.
    for le in [true, false] {
        let mut doc = tiff_doc(
            le,
            vec![
                Entry::orientation(6, le),
                Entry::datetime_raw(DATETIME_TAG, "2003:04:05 06:07:08"),
            ],
            None,
            None,
        );
        doc.ifd0_count = Some(1025);
        assert_eq!(
            header_with(le, &doc),
            plain_header(8, 8),
            "1025 entries exceeds the hard cap"
        );
    }
}

#[test]
fn tiff_entry_count_at_the_hard_cap_is_walked_to_the_last_entry() {
    // Boundary: exactly 1024 entries is legal, and the walk has to reach the
    // last one (orientation stored at index 1023).
    for le in [true, false] {
        let mut ifd0: Vec<Entry> = (0..1023u32)
            .map(|index| Entry {
                tag: 0x9400 + u16::try_from(index).expect("filler tag fits u16"),
                kind: 4,
                count: 1,
                value: Value::Raw([0, 0, 0, 0]),
            })
            .collect();
        ifd0.push(Entry::orientation(5, le));
        let header = header_with(le, &tiff_doc(le, ifd0, None, None));
        assert_eq!(header.orientation, 5, "orientation at index 1023");
        assert_eq!((header.width, header.height), (8, 8));
    }
}

#[test]
fn tiff_entry_table_truncated_past_the_payload_stops_the_walk() {
    // Declared 600 entries, one real entry: the entry at index 0 is still read,
    // the walk stops as soon as an entry slot would leave the payload.
    for le in [true, false] {
        let mut doc = tiff_doc(
            le,
            vec![Entry::datetime_raw(DATETIME_TAG, "2003:04:05 06:07:08")],
            None,
            None,
        );
        doc.ifd0_count = Some(600);
        let header = header_with(le, &doc);
        assert_eq!(header.capture_ms, Some(1_049_522_828_000));
        assert_eq!(header.orientation, 0, "walk must stop at the payload end");
    }
}

#[test]
fn orientation_with_the_wrong_value_type_is_ignored() {
    for le in [true, false] {
        let doc = tiff_doc(le, vec![Entry::orientation_wrong_type(le)], None, None);
        assert_eq!(header_with(le, &doc), plain_header(8, 8));
    }
}

#[test]
fn orientation_is_clamped_into_the_exif_one_to_eight_range() {
    for le in [true, false] {
        for (stored, expected) in [
            (0u16, 1u8),
            (1, 1),
            (2, 2),
            (6, 6),
            (8, 8),
            (9, 8),
            (u16::MAX, 8),
        ] {
            let doc = tiff_doc(le, vec![Entry::orientation(stored, le)], None, None);
            let mut want = plain_header(8, 8);
            want.orientation = expected;
            assert_eq!(header_with(le, &doc), want, "stored {stored}");
        }
    }
}

#[test]
fn absent_orientation_entry_reports_zero() {
    for le in [true, false] {
        let doc = tiff_doc(
            le,
            vec![Entry::datetime_raw(DATETIME_TAG, "2003:04:05 06:07:08")],
            None,
            None,
        );
        let header = header_with(le, &doc);
        assert_eq!(header.orientation, 0);
        assert_eq!(header.capture_ms, Some(1_049_522_828_000));
    }
}

#[test]
fn sub_ifd_entries_must_be_long_type() {
    // Both sub-IFD pointers must be value type 4 (LONG); a SHORT entry is a
    // malformed file, not a license to reinterpret the inline bytes.
    for le in [true, false] {
        let doc = tiff_doc(
            le,
            vec![
                Entry::orientation(6, le),
                Entry {
                    tag: EXIF_IFD_TAG,
                    kind: 3,
                    count: 1,
                    value: Value::ExifIfd,
                },
                Entry {
                    tag: GPS_IFD_TAG,
                    kind: 3,
                    count: 1,
                    value: Value::GpsIfd,
                },
            ],
            Some(vec![Entry::datetime_raw(
                DATETIME_ORIGINAL,
                "2001:02:03 04:05:06",
            )]),
            Some(vec![Entry::rationals(
                GPS_LAT,
                &[(34, 1), (5, 1), (36, 1)],
                le,
            )]),
        );
        let mut want = plain_header(8, 8);
        want.orientation = 6;
        assert_eq!(header_with(le, &doc), want);
    }
}

#[test]
fn sub_ifd_pointers_must_land_inside_the_payload() {
    let probe = reference_doc(true).build();
    let len = u32::try_from(probe.len()).expect("fixture fits u32");
    for target in [0u32, 4, 7, len, u32::MAX] {
        let doc = tiff_doc(
            true,
            vec![
                Entry::orientation(6, true),
                Entry::pointer(EXIF_IFD_TAG, target),
                Entry::pointer(GPS_IFD_TAG, target),
            ],
            Some(vec![Entry::datetime_raw(
                DATETIME_ORIGINAL,
                "2001:02:03 04:05:06",
            )]),
            Some(vec![
                Entry::rationals(GPS_LAT, &[(34, 1), (5, 1), (36, 1)], true),
                Entry::rationals(GPS_LON, &[(118, 1), (14, 1), (12, 1)], true),
            ]),
        );
        let mut want = plain_header(8, 8);
        want.orientation = 6;
        assert_eq!(
            header_with(true, &doc),
            want,
            "sub-IFD offset {target} is outside the payload"
        );
    }
}

// ---------------------------------------------------------------------------
// EXIF DateTime: shape, calendar, clock, and stamp precedence
// ---------------------------------------------------------------------------

/// `YYYY:MM:DD HH:MM:SS` — the EXIF stamp shape, colons inside the date too.
const STAMP: &str = "2005:01:02 03:04:05";
const STAMP_MS: i64 = 1_104_635_045_000;
const ORIGINAL_STAMP: &str = "2001:02:03 04:05:06";
const ORIGINAL_MS: i64 = 981_173_106_000;
const DIGITIZED_STAMP: &str = "2002:03:04 05:06:07";
const DIGITIZED_MS: i64 = 1_015_218_367_000;
const IFD0_STAMP: &str = "2003:04:05 06:07:08";
const IFD0_MS: i64 = 1_049_522_828_000;

/// Read a stamp through the IFD0 `DateTime` slot, both byte orders.
fn capture_of(text: &str) -> Option<i64> {
    let le = header_with(
        true,
        &tiff_doc(
            true,
            vec![Entry::datetime_raw(DATETIME_TAG, text)],
            None,
            None,
        ),
    );
    let be = header_with(
        false,
        &tiff_doc(
            false,
            vec![Entry::datetime_raw(DATETIME_TAG, text)],
            None,
            None,
        ),
    );
    assert_eq!(
        le.capture_ms, be.capture_ms,
        "stamp {text:?} must agree across endianness"
    );
    le.capture_ms
}

#[test]
fn orientation_is_only_read_from_tag_274() {
    for le in [true, false] {
        let mut good = plain_header(8, 8);
        good.orientation = 3;
        let doc = tiff_doc(le, vec![Entry::orientation(3, le)], None, None);
        assert_eq!(header_with(le, &doc), good, "tag {ORIENT_TAG:#06x}");
        // The same value under a neighbouring tag must not be picked up.
        let mut entry = Entry::orientation(3, le);
        entry.tag = ORIENT_TAG + 1;
        assert_eq!(
            header_with(le, &tiff_doc(le, vec![entry], None, None)),
            plain_header(8, 8)
        );
    }
}

#[test]
fn datetime_shorter_than_nineteen_characters_is_rejected() {
    // Boundary - 1 sweep: 0..=18 characters all fail, 19 is the first legal one.
    for len in 0..19usize {
        let text = &STAMP[..len];
        assert_eq!(
            capture_of(text),
            None,
            "{len} characters is below the stamp width"
        );
    }
    assert_eq!(capture_of(STAMP), Some(STAMP_MS));
}

#[test]
fn datetime_is_cut_at_the_first_nul_and_trailing_text_is_ignored() {
    assert_eq!(capture_of("2005:01:02 03:04:05 +0800"), Some(STAMP_MS));
    assert_eq!(capture_of("2005:01:02 03:04:05\0trailing"), Some(STAMP_MS));
    assert_eq!(capture_of("2005:01:02 03:04:05\0"), Some(STAMP_MS));
    assert_eq!(
        capture_of("\02005:01:02 03:04:05"),
        None,
        "the NUL ends the value"
    );
    // A value with no terminator at all still parses (the `map_or` default arm).
    let doc = tiff_doc(
        true,
        vec![Entry::bytes(DATETIME_TAG, 2, STAMP.as_bytes().to_vec())],
        None,
        None,
    );
    assert_eq!(header_with(true, &doc).capture_ms, Some(STAMP_MS));
}

#[test]
fn datetime_separators_must_be_colon_colon_space_colon_colon() {
    for bad in [
        "2005-01-02 03:04:05",
        "2005:01-02 03:04:05",
        "2005:01:02T03:04:05",
        "2005:01:02 03-04:05",
        "2005:01:02 03:04-05",
        "2005 01 02 03:04:05",
        "2005.01.02 03:04:05",
    ] {
        assert_eq!(capture_of(bad), None, "separator in {bad:?}");
    }
    assert_eq!(capture_of(STAMP), Some(STAMP_MS));
}

#[test]
fn datetime_fields_must_be_ascii_decimal_digits() {
    for bad in [
        "200X:01:02 03:04:05",
        "20a5:01:02 03:04:05",
        "2 05:01:02 03:04:05",
        "2005:0X:02 03:04:05",
        "2005:01:X2 03:04:05",
        "2005:01:02 0X:04:05",
        "2005:01:02 03:0X:05",
        "2005:01:02 03:04:0X",
        "2005:01:02 03:04:+5",
        "/005:01:02 03:04:05",
    ] {
        assert_eq!(capture_of(bad), None, "non-digit field in {bad:?}");
    }
    assert_eq!(capture_of("9999:12:31 23:59:59"), Some(253_402_300_799_000));
}

#[test]
fn datetime_calendar_validity_boundaries() {
    for (text, want) in [
        ("0000:01:01 00:00:00", None),
        ("0001:01:01 00:00:00", Some(-62_135_596_800_000)),
        ("1969:12:31 23:59:59", Some(-1_000)),
        ("1970:01:01 00:00:00", Some(0)),
        ("1900:02:29 00:00:00", None),
        ("2000:02:29 12:00:00", Some(951_825_600_000)),
        ("2004:02:29 23:59:59", Some(1_078_099_199_000)),
        ("2005:02:28 23:59:59", Some(1_109_635_199_000)),
        ("2005:02:29 00:00:00", None),
        ("2005:02:30 00:00:00", None),
        ("2100:02:29 00:00:00", None),
        ("2004:02:30 00:00:00", None),
        ("2005:00:05 00:00:00", None),
        ("2005:13:05 00:00:00", None),
        ("2005:01:00 00:00:00", None),
        ("2005:01:31 23:59:59", Some(1_107_215_999_000)),
        ("2005:01:32 00:00:00", None),
        ("2005:04:30 00:00:00", Some(1_114_819_200_000)),
        ("2005:04:31 00:00:00", None),
        ("2005:06:31 00:00:00", None),
        ("2005:12:31 23:59:59", Some(1_136_073_599_000)),
        ("9999:12:31 23:59:59", Some(253_402_300_799_000)),
    ] {
        assert_eq!(capture_of(text), want, "calendar check for {text:?}");
    }
}

#[test]
fn datetime_time_of_day_boundaries() {
    for (text, want) in [
        ("2005:01:02 00:00:00", Some(1_104_624_000_000)),
        ("2005:01:02 23:59:59", Some(1_104_710_399_000)),
        ("2005:01:02 24:00:00", None),
        ("2005:01:02 00:60:00", None),
        ("2005:01:02 00:00:61", None),
        ("2005:01:02 03:04:60", Some(1_104_635_100_000)),
        ("2005:01:02 03:04:59", Some(1_104_635_099_000)),
    ] {
        assert_eq!(capture_of(text), want, "clock check for {text:?}");
    }
}

#[test]
fn datetime_entry_with_an_unknown_value_type_is_ignored() {
    for kind in [0u16, 8, 13, 65535] {
        let mut entry = Entry::datetime_raw(DATETIME_TAG, STAMP);
        entry.kind = kind;
        let doc = tiff_doc(true, vec![entry], None, None);
        assert_eq!(
            header_with(true, &doc).capture_ms,
            None,
            "value type {kind} has no size"
        );
    }
}

#[test]
fn datetime_heap_pointer_must_land_inside_the_payload() {
    let probe = datetime_pointer_doc(0);
    let len = u32::try_from(probe.len()).expect("fixture fits u32");
    for pointer in [len, len + 1, u32::MAX] {
        let tiff = datetime_pointer_doc(pointer);
        assert_eq!(
            header_from_tiff(&tiff, "tiff-datetime-pointer").capture_ms,
            None,
            "heap pointer {pointer} is outside the payload"
        );
    }
    // A pointer that lands inside but does not hold a stamp must still be safe.
    assert_eq!(
        header_from_tiff(&probe, "tiff-datetime-zero-pointer").capture_ms,
        None
    );
}

fn datetime_pointer_doc(pointer: u32) -> Vec<u8> {
    tiff_doc(
        true,
        vec![Entry {
            tag: DATETIME_TAG,
            kind: 2,
            count: 20,
            value: Value::Raw(pointer.to_le_bytes()),
        }],
        None,
        None,
    )
    .build()
}

#[test]
fn capture_ms_prefers_original_then_digitized_then_ifd0_datetime() {
    let bogus = "2005:13:01 00:00:00"; // calendar-invalid: parses to nothing
    for le in [true, false] {
        let cases: Vec<(Vec<Entry>, Vec<Entry>, Option<i64>)> = vec![
            (vec![], vec![], None),
            (
                vec![],
                vec![Entry::datetime_raw(DATETIME_TAG, IFD0_STAMP)],
                Some(IFD0_MS),
            ),
            (
                vec![Entry::datetime_raw(DATETIME_ORIGINAL, ORIGINAL_STAMP)],
                vec![],
                Some(ORIGINAL_MS),
            ),
            (
                vec![Entry::datetime_raw(DATETIME_DIGITIZED, DIGITIZED_STAMP)],
                vec![],
                Some(DIGITIZED_MS),
            ),
            (
                vec![
                    Entry::datetime_raw(DATETIME_DIGITIZED, DIGITIZED_STAMP),
                    Entry::datetime_raw(DATETIME_ORIGINAL, ORIGINAL_STAMP),
                ],
                vec![],
                Some(ORIGINAL_MS),
            ),
            (
                vec![Entry::datetime_raw(DATETIME_ORIGINAL, ORIGINAL_STAMP)],
                vec![Entry::datetime_raw(DATETIME_TAG, IFD0_STAMP)],
                Some(ORIGINAL_MS),
            ),
            (
                vec![Entry::datetime_raw(DATETIME_DIGITIZED, DIGITIZED_STAMP)],
                vec![Entry::datetime_raw(DATETIME_TAG, IFD0_STAMP)],
                Some(DIGITIZED_MS),
            ),
            (
                vec![Entry::datetime_raw(DATETIME_ORIGINAL, bogus)],
                vec![Entry::datetime_raw(DATETIME_TAG, IFD0_STAMP)],
                Some(IFD0_MS),
            ),
            (
                vec![Entry::gps_ref(GPS_LAT_REF, b'N')],
                vec![Entry::datetime_raw(DATETIME_TAG, IFD0_STAMP)],
                Some(IFD0_MS),
            ),
            (
                vec![Entry::datetime_raw(DATETIME_ORIGINAL, bogus)],
                vec![],
                None,
            ),
        ];
        for (index, (exif_entries, ifd_extra, want)) in cases.into_iter().enumerate() {
            let mut ifd0 = vec![Entry::exif_ifd()];
            ifd0.extend(ifd_extra);
            let doc = tiff_doc(le, ifd0, Some(exif_entries), None);
            assert_eq!(
                header_with(le, &doc).capture_ms,
                want,
                "precedence case {index}"
            );
        }
    }
}

#[test]
fn capture_ms_survives_an_exif_sub_ifd_without_any_stamp() {
    // The sub-IFD exists and is well-formed but carries no date: the IFD0
    // fallback must still be consulted.
    for le in [true, false] {
        let doc = tiff_doc(
            le,
            vec![
                Entry::exif_ifd(),
                Entry::datetime_raw(DATETIME_TAG, IFD0_STAMP),
            ],
            Some(vec![Entry::orientation(4, le)]),
            None,
        );
        let header = header_with(le, &doc);
        assert_eq!(header.capture_ms, Some(IFD0_MS), "endianness {le}");
        // Orientation lives in IFD0 only, so a tag inside the EXIF sub-IFD
        // must not leak into the header.
        assert_eq!(header.orientation, 0, "endianness {le}");
    }
}

// ---------------------------------------------------------------------------
// GPS sub-IFD: references, rational bounds, rounding
// ---------------------------------------------------------------------------

const GPS_LAT_PARTS: [(u32, u32); 3] = [(34, 1), (5, 1), (36, 1)];
const GPS_LON_PARTS: [(u32, u32); 3] = [(118, 1), (14, 1), (12, 1)];

/// Build a GPS sub-IFD body, omitting whichever component a test drops.
fn gps_entries(
    le: bool,
    lat_ref: Option<u8>,
    lon_ref: Option<u8>,
    lat: &[(u32, u32)],
    lon: &[(u32, u32)],
) -> Vec<Entry> {
    let mut entries = Vec::new();
    if let Some(letter) = lat_ref {
        entries.push(Entry::gps_ref(GPS_LAT_REF, letter));
    }
    if let Some(letter) = lon_ref {
        entries.push(Entry::gps_ref(GPS_LON_REF, letter));
    }
    if !lat.is_empty() {
        entries.push(Entry::rationals(GPS_LAT, lat, le));
    }
    if !lon.is_empty() {
        entries.push(Entry::rationals(GPS_LON, lon, le));
    }
    entries
}

fn gps_header_with(le: bool, gps: Vec<Entry>) -> PhotoHeader {
    header_with(le, &tiff_doc(le, vec![Entry::gps_ifd()], None, Some(gps)))
}

/// Parse the same GPS block in both byte orders and return the coordinates.
fn gps_both_orders(gps: impl Fn(bool) -> Vec<Entry>) -> (Option<i32>, Option<i32>) {
    let mut seen: Option<(Option<i32>, Option<i32>)> = None;
    for le in [true, false] {
        let header = gps_header_with(le, gps(le));
        let pair = (header.gps_lat_e7, header.gps_lon_e7);
        if let Some(previous) = seen {
            assert_eq!(previous, pair, "endianness changed the GPS result");
        } else {
            seen = Some(pair);
        }
    }
    seen.expect("the endianness loop always runs")
}

#[test]
fn gps_reference_letters_accept_both_cases_and_all_four_quadrants() {
    for (lat_ref, lon_ref, lat, lon) in [
        (b'n', b'e', 340_933_333, 1_182_366_667),
        (b'N', b'E', 340_933_333, 1_182_366_667),
        (b's', b'e', -340_933_333, 1_182_366_667),
        (b'N', b'W', 340_933_333, -1_182_366_667),
        (b's', b'w', -340_933_333, -1_182_366_667),
    ] {
        assert_eq!(
            gps_both_orders(|le| gps_entries(
                le,
                Some(lat_ref),
                Some(lon_ref),
                &GPS_LAT_PARTS,
                &GPS_LON_PARTS
            )),
            (Some(lat), Some(lon)),
            "references {}{}",
            char::from(lat_ref),
            char::from(lon_ref)
        );
    }
}

#[test]
fn gps_without_reference_entries_defaults_to_north_and_east() {
    assert_eq!(
        gps_both_orders(|le| gps_entries(le, None, None, &GPS_LAT_PARTS, &GPS_LON_PARTS)),
        (Some(340_933_333), Some(1_182_366_667))
    );
}

#[test]
fn an_empty_reference_entry_falls_back_to_the_default_hemisphere() {
    // A zero-count ASCII entry parses to an empty slice, which is treated the
    // same way as an absent entry: the hemisphere defaults to N/E.
    let empty_ref = |tag: u16| Entry {
        tag,
        kind: 2,
        count: 0,
        value: Value::Raw([0, 0, 0, 0]),
    };
    assert_eq!(
        gps_both_orders(|le| {
            let mut entries = vec![empty_ref(GPS_LAT_REF)];
            entries.extend(gps_entries(
                le,
                None,
                Some(b'w'),
                &GPS_LAT_PARTS,
                &GPS_LON_PARTS,
            ));
            entries
        }),
        (Some(340_933_333), Some(-1_182_366_667))
    );
}

#[test]
fn one_unusable_reference_letter_drops_both_coordinates() {
    for bad in [b'X', b'x', b'E', b'0', b'-'] {
        assert_eq!(
            gps_both_orders(|le| gps_entries(
                le,
                Some(bad),
                Some(b'E'),
                &GPS_LAT_PARTS,
                &GPS_LON_PARTS
            )),
            (None, None),
            "latitude reference {:?}",
            char::from(bad)
        );
    }
    for bad in [b'Q', b'q', b'N', b' '] {
        assert_eq!(
            gps_both_orders(|le| gps_entries(
                le,
                Some(b'S'),
                Some(bad),
                &GPS_LAT_PARTS,
                &GPS_LON_PARTS
            )),
            (None, None),
            "longitude reference {:?}",
            char::from(bad)
        );
    }
}

#[test]
fn gps_rationals_must_declare_exactly_three_components() {
    let two = [(34, 1), (5, 1)];
    let four = [(34, 1), (5, 1), (36, 1), (0, 1)];
    assert_eq!(
        gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &two, &GPS_LON_PARTS)),
        (None, None),
        "two components"
    );
    assert_eq!(
        gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &four, &GPS_LON_PARTS)),
        (None, None),
        "four components"
    );
    assert_eq!(
        gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &GPS_LAT_PARTS, &four)),
        (None, None),
        "four longitude components"
    );
}

#[test]
fn gps_rational_with_a_zero_denominator_is_rejected() {
    for position in 0..3 {
        let mut parts = GPS_LAT_PARTS;
        parts[position].1 = 0;
        assert_eq!(
            gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &parts, &GPS_LON_PARTS)),
            (None, None),
            "zero denominator at component {position}"
        );
    }
    assert_eq!(
        gps_both_orders(|le| gps_entries(
            le,
            Some(b'n'),
            Some(b'e'),
            &GPS_LAT_PARTS,
            &[(1, 0), (0, 1), (0, 1)]
        )),
        (None, None),
        "zero longitude denominator"
    );
}

#[test]
fn gps_latitude_degrees_are_capped_at_ninety() {
    assert_eq!(
        gps_both_orders(|le| gps_entries(
            le,
            Some(b'S'),
            Some(b'e'),
            &[(90, 1), (0, 1), (0, 1)],
            &GPS_LON_PARTS
        )),
        (Some(-900_000_000), Some(1_182_366_667)),
        "exactly ninety degrees"
    );
    assert_eq!(
        gps_both_orders(|le| gps_entries(
            le,
            Some(b'n'),
            Some(b'e'),
            &[(89, 1), (59, 1), (59, 1)],
            &GPS_LON_PARTS
        )),
        (Some(899_997_222), Some(1_182_366_667)),
        "one arc-second below the pole"
    );
    for over in [
        [(91, 1), (0, 1), (0, 1)],
        [(90, 1), (0, 1), (1, 1)],
        [(2_147_483_648, 1), (0, 1), (0, 1)],
    ] {
        assert_eq!(
            gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &over, &GPS_LON_PARTS)),
            (None, None),
            "latitude over the limit"
        );
    }
}

#[test]
fn gps_minutes_and_seconds_must_stay_below_sixty() {
    for (parts, expected, note) in [
        (
            [(10, 1), (59, 1), (0, 1)],
            Some(109_833_333),
            "fifty-nine minutes",
        ),
        ([(10, 1), (60, 1), (0, 1)], None, "sixty minutes"),
        (
            [(10, 1), (0, 1), (59, 1)],
            Some(100_163_889),
            "fifty-nine seconds",
        ),
        ([(10, 1), (0, 1), (60, 1)], None, "sixty seconds"),
        (
            [(0, 1), (59, 1), (59, 1)],
            Some(9_997_222),
            "both components maximal",
        ),
    ] {
        // A rejected latitude component takes the longitude with it, because
        // the parser returns one `Option` pair for the whole GPS sub-IFD.
        assert_eq!(
            gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &parts, &GPS_LON_PARTS)),
            match expected {
                Some(value) => (Some(value), Some(1_182_366_667)),
                None => (None, None),
            },
            "{note}"
        );
    }
}

#[test]
fn gps_longitude_degrees_are_capped_at_one_hundred_eighty() {
    assert_eq!(
        gps_both_orders(|le| gps_entries(
            le,
            Some(b'n'),
            Some(b'W'),
            &GPS_LAT_PARTS,
            &[(180, 1), (0, 1), (0, 1)]
        )),
        (Some(340_933_333), Some(-1_800_000_000)),
        "exactly one hundred eighty degrees"
    );
    assert_eq!(
        gps_both_orders(|le| gps_entries(
            le,
            Some(b'n'),
            Some(b'E'),
            &GPS_LAT_PARTS,
            &[(179, 1), (59, 1), (59, 1)]
        )),
        (Some(340_933_333), Some(1_799_997_222)),
        "one arc-second below the antimeridian"
    );
    for over in [
        [(181, 1), (0, 1), (0, 1)],
        [(180, 1), (0, 1), (1, 1)],
        [(4_294_967_295, 1), (0, 1), (0, 1)],
    ] {
        assert_eq!(
            gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &GPS_LAT_PARTS, &over)),
            (None, None),
            "longitude over the limit"
        );
    }
}

#[test]
fn gps_rationals_round_to_the_nearest_ten_millionth() {
    for (parts, expected, note) in [
        ([(1, 2), (0, 1), (0, 1)], 5_000_000, "half a degree"),
        ([(0, 1), (1, 3), (0, 1)], 55_556, "a third of a minute"),
        ([(0, 1), (0, 1), (1, 3)], 926, "a third of a second"),
        (
            [(0, 1), (0, 1), (3, 4)],
            2_083,
            "three quarters of a second",
        ),
        (
            [(34, 5), (36, 1), (3_624, 100)],
            74_100_667,
            "mixed fractional components",
        ),
    ] {
        assert_eq!(
            gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &parts, &GPS_LON_PARTS)),
            (Some(expected), Some(1_182_366_667)),
            "{note}"
        );
        // The southern hemisphere negates before rounding, so the magnitude
        // rounds away from zero in exactly the same way.
        assert_eq!(
            gps_both_orders(|le| gps_entries(le, Some(b'S'), Some(b'e'), &parts, &GPS_LON_PARTS)),
            (Some(-expected), Some(1_182_366_667)),
            "{note} south"
        );
    }
}

#[test]
fn gps_requires_both_coordinates_or_neither() {
    assert_eq!(
        gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &GPS_LAT_PARTS, &[])),
        (None, None),
        "longitude missing"
    );
    assert_eq!(
        gps_both_orders(|le| gps_entries(le, Some(b'n'), Some(b'e'), &[], &GPS_LON_PARTS)),
        (None, None),
        "latitude missing"
    );
}

#[test]
fn gps_entries_without_a_gps_ifd_pointer_are_ignored() {
    // The coordinates only count when reached through tag 0x8825; the same
    // entries parked in IFD0 must not leak into the header.
    for le in [true, false] {
        let header = header_with(
            le,
            &tiff_doc(
                le,
                vec![
                    Entry::gps_ref(GPS_LAT_REF, b's'),
                    Entry::gps_ref(GPS_LON_REF, b'w'),
                    Entry::rationals(GPS_LAT, &GPS_LAT_PARTS, le),
                    Entry::rationals(GPS_LON, &GPS_LON_PARTS, le),
                ],
                None,
                None,
            ),
        );
        assert_eq!((header.gps_lat_e7, header.gps_lon_e7), (None, None));
    }
}

#[test]
fn the_same_tiff_in_a_png_chunk_and_a_jpeg_app1_reports_the_same_header() {
    // Two real containers, one identical metadata blob: the container walk and
    // the EXIF walk must not disagree.
    for le in [true, false] {
        let tiff = reference_doc(le).build();
        let png = photo_header_of(&png_with_exif(&tiff), &format!("cross-png-{le}"))
            .expect("png container with an eXIf chunk");
        let jpeg = photo_header_of(&jpeg_with_app1(&tiff, 8, 8), &format!("cross-jpeg-{le}"))
            .expect("jpeg container with an Exif APP1 segment");
        assert_eq!(png, reference_header(), "png, little_endian {le}");
        assert_eq!(png, jpeg, "container disagreement, little_endian {le}");
    }
}

/// Section 7: the EXIF walker consumes attacker-controlled offsets, so the
/// whole 12-byte-entry encoding is a large input space. Seeded xorshift64*
/// stands in for proptest (no dev-dependency slot in `Cargo.toml`); every
/// failure reports the seed and the case index.
#[test]
fn random_tiff_payloads_never_panic_and_respect_their_bounds() {
    const CASES: usize = 1_000;
    const CAPTURE_MIN: i64 = -62_135_596_800_000;
    const CAPTURE_MAX: i64 = 253_402_300_800_000;
    let mut rng = common::Rng::new(0x71EF_5149_DF0D_50B5);
    let base = reference_doc(true).build();
    assert!(base.len() > 64, "reference tiff must be worth mutating");
    let reference = reference_header();
    let dir = tmp_dir("random-tiffs");
    let mut identical = 0usize;
    for case in 0..CASES {
        let mut tiff = base.clone();
        for _ in 0..1 + rng.below(2) {
            let at = rng.below(tiff.len());
            tiff[at] = rng.byte();
        }
        let name = format!("mutant-tiff-{case}");
        let path = dir.file(&name);
        write_file(&path, &png_with_exif(&tiff));
        let Ok(header) = photo_header(&path) else {
            common::fail_with_seed(rng.seed, &name, "a PNG container must always parse");
        };
        assert!(
            header.orientation <= 8,
            "seed {} case {case}: orientation {} outside 1..=8",
            rng.seed,
            header.orientation
        );
        if let Some(lat) = header.gps_lat_e7 {
            assert!(
                lat.abs() <= 900_000_000,
                "seed {} case {case}: latitude {lat} out of range",
                rng.seed
            );
        }
        if let Some(lon) = header.gps_lon_e7 {
            assert!(
                lon.abs() <= 1_800_000_000,
                "seed {} case {case}: longitude {lon} out of range",
                rng.seed
            );
        }
        if let Some(capture_ms) = header.capture_ms {
            assert!(
                (CAPTURE_MIN..=CAPTURE_MAX).contains(&capture_ms),
                "seed {} case {case}: capture {capture_ms} outside the EXIF calendar",
                rng.seed
            );
        }
        assert_eq!(header.width, 8, "seed {} case {case}", rng.seed);
        if header == reference {
            identical += 1;
        }
    }
    assert!(
        identical * 10 > CASES,
        "the mutants must mostly keep the reference metadata, got {identical}/{CASES}"
    );
}
