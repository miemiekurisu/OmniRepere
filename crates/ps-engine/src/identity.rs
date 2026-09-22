//! Batch 2A identity plane (authority doc §69): physical file identity and
//! BLAKE3 content confirmation on a dedicated EngineState keyspace.
//!
//! Key layout (byte-sorted, root then object — mirrors the `b'o'` plane):
//! ```text
//! identity:  b'x' + u64_be(root_id) + u64_be(object_id) -> IdentityRecord
//! ```
//!
//! Record layout (little-endian, self-describing lengths):
//! ```text
//! dev u64, ino u64, flags u8, hash [u8;32] | absent, path len u16, path,
//! simhash tail? [present u8, value u64] — batch 2B appends this tail, so
//! rows written before it still decode (missing tail = no digest).
//! ```
//!
//! Design notes (evidence: size-first partitioning then full-hash
//! confirmation is the production dedup pipeline shape; head/tail
//! prehashing only pays off when a bulk scanner must avoid full reads,
//! which our upsert already does):
//! - files at or below the configured cap are FULLY hashed at upsert time,
//!   so a stored digest is always a confirmed identity, not a hint;
//! - oversized and zero-byte files skip hashing (zero-byte content is
//!   fully described by its size; oversized files keep size+mtime identity
//!   until batch 2C/2E attach cheaper media features);
//! - the raw `io::copy` path is avoided because its 8 KiB intermediate
//!   buffer cannot fill BLAKE3's SIMD lanes; we hash through a
//!   caller-provided scratch buffer (one allocation per apply pass).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use blake3::Hasher;
use ps_engine_state::{EngineStateStore, Result as StateResult, StateError};

pub type Hash = [u8; 32];

/// Identity plane key prefix (byte-sorted: root then object).
const IDENTITY_PREFIX: u8 = b'x';

/// Full-hash cap bounds (bytes). The cap never degrades below `MIN` so a
/// misconfiguration cannot turn "confirmed" digests into prefix digests.
pub const HASH_CAP_MIN: u64 = 64 * 1024;
pub const HASH_CAP_MAX: u64 = 2 * 1024 * 1024 * 1024;
pub const HASH_CAP_DEFAULT: u64 = 64 * 1024 * 1024;

/// Read chunk sized so BLAKE3 keeps its SIMD lanes fed; the scratch buffer
/// is reused across every upsert in the pass.
const HASH_BUF_LEN: usize = 256 * 1024;

/// Hash-presence flag bit (flags byte).
const FLAG_HASH: u8 = 1;
/// Simhash-tail presence byte value (batch 2B backward-compatible tail).
const TAIL_SIMHASH: u8 = 2;
/// Photo-tail presence byte (batch 2C legacy): phash + dims + sharp/exposure.
const TAIL_PHOTO: u8 = 3;
/// Photo-tail presence byte (L0 v2): adds capture time, GPS and PDQ room.
const TAIL_PHOTO2: u8 = 6;
const TAIL_AUDIO: u8 = 4;
const TAIL_VIDEO: u8 = 5;

/// One file's physical + content identity.
///
/// The path is the projectable form of the object's location at write
/// time; identity consumers (batch 2F grouping) read it directly without
/// a second index. Windows stores the stable NTFS `(VolumeSerialNumber,
/// file index)` identity (doc §12.4) — no longer zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityRecord {
    /// Unix volume id (`st_dev`) or Windows volume serial; 0 when the
    /// platform/volume has no stable id yet.
    pub dev: u64,
    /// Inode number (or Windows file index); rename/hardlink recognition
    /// on the same volume.
    pub ino: u64,
    /// BLAKE3 digest when the content was confirmed under the cap.
    pub hash: Option<Hash>,
    /// OS-form path projection (bytes preserved, not always valid UTF-8).
    pub path: Vec<u8>,
    /// 64-bit SimHash of the extracted body (batch 2B; None for
    /// content-less/failed objects). Stored as a backward-compatible tail
    /// so rows from older ingests still decode.
    pub sim_hash: Option<u64>,
    /// Batch 2C photo metrics tail (None for non-photo objects or when
    /// header/metrics failed).
    pub photo: Option<TailPhoto>,
    /// Batch 2D audio facts tail (variable length, tag+len framed).
    pub audio: Option<TailAudio>,
    /// Batch 2E video facts tail (mask-coded, fixed + variable parts).
    pub video: Option<TailVideo>,
}

impl IdentityRecord {
    /// Neutral record: identity unknown.
    pub const ZERO: IdentityRecord = IdentityRecord {
        dev: 0,
        ino: 0,
        hash: None,
        path: Vec::new(),
        sim_hash: None,
        photo: None,
        audio: None,
        video: None,
    };

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(17 + 32 + 2 + self.path.len());
        out.extend_from_slice(&self.dev.to_le_bytes());
        out.extend_from_slice(&self.ino.to_le_bytes());
        let mut flags = 0u8;
        if self.hash.is_some() {
            flags |= FLAG_HASH;
        }
        out.push(flags);
        if let Some(hash) = &self.hash {
            out.extend_from_slice(hash);
        }
        let path_len = u16::try_from(self.path.len()).unwrap_or(0);
        out.extend_from_slice(&path_len.to_le_bytes());
        out.extend_from_slice(&self.path[..path_len as usize]);
        if let Some(sim_hash) = self.sim_hash {
            out.push(TAIL_SIMHASH);
            out.extend_from_slice(&sim_hash.to_le_bytes());
        }
        if let Some(photo) = self.photo {
            out.push(TAIL_PHOTO2);
            out.extend_from_slice(&photo.encode());
        }
        if let Some(audio) = &self.audio {
            out.push(TAIL_AUDIO);
            let payload = audio.encode();
            out.extend_from_slice(&u16::try_from(payload.len()).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&payload);
        }
        if let Some(video) = &self.video {
            out.push(TAIL_VIDEO);
            let payload = video.encode();
            out.extend_from_slice(&u16::try_from(payload.len()).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&payload);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> StateResult<Self> {
        if bytes.len() < 19 {
            return Err(StateError::Corrupt("identity record truncated".into()));
        }
        let dev = u64::from_le_bytes(bytes[0..8].try_into().expect("08"));
        let ino = u64::from_le_bytes(bytes[8..16].try_into().expect("08"));
        let flags = bytes[16];
        let mut rest = &bytes[17..];
        let hash = if flags & FLAG_HASH != 0 {
            if rest.len() < 32 {
                return Err(StateError::Corrupt("identity hash truncated".into()));
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&rest[..32]);
            rest = &rest[32..];
            Some(hash)
        } else {
            None
        };
        if rest.len() < 2 {
            return Err(StateError::Corrupt("identity path length missing".into()));
        }
        let path_len = u16::from_le_bytes(rest[..2].try_into().expect("02")) as usize;
        rest = &rest[2..];
        if rest.len() < path_len {
            return Err(StateError::Corrupt("identity path truncated".into()));
        }
        let path = rest[..path_len].to_vec();
        rest = &rest[path_len..];
        let mut sim_hash = None;
        let mut photo = None;
        let mut audio = None;
        let mut video = None;
        while !rest.is_empty() {
            match rest.first().copied() {
                Some(TAIL_SIMHASH) => {
                    if sim_hash.is_some() || rest.len() < 9 {
                        return Err(StateError::Corrupt("identity simhash tail bad".into()));
                    }
                    let mut value = [0u8; 8];
                    value.copy_from_slice(&rest[1..9]);
                    sim_hash = Some(u64::from_le_bytes(value));
                    rest = &rest[9..];
                }
                Some(TAIL_PHOTO) => {
                    if photo.is_some() || rest.len() < 1 + PHOTO_TAIL_BYTES {
                        return Err(StateError::Corrupt("identity photo tail truncated".into()));
                    }
                    photo = Some(TailPhoto::decode_legacy(&rest[1..1 + PHOTO_TAIL_BYTES]));
                    rest = &rest[1 + PHOTO_TAIL_BYTES..];
                }
                Some(TAIL_PHOTO2) => {
                    if photo.is_some() || rest.len() < 1 + PHOTO_TAIL_V2_BYTES {
                        return Err(StateError::Corrupt(
                            "identity photo v2 tail truncated".into(),
                        ));
                    }
                    photo = Some(TailPhoto::decode(&rest[1..1 + PHOTO_TAIL_V2_BYTES]));
                    rest = &rest[1 + PHOTO_TAIL_V2_BYTES..];
                }
                Some(TAIL_AUDIO) => {
                    if audio.is_some() || rest.len() < 3 {
                        return Err(StateError::Corrupt(
                            "identity audio tail length missing".into(),
                        ));
                    }
                    let payload_len =
                        u16::from_le_bytes(rest[1..3].try_into().expect("02")) as usize;
                    let block = 3 + payload_len;
                    if rest.len() < block {
                        return Err(StateError::Corrupt("identity audio tail truncated".into()));
                    }
                    audio = Some(TailAudio::decode(&rest[3..block]));
                    rest = &rest[block..];
                }
                Some(TAIL_VIDEO) => {
                    if video.is_some() || rest.len() < 3 {
                        return Err(StateError::Corrupt(
                            "identity video tail length missing".into(),
                        ));
                    }
                    let payload_len =
                        u16::from_le_bytes(rest[1..3].try_into().expect("02")) as usize;
                    let block = 3 + payload_len;
                    if rest.len() < block {
                        return Err(StateError::Corrupt("identity video tail truncated".into()));
                    }
                    video = Some(TailVideo::decode(&rest[3..block]));
                    rest = &rest[block..];
                }
                Some(_) => {
                    return Err(StateError::Corrupt("unknown identity tail".into()));
                }
                None => break,
            }
        }
        Ok(Self {
            dev,
            ino,
            hash,
            path,
            sim_hash,
            photo,
            audio: audio.transpose()?,
            video: video.transpose()?,
        })
    }
}

/// Batch 2C legacy identity tail: photo metrics snapshot (19 bytes fixed).
/// Byte length of the fixed legacy photo tail (phash8 + dims8 + 3 scalars).
const PHOTO_TAIL_BYTES: usize = 19;
/// Batch L0 v2 identity tail: adds capture time, GPS and PDQ space
/// (phash8 + dims8 + 3 scalars + mask + pdq32 + capture8 + gps8 = 68).
const PHOTO_TAIL_V2_BYTES: usize = 68;
const PHOTO_MASK_PDQ: u8 = 1;
const PHOTO_MASK_CAPTURE: u8 = 2;
const PHOTO_MASK_LAT: u8 = 4;
const PHOTO_MASK_LON: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TailPhoto {
    /// 64-bit DCT pHash (0 when the head passed but decode was refused).
    pub phash: u64,
    /// 256-bit PDQ-family hash. None means it was not computed or decode was
    /// refused; the mask bit distinguishes a stored zero digest from absence.
    pub pdq: Option<[u8; 32]>,
    pub width: u32,
    pub height: u32,
    /// Laplacian variance band 0..=100 (0 when decode was refused).
    pub sharpness: u8,
    /// mean luma 0..=255 (0 when decode was refused).
    pub exposure: u8,
    /// EXIF orientation 1..=8 (0 unknown; header-grade, no decode).
    pub orientation: u8,
    /// Capture timestamp in UTC epoch milliseconds from EXIF.
    pub capture_ms: Option<i64>,
    /// Latitude scaled by 1e7, signed (S is negative).
    pub gps_lat_e7: Option<i32>,
    /// Longitude scaled by 1e7, signed (W is negative).
    pub gps_lon_e7: Option<i32>,
    /// Metrics-method version (see METRICS_VERSION); 0 decodes legacy rows.
    pub metrics_ver: u8,
}

impl TailPhoto {
    /// Metrics-method version (nibble 5-7 of the orientation byte): bumped
    /// when the phash/sharpness/PDQ method changes so legacy tails fail the
    /// identity-reuse gate and recompute under the current method
    /// (v1 = historical full-res path, v2 = <=512-axis pre-scale,
    /// v3 = EXIF capture/GPS projection with PDQ storage slots,
    /// v4 = computed 256-bit PDQ digest).
    pub const METRICS_VERSION: u8 = 4;

    pub fn encode(&self) -> [u8; PHOTO_TAIL_V2_BYTES] {
        let mut out = [0u8; PHOTO_TAIL_V2_BYTES];
        out[0..8].copy_from_slice(&self.phash.to_le_bytes());
        out[8..12].copy_from_slice(&self.width.to_le_bytes());
        out[12..16].copy_from_slice(&self.height.to_le_bytes());
        out[16] = self.sharpness;
        out[17] = self.exposure;
        out[18] = (self.orientation & 0x0F) | (self.metrics_ver << 4);
        if let Some(pdq) = self.pdq {
            out[19] |= PHOTO_MASK_PDQ;
            out[20..52].copy_from_slice(&pdq);
        }
        if let Some(capture_ms) = self.capture_ms {
            out[19] |= PHOTO_MASK_CAPTURE;
            out[52..60].copy_from_slice(&capture_ms.to_le_bytes());
        }
        if let Some(lat) = self.gps_lat_e7 {
            out[19] |= PHOTO_MASK_LAT;
            out[60..64].copy_from_slice(&lat.to_le_bytes());
        }
        if let Some(lon) = self.gps_lon_e7 {
            out[19] |= PHOTO_MASK_LON;
            out[64..68].copy_from_slice(&lon.to_le_bytes());
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Self {
        let mut out = Self::default();
        let mut value = [0u8; 8];
        value.copy_from_slice(&bytes[0..8]);
        out.phash = u64::from_le_bytes(value);
        let mut dims = [0u8; 4];
        dims.copy_from_slice(&bytes[8..12]);
        out.width = u32::from_le_bytes(dims);
        let mut dims = [0u8; 4];
        dims.copy_from_slice(&bytes[12..16]);
        out.height = u32::from_le_bytes(dims);
        out.sharpness = bytes.get(16).copied().unwrap_or(0);
        out.exposure = bytes.get(17).copied().unwrap_or(0);
        out.orientation = bytes.get(18).map_or(0, |b| b & 0x0F);
        out.metrics_ver = bytes.get(18).map_or(0, |b| b >> 4);
        let mask = bytes.get(19).copied().unwrap_or(0);
        if mask & PHOTO_MASK_PDQ != 0 {
            let mut pdq = [0u8; 32];
            pdq.copy_from_slice(&bytes[20..52]);
            out.pdq = Some(pdq);
        }
        if mask & PHOTO_MASK_CAPTURE != 0 {
            let mut capture = [0u8; 8];
            capture.copy_from_slice(&bytes[52..60]);
            out.capture_ms = Some(i64::from_le_bytes(capture));
        }
        if mask & PHOTO_MASK_LAT != 0 {
            let mut lat = [0u8; 4];
            lat.copy_from_slice(&bytes[60..64]);
            out.gps_lat_e7 = Some(i32::from_le_bytes(lat));
        }
        if mask & PHOTO_MASK_LON != 0 {
            let mut lon = [0u8; 4];
            lon.copy_from_slice(&bytes[64..68]);
            out.gps_lon_e7 = Some(i32::from_le_bytes(lon));
        }
        out
    }

    pub fn decode_legacy(bytes: &[u8]) -> Self {
        let mut out = Self::default();
        let mut value = [0u8; 8];
        value.copy_from_slice(&bytes[0..8]);
        out.phash = u64::from_le_bytes(value);
        let mut dims = [0u8; 4];
        dims.copy_from_slice(&bytes[8..12]);
        out.width = u32::from_le_bytes(dims);
        let mut dims = [0u8; 4];
        dims.copy_from_slice(&bytes[12..16]);
        out.height = u32::from_le_bytes(dims);
        out.sharpness = bytes.get(16).copied().unwrap_or(0);
        out.exposure = bytes.get(17).copied().unwrap_or(0);
        out.orientation = bytes.get(18).map_or(0, |b| b & 0x0F);
        out.metrics_ver = bytes.get(18).map_or(0, |b| b >> 4);
        out
    }
}

/// Batch 2D audio tail: probe-only container facts (variable length,
/// mask-gated fields; always reads back in a closed range scan).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TailAudio {
    pub duration_ms: Option<u64>,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: Option<u16>,
    pub lossless: bool,
    pub codec: Option<AudioCodec>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub date: Option<String>,
    pub year: Option<u16>,
    pub track: Option<u16>,
    pub disc: Option<u16>,
}

/// Enumerated codec names (stable u8 wire codes; 0 = unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioCodec {
    PcmSigned,
    PcmUnsigned,
    PcmF32,
    PcmF64,
    Flac,
    Alac,
    Vorbis,
    Opus,
    Mp3,
    Aac,
}

pub const AUDIO_CODEC_TABLE: [Option<AudioCodec>; 11] = [
    None,
    Some(AudioCodec::PcmSigned),
    Some(AudioCodec::PcmUnsigned),
    Some(AudioCodec::PcmF32),
    Some(AudioCodec::PcmF64),
    Some(AudioCodec::Flac),
    Some(AudioCodec::Alac),
    Some(AudioCodec::Vorbis),
    Some(AudioCodec::Opus),
    Some(AudioCodec::Mp3),
    Some(AudioCodec::Aac),
];

#[must_use]
pub fn audio_codec_to_byte(codec: Option<AudioCodec>) -> u8 {
    AUDIO_CODEC_TABLE
        .iter()
        .position(|c| *c == codec)
        .and_then(|i| u8::try_from(i).ok())
        .unwrap_or(0)
}

#[must_use]
pub fn audio_codec_from_byte(byte: u8) -> Option<AudioCodec> {
    AUDIO_CODEC_TABLE.get(usize::from(byte)).copied().flatten()
}

/// Map a symphonia codec name onto the stable wire code (None -> 0).
#[must_use]
pub fn codec_from_name(name: Option<&str>) -> Option<AudioCodec> {
    match name {
        Some("pcm/s") | Some("pcm") | Some("pcm_s16le") => Some(AudioCodec::PcmSigned),
        Some("pcm/u") => Some(AudioCodec::PcmUnsigned),
        Some("pcm/f32") => Some(AudioCodec::PcmF32),
        Some("pcm/f64") => Some(AudioCodec::PcmF64),
        Some("flac") => Some(AudioCodec::Flac),
        Some("alac") => Some(AudioCodec::Alac),
        Some("vorbis") => Some(AudioCodec::Vorbis),
        Some("opus") => Some(AudioCodec::Opus),
        Some("mp3") | Some("mp1") | Some("mp2") => Some(AudioCodec::Mp3),
        Some("aac") => Some(AudioCodec::Aac),
        Some(_) | None => audio_codec_from_byte(0),
    }
}

/// Presence bits inside the audio tail payload.
const AUD_HAS_DURATION: u16 = 1 << 0;
const AUD_HAS_BIT_DEPTH: u16 = 1 << 1;
const AUD_HAS_TITLE: u16 = 1 << 2;
const AUD_HAS_ARTIST: u16 = 1 << 3;
const AUD_HAS_ALBUM: u16 = 1 << 4;
const AUD_HAS_GENRE: u16 = 1 << 5;
const AUD_HAS_DATE: u16 = 1 << 6;
const AUD_HAS_YEAR: u16 = 1 << 7;
const AUD_HAS_TRACK: u16 = 1 << 8;
const AUD_HAS_DISC: u16 = 1 << 9;
const AUD_LOSSLESS: u16 = 1 << 10;

impl TailAudio {
    fn mask(&self) -> u16 {
        let mut mask = 0u16;
        if self.duration_ms.is_some() {
            mask |= AUD_HAS_DURATION;
        }
        if self.bit_depth.is_some() {
            mask |= AUD_HAS_BIT_DEPTH;
        }
        if self.title.is_some() {
            mask |= AUD_HAS_TITLE;
        }
        if self.artist.is_some() {
            mask |= AUD_HAS_ARTIST;
        }
        if self.album.is_some() {
            mask |= AUD_HAS_ALBUM;
        }
        if self.genre.is_some() {
            mask |= AUD_HAS_GENRE;
        }
        if self.date.is_some() {
            mask |= AUD_HAS_DATE;
        }
        if self.year.is_some() {
            mask |= AUD_HAS_YEAR;
        }
        if self.track.is_some() {
            mask |= AUD_HAS_TRACK;
        }
        if self.disc.is_some() {
            mask |= AUD_HAS_DISC;
        }
        if self.lossless {
            mask |= AUD_LOSSLESS;
        }
        mask
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + 4 + 2 + 1 + 8 + 2 + 4 * 16);
        out.extend_from_slice(&self.mask().to_le_bytes());
        out.extend_from_slice(&self.sample_rate.to_le_bytes());
        out.extend_from_slice(&self.channels.to_le_bytes());
        out.push(audio_codec_to_byte(self.codec));
        if let Some(ms) = self.duration_ms {
            out.extend_from_slice(&ms.to_le_bytes());
        }
        if let Some(bits) = self.bit_depth {
            out.extend_from_slice(&bits.to_le_bytes());
        }
        for value in [
            self.title.as_deref(),
            self.artist.as_deref(),
            self.album.as_deref(),
            self.genre.as_deref(),
            self.date.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            let len = u16::try_from(value.len()).unwrap_or(0);
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&value.as_bytes()[..usize::from(len)]);
        }
        if let Some(year) = self.year {
            out.extend_from_slice(&year.to_le_bytes());
        }
        if let Some(track) = self.track {
            out.extend_from_slice(&track.to_le_bytes());
        }
        if let Some(disc) = self.disc {
            out.extend_from_slice(&disc.to_le_bytes());
        }
        out
    }

    pub(crate) fn decode(bytes: &[u8]) -> StateResult<Self> {
        if bytes.len() < 9 {
            return Err(StateError::Corrupt("audio tail truncated".into()));
        }
        let mask = u16::from_le_bytes(bytes[0..2].try_into().expect("02"));
        let sample_rate = u32::from_le_bytes(bytes[2..6].try_into().expect("04"));
        let channels = u16::from_le_bytes(bytes[6..8].try_into().expect("02"));
        let codec = audio_codec_from_byte(bytes[8]).filter(|_| bytes[8] != 0);
        let mut rest = &bytes[9..];
        let mut take = |n: usize| -> StateResult<&[u8]> {
            if rest.len() < n {
                return Err(StateError::Corrupt("audio tail field truncated".into()));
            }
            let taken = &rest[..n];
            rest = &rest[n..];
            Ok(taken)
        };
        let mut out = Self {
            sample_rate,
            channels,
            codec,
            lossless: mask & AUD_LOSSLESS != 0,
            ..Self::default()
        };
        if mask & AUD_HAS_DURATION != 0 {
            let field = take(8)?;
            out.duration_ms = Some(u64::from_le_bytes(field.try_into().expect("08")));
        }
        if mask & AUD_HAS_BIT_DEPTH != 0 {
            let field = take(2)?;
            out.bit_depth = Some(u16::from_le_bytes(field.try_into().expect("02")));
        }
        // Strings decode in encode order; each presence bit consumes one
        // length-prefixed field. Per-bit, not per-slot, so mixed mask
        // patterns stay closed-range decoded.
        for (bit, dest) in [
            (AUD_HAS_TITLE, &mut out.title),
            (AUD_HAS_ARTIST, &mut out.artist),
            (AUD_HAS_ALBUM, &mut out.album),
            (AUD_HAS_GENRE, &mut out.genre),
            (AUD_HAS_DATE, &mut out.date),
        ] {
            if mask & bit != 0 {
                let len_field = take(2)?;
                let len = u16::from_le_bytes(len_field.try_into().expect("02"));
                let field = take(usize::from(len))?;
                let value = String::from_utf8_lossy(field).into_owned();
                *dest = Some(value);
            }
        }
        if mask & AUD_HAS_YEAR != 0 {
            let field = take(2)?;
            out.year = Some(u16::from_le_bytes(field.try_into().expect("02")));
        }
        if mask & AUD_HAS_TRACK != 0 {
            let field = take(2)?;
            out.track = Some(u16::from_le_bytes(field.try_into().expect("02")));
        }
        if mask & AUD_HAS_DISC != 0 {
            let field = take(2)?;
            out.disc = Some(u16::from_le_bytes(field.try_into().expect("02")));
        }
        if !rest.is_empty() {
            return Err(StateError::Corrupt("audio tail trailing bytes".into()));
        }
        Ok(out)
    }
}
/// Batch 2E video tail: fixed layout (no strings) — compact and fully
/// closed-range decode; langs are utf-8 joined with commas (languages
/// are ASCII3/BCP-47 stubs; embedded subtitle sets are small).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TailVideo {
    pub duration_ms: Option<u64>,
    pub width: u32,
    pub height: u32,
    pub nb_frames: Option<u64>,
    pub bitrate_bps: Option<u64>,
    pub rotation_deg: u16,
    pub video_streams: u16,
    pub audio_streams: u16,
    pub audio_sample_rate: u32,
    pub codec: Option<VideoCodec>,
    pub subtitle_langs: Vec<String>,
    /// 4B-3 scene-keyframe perceptual hashes (scene pHash-sample; zero when
    /// the extractor was disengaged). Two video releases of the same
    /// content replay (mostly) the same scenes, so SOME keyframe pair
    /// matches even when encoders diverge elsewhere. Decode-refused frames
    /// (phash 0) are dropped at ingest.
    pub phashes: Vec<u64>,
}

/// Hard cap on stored video phashes (matches the keyframe sample size).
pub const VIDEO_PHASHES_MAX: usize = 8;

/// Enumerated container codecs (stable u8; 0 = unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
    Vp8,
    Vp9,
    Mpeg2,
    Mpeg4,
    Mjpeg,
}

pub const VIDEO_CODEC_TABLE: [Option<VideoCodec>; 9] = [
    None,
    Some(VideoCodec::H264),
    Some(VideoCodec::H265),
    Some(VideoCodec::Av1),
    Some(VideoCodec::Vp8),
    Some(VideoCodec::Vp9),
    Some(VideoCodec::Mpeg2),
    Some(VideoCodec::Mpeg4),
    Some(VideoCodec::Mjpeg),
];

#[must_use]
pub fn video_codec_to_byte(codec: Option<VideoCodec>) -> u8 {
    VIDEO_CODEC_TABLE
        .iter()
        .position(|c| *c == codec)
        .and_then(|i| u8::try_from(i).ok())
        .unwrap_or(0)
}

#[must_use]
pub fn video_codec_from_byte(byte: u8) -> Option<VideoCodec> {
    VIDEO_CODEC_TABLE.get(usize::from(byte)).copied().flatten()
}

/// Map an ffprobe `codec_name` onto the stable wire code.
#[must_use]
pub fn video_codec_from_name(name: Option<&str>) -> Option<VideoCodec> {
    match name {
        Some("h264") => Some(VideoCodec::H264),
        Some("h265") | Some("hevc") => Some(VideoCodec::H265),
        Some("av1") => Some(VideoCodec::Av1),
        Some("vp8") => Some(VideoCodec::Vp8),
        Some("vp9") => Some(VideoCodec::Vp9),
        Some("mpeg2video") => Some(VideoCodec::Mpeg2),
        Some("mpeg4") => Some(VideoCodec::Mpeg4),
        Some("mjpeg") => Some(VideoCodec::Mjpeg),
        _ => None,
    }
}

const VID_HAS_DURATION: u8 = 1 << 0;
const VID_HAS_NB_FRAMES: u8 = 1 << 1;
const VID_HAS_BITRATE: u8 = 1 << 2;
const VID_HAS_ROTATION: u8 = 1 << 3;
const VID_FRAME_LANGS: u8 = 1 << 5;
/// 4B-3: appended LAST so older readers keep decoding rows pre-dating it.
const VID_HAS_PHASHES: u8 = 1 << 6;

impl TailVideo {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut mask = 0u8;
        if self.duration_ms.is_some() {
            mask |= VID_HAS_DURATION;
        }
        if self.nb_frames.is_some() {
            mask |= VID_HAS_NB_FRAMES;
        }
        if self.bitrate_bps.is_some() {
            mask |= VID_HAS_BITRATE;
        }
        if self.rotation_deg != 0 {
            mask |= VID_HAS_ROTATION;
        }
        if !self.subtitle_langs.is_empty() {
            mask |= VID_FRAME_LANGS;
        }
        if !self.phashes.is_empty() {
            mask |= VID_HAS_PHASHES;
        }
        let mut out = Vec::with_capacity(9 + 8 + 8 + 8 + 24 + 64);
        out.push(mask);
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&self.video_streams.to_le_bytes());
        out.extend_from_slice(&self.audio_streams.to_le_bytes());
        out.extend_from_slice(&self.audio_sample_rate.to_le_bytes());
        out.push(video_codec_to_byte(self.codec));
        if let Some(ms) = self.duration_ms {
            out.extend_from_slice(&ms.to_le_bytes());
        }
        if let Some(frames) = self.nb_frames {
            out.extend_from_slice(&frames.to_le_bytes());
        }
        if let Some(bitrate) = self.bitrate_bps {
            out.extend_from_slice(&bitrate.to_le_bytes());
        }
        if self.rotation_deg != 0 {
            // u16: rotations may exceed 255 (270/345 live in the wild)
            out.extend_from_slice(&self.rotation_deg.to_le_bytes());
        }
        if !self.subtitle_langs.is_empty() {
            let joined = self.subtitle_langs.join(",");
            let len = u16::try_from(joined.len()).unwrap_or(0);
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(joined.as_bytes());
        }
        if !self.phashes.is_empty() {
            let count = self.phashes.len().min(VIDEO_PHASHES_MAX);
            // u8 count: the cap is 8, a count byte can never overflow here.
            out.push(u8::try_from(count).unwrap_or(0));
            for phash in &self.phashes[..count] {
                out.extend_from_slice(&phash.to_le_bytes());
            }
        }
        out
    }

    pub(crate) fn decode(bytes: &[u8]) -> StateResult<Self> {
        if bytes.len() < 11 {
            return Err(StateError::Corrupt("video tail truncated".into()));
        }
        let mask = bytes[0];
        let width = u32::from_le_bytes(bytes[1..5].try_into().expect("04"));
        let height = u32::from_le_bytes(bytes[5..9].try_into().expect("04"));
        let video_streams = u16::from_le_bytes(bytes[9..11].try_into().expect("02"));
        let mut rest = &bytes[11..];
        let mut take = |n: usize| -> StateResult<&[u8]> {
            if rest.len() < n {
                return Err(StateError::Corrupt("video tail field truncated".into()));
            }
            let taken = &rest[..n];
            rest = &rest[n..];
            Ok(taken)
        };
        let audio_streams = u16::from_le_bytes(take(2)?.try_into().expect("02"));
        let audio_sample_rate = u32::from_le_bytes(take(4)?.try_into().expect("04"));
        let codec_byte = take(1)?[0];
        let mut out = Self {
            width,
            height,
            video_streams,
            audio_streams,
            audio_sample_rate,
            codec: video_codec_from_byte(codec_byte).filter(|_| codec_byte != 0),
            ..Self::default()
        };
        if mask & VID_HAS_DURATION != 0 {
            let field = take(8)?;
            out.duration_ms = Some(u64::from_le_bytes(field.try_into().expect("08")));
        }
        if mask & VID_HAS_NB_FRAMES != 0 {
            let field = take(8)?;
            out.nb_frames = Some(u64::from_le_bytes(field.try_into().expect("08")));
        }
        if mask & VID_HAS_BITRATE != 0 {
            let field = take(8)?;
            out.bitrate_bps = Some(u64::from_le_bytes(field.try_into().expect("08")));
        }
        if mask & VID_HAS_ROTATION != 0 {
            let field = take(2)?;
            out.rotation_deg = u16::from_le_bytes(field.try_into().expect("02"));
        }
        if mask & VID_FRAME_LANGS != 0 {
            let len_field = take(2)?;
            let len = u16::from_le_bytes(len_field.try_into().expect("02"));
            let field = take(usize::from(len))?;
            let joined = String::from_utf8_lossy(field).into_owned();
            out.subtitle_langs = joined
                .split(',')
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect();
        }
        if mask & VID_HAS_PHASHES != 0 {
            let count = usize::from(take(1)?[0]);
            // count bytes must be a whole run of u64s inside the cap
            if count > VIDEO_PHASHES_MAX {
                return Err(StateError::Corrupt("video phash count exceeds cap".into()));
            }
            let plain = take(count * 8)?;
            out.phashes = plain
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| u64::from_le_bytes(*b))
                .collect();
        }
        if !rest.is_empty() {
            return Err(StateError::Corrupt("video tail trailing bytes".into()));
        }
        Ok(out)
    }
}

/// Clamp a configured cap into the accepted range.
#[must_use]
pub fn hash_cap_clamped(cap: u64) -> u64 {
    cap.clamp(HASH_CAP_MIN, HASH_CAP_MAX)
}
/// Hashing policy: zero-byte files are skipped (size 0 already is their
/// identity); files above the cap skip; cap 0 disables hashing entirely.
#[must_use]
pub fn should_hash(size: u64, cap: u64) -> bool {
    cap > 0 && size > 0 && size <= cap
}

#[derive(Debug)]
pub enum HashError {
    Open(std::io::Error),
    Read(std::io::Error),
}

impl core::fmt::Display for HashError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            HashError::Open(e) => write!(f, "open for hash: {e}"),
            HashError::Read(e) => write!(f, "read for hash: {e}"),
        }
    }
}

/// BLAKE3 of a whole file, streamed through `buf` (reused scratch, grown
/// once to the chunk size and never shrunk). The cap policy produces
/// `None` digests at the caller, so this treats only IO failure as an
/// error; a file rewritten mid-read yields whatever bytes arrived, and the
/// next reconcile recomputes because mtime moved.
pub fn content_hash_into(path: &Path, buf: &mut Vec<u8>) -> Result<Hash, HashError> {
    let mut file = File::open(path).map_err(HashError::Open)?;
    if buf.is_empty() {
        buf.resize(HASH_BUF_LEN, 0);
    }
    let mut hasher = Hasher::new();
    loop {
        let n = file.read(buf).map_err(HashError::Read)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let mut digest = [0u8; 32];
    digest.copy_from_slice(hasher.finalize().as_bytes());
    Ok(digest)
}

/// Allocating convenience wrapper (tests, one-shot tools).
pub fn content_hash(path: &Path) -> Result<Hash, HashError> {
    let mut buf = Vec::with_capacity(HASH_BUF_LEN);
    content_hash_into(path, &mut buf)
}

#[cfg(unix)]
#[must_use]
pub fn physical_identity(md: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((md.dev(), md.ino()))
}

/// One-stat convenience: physical identity straight from a path.
///
/// Unix reads `(st_dev, st_ino)` from metadata; Windows reads the stable
/// NTFS `(VolumeSerialNumber, file index)` via handle (doc §12.4, now
/// implemented — no longer `dev=ino=0`). `None` on platforms/volumes
/// without a stable file id keeps size+mtime identity as the fallback.
pub fn physical_identity_of_path(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        std::fs::metadata(path)
            .ok()
            .and_then(|md| physical_identity(&md))
    }
    #[cfg(windows)]
    {
        ps_fs::physical_file_identity(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// Identity plane write key for one file.
pub fn identity_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(17);
    key.push(IDENTITY_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

/// Exclusive end bound of a root's identity keys (`b'x' + be(root+1)`).
pub fn identity_prefix_end(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(IDENTITY_PREFIX);
    key.extend_from_slice(&(root_id.saturating_add(1)).to_be_bytes());
    key
}

pub fn identity_get(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<Option<IdentityRecord>> {
    match store.get(&identity_key(root_id, object_id))? {
        Some(bytes) => IdentityRecord::decode(&bytes).map(Some),
        None => Ok(None),
    }
}

/// Removes one root's whole identity plane (root-removal parity with the
/// `b'o'` plane purge); chunked deletes bound memory and reruns restart
/// from the advanced cursor.
pub fn identity_remove_root(store: &dyn EngineStateStore, root_id: u64) -> StateResult<()> {
    const SCAN_CHUNK: usize = 4_096;
    let start = identity_key(root_id, 0);
    let end = identity_prefix_end(root_id);
    let mut cursor = start;
    while cursor < end {
        let rows = store.scan_range(&cursor, &end, SCAN_CHUNK)?;
        if rows.is_empty() {
            break;
        }
        let keys: Vec<Vec<u8>> = rows.iter().map(|(k, _)| k.clone()).collect();
        store.remove_batch(&keys)?;
        cursor = capacity_next(keys.last().expect("non-empty keys"));
    }
    Ok(())
}

/// Lexicographic successor of a scan key, exclusive.
fn capacity_next(key: &[u8]) -> Vec<u8> {
    let mut next = key.to_vec();
    for byte in next.iter_mut().rev() {
        if *byte == u8::MAX {
            *byte = 0;
        } else {
            *byte += 1;
            return next;
        }
    }
    // all-0xFF key: widen so strictly-after holds
    next.push(0);
    next
}

/// Chunked scan of a root's identity rows, ascending by object id. One
/// chunk refill (plus its decode) is in memory at a time; `exhausted`
/// latches once a short chunk proves the range end.
pub struct IdentityScan<'a> {
    store: &'a dyn EngineStateStore,
    end: Vec<u8>,
    cursor: Vec<u8>,
    chunk: usize,
    queue: std::collections::VecDeque<(u64, IdentityRecord)>,
    exhausted: bool,
}

impl<'a> IdentityScan<'a> {
    pub fn new(store: &'a dyn EngineStateStore, root_id: u64, chunk: usize) -> Self {
        Self {
            store,
            end: identity_prefix_end(root_id),
            cursor: identity_key(root_id, 0),
            chunk,
            queue: std::collections::VecDeque::new(),
            exhausted: false,
        }
    }

    /// Next row, or None when the plane is exhausted. Named `next_row`
    /// (not `Iterator::next`) so the API stays honestly explicit.
    pub fn next_row(&mut self) -> StateResult<Option<(u64, IdentityRecord)>> {
        if let Some(row) = self.queue.pop_front() {
            return Ok(Some(row));
        }
        if self.exhausted {
            return Ok(None);
        }
        let rows = self.store.scan_range(&self.cursor, &self.end, self.chunk)?;
        if rows.is_empty() {
            self.exhausted = true;
            return Ok(None);
        }
        let last_raw = rows.last().map(|(k, _)| k.clone()).expect("non-empty");
        for (key, value) in rows {
            let mut be = [0u8; 8];
            be.copy_from_slice(&key[key.len() - 8..]);
            let record = IdentityRecord::decode(&value)?;
            self.queue.push_back((u64::from_be_bytes(be), record));
        }
        self.cursor = capacity_next(&last_raw);
        if self.queue.len() < self.chunk {
            self.exhausted = true;
        }
        Ok(self.queue.pop_front())
    }
}

/// Duplicates-of-one-object query (batch 2A consumer; batch 2F layers
/// grouping on top). Cross-volume content matches are a batch-2F
/// question; when dev is known on both sides they must share the volume
/// to claim duplicate identity, and an unknown dev (0) degrades to
/// hash-only matching.
pub fn duplicates_of(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    top_k: usize,
    chunk: usize,
) -> StateResult<Vec<(u64, u64, Vec<u8>)>> {
    if top_k == 0 {
        return Ok(Vec::new());
    }
    let Some(IdentityRecord {
        dev: mine_dev,
        hash: Some(mine_hash),
        ..
    }) = identity_get(store, root_id, object_id)?
    else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    let mut scan = IdentityScan::new(store, root_id, chunk);
    while found.len() < top_k {
        let Some((obj, rec)) = scan.next_row()? else {
            break;
        };
        if obj == object_id {
            continue;
        }
        if rec.dev != 0 && mine_dev != 0 && rec.dev != mine_dev {
            continue;
        }
        if rec.hash.as_ref().is_some_and(|h| *h == mine_hash) {
            found.push((obj, rec.ino, rec.path));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timed_test;
    use ps_engine_state::{StateBackend, open_state_store};
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        // shared runner: registered for the timed_test! RunDrainer wipe.
        crate::test_support::tmp_dir("ps-engine-identity", name)
    }

    fn put(store: &dyn EngineStateStore, root: u64, obj: u64, rec: &IdentityRecord) {
        store
            .put_batch(&[(identity_key(root, obj), rec.encode())])
            .unwrap();
    }

    fn make(dev: u64, ino: u64, hash: Option<Hash>, path: &[u8]) -> IdentityRecord {
        IdentityRecord {
            dev,
            ino,
            hash,
            path: path.to_vec(),
            sim_hash: None,
            photo: None,
            audio: None,
            video: None,
        }
    }

    timed_test!(record_roundtrip_with_and_without_hash, 30, {
        let rec = IdentityRecord {
            dev: u64::MAX,
            ino: u64::MAX,
            hash: Some([7u8; 32]),
            path: b"/x/\xFF\x01".to_vec(),
            sim_hash: Some(u64::MAX),
            photo: None,
            audio: None,
            video: None,
        };
        let bytes = rec.encode();
        assert_eq!(bytes.len(), 16 + 1 + 32 + 2 + 5 + 9);
        assert_eq!(IdentityRecord::decode(&bytes).unwrap(), rec);
        let no_hash = IdentityRecord::ZERO;
        let bytes = no_hash.encode();
        assert_eq!(bytes.len(), 19);
        assert_eq!(IdentityRecord::decode(&bytes).unwrap(), no_hash);
    });

    timed_test!(legacy_record_without_tail_roundtrips, 30, {
        // pre-2B row: tail absent -> sim_hash None, decode identical shape
        let legacy = [1u8, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let rec = IdentityRecord::decode(&legacy).unwrap();
        assert_eq!(rec.sim_hash, None);
        assert_eq!(rec.hash, None);
        assert_eq!(rec.path, b"");
    });

    // Metrics-version gate: the photo tail's page packs orientation
    // (low nibble) + method version (high nibble). Round-trip preserves
    // both, and a legacy row (version nibble cleared in storage) decodes
    // with ver 0 while orientation survives, so the reuse gate treats it
    // as "must recompute".
    timed_test!(
        photo_tail_metrics_version_roundtrips_and_legacies_decode_zero,
        30,
        {
            assert_eq!(TailPhoto::METRICS_VERSION, 4);
            let rec = IdentityRecord {
                dev: 1,
                ino: 2,
                hash: None,
                path: b"p.jpg".to_vec(),
                sim_hash: None,
                photo: Some(TailPhoto {
                    phash: 0x0123_4567_89AB_CDEF,
                    pdq: Some([0x5A; 32]),
                    width: 4032,
                    height: 3024,
                    sharpness: 77,
                    exposure: 128,
                    orientation: 8,
                    capture_ms: Some(1_789_000_000_000),
                    gps_lat_e7: Some(312_345_678),
                    gps_lon_e7: Some(-121_500_000),
                    metrics_ver: TailPhoto::METRICS_VERSION,
                }),
                audio: None,
                video: None,
            };
            let bytes = rec.encode();
            assert_eq!(
                IdentityRecord::decode(&bytes).unwrap().photo,
                rec.photo,
                "full round-trip keeps photo tail"
            );

            // simulate legacy storage: the photo tail sits at the END of the
            // buffer with its `1` tail-type marker before it; the orientation
            // byte is the tail's byte 18 (offset tail_start + 18)
            let mut legacy = bytes;
            let nib = legacy.len() - PHOTO_TAIL_V2_BYTES + 18;
            legacy[nib] &= 0x0F;
            let photo = IdentityRecord::decode(&legacy)
                .unwrap()
                .photo
                .expect("tail decodes");
            assert_eq!(photo.metrics_ver, 0, "version nibble cleared -> 0");
            assert_eq!(photo.orientation, 8, "orientation nibble untouched");
        }
    );

    timed_test!(legacy_photo_tail_still_decodes, 30, {
        let base = IdentityRecord {
            dev: 1,
            ino: 2,
            hash: None,
            path: b"old.jpg".to_vec(),
            sim_hash: None,
            photo: None,
            audio: None,
            video: None,
        };
        let mut bytes = base.encode();
        bytes.push(TAIL_PHOTO);
        let mut tail = [0u8; PHOTO_TAIL_BYTES];
        tail[0..8].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        tail[8..12].copy_from_slice(&640u32.to_le_bytes());
        tail[12..16].copy_from_slice(&480u32.to_le_bytes());
        tail[16] = 11;
        tail[17] = 22;
        tail[18] = 6;
        bytes.extend_from_slice(&tail);
        let photo = IdentityRecord::decode(&bytes)
            .expect("legacy photo tail decodes")
            .photo
            .expect("photo tail present");
        assert_eq!(photo.phash, 0x1122_3344_5566_7788);
        assert_eq!(photo.orientation, 6);
        assert_eq!(photo.metrics_ver, 0);
        assert_eq!(photo.pdq, None);
        assert_eq!(photo.capture_ms, None);
    });

    timed_test!(identity_tail_rejects_unknown_or_truncated_photo_v2, 30, {
        let rec = IdentityRecord {
            dev: 1,
            ino: 2,
            hash: None,
            path: b"p.jpg".to_vec(),
            sim_hash: None,
            photo: None,
            audio: None,
            video: None,
        };
        let mut unknown = rec.encode();
        unknown.push(0x9F);
        assert!(matches!(
            IdentityRecord::decode(&unknown),
            Err(StateError::Corrupt(_))
        ));

        let mut truncated = rec.encode();
        truncated.push(TAIL_PHOTO2);
        truncated.extend_from_slice(&[0u8; PHOTO_TAIL_V2_BYTES - 1]);
        assert!(matches!(
            IdentityRecord::decode(&truncated),
            Err(StateError::Corrupt(_))
        ));
    });

    // Regression: the encoder appends tail blocks in a fixed order
    // (sim, photo, audio, video); the decoder must read them in the SAME
    // order or a record carrying BOTH audio+video (possible once the ext
    // gates ever overlap, e.g. mkv re-gating) fails as Corrupt.
    timed_test!(
        record_with_audio_and_video_tail_roundtrips_in_decoder_order,
        30,
        {
            let rec = IdentityRecord {
                dev: 3,
                ino: 5,
                hash: None,
                path: b"a.mkv".to_vec(),
                sim_hash: Some(0xA55A_5AA5_A55A_5AA5),
                photo: None,
                audio: Some(TailAudio {
                    duration_ms: Some(123_456),
                    sample_rate: 48_000,
                    channels: 2,
                    ..TailAudio::default()
                }),
                video: Some(TailVideo {
                    duration_ms: Some(123_456),
                    width: 1920,
                    height: 1080,
                    phashes: vec![0x0102_0304_0506_0708, 0x1122_3344_5566_7788],
                    ..TailVideo::default()
                }),
            };
            let bytes = rec.encode();
            let decoded = IdentityRecord::decode(&bytes).unwrap();
            assert_eq!(decoded, rec);
            // explicit phash tail round-trip through the mask bit
            assert_eq!(decoded.video.as_ref().expect("video").phashes.len(), 2);

            // cap enforcement + appended-last wire order: the phash block sits
            // after the langs block inside the video tail
            let overcap = TailVideo {
                phashes: (0..=u64::try_from(VIDEO_PHASHES_MAX).unwrap_or(0) + 1)
                    .collect::<Vec<_>>(),
                ..TailVideo::default()
            };
            let enc = overcap.encode();
            // fixed head 18 + count byte + 8 capped u64 blocks
            assert_eq!(enc.len(), 18 + 1 + 8 * VIDEO_PHASHES_MAX);
            let dec = IdentityRecord::decode(
                &IdentityRecord {
                    dev: 1,
                    ino: 2,
                    hash: None,
                    path: b"v.mkv".to_vec(),
                    sim_hash: None,
                    photo: None,
                    audio: None,
                    video: Some(overcap),
                }
                .encode(),
            )
            .unwrap()
            .video
            .expect("tail");
            assert_eq!(dec.phashes.len(), VIDEO_PHASHES_MAX, "capped at encode");
            // structural wire-order probe: fixed head = dev8+ino8+flags1
            // (no hash) + path_len2 + path; tails follow in the fixed
            // order sim → audio → video, each framed payload being u16-length
            let head = 16 + 1 + 2 + rec.path.len();
            assert_eq!(bytes[head], TAIL_SIMHASH, "sim tail first");
            let audio_at = head + 9; // sim tail = 1 tag + 8B value
            assert_eq!(bytes[audio_at], TAIL_AUDIO, "audio second");
            let audio_len =
                u16::from_le_bytes(bytes[audio_at + 1..audio_at + 3].try_into().unwrap()) as usize;
            let video_at = audio_at + 3 + audio_len;
            assert_eq!(bytes[video_at], TAIL_VIDEO, "video last");
            let video_len =
                u16::from_le_bytes(bytes[video_at + 1..video_at + 3].try_into().unwrap()) as usize;
            assert_eq!(
                video_at + 3 + video_len,
                bytes.len(),
                "video tail ends record"
            );
        }
    );

    timed_test!(record_decode_rejects_truncated, 30, {
        let rec = IdentityRecord {
            dev: 1,
            ino: 2,
            hash: Some([1; 32]),
            path: b"ab".to_vec(),
            sim_hash: None,
            photo: None,
            audio: None,
            video: None,
        };
        let bytes = rec.encode();
        assert_eq!(bytes.len(), 53);
        for cut in [0, 8, 16, 17, 18, 19, 33, 49] {
            assert!(
                IdentityRecord::decode(&bytes[..cut]).is_err(),
                "truncate at {cut} must fail"
            );
        }
        assert!(IdentityRecord::decode(&bytes).is_ok());
        // declared path longer than stored bytes
        let mut bad = bytes.clone();
        bad.truncate(50);
        assert!(IdentityRecord::decode(&bad).is_err());
        // hash flagged but digest cut off
        let mut no_path = make(1, 2, Some([3; 32]), b"");
        no_path.path = Vec::new();
        let mut bytes2 = no_path.encode();
        bytes2.truncate(49);
        assert!(IdentityRecord::decode(&bytes2).is_err());
    });

    timed_test!(cap_clamped_into_bounds, 30, {
        assert_eq!(hash_cap_clamped(0), HASH_CAP_MIN);
        assert_eq!(hash_cap_clamped(1), HASH_CAP_MIN);
        assert_eq!(hash_cap_clamped(HASH_CAP_MIN - 1), HASH_CAP_MIN);
        assert_eq!(hash_cap_clamped(HASH_CAP_MIN), HASH_CAP_MIN);
        assert_eq!(hash_cap_clamped(HASH_CAP_MIN + 1), HASH_CAP_MIN + 1);
        assert_eq!(hash_cap_clamped(HASH_CAP_MAX), HASH_CAP_MAX);
        assert_eq!(hash_cap_clamped(HASH_CAP_MAX + 1), HASH_CAP_MAX);
        assert_eq!(hash_cap_clamped(u64::MAX), HASH_CAP_MAX);
    });

    // ---- perf smoke (doc §64: identity-plane codec cost) ----

    /// Nearest-rank percentile over a mutable sample (indexer/engine
    /// test twins exist; this module measures the wire codec itself).
    fn percentile(values: &mut [f64], p_pct: u32) -> f64 {
        assert!(!values.is_empty(), "percentile of empty sample");
        assert!(p_pct <= 100, "percentile must stay in 0..=100");
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let rank = (usize::try_from(p_pct).unwrap_or(0) * values.len()).div_ceil(100);
        values[rank.saturating_sub(1)]
    }

    // TailVideo wire codec: 2000 full encode+decode roundtrips of an
    // 8-phash tail (the 4B-3 realistic worst size). This cost sits on
    // every video upsert AND every plane-scan row decode (video_similar).
    // Budget covers 2x the recorded 2026-09-13 baseline so codec
    // regressions trip before they matter at 1M-row planes.
    timed_test!(perf_tailvideo_codec_roundtrip_percentiles, 30, {
        let tail = TailVideo {
            duration_ms: Some(1_485_000),
            width: 1920,
            height: 1080,
            nb_frames: Some(222_750),
            bitrate_bps: Some(8_500_000),
            rotation_deg: 270,
            video_streams: 1,
            audio_streams: 2,
            audio_sample_rate: 48_000,
            codec: Some(VideoCodec::H265),
            subtitle_langs: vec!["jpn".into(), "eng".into()],
            phashes: (1..=VIDEO_PHASHES_MAX as u64).collect::<Vec<_>>(),
        };
        let bytes = tail.encode();
        assert_eq!(TailVideo::decode(&bytes).expect("valid tail"), tail);
        let runs = 2_000usize;
        let mut walls: Vec<f64> = Vec::with_capacity(runs);
        for _ in 0..runs {
            let started = std::time::Instant::now();
            let encoded = tail.encode();
            let decoded = TailVideo::decode(&encoded).expect("roundtrip");
            walls.push(started.elapsed().as_secs_f64() * 1_000_000.0);
            assert_eq!(decoded, tail);
        }
        let p50 = percentile(&mut walls.clone(), 50);
        let p95 = percentile(&mut walls, 95);
        eprintln!("_perf tailvideo-codec p50={p50:.2}us p95={p95:.2}us");
        assert!(
            p95 <= 100.0,
            "TailVideo codec regressed: p95 {p95:.2}us > 100us budget"
        );
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/bench-results");
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(
                dir.join("tailvideo-codec.md"),
                format!(
                    "# TailVideo wire codec (18-field tail, {VIDEO_PHASHES_MAX} phashes; \
                     {runs} roundtrips, DEBUG build)\n\n\
                     - p50: {p50:.2}us\n\
                     - p95: {p95:.2}us (budget <= 100us)\n"
                ),
            );
        }
    });

    timed_test!(should_hash_policy_edges, 30, {
        assert!(!should_hash(0, HASH_CAP_MAX));
        assert!(!should_hash(1, 0));
        assert!(should_hash(1, HASH_CAP_MIN));
        assert!(!should_hash(HASH_CAP_MIN + 1, HASH_CAP_MIN));
        assert!(
            should_hash(HASH_CAP_MIN - 1, HASH_CAP_MIN),
            "unclamped call"
        );
        assert!(should_hash(HASH_CAP_DEFAULT, HASH_CAP_DEFAULT));
        assert!(!should_hash(HASH_CAP_DEFAULT + 1, HASH_CAP_DEFAULT));
    });

    timed_test!(identity_scan_orders_and_isolates_roots_debug, 30, {
        let dir = tmp_dir("scan");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        put(store.as_ref(), 1, 9, &make(1, 11, Some([1; 32]), b"/a"));
        put(store.as_ref(), 1, 2, &make(1, 12, None, b"/b"));
        put(store.as_ref(), 2, 0, &make(1, 13, Some([1; 32]), b"/c"));
        put(
            store.as_ref(),
            1,
            u64::MAX,
            &make(1, 14, Some([2; 32]), b"/d"),
        );

        let mut scan = IdentityScan::new(store.as_ref(), 1, 2);
        let mut seen = Vec::new();
        while let Some((obj, _)) = scan.next_row().unwrap() {
            seen.push(obj);
        }
        assert_eq!(seen, vec![2, 9, u64::MAX]);

        let mut scan2 = IdentityScan::new(store.as_ref(), 2, 1);
        assert_eq!(scan2.next_row().unwrap().unwrap().0, 0);
        assert!(scan2.next_row().unwrap().is_none());
    });

    timed_test!(duplicates_of_groups_same_hash_and_shared_dev, 30, {
        let dir = tmp_dir("dup");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        put(store.as_ref(), 1, 100, &make(5, 1, Some([9; 32]), b"/a"));
        put(
            store.as_ref(),
            1,
            101,
            &make(5, 2, Some([9; 32]), b"/a-copy"),
        );
        put(
            store.as_ref(),
            1,
            102,
            &make(7, 3, Some([9; 32]), b"/other-vol"),
        );
        put(
            store.as_ref(),
            1,
            103,
            &make(5, 4, Some([8; 32]), b"/different"),
        );
        put(store.as_ref(), 1, 104, &make(5, 5, None, b"/unhashed"));

        let dups = duplicates_of(store.as_ref(), 1, 100, 10, 2).unwrap();
        assert_eq!(dups, vec![(101u64, 2u64, b"/a-copy".to_vec())]);

        assert!(
            duplicates_of(store.as_ref(), 1, 100, 0, 2)
                .unwrap()
                .is_empty()
        );
        assert!(
            duplicates_of(store.as_ref(), 1, 104, 10, 2)
                .unwrap()
                .is_empty()
        );
        assert!(
            duplicates_of(store.as_ref(), 1, 999, 10, 2)
                .unwrap()
                .is_empty()
        );

        // hardlink twins: same ino, found via content hash either way
        put(store.as_ref(), 2, 200, &make(5, 6, Some([9; 32]), b"/b"));
        put(
            store.as_ref(),
            2,
            201,
            &make(5, 6, Some([9; 32]), b"/b-link"),
        );
        let dups2 = duplicates_of(store.as_ref(), 2, 200, 10, 16).unwrap();
        assert_eq!(dups2, vec![(201u64, 6u64, b"/b-link".to_vec())]);
    });

    timed_test!(remove_root_sweep_hits_only_that_root, 30, {
        let dir = tmp_dir("sweep");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        put(store.as_ref(), 3, 1, &IdentityRecord::ZERO);
        put(store.as_ref(), 3, 2, &IdentityRecord::ZERO);
        put(store.as_ref(), 4, 1, &IdentityRecord::ZERO);
        identity_remove_root(store.as_ref(), 3).unwrap();
        assert!(identity_get(store.as_ref(), 3, 1).unwrap().is_none());
        assert!(identity_get(store.as_ref(), 3, 2).unwrap().is_none());
        assert!(identity_get(store.as_ref(), 4, 1).unwrap().is_some());
        // idempotent re-run
        identity_remove_root(store.as_ref(), 3).unwrap();
        assert!(identity_get(store.as_ref(), 3, 1).unwrap().is_none());
    });
}
