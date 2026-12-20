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
//! confirmation is the production dedup pipeline shape; head/middle/tail
//! prehashing only pays off when a bulk scanner must avoid full reads,
//! which our upsert already does):
//! - files at or below the configured cap are FULLY hashed at upsert time,
//!   so a stored digest is always a confirmed identity, not a hint;
//! - zero-byte files skip hashing (their content is fully described by
//!   size); oversized files above the full-hash cap get a bounded
//!   head/tail 64 KiB XXH3-128 sample instead of a full read, which is what
//!   lets copies of multi-GB media collapse into one content group;
//! - the sample is a size + prefix/suffix probe (the fclones shape): byte
//!   size is mandatory and the head/tail digest must match, while filename
//!   and text SimHash stay auxiliary signals so a renamed copy still groups;
//! - the raw `io::copy` path is avoided because its 8 KiB intermediate
//!   buffer cannot fill BLAKE3's SIMD lanes; we hash through a
//!   caller-provided scratch buffer (one allocation per apply pass).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use blake3::Hasher;
use ps_engine_state::{EngineStateStore, Result as StateResult, StateError};
use xxhash_rust::xxh3::Xxh3;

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

/// Partial-hash window for oversized files: the first and the last window of
/// this size are sampled (fclones-style prefix/suffix probe). Two copies of a
/// large media file keep distinct physical identities, so size alone is not
/// enough and a full read is not affordable; 2 × 64 KiB is a strong, bounded
/// probe and keeps the false-positive surface far below file-name/size
/// heuristics while costing at most 128 KiB of reads per file.
pub const SAMPLE_WINDOW_BYTES: usize = 64 * 1024;
/// Number of disjoint windows sampled from a large file (head + tail).
pub const SAMPLE_WINDOWS: usize = 2;
/// Version of the sample hash layout and algorithm. A stored sample whose
/// version does not match is recomputed instead of compared across methods.
/// v1 = BLAKE3 over head/middle/tail 128 KiB windows (legacy rows).
/// v2 = XXH3-128 over head/tail 64 KiB windows (current).
pub const SAMPLE_VERSION: u8 = 2;
/// Legacy sample layout still accepted by the record decoder so that an
/// existing index keeps decoding; the indexer recomputes it lazily.
pub const SAMPLE_VERSION_LEGACY: u8 = 1;
/// Oversized files at or below this size are excluded from sampling; the
/// full-hash cap already covers them at the default configuration, and below
/// this bound a full BLAKE3 read is cheap enough to prefer.
pub const SAMPLE_DEDUPE_MIN_BYTES: u64 = 64 * 1024 * 1024;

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
/// Head/tail sample tail presence byte (oversized-file dedupe).
const TAIL_SAMPLE: u8 = 7;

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
    /// Head/middle/tail sample for files above the full-hash cap; None for files
    /// inside the cap (their BLAKE3 digest is authoritative) or when the
    /// sample read failed.
    pub sample: Option<TailSample>,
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
        sample: None,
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
        if let Some(sample) = self.sample {
            out.push(TAIL_SAMPLE);
            out.extend_from_slice(&sample.encode());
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
        let mut sample = None;
        while !rest.is_empty() {
            match rest[0] {
                TAIL_SIMHASH => {
                    if sim_hash.is_some() || rest.len() < 9 {
                        return Err(StateError::Corrupt("identity simhash tail bad".into()));
                    }
                    let mut value = [0u8; 8];
                    value.copy_from_slice(&rest[1..9]);
                    sim_hash = Some(u64::from_le_bytes(value));
                    rest = &rest[9..];
                }
                TAIL_PHOTO => {
                    if photo.is_some() || rest.len() < 1 + PHOTO_TAIL_BYTES {
                        return Err(StateError::Corrupt("identity photo tail truncated".into()));
                    }
                    photo = Some(TailPhoto::decode_legacy(&rest[1..1 + PHOTO_TAIL_BYTES]));
                    rest = &rest[1 + PHOTO_TAIL_BYTES..];
                }
                TAIL_PHOTO2 => {
                    if photo.is_some() || rest.len() < 1 + PHOTO_TAIL_V2_BYTES {
                        return Err(StateError::Corrupt(
                            "identity photo v2 tail truncated".into(),
                        ));
                    }
                    photo = Some(TailPhoto::decode(&rest[1..1 + PHOTO_TAIL_V2_BYTES]));
                    rest = &rest[1 + PHOTO_TAIL_V2_BYTES..];
                }
                TAIL_AUDIO => {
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
                TAIL_VIDEO => {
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
                TAIL_SAMPLE => {
                    if sample.is_some() || rest.len() < 1 + SAMPLE_TAIL_BYTES {
                        return Err(StateError::Corrupt("identity sample tail truncated".into()));
                    }
                    sample = Some(
                        TailSample::decode(&rest[1..1 + SAMPLE_TAIL_BYTES]).ok_or_else(|| {
                            StateError::Corrupt("identity sample tail bad".into())
                        })?,
                    );
                    rest = &rest[1 + SAMPLE_TAIL_BYTES..];
                }
                _ => {
                    return Err(StateError::Corrupt("unknown identity tail".into()));
                }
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
            sample,
        })
    }

    /// Content-group token for this record. The confirmed BLAKE3 digest wins
    /// when present; oversized files that skipped the full read fall back to
    /// the domain-separated sample token. `None` means "no content evidence".
    ///
    /// This token is the b-layer group key: it always carries content
    /// evidence (full digest or `size + XXH3-128(head ‖ tail)`), never a
    /// filename or SimHash alone.
    #[must_use]
    pub fn dedupe_token(&self) -> Option<Hash> {
        match self.hash {
            Some(hash) => Some(hash),
            None => self.sample.as_ref().map(sample_token),
        }
    }
}

/// a-layer candidate signals: identical filename text, identical text
/// SimHash, and identical byte size.
///
/// These three are a cheap screen, never a proof of sameness: two files can
/// share a name, a size and a SimHash while their bytes differ. The b-layer
/// head/tail XXH3-128 digest is the authority. `same_size` is the gate into
/// the b-layer (the fclones shape): files of different sizes can never be the
/// same file, so the digest read is pointless for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CandidateSignals {
    pub same_size: bool,
    pub same_filename: bool,
    pub same_sim_hash: bool,
}

impl CandidateSignals {
    /// All three a-layer elements matched. Still a candidate, not a verdict.
    #[must_use]
    pub const fn triple(&self) -> bool {
        self.same_size && self.same_filename && self.same_sim_hash
    }
}

/// Last path component as raw bytes.
///
/// Identity paths are stored as OS-encoded bytes, so this comparison is
/// byte-exact: Windows case differences stay different names, and a
/// non-UTF-8 name compares without a lossy round-trip.
#[must_use]
pub fn file_name_bytes(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|byte| is_path_separator(*byte)) {
        Some(index) => &path[index + 1..],
        None => path,
    }
}

#[cfg(windows)]
fn is_path_separator(byte: u8) -> bool {
    byte == b'\\' || byte == b'/'
}

#[cfg(not(windows))]
fn is_path_separator(byte: u8) -> bool {
    byte == b'/'
}

/// Computes the a-layer screen for two records. Size comes from the stored
/// sample because a full-hash row has no size field; a full-hash pair never
/// reaches this screen (hash equality is already decisive).
#[must_use]
pub fn candidate_signals(a: &IdentityRecord, b: &IdentityRecord) -> CandidateSignals {
    let same_size = match (a.sample, b.sample) {
        (Some(left), Some(right)) => left.size == right.size,
        _ => false,
    };
    let left_name = file_name_bytes(&a.path);
    let same_filename = !left_name.is_empty() && left_name == file_name_bytes(&b.path);
    let same_sim_hash = match (a.sim_hash, b.sim_hash) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    };
    CandidateSignals {
        same_size,
        same_filename,
        same_sim_hash,
    }
}

/// Whether a record carries any content evidence at all.
#[must_use]
pub fn has_content_evidence(record: &IdentityRecord) -> bool {
    record.hash.is_some() || record.sample.is_some()
}

/// Outcome of the progressive comparison ladder.
///
/// The ladder for files above [`SAMPLE_DEDUPE_MIN_BYTES`]:
///
/// 1. a-layer (cheap): filename text, text SimHash and byte size are screened.
///    Two files of different sizes can never be the same file, so a size
///    mismatch stops here and the b-layer is never consulted.
/// 2. b-layer (authority): head 64 KiB plus tail 64 KiB welled into one
///    XXH3-128 digest per file. Equal size, equal sample layout version and
///    equal digest means the same file.
///
/// Filename and SimHash are recorded signals, never vetoes: a renamed or
/// moved copy of one oversized file must still collapse into one group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupeEvidence {
    /// Both rows carry a confirmed full BLAKE3 digest and they match.
    FullHashEqual,
    /// Both rows carry a confirmed full BLAKE3 digest and they differ.
    FullHashDiffer,
    /// a-layer rejected the pair on byte size; b-layer not consulted.
    SizeMismatch,
    /// b-layer confirmed: equal size, equal layout version, equal digest.
    SampleEqual(CandidateSignals),
    /// b-layer refuted: equal size but layout version or digest differs.
    SampleDiffer(CandidateSignals),
    /// Nothing comparable: missing evidence, or full-hash vs sample-only.
    NoEvidence,
}

impl DedupeEvidence {
    /// Same-file verdict. Only content evidence can reach this.
    #[must_use]
    pub const fn is_same(self) -> bool {
        matches!(self, Self::FullHashEqual | Self::SampleEqual(_))
    }
}

/// Runs the progressive comparison and reports which rung decided.
#[must_use]
pub fn dedupe_evidence(a: &IdentityRecord, b: &IdentityRecord) -> DedupeEvidence {
    match (a.hash, b.hash) {
        (Some(left), Some(right)) => {
            return if left == right {
                DedupeEvidence::FullHashEqual
            } else {
                DedupeEvidence::FullHashDiffer
            };
        }
        (Some(_), None) | (None, Some(_)) => return DedupeEvidence::NoEvidence,
        (None, None) => {}
    }
    let (Some(left), Some(right)) = (a.sample, b.sample) else {
        return DedupeEvidence::NoEvidence;
    };
    let signals = candidate_signals(a, b);
    if !signals.same_size {
        return DedupeEvidence::SizeMismatch;
    }
    if left.version == right.version && left.digest == right.digest {
        DedupeEvidence::SampleEqual(signals)
    } else {
        DedupeEvidence::SampleDiffer(signals)
    }
}

/// Same-file predicate built on [`dedupe_evidence`].
#[must_use]
pub fn same_content(a: &IdentityRecord, b: &IdentityRecord) -> bool {
    dedupe_evidence(a, b).is_same()
}

/// Fixed payload width of the sample tail (version1 + size8 + digest32).
const SAMPLE_TAIL_BYTES: usize = 1 + 8 + 32;

/// Bounded content probe for files above the full-hash cap: byte size plus an
/// XXH3-128 digest over the versioned domain, size, sample window and the
/// head/tail windows (`digest[16..]` is reserved and stays zero). Size travels
/// with the digest because a digest without its size cannot be compared, and
/// the same window content in two differently-sized files must not group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TailSample {
    pub version: u8,
    pub size: u64,
    pub digest: [u8; 32],
}

impl Default for TailSample {
    fn default() -> Self {
        Self {
            version: SAMPLE_VERSION,
            size: 0,
            digest: [0u8; 32],
        }
    }
}

impl TailSample {
    #[must_use]
    pub fn encode(&self) -> [u8; SAMPLE_TAIL_BYTES] {
        let mut out = [0u8; SAMPLE_TAIL_BYTES];
        out[0] = self.version;
        out[1..9].copy_from_slice(&self.size.to_le_bytes());
        out[9..].copy_from_slice(&self.digest);
        out
    }

    /// Decodes the fixed payload. `None` on a wrong width keeps the record
    /// decoder honest instead of panicking on a corrupt row. The legacy v1
    /// layout is the same width, so it decodes too: old index rows stay
    /// readable and the indexer upgrades them when it next re-samples.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != SAMPLE_TAIL_BYTES {
            return None;
        }
        if bytes[0] != SAMPLE_VERSION && bytes[0] != SAMPLE_VERSION_LEGACY {
            return None;
        }
        let mut size = [0u8; 8];
        size.copy_from_slice(&bytes[1..9]);
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&bytes[9..]);
        Some(Self {
            version: bytes[0],
            size: u64::from_le_bytes(size),
            digest,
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

/// Sampling policy: only files above BOTH the fixed floor and the full-hash
/// cap are sampled. Files inside the cap keep BLAKE3 as their authority, and
/// nothing below the floor needs a partial read. `cap == 0` disables every
/// content read (same contract as [`should_hash`]), so sampling is off too;
/// production callers pass a cap already clamped by [`hash_cap_clamped`].
#[must_use]
pub fn should_sample(size: u64, cap: u64) -> bool {
    cap > 0 && size > SAMPLE_DEDUPE_MIN_BYTES && !should_hash(size, cap)
}

/// Domain-separated 32-byte group token for a sampled file. The versioned
/// domain string keeps sample groups disjoint from full-hash groups, and the
/// digest width matches the existing content-group key exactly.
///
/// The domain string is deliberately NOT bumped between sample layouts: the
/// layout version byte already separates v1 and v2 tokens, and keeping the
/// namespace stable means a legacy v1 row still maps to the group key it was
/// originally written under, so the upgrade emits a matching `Leave` delta
/// instead of orphaning the old group entry.
#[must_use]
pub fn sample_token(sample: &TailSample) -> Hash {
    let mut hasher = Hasher::new();
    hasher.update(b"ps-sample-token-v1\0");
    hasher.update(&[sample.version]);
    hasher.update(&sample.size.to_le_bytes());
    hasher.update(&sample.digest);
    *hasher.finalize().as_bytes()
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
    content_hash_reader(File::open(path).map_err(HashError::Open)?, buf)
}

/// Reader seam: production opens the file and hands the handle here. Tests
/// inject failing readers so the IO error branches are reachable without
/// depending on OS-level fault injection.
fn content_hash_reader<R: Read>(mut reader: R, buf: &mut Vec<u8>) -> Result<Hash, HashError> {
    if buf.is_empty() {
        buf.resize(HASH_BUF_LEN, 0);
    }
    let mut hasher = Hasher::new();
    loop {
        let n = reader.read(buf).map_err(HashError::Read)?;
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

/// XXH3-128 over the head and tail windows of a file.
///
/// For files longer than `SAMPLE_WINDOWS × window_bytes` the two windows are
/// disjoint (head and tail) and each is read exactly once, so the cost is
/// bounded at `2 × window_bytes` regardless of file size. Shorter files
/// degrade to one sequential full read, so the sample then covers the whole
/// file. A file that shrinks between stat and read is an error — a short
/// sample must not claim equality from fewer bytes than its recorded size.
pub fn sample_hash_into(
    path: &Path,
    size: u64,
    window_bytes: usize,
    buf: &mut Vec<u8>,
) -> Result<TailSample, HashError> {
    // Zero work never touches the filesystem: a caller may probe a path that
    // vanished between stat and open and still get a well-formed empty sample.
    if window_bytes == 0 || size == 0 {
        return Ok(empty_sample(size, window_bytes));
    }
    sample_hash_reader(
        File::open(path).map_err(HashError::Open)?,
        size,
        window_bytes,
        buf,
    )
}

/// The zero-work layout: a well-formed sample for a vanished file or a zero
/// window, built without touching the filesystem. It intentionally does not
/// reuse the generic [`sample_hash_reader`] seam — constructing a reader just
/// to hit its own early return would monomorphize the whole read path for a
/// branch that never executes.
fn empty_sample(size: u64, window_bytes: usize) -> TailSample {
    let window = u64::try_from(window_bytes).unwrap_or(u64::MAX);
    TailSample {
        version: SAMPLE_VERSION,
        size,
        digest: xxh3_sample_digest(&sample_header(size, window)),
    }
}

/// Versioned XXH3 header shared by both sample layouts, so the streaming and
/// zero-work digests cannot drift apart.
fn sample_header(size: u64, window: u64) -> Xxh3 {
    let mut hasher = Xxh3::new();
    hasher.update(b"ps-sample-v2\0");
    hasher.update(&[SAMPLE_VERSION]);
    hasher.update(&size.to_le_bytes());
    hasher.update(&window.to_le_bytes());
    hasher
}

/// Reader seam for [`sample_hash_into`]; see `content_hash_reader`.
fn sample_hash_reader<R: Read + Seek>(
    mut reader: R,
    size: u64,
    window_bytes: usize,
    buf: &mut Vec<u8>,
) -> Result<TailSample, HashError> {
    let window = u64::try_from(window_bytes).unwrap_or(u64::MAX);
    let mut sample = TailSample {
        version: SAMPLE_VERSION,
        size,
        digest: [0u8; 32],
    };
    let mut hasher = sample_header(size, window);
    if window == 0 || size == 0 {
        sample.digest = xxh3_sample_digest(&hasher);
        return Ok(sample);
    }
    if buf.is_empty() {
        buf.resize(HASH_BUF_LEN, 0);
    }
    let covered = window.saturating_mul(u64::try_from(SAMPLE_WINDOWS).unwrap_or(u64::MAX));
    if size <= covered {
        // Shorter than two disjoint windows: one sequential read covers the
        // whole file exactly once, and no seek or overlap is needed.
        hash_exact_chunks(&mut reader, size, buf, |chunk| hasher.update(chunk))?;
    } else {
        hash_exact_chunks(&mut reader, window, buf, |chunk| hasher.update(chunk))?;
        // size > 2 × window guarantees `size - window > window`, so the head
        // and tail windows are disjoint and both stay inside the file.
        reader
            .seek(SeekFrom::Start(size - window))
            .map_err(HashError::Read)?;
        hash_exact_chunks(&mut reader, window, buf, |chunk| hasher.update(chunk))?;
    }
    sample.digest = xxh3_sample_digest(&hasher);
    Ok(sample)
}

/// Packs the 128-bit XXH3 result into the fixed 32-byte digest slot. The upper
/// half is reserved and stays zero; the sample token is domain-separated, so a
/// zero tail cannot collide with a full BLAKE3 digest.
fn xxh3_sample_digest(hasher: &Xxh3) -> [u8; 32] {
    let mut digest = [0u8; 32];
    digest[..16].copy_from_slice(&hasher.digest128().to_le_bytes());
    digest
}

/// Streams exactly `remaining` bytes through `update`, reading via `buf`.
fn hash_exact_chunks<R: Read>(
    reader: &mut R,
    mut remaining: u64,
    buf: &mut [u8],
    mut update: impl FnMut(&[u8]),
) -> Result<(), HashError> {
    debug_assert!(!buf.is_empty(), "scratch buffer is sized by the caller");
    while remaining > 0 {
        // `min` bounds the value by `buf.len()`, so the conversion is exact.
        let scratch = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        let want = usize::try_from(remaining.min(scratch)).unwrap_or(buf.len());
        let n = reader.read(&mut buf[..want]).map_err(HashError::Read)?;
        if n == 0 {
            return Err(HashError::Read(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "file shrank while sampling",
            )));
        }
        update(&buf[..n]);
        remaining -= u64::try_from(n).unwrap_or(remaining);
    }
    Ok(())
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

/// Bounds covering the identity rows of every root (`[b'x', b'y')`).
pub fn identity_scan_bounds() -> (Vec<u8>, Vec<u8>) {
    (vec![IDENTITY_PREFIX], vec![IDENTITY_PREFIX + 1])
}

/// Splits an identity-plane key (`root u64_be + object u64_be`) back into its
/// parts. Returns `None` for any key that is not exactly one identity row.
#[must_use]
pub fn identity_key_parts(key: &[u8]) -> Option<(u64, u64)> {
    if key.len() != 17 || key[0] != IDENTITY_PREFIX {
        return None;
    }
    let root = u64::from_be_bytes(key[1..9].try_into().ok()?);
    let object = u64::from_be_bytes(key[9..17].try_into().ok()?);
    Some((root, object))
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

/// OS path projection stored in an identity record. The bytes came from
/// `OsStr::as_encoded_bytes` at write time, so decoding them back is the
/// documented round-trip and preserves non-UTF-8 Windows/Unix names.
pub fn identity_path(record: &IdentityRecord) -> &Path {
    // SAFETY: identity rows store `OsStr::as_encoded_bytes` verbatim; the
    // inverse conversion requires exactly that provenance, which every
    // writer in this crate upholds.
    Path::new(unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(&record.path) })
}

/// Cursor-row prefix for the oversized-file sample backfill:
/// `b'S' + u64_be(root_id)` -> [`SampleBackfillCursor`]. `b'S'` sits outside
/// every other plane prefix (`o`, `r`, `c`, `h`, `D`, `f`, `n`, `x`).
pub const SAMPLE_BACKFILL_PREFIX: u8 = b'S';

/// Durable progress of the legacy-row sample backfill. `next_object_id` is
/// the first id not yet examined; `done` latches after a full ascending
/// sweep so a settled index never re-reads the whole identity plane on every
/// maintenance tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SampleBackfillCursor {
    pub next_object_id: u64,
    pub done: bool,
}

/// Fixed 9-byte payload shared by every backfill cursor: u64 next id plus
/// one done byte.
fn encode_backfill_cursor(next_object_id: u64, done: bool) -> [u8; 9] {
    let mut out = [0u8; 9];
    out[..8].copy_from_slice(&next_object_id.to_be_bytes());
    out[8] = u8::from(done);
    out
}

/// `None` on a wrong width or a non-boolean flag byte: a corrupt cursor
/// restarts the sweep instead of decoding into a surprising position.
fn decode_backfill_cursor(bytes: &[u8]) -> Option<(u64, bool)> {
    let payload: [u8; 9] = bytes.try_into().ok()?;
    let done = match payload[8] {
        0 => false,
        1 => true,
        _ => return None,
    };
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&payload[..8]);
    Some((u64::from_be_bytes(raw), done))
}

impl SampleBackfillCursor {
    /// Fixed payload: u64 next id + one done byte.
    #[must_use]
    pub fn encode(&self) -> [u8; 9] {
        encode_backfill_cursor(self.next_object_id, self.done)
    }

    /// `None` on a wrong width or a non-boolean flag byte: a corrupt cursor
    /// restarts the sweep instead of decoding into a surprising position.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        decode_backfill_cursor(bytes).map(|(next_object_id, done)| Self {
            next_object_id,
            done,
        })
    }
}

pub fn sample_backfill_key(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(SAMPLE_BACKFILL_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key
}

pub fn sample_backfill_get(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<SampleBackfillCursor>> {
    match store.get(&sample_backfill_key(root_id))? {
        Some(bytes) => Ok(SampleBackfillCursor::decode(&bytes)),
        None => Ok(None),
    }
}

/// Cursor-row prefix for the content-fingerprint backfill:
/// `b'K' + u64_be(root_id)` -> [`SimHashBackfillCursor`]. `b'K'` is outside
/// every other plane prefix (`x`, `o`, `r`, `c`, `h`, `D`, `f`, `n`, `S`,
/// `H`, `R`, `C`, `G`), so this is a purely additive key: no existing reader
/// sees it.
pub const SIMHASH_BACKFILL_PREFIX: u8 = b'K';

/// Durable progress of the SimHash re-fingerprint sweep. Changing the
/// fingerprint normalization necessarily changes every stored digest; this
/// cursor walks the identity plane once, recomputes from the TextStore body,
/// and latches `done` so a settled index never re-reads the whole plane on
/// every maintenance tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SimHashBackfillCursor {
    pub next_object_id: u64,
    pub done: bool,
}

impl SimHashBackfillCursor {
    /// Fixed payload: u64 next id + one done byte.
    #[must_use]
    pub fn encode(&self) -> [u8; 9] {
        encode_backfill_cursor(self.next_object_id, self.done)
    }

    /// `None` on a wrong width or a non-boolean flag byte: a corrupt cursor
    /// restarts the sweep instead of decoding into a surprising position.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        decode_backfill_cursor(bytes).map(|(next_object_id, done)| Self {
            next_object_id,
            done,
        })
    }
}

pub fn simhash_backfill_key(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(SIMHASH_BACKFILL_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key
}

pub fn simhash_backfill_get(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<SimHashBackfillCursor>> {
    match store.get(&simhash_backfill_key(root_id))? {
        Some(bytes) => Ok(SimHashBackfillCursor::decode(&bytes)),
        None => Ok(None),
    }
}

/// Cursor-row prefix for the heavy-lane backfill: `b'H' + u64_be(root)` ->
/// [`HeavyBackfillCursor`]. `b'H'` sorts above the `b'D'` completion markers
/// and below `b'R'` re-analysis rows, so it lands outside every other scan
/// range and is a purely additive key: no existing reader sees it.
pub const HEAVY_BACKFILL_PREFIX: u8 = b'H';

/// Durable progress of the heavy-lane backfill. Some objects never got a
/// `b'h'` pending row: rows written by a build that predates the lane, and
/// rows skipped by `diff_against_state` because their bytes never changed.
/// This cursor walks the identity plane once and arms pending rows for the
/// photo/video objects it finds, so "heavy: 0 jobs" on a mature index is a
/// real answer instead of an unobserved backlog.
///
/// `next_object_id` is the first id not yet examined; `done` latches after a
/// full ascending sweep so a settled index never re-reads the plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeavyBackfillCursor {
    pub next_object_id: u64,
    pub done: bool,
}

impl HeavyBackfillCursor {
    /// Fixed payload: u64 next id + one done byte.
    #[must_use]
    pub fn encode(&self) -> [u8; 9] {
        encode_backfill_cursor(self.next_object_id, self.done)
    }

    /// `None` on a wrong width or a non-boolean flag byte: a corrupt cursor
    /// restarts the sweep instead of decoding into a surprising position.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        decode_backfill_cursor(bytes).map(|(next_object_id, done)| Self {
            next_object_id,
            done,
        })
    }
}

pub fn heavy_backfill_key(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(HEAVY_BACKFILL_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key
}

pub fn heavy_backfill_get(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<HeavyBackfillCursor>> {
    match store.get(&heavy_backfill_key(root_id))? {
        Some(bytes) => Ok(HeavyBackfillCursor::decode(&bytes)),
        None => Ok(None),
    }
}

/// Cursor-row prefix for the video-cover self-heal sweep:
/// `b'V' + u64_be(root)` -> [`VideoCoverBackfillCursor`]. `b'V'` is outside
/// every existing plane prefix, so this is a purely additive key.
pub const VIDEO_COVER_BACKFILL_PREFIX: u8 = b'V';

/// Durable progress of the cover self-heal sweep.
///
/// Unlike the one-shot backfills this cursor never latches `done` forever:
/// ffmpeg may be installed after a library was indexed, and a transient
/// extraction failure deserves a later retry. `done_at_ms == 0` means a
/// sweep is in progress from `next_object_id`; a non-zero value records when
/// the last sweep finished, and the lane starts a new one only after its
/// re-sweep interval has elapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoCoverBackfillCursor {
    pub next_object_id: u64,
    pub done_at_ms: u64,
}

impl VideoCoverBackfillCursor {
    /// Fixed payload: u64 next id + u64 sweep-completed wall clock.
    #[must_use]
    pub fn encode(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&self.next_object_id.to_be_bytes());
        out[8..].copy_from_slice(&self.done_at_ms.to_be_bytes());
        out
    }

    /// `None` on a wrong width; a corrupt cursor restarts the sweep at 0.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let raw: [u8; 16] = bytes.try_into().ok()?;
        Some(Self {
            next_object_id: u64::from_be_bytes(raw[..8].try_into().ok()?),
            done_at_ms: u64::from_be_bytes(raw[8..].try_into().ok()?),
        })
    }
}

pub fn video_cover_backfill_key(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(VIDEO_COVER_BACKFILL_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key
}

pub fn video_cover_backfill_get(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<VideoCoverBackfillCursor>> {
    match store.get(&video_cover_backfill_key(root_id))? {
        Some(bytes) => Ok(VideoCoverBackfillCursor::decode(&bytes)),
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
        Self::starting_at(store, root_id, 0, chunk)
    }

    /// Scan beginning at `first_object_id` (inclusive). The sample backfill
    /// resumes from its durable cursor through this constructor.
    pub fn starting_at(
        store: &'a dyn EngineStateStore,
        root_id: u64,
        first_object_id: u64,
        chunk: usize,
    ) -> Self {
        // A zero chunk would make `scan_range` return an empty page, which the
        // scan would read as "exhausted" and silently skip real rows.
        let chunk = chunk.max(1);
        Self {
            store,
            end: identity_prefix_end(root_id),
            cursor: identity_key(root_id, first_object_id),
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
/// content-only matching.
///
/// Every candidate pair runs the progressive ladder in [`dedupe_evidence`]:
/// the a-layer metadata screen rejects size mismatches without consulting the
/// b-layer, and only the b-layer (full BLAKE3 digest, or the oversized
/// `size + version + XXH3-128(head ‖ tail)` sample) can declare two rows the
/// same file. Filename and SimHash never decide on their own.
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
    let Some(mine) = identity_get(store, root_id, object_id)? else {
        return Ok(Vec::new());
    };
    if !has_content_evidence(&mine) {
        return Ok(Vec::new());
    }
    let mine_dev = mine.dev;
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
        if has_content_evidence(&rec) && same_content(&mine, &rec) {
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
            sample: None,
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
            sample: None,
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
                sample: None,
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
            sample: None,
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
            sample: None,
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
                sample: None,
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
                    sample: None,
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
            sample: None,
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

    fn sampled(path: &[u8], size: u64, digest: [u8; 32]) -> IdentityRecord {
        IdentityRecord {
            sample: Some(TailSample {
                version: SAMPLE_VERSION,
                size,
                digest,
            }),
            ..make(5, 0, None, path)
        }
    }

    timed_test!(tail_sample_codec_roundtrip_and_rejections, 30, {
        let sample = TailSample {
            version: SAMPLE_VERSION,
            size: u64::MAX,
            digest: [0xAB; 32],
        };
        let bytes = sample.encode();
        assert_eq!(bytes.len(), SAMPLE_TAIL_BYTES);
        assert_eq!(TailSample::decode(&bytes), Some(sample));

        let default = TailSample::default();
        assert_eq!(default.version, SAMPLE_VERSION);
        assert_eq!(default.size, 0);
        assert_eq!(default.digest, [0u8; 32]);

        // width -1 / +1 and an empty slice are rejected, not panicked on.
        for len in [0usize, SAMPLE_TAIL_BYTES - 1] {
            assert_eq!(TailSample::decode(&bytes[..len]), None);
        }
        let mut oversized = [0u8; SAMPLE_TAIL_BYTES + 1];
        oversized[..SAMPLE_TAIL_BYTES].copy_from_slice(&bytes);
        assert_eq!(TailSample::decode(&oversized), None);
        assert_eq!(
            TailSample::decode(&[0u8; SAMPLE_TAIL_BYTES]),
            None,
            "version 0 is not a valid sample layout"
        );
        // The legacy v1 layout is the same width and must stay decodable so an
        // existing index keeps loading; it is upgraded lazily by the indexer.
        let mut legacy = bytes;
        legacy[0] = SAMPLE_VERSION_LEGACY;
        let decoded_legacy = TailSample::decode(&legacy).expect("v1 rows stay readable");
        assert_eq!(decoded_legacy.version, SAMPLE_VERSION_LEGACY);
        assert_eq!(decoded_legacy.size, u64::MAX);
        assert_eq!(decoded_legacy.digest, [0xAB; 32]);
        assert_ne!(
            sample_token(&decoded_legacy),
            sample_token(&sample),
            "a v1 token must never collide with a v2 token"
        );
        let unknown_version = SAMPLE_VERSION.wrapping_add(1);
        assert!(unknown_version != SAMPLE_VERSION_LEGACY);
        let mut wrong_version = bytes;
        wrong_version[0] = unknown_version;
        assert_eq!(TailSample::decode(&wrong_version), None);
    });

    timed_test!(
        record_with_sample_tail_roundtrips_and_legacy_decodes_none,
        30,
        {
            let rec = IdentityRecord {
                sample: Some(TailSample {
                    version: SAMPLE_VERSION,
                    size: 8 * 1024 * 1024 * 1024,
                    digest: [4u8; 32],
                }),
                ..make(3, 7, None, b"big.mkv")
            };
            let bytes = rec.encode();
            // 16 dev/ino + 1 flags + 2 path length + 7 path + 1 tail marker + 41 payload
            assert_eq!(bytes.len(), 16 + 1 + 2 + 7 + 1 + SAMPLE_TAIL_BYTES);
            assert_eq!(IdentityRecord::decode(&bytes).unwrap(), rec);

            let legacy = IdentityRecord::decode(&make(3, 7, None, b"big.mkv").encode()).unwrap();
            assert_eq!(legacy.sample, None, "pre-sample rows decode as no sample");

            // A v1 sample row must still decode so an existing index loads.
            let mut v1 = rec.encode();
            v1[16 + 1 + 2 + 7 + 1] = SAMPLE_VERSION_LEGACY;
            let v1_rec = IdentityRecord::decode(&v1).unwrap();
            assert_eq!(
                v1_rec.sample.map(|s| s.version),
                Some(SAMPLE_VERSION_LEGACY)
            );

            // truncated tail
            let mut short = rec.encode();
            short.pop();
            assert!(IdentityRecord::decode(&short).is_err());
            // duplicate tail must be rejected rather than silently overwriting.
            let mut duplicate = rec.encode();
            duplicate.push(TAIL_SAMPLE);
            duplicate.extend_from_slice(&rec.sample.unwrap().encode());
            assert!(IdentityRecord::decode(&duplicate).is_err());
        }
    );

    timed_test!(dedupe_token_prefers_hash_then_sample, 30, {
        let mut with_both = sampled(b"both", 1, [0x11; 32]);
        with_both.hash = Some([0x22; 32]);
        assert_eq!(with_both.dedupe_token(), Some([0x22; 32]));

        let only_sample = sampled(b"sample", 1, [0x33; 32]);
        let expected = sample_token(only_sample.sample.as_ref().unwrap());
        assert_eq!(only_sample.dedupe_token(), Some(expected));

        assert_eq!(make(1, 1, None, b"nothing").dedupe_token(), None);

        // The same 32 bytes used as a full digest and as a sample digest must
        // not collide: the sample token is domain-separated.
        let plain = make(1, 1, Some([0x44; 32]), b"plain");
        let same_bytes = sampled(b"plain", 1, [0x44; 32]);
        assert_ne!(plain.dedupe_token(), same_bytes.dedupe_token());
    });

    timed_test!(duplicates_of_groups_oversized_sample_copies, 30, {
        let dir = tmp_dir("dup-sample");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        put(
            store.as_ref(),
            1,
            100,
            &sampled(b"/movie.mkv", 5_000_000_000, [0x55; 32]),
        );
        put(
            store.as_ref(),
            1,
            101,
            &sampled(b"/copy.mkv", 5_000_000_000, [0x55; 32]),
        );
        put(
            store.as_ref(),
            1,
            102,
            &sampled(b"/other.mkv", 5_000_000_000, [0x56; 32]),
        );
        let mut other_volume = sampled(b"/same-size-diff-volume.mkv", 5_000_000_000, [0x55; 32]);
        other_volume.dev = 7;
        put(store.as_ref(), 1, 103, &other_volume);

        let dups = duplicates_of(store.as_ref(), 1, 100, 10, 2).unwrap();
        assert_eq!(dups, vec![(101u64, 0u64, b"/copy.mkv".to_vec())]);
        assert!(
            duplicates_of(store.as_ref(), 1, 103, 10, 2)
                .unwrap()
                .is_empty()
        );
    });

    timed_test!(file_name_bytes_uses_os_separators_only, 30, {
        assert_eq!(file_name_bytes(b""), b"");
        assert_eq!(file_name_bytes(b"name.txt"), b"name.txt");
        assert_eq!(file_name_bytes(b"a/b/name.txt"), b"name.txt");
        assert_eq!(
            file_name_bytes(b"a/b/"),
            b"",
            "trailing separator yields an empty name"
        );
        assert_eq!(
            file_name_bytes(b"a/\xFF\x01"),
            b"\xFF\x01",
            "non-UTF-8 names compare as bytes"
        );
        #[cfg(windows)]
        assert_eq!(file_name_bytes(b"C:\\dir\\name.txt"), b"name.txt");
        #[cfg(not(windows))]
        assert_eq!(
            file_name_bytes(b"C:\\dir\\name.txt"),
            b"C:\\dir\\name.txt",
            "backslash is an ordinary byte off Windows"
        );
    });

    timed_test!(candidate_signals_screen_each_element, 30, {
        let mut a = sampled(b"/x/movie.mkv", 64, [0x01; 32]);
        a.sim_hash = Some(0x1234);
        let mut b = sampled(b"/y/movie.mkv", 64, [0x01; 32]);
        b.sim_hash = Some(0x1234);
        let full = candidate_signals(&a, &b);
        assert!(full.same_size && full.same_filename && full.same_sim_hash && full.triple());

        let mut bigger = b.clone();
        bigger.sample = Some(TailSample {
            version: SAMPLE_VERSION,
            size: 65,
            digest: [0x01; 32],
        });
        let sized = candidate_signals(&a, &bigger);
        assert!(!sized.same_size && sized.same_filename && sized.same_sim_hash);
        assert!(!sized.triple());

        let mut renamed = b.clone();
        renamed.path = b"/y/other.mkv".to_vec();
        let named = candidate_signals(&a, &renamed);
        assert!(named.same_size && !named.same_filename && named.same_sim_hash);
        assert!(!named.triple());

        let mut no_sim = b;
        no_sim.sim_hash = None;
        let simmed = candidate_signals(&a, &no_sim);
        assert!(simmed.same_size && simmed.same_filename && !simmed.same_sim_hash);
        assert!(!simmed.triple());

        // A full-hash row has no size field, so the a-layer cannot gate it;
        // hash equality is already decisive there.
        let hashed = make(5, 0, Some([0x01; 32]), b"/x/movie.mkv");
        assert!(!candidate_signals(&a, &hashed).same_size);
    });

    timed_test!(dedupe_evidence_full_hash_rungs, 30, {
        let a = make(5, 1, Some([0x10; 32]), b"/a");
        let b = make(5, 2, Some([0x10; 32]), b"/b");
        assert_eq!(dedupe_evidence(&a, &b), DedupeEvidence::FullHashEqual);
        assert!(same_content(&a, &b));
        assert!(dedupe_evidence(&a, &b).is_same());

        let c = make(5, 3, Some([0x11; 32]), b"/c");
        assert_eq!(dedupe_evidence(&a, &c), DedupeEvidence::FullHashDiffer);
        assert!(!same_content(&a, &c));

        // Full digest vs sample-only: different evidence kinds are never one identity.
        let s = sampled(b"/s", 64, [0x10; 32]);
        assert_eq!(dedupe_evidence(&a, &s), DedupeEvidence::NoEvidence);
        assert!(!same_content(&a, &s));
        assert!(has_content_evidence(&a));
        assert!(has_content_evidence(&s));

        let empty = make(5, 4, None, b"/e");
        assert!(!has_content_evidence(&empty));
        assert_eq!(dedupe_evidence(&empty, &empty), DedupeEvidence::NoEvidence);
        assert!(!same_content(&empty, &empty));
    });

    timed_test!(dedupe_evidence_oversized_ladder, 30, {
        let mut mine = sampled(b"/lib/movie.mkv", 5_000_000_000, [0x55; 32]);
        mine.sim_hash = Some(7);
        let mut twin = sampled(b"/backup/movie.mkv", 5_000_000_000, [0x55; 32]);
        twin.sim_hash = Some(7);

        let triple = CandidateSignals {
            same_size: true,
            same_filename: true,
            same_sim_hash: true,
        };
        assert_eq!(
            dedupe_evidence(&mine, &twin),
            DedupeEvidence::SampleEqual(triple)
        );
        assert!(same_content(&mine, &twin));

        // A renamed copy still groups: name and SimHash never veto content.
        let renamed = sampled(b"/backup/renamed.mkv", 5_000_000_000, [0x55; 32]);
        let renamed_evidence = dedupe_evidence(&mine, &renamed);
        assert!(renamed_evidence.is_same());
        assert_eq!(
            renamed_evidence,
            DedupeEvidence::SampleEqual(CandidateSignals {
                same_size: true,
                same_filename: false,
                same_sim_hash: false,
            })
        );

        // Same name, same size, same SimHash, different tail bytes: the
        // triple match is only a screen, so this must NOT merge.
        let mut impostor = sampled(b"/lib/movie.mkv", 5_000_000_000, [0x56; 32]);
        impostor.sim_hash = Some(7);
        assert!(candidate_signals(&mine, &impostor).triple());
        assert_eq!(
            dedupe_evidence(&mine, &impostor),
            DedupeEvidence::SampleDiffer(triple)
        );
        assert!(!same_content(&mine, &impostor));

        // Boundary: one byte of size difference stops at the a-layer.
        let shorter = sampled(b"/lib/movie.mkv", 4_999_999_999, [0x55; 32]);
        assert_eq!(
            dedupe_evidence(&mine, &shorter),
            DedupeEvidence::SizeMismatch
        );
        assert!(!same_content(&mine, &shorter));

        // A v1 and a v2 digest were computed over different layouts and are
        // therefore incomparable; the lazy rescan upgrades v1 rows instead of
        // pretending they match.
        let mut legacy = twin;
        legacy.sample = Some(TailSample {
            version: SAMPLE_VERSION_LEGACY,
            size: 5_000_000_000,
            digest: [0x55; 32],
        });
        assert_eq!(
            dedupe_evidence(&mine, &legacy),
            DedupeEvidence::SampleDiffer(triple)
        );
        assert!(!same_content(&mine, &legacy));
    });

    timed_test!(duplicates_of_requires_content_proof_for_triple_match, 30, {
        let dir = tmp_dir("dup-triple");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        let mut mine = sampled(b"/lib/same.mkv", 5_000_000_000, [0x55; 32]);
        mine.sim_hash = Some(9);
        let mut impostor = sampled(b"/copy/same.mkv", 5_000_000_000, [0x56; 32]);
        impostor.sim_hash = Some(9);
        let mut renamed = sampled(b"/copy/renamed.mkv", 5_000_000_000, [0x55; 32]);
        renamed.sim_hash = Some(9);
        put(store.as_ref(), 1, 100, &mine);
        put(store.as_ref(), 1, 101, &impostor);
        put(store.as_ref(), 1, 102, &renamed);
        put(store.as_ref(), 1, 103, &make(5, 5, None, b"/copy/same.mkv"));

        let dups = duplicates_of(store.as_ref(), 1, 100, 10, 2).unwrap();
        assert_eq!(
            dups,
            vec![(102u64, 0u64, b"/copy/renamed.mkv".to_vec())],
            "name + size + SimHash is a screen; the head/tail digest decides"
        );
    });

    timed_test!(sample_hash_into_probes_head_and_tail_only, 30, {
        let dir = tmp_dir("sample-windows");
        let path = dir.join("media.bin");
        let window = 64usize;
        let size = window * SAMPLE_WINDOWS + 100; // > 2 windows, so seek path
        std::fs::write(&path, vec![7u8; size]).unwrap();

        let base = sample_hash_into(&path, size as u64, window, &mut Vec::new()).unwrap();
        assert_eq!(base.size, size as u64);
        assert_eq!(base.version, SAMPLE_VERSION);
        // XXH3-128 occupies the first 16 bytes; the reserved upper half stays
        // zero so the fixed 32-byte slot is deterministic.
        assert_eq!(&base.digest[16..], &[0u8; 16]);

        // Head and tail are the probe: any byte inside either window changes it.
        for offset in [0usize, window - 1, size - window, size - 1] {
            let mut bytes = vec![7u8; size];
            bytes[offset] = 8;
            std::fs::write(&path, &bytes).unwrap();
            let changed = sample_hash_into(&path, size as u64, window, &mut Vec::new()).unwrap();
            assert_ne!(
                changed.digest, base.digest,
                "byte {offset} is inside a sampled window and must change the digest"
            );
        }

        // The middle is intentionally out of scope: large media that differs
        // only in the middle still groups (the user-approved fclones shape).
        for offset in [window, size / 2, size - window - 1] {
            let mut bytes = vec![7u8; size];
            bytes[offset] = 9;
            std::fs::write(&path, &bytes).unwrap();
            let unchanged = sample_hash_into(&path, size as u64, window, &mut Vec::new()).unwrap();
            assert_eq!(
                unchanged.digest, base.digest,
                "byte {offset} is outside head/tail and must not affect the digest"
            );
        }

        // Rewriting the same content reproduces the digest exactly.
        std::fs::write(&path, vec![7u8; size]).unwrap();
        let again = sample_hash_into(&path, size as u64, window, &mut Vec::new()).unwrap();
        assert_eq!(again.digest, base.digest);

        // Domain separation still includes the size: equal windows in a
        // different-sized file must not produce the same sample.
        std::fs::write(&path, vec![7u8; size + 1]).unwrap();
        let bigger = sample_hash_into(&path, (size + 1) as u64, window, &mut Vec::new()).unwrap();
        assert_ne!(bigger.digest, base.digest);
    });

    timed_test!(sample_hash_into_short_file_covers_whole_file, 30, {
        let dir = tmp_dir("sample-short");
        let path = dir.join("short.bin");
        let window = 64usize;
        let size = window * SAMPLE_WINDOWS;
        std::fs::write(&path, vec![1u8; size]).unwrap();
        let base = sample_hash_into(&path, size as u64, window, &mut Vec::new()).unwrap();

        let mut bytes = vec![1u8; size];
        bytes[size - 1] = 2;
        std::fs::write(&path, &bytes).unwrap();
        let changed = sample_hash_into(&path, size as u64, window, &mut Vec::new()).unwrap();
        assert_ne!(changed.digest, base.digest);

        // boundary-1 / boundary / boundary+1 all sample successfully and keep
        // the declared size in the record.
        for edge in [window - 1, window, window + 1, size - 1, size, size + 1] {
            std::fs::write(&path, vec![0u8; edge]).unwrap();
            let sample = sample_hash_into(&path, edge as u64, window, &mut Vec::new()).unwrap();
            assert_eq!(sample.size, edge as u64);
        }
    });

    timed_test!(sample_hash_into_zero_and_shrink_edges, 30, {
        let dir = tmp_dir("sample-edges");
        let missing = dir.join("missing.bin");
        // size 0 and window 0 short-circuit before opening the file.
        let zero = sample_hash_into(&missing, 0, 128, &mut Vec::new()).unwrap();
        assert_eq!(zero.size, 0);
        let zero_window = sample_hash_into(&missing, 10, 0, &mut Vec::new()).unwrap();
        assert_eq!(zero_window.size, 10);

        let path = dir.join("shrinking.bin");
        std::fs::write(&path, vec![3u8; 100]).unwrap();
        let err = sample_hash_into(&path, 200, 32, &mut Vec::new()).unwrap_err();
        match err {
            HashError::Read(e) => assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof),
            HashError::Open(e) => panic!("unexpected open error: {e}"),
        }
        assert!(matches!(
            sample_hash_into(&path, 200, 32, &mut Vec::new()),
            Err(HashError::Read(_))
        ));
    });

    timed_test!(should_sample_policy_edges, 30, {
        assert!(!should_sample(0, HASH_CAP_DEFAULT));
        assert!(!should_sample(SAMPLE_DEDUPE_MIN_BYTES, HASH_CAP_DEFAULT));
        assert!(should_sample(SAMPLE_DEDUPE_MIN_BYTES + 1, HASH_CAP_DEFAULT));
        // Inside the configured cap the full digest wins, however large the floor.
        assert!(!should_sample(SAMPLE_DEDUPE_MIN_BYTES + 1, HASH_CAP_MAX));
        // Above the cap, sampling takes over even with the smallest cap.
        assert!(should_sample(SAMPLE_DEDUPE_MIN_BYTES + 1, HASH_CAP_MIN));
        assert!(!should_sample(SAMPLE_DEDUPE_MIN_BYTES - 1, HASH_CAP_MIN));
        assert!(should_sample(HASH_CAP_MAX + 1, HASH_CAP_MAX));
        // A zero cap disables content reads entirely, sampling included.
        assert!(!should_sample(SAMPLE_DEDUPE_MIN_BYTES + 1, 0));
        assert!(!should_sample(u64::MAX, 0));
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

    fn push_tail(out: &mut Vec<u8>, tag: u8, payload: &[u8]) {
        out.push(tag);
        out.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(payload);
    }

    timed_test!(identity_decode_rejects_every_truncated_tail, 30, {
        let base = make(1, 2, None, b"x").encode();
        assert_eq!(base.len(), 20);

        // Declared path length exceeds the bytes that follow it.
        let mut path_trunc = base[..19].to_vec();
        path_trunc[17] = 5;
        path_trunc[18] = 0;
        assert!(IdentityRecord::decode(&path_trunc).is_err());

        // Hash flag set but fewer than 32 digest bytes remain.
        let mut hash_trunc = base.clone();
        hash_trunc[16] |= FLAG_HASH;
        assert!(IdentityRecord::decode(&hash_trunc).is_err());

        let mut sim_short = base.clone();
        sim_short.push(TAIL_SIMHASH);
        assert!(IdentityRecord::decode(&sim_short).is_err());
        let mut sim_dup = base.clone();
        sim_dup.push(TAIL_SIMHASH);
        sim_dup.extend_from_slice(&0u64.to_le_bytes());
        sim_dup.push(TAIL_SIMHASH);
        sim_dup.extend_from_slice(&1u64.to_le_bytes());
        assert!(IdentityRecord::decode(&sim_dup).is_err());

        let mut photo_short = base.clone();
        photo_short.push(TAIL_PHOTO);
        assert!(IdentityRecord::decode(&photo_short).is_err());
        let mut photo_dup = base.clone();
        photo_dup.push(TAIL_PHOTO);
        photo_dup.extend_from_slice(&[0u8; PHOTO_TAIL_BYTES]);
        photo_dup.push(TAIL_PHOTO);
        photo_dup.extend_from_slice(&[0u8; PHOTO_TAIL_BYTES]);
        assert!(IdentityRecord::decode(&photo_dup).is_err());

        let mut photo2_short = base.clone();
        photo2_short.push(TAIL_PHOTO2);
        assert!(IdentityRecord::decode(&photo2_short).is_err());

        let mut audio_missing_len = base.clone();
        audio_missing_len.push(TAIL_AUDIO);
        assert!(IdentityRecord::decode(&audio_missing_len).is_err());
        let mut audio_trunc = base.clone();
        audio_trunc.push(TAIL_AUDIO);
        audio_trunc.extend_from_slice(&10u16.to_le_bytes());
        audio_trunc.extend_from_slice(&[0u8; 3]);
        assert!(IdentityRecord::decode(&audio_trunc).is_err());
        let audio = TailAudio::default().encode();
        let mut audio_dup = base.clone();
        push_tail(&mut audio_dup, TAIL_AUDIO, &audio);
        push_tail(&mut audio_dup, TAIL_AUDIO, &audio);
        assert!(IdentityRecord::decode(&audio_dup).is_err());

        let mut video_missing_len = base.clone();
        video_missing_len.push(TAIL_VIDEO);
        assert!(IdentityRecord::decode(&video_missing_len).is_err());
        let mut video_trunc = base.clone();
        video_trunc.push(TAIL_VIDEO);
        video_trunc.extend_from_slice(&40u16.to_le_bytes());
        video_trunc.extend_from_slice(&[0u8; 3]);
        assert!(IdentityRecord::decode(&video_trunc).is_err());
        let video = TailVideo::default().encode();
        let mut video_dup = base.clone();
        push_tail(&mut video_dup, TAIL_VIDEO, &video);
        push_tail(&mut video_dup, TAIL_VIDEO, &video);
        assert!(IdentityRecord::decode(&video_dup).is_err());

        let mut sample_short = base.clone();
        sample_short.push(TAIL_SAMPLE);
        assert!(IdentityRecord::decode(&sample_short).is_err());
        // A full-width payload with version 0 fails TailSample::decode.
        let mut sample_bad = base.clone();
        sample_bad.push(TAIL_SAMPLE);
        sample_bad.extend_from_slice(&[0u8; SAMPLE_TAIL_BYTES]);
        assert!(IdentityRecord::decode(&sample_bad).is_err());

        let mut unknown = base;
        unknown.push(0xFE);
        assert!(IdentityRecord::decode(&unknown).is_err());
    });

    timed_test!(photo_tail_v2_optional_fields_roundtrip, 30, {
        let photo = TailPhoto {
            phash: 0x1122_3344_5566_7788,
            width: 4_000,
            height: 3_000,
            sharpness: 77,
            exposure: 128,
            orientation: 6,
            capture_ms: Some(1_700_000_000_123),
            gps_lat_e7: Some(-33_868_000),
            gps_lon_e7: Some(151_209_000),
            pdq: Some([0x5A; 32]),
            metrics_ver: TailPhoto::METRICS_VERSION,
        };
        let bytes = photo.encode();
        assert_eq!(bytes.len(), PHOTO_TAIL_V2_BYTES);
        assert_eq!(TailPhoto::decode(&bytes), photo);
    });

    timed_test!(audio_tail_all_optional_fields_roundtrip, 30, {
        let audio = TailAudio {
            duration_ms: Some(u64::MAX),
            sample_rate: 48_000,
            channels: 2,
            bit_depth: Some(24),
            lossless: true,
            codec: Some(AudioCodec::Flac),
            title: Some("title".into()),
            artist: Some("artist".into()),
            album: Some("album".into()),
            genre: Some("genre".into()),
            date: Some("2026".into()),
            year: Some(2026),
            track: Some(3),
            disc: Some(2),
        };
        let bytes = audio.encode();
        assert_eq!(TailAudio::decode(&bytes).unwrap(), audio);

        // Every truncation point must fail closed, and trailing bytes are
        // rejected rather than silently ignored.
        for cut in 0..bytes.len() {
            assert!(TailAudio::decode(&bytes[..cut]).is_err(), "cut {cut}");
        }
        let mut trailing = bytes;
        trailing.push(0);
        assert!(TailAudio::decode(&trailing).is_err());
    });

    timed_test!(audio_and_video_codec_name_tables_are_complete, 30, {
        let audio_cases: &[(Option<&str>, Option<AudioCodec>)] = &[
            (Some("pcm/s"), Some(AudioCodec::PcmSigned)),
            (Some("pcm"), Some(AudioCodec::PcmSigned)),
            (Some("pcm_s16le"), Some(AudioCodec::PcmSigned)),
            (Some("pcm/u"), Some(AudioCodec::PcmUnsigned)),
            (Some("pcm/f32"), Some(AudioCodec::PcmF32)),
            (Some("pcm/f64"), Some(AudioCodec::PcmF64)),
            (Some("flac"), Some(AudioCodec::Flac)),
            (Some("alac"), Some(AudioCodec::Alac)),
            (Some("vorbis"), Some(AudioCodec::Vorbis)),
            (Some("opus"), Some(AudioCodec::Opus)),
            (Some("mp3"), Some(AudioCodec::Mp3)),
            (Some("mp1"), Some(AudioCodec::Mp3)),
            (Some("mp2"), Some(AudioCodec::Mp3)),
            (Some("aac"), Some(AudioCodec::Aac)),
            (Some("unknown"), None),
            (None, None),
        ];
        for &(name, expected) in audio_cases {
            assert_eq!(codec_from_name(name), expected, "audio {name:?}");
        }
        let video_cases: &[(Option<&str>, Option<VideoCodec>)] = &[
            (Some("h264"), Some(VideoCodec::H264)),
            (Some("h265"), Some(VideoCodec::H265)),
            (Some("hevc"), Some(VideoCodec::H265)),
            (Some("av1"), Some(VideoCodec::Av1)),
            (Some("vp8"), Some(VideoCodec::Vp8)),
            (Some("vp9"), Some(VideoCodec::Vp9)),
            (Some("mpeg2video"), Some(VideoCodec::Mpeg2)),
            (Some("mpeg4"), Some(VideoCodec::Mpeg4)),
            (Some("mjpeg"), Some(VideoCodec::Mjpeg)),
            (Some("unknown"), None),
            (None, None),
        ];
        for &(name, expected) in video_cases {
            assert_eq!(video_codec_from_name(name), expected, "video {name:?}");
        }
        assert_eq!(audio_codec_to_byte(None), 0);
        assert_eq!(video_codec_to_byte(None), 0);
    });

    timed_test!(video_tail_all_optional_fields_and_rejections, 30, {
        let video = TailVideo {
            duration_ms: Some(7_200_000),
            width: 3_840,
            height: 2_160,
            nb_frames: Some(172_800),
            bitrate_bps: Some(25_000_000),
            rotation_deg: 270,
            video_streams: 1,
            audio_streams: 2,
            audio_sample_rate: 48_000,
            codec: Some(VideoCodec::H265),
            subtitle_langs: vec!["en".into(), "zh".into()],
            phashes: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        let bytes = video.encode();
        assert_eq!(TailVideo::decode(&bytes).unwrap(), video);
        for cut in 0..bytes.len() {
            assert!(TailVideo::decode(&bytes[..cut]).is_err(), "cut {cut}");
        }
        let mut trailing = bytes;
        trailing.push(0);
        assert!(TailVideo::decode(&trailing).is_err());

        // Count byte above the hard cap is rejected before any sizing math.
        let mut over_cap = vec![VID_HAS_PHASHES];
        over_cap.extend_from_slice(&0u32.to_le_bytes());
        over_cap.extend_from_slice(&0u32.to_le_bytes());
        over_cap.extend_from_slice(&0u16.to_le_bytes());
        over_cap.extend_from_slice(&0u16.to_le_bytes());
        over_cap.extend_from_slice(&0u32.to_le_bytes());
        over_cap.push(0);
        over_cap.push(u8::try_from(VIDEO_PHASHES_MAX + 1).unwrap());
        assert!(TailVideo::decode(&over_cap).is_err());

        // A codec byte with no pHash count is a truncated field block.
        assert!(TailVideo::decode(&over_cap[..17]).is_err());

        // An empty pHash run is legal: count 0 consumes no payload bytes.
        let mut empty_phashes = over_cap[..18].to_vec();
        empty_phashes.push(0);
        let decoded = TailVideo::decode(&empty_phashes).unwrap();
        assert!(decoded.phashes.is_empty());
        assert_eq!(decoded.width, 0);
    });

    timed_test!(hash_error_display_and_capacity_next_edges, 30, {
        let open = HashError::Open(std::io::Error::new(std::io::ErrorKind::NotFound, "open"));
        assert!(format!("{open}").starts_with("open for hash:"));
        let read = HashError::Read(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "read",
        ));
        assert!(format!("{read}").starts_with("read for hash:"));

        assert_eq!(capacity_next(&[1, 2]), vec![1, 3]);
        assert_eq!(capacity_next(&[1, u8::MAX]), vec![2, 0]);
        assert_eq!(capacity_next(&[u8::MAX]), vec![0, 0]);
    });

    /// Scripted IO source: each `read` consumes the next scripted outcome and
    /// `seek` fails on demand, so the hash IO error branches are reachable
    /// without OS-level fault injection.
    struct ScriptedIo {
        chunks: std::collections::VecDeque<std::io::Result<Vec<u8>>>,
        fail_seek: bool,
    }

    impl ScriptedIo {
        fn new(chunks: Vec<std::io::Result<Vec<u8>>>) -> Self {
            Self {
                chunks: chunks.into(),
                fail_seek: false,
            }
        }
    }

    impl std::io::Read for ScriptedIo {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.chunks.pop_front() {
                None => Ok(0),
                Some(Err(err)) => Err(err),
                Some(Ok(data)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok(n)
                }
            }
        }
    }

    impl std::io::Seek for ScriptedIo {
        fn seek(&mut self, _from: std::io::SeekFrom) -> std::io::Result<u64> {
            if self.fail_seek {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "injected seek failure",
                ));
            }
            Ok(0)
        }
    }

    timed_test!(content_hash_reports_open_and_read_failures, 30, {
        let dir = tmp_dir("hash-faults");
        std::fs::create_dir_all(&dir).unwrap();
        let mut buf = Vec::new();
        // Missing path: open error before any read.
        let err = content_hash_into(&dir.join("absent.bin"), &mut buf).unwrap_err();
        assert!(matches!(err, HashError::Open(_)));

        // Reader error after a successful open.
        let mut buf = Vec::new();
        let err = content_hash_reader(
            ScriptedIo::new(vec![Err(std::io::Error::other("injected read failure"))]),
            &mut buf,
        )
        .unwrap_err();
        assert!(matches!(err, HashError::Read(_)));
    });

    timed_test!(sample_hash_reports_read_and_seek_failures, 30, {
        let window = SAMPLE_WINDOW_BYTES;
        let covered = u64::try_from(window * SAMPLE_WINDOWS).unwrap();

        // Short-file branch: the read error propagates out of hash_exact_chunks.
        let mut buf = Vec::new();
        let err = sample_hash_reader(
            ScriptedIo::new(vec![Err(std::io::Error::other("injected head read"))]),
            64,
            window,
            &mut buf,
        )
        .unwrap_err();
        assert!(matches!(err, HashError::Read(_)));

        // Oversized branch: a head read failure also propagates.
        let mut buf = Vec::new();
        let err = sample_hash_reader(
            ScriptedIo::new(vec![Err(std::io::Error::other(
                "injected oversized head read",
            ))]),
            covered + 1,
            window,
            &mut buf,
        )
        .unwrap_err();
        assert!(matches!(err, HashError::Read(_)));

        // Oversized branch: head window reads, then the tail seek fails.
        let mut buf = Vec::new();
        let mut oversized = ScriptedIo::new(vec![Ok(vec![0u8; window])]);
        oversized.fail_seek = true;
        let err = sample_hash_reader(oversized, covered + 1, window, &mut buf).unwrap_err();
        assert!(matches!(err, HashError::Read(_)));

        // A zero-byte read mid-stream means the file shrank: never a success.
        let mut buf = Vec::new();
        let err = sample_hash_reader(ScriptedIo::new(vec![Ok(Vec::new())]), 100, window, &mut buf)
            .unwrap_err();
        assert!(matches!(err, HashError::Read(_)));
    });

    timed_test!(sample_hash_zero_work_skips_filesystem, 30, {
        let dir = tmp_dir("sample-zero");
        let missing = dir.join("absent.bin");
        let mut buf = Vec::new();
        // size == 0 and window == 0 return a well-formed sample without open.
        let sample = sample_hash_into(&missing, 0, SAMPLE_WINDOW_BYTES, &mut buf).unwrap();
        assert_eq!(sample.size, 0);
        assert_eq!(sample.version, SAMPLE_VERSION);
        let sample = sample_hash_into(&missing, 123, 0, &mut buf).unwrap();
        assert_eq!(sample.size, 123);

        // The reader seam keeps the same zero-work contract for direct callers,
        // and both layouts must produce byte-identical digests. A scripted
        // reader with no chunks proves neither call touches the stream.
        for (size, window_bytes) in [(0u64, SAMPLE_WINDOW_BYTES), (123u64, 0usize)] {
            let via_into = sample_hash_into(&missing, size, window_bytes, &mut buf).unwrap();
            let via_reader =
                sample_hash_reader(ScriptedIo::new(Vec::new()), size, window_bytes, &mut buf)
                    .unwrap();
            assert_eq!(via_reader, via_into, "size={size} window={window_bytes}");
            assert_eq!(via_reader, empty_sample(size, window_bytes));
        }

        // Real work on a missing path is an open error.
        let err = sample_hash_into(&missing, 100, SAMPLE_WINDOW_BYTES, &mut buf).unwrap_err();
        assert!(matches!(err, HashError::Open(_)));
    });

    timed_test!(
        identity_decode_propagates_audio_and_video_tail_errors,
        30,
        {
            let base = make(1, 2, None, b"x").encode();

            // Audio payload satisfies the record-level length but advertises a
            // duration it does not carry.
            let mut audio_short = base.clone();
            push_tail(&mut audio_short, TAIL_AUDIO, &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert!(matches!(
                IdentityRecord::decode(&audio_short),
                Err(StateError::Corrupt(_))
            ));

            // Same for video: a duration bit with no duration words behind it.
            let mut video_short = base.clone();
            let mut payload = vec![VID_HAS_DURATION];
            payload.extend_from_slice(&[0u8; 17]);
            push_tail(&mut video_short, TAIL_VIDEO, &payload);
            assert!(matches!(
                IdentityRecord::decode(&video_short),
                Err(StateError::Corrupt(_))
            ));
        }
    );

    /// Fault-injection store (AGENTS §11 rare-OS-error boundary): delegates to
    /// a real backend but fails one operation on demand, so identity-plane
    /// error branches are reachable without corrupting persistence.
    struct FaultStore {
        inner: Box<dyn EngineStateStore>,
        fail_get: bool,
        fail_scan: bool,
        fail_remove: bool,
        corrupt_scan: bool,
    }

    impl FaultStore {
        fn new(inner: Box<dyn EngineStateStore>) -> Self {
            Self {
                inner,
                fail_get: false,
                fail_scan: false,
                fail_remove: false,
                corrupt_scan: false,
            }
        }
    }

    impl EngineStateStore for FaultStore {
        fn get(&self, key: &[u8]) -> StateResult<Option<Vec<u8>>> {
            if self.fail_get {
                return Err(StateError::Other("injected get failure".into()));
            }
            self.inner.get(key)
        }

        fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> StateResult<()> {
            self.inner.put_batch(batch)
        }

        fn remove_batch(&self, keys: &[Vec<u8>]) -> StateResult<()> {
            if self.fail_remove {
                return Err(StateError::Other("injected remove failure".into()));
            }
            self.inner.remove_batch(keys)
        }

        fn scan_range(
            &self,
            start: &[u8],
            end: &[u8],
            max_items: usize,
        ) -> StateResult<Vec<(Vec<u8>, Vec<u8>)>> {
            if self.fail_scan {
                return Err(StateError::Other("injected scan failure".into()));
            }
            if self.corrupt_scan {
                return Ok(vec![(identity_key(1, 5), b"x".to_vec())]);
            }
            self.inner.scan_range(start, end, max_items)
        }

        fn entry_count(&self) -> StateResult<u64> {
            self.inner.entry_count()
        }
    }

    timed_test!(identity_remove_root_reports_scan_and_remove_faults, 30, {
        let scan_dir = tmp_dir("fault-scan");
        let scan_store = open_state_store(StateBackend::Redb, &scan_dir).unwrap();
        put(
            scan_store.as_ref(),
            9,
            1,
            &make(0, 11, Some([3u8; 32]), b"a.bin"),
        );
        let mut scan_fault = FaultStore::new(scan_store);
        scan_fault.fail_scan = true;
        assert!(matches!(
            identity_remove_root(&scan_fault, 9),
            Err(StateError::Other(_))
        ));

        let remove_dir = tmp_dir("fault-remove");
        let remove_store = open_state_store(StateBackend::Redb, &remove_dir).unwrap();
        put(
            remove_store.as_ref(),
            9,
            1,
            &make(0, 11, Some([3u8; 32]), b"a.bin"),
        );
        let mut remove_fault = FaultStore::new(remove_store);
        remove_fault.fail_remove = true;
        assert!(matches!(
            identity_remove_root(&remove_fault, 9),
            Err(StateError::Other(_))
        ));
    });

    timed_test!(identity_scan_reports_scan_and_decode_faults, 30, {
        let scan_dir = tmp_dir("scan-fault");
        let scan_store = open_state_store(StateBackend::Redb, &scan_dir).unwrap();
        let mut scan_fault = FaultStore::new(scan_store);
        scan_fault.fail_scan = true;
        let mut scan = IdentityScan::new(&scan_fault, 1, 8);
        assert!(matches!(scan.next_row(), Err(StateError::Other(_))));

        let corrupt_dir = tmp_dir("scan-corrupt");
        let corrupt_store = open_state_store(StateBackend::Redb, &corrupt_dir).unwrap();
        let mut corrupt_fault = FaultStore::new(corrupt_store);
        corrupt_fault.corrupt_scan = true;
        let mut scan = IdentityScan::new(&corrupt_fault, 1, 8);
        assert!(matches!(scan.next_row(), Err(StateError::Corrupt(_))));
    });

    timed_test!(duplicates_of_reports_get_and_scan_faults, 30, {
        let get_dir = tmp_dir("dup-get-fault");
        let get_store = open_state_store(StateBackend::Redb, &get_dir).unwrap();
        put(
            get_store.as_ref(),
            9,
            1,
            &make(0, 11, Some([3u8; 32]), b"a.bin"),
        );
        let mut get_fault = FaultStore::new(get_store);
        get_fault.fail_get = true;
        assert!(matches!(
            duplicates_of(&get_fault, 9, 1, 8, 8),
            Err(StateError::Other(_))
        ));

        let scan_dir = tmp_dir("dup-scan-fault");
        let scan_store = open_state_store(StateBackend::Redb, &scan_dir).unwrap();
        put(
            scan_store.as_ref(),
            9,
            1,
            &make(0, 11, Some([3u8; 32]), b"a.bin"),
        );
        let mut scan_fault = FaultStore::new(scan_store);
        scan_fault.fail_scan = true;
        assert!(matches!(
            duplicates_of(&scan_fault, 9, 1, 8, 8),
            Err(StateError::Other(_))
        ));
    });

    timed_test!(scripted_io_reaches_eof_and_seek_success, 30, {
        // `content_hash_reader` issues one final read after consuming the data;
        // the scripted source returns EOF (Ok(0)) there.
        let mut buf = Vec::new();
        let scripted =
            content_hash_reader(ScriptedIo::new(vec![Ok(b"abc".to_vec())]), &mut buf).unwrap();
        let mut cursor_buf = Vec::new();
        let expected =
            content_hash_reader(std::io::Cursor::new(b"abc".to_vec()), &mut cursor_buf).unwrap();
        assert_eq!(scripted, expected);

        // Oversized sample: head window, successful seek, tail window.
        let window = SAMPLE_WINDOW_BYTES;
        let covered = u64::try_from(window * SAMPLE_WINDOWS).unwrap();
        let head = vec![0xAAu8; window];
        let tail = vec![0xBBu8; window];
        let mut buf = Vec::new();
        let scripted = sample_hash_reader(
            ScriptedIo::new(vec![Ok(head.clone()), Ok(tail.clone())]),
            covered + 1,
            window,
            &mut buf,
        )
        .unwrap();

        // A real cursor with one filler byte between the two windows proves the
        // scripted seek lands on the same tail window.
        let mut cursor_bytes = head;
        cursor_bytes.push(0x7F);
        cursor_bytes.extend_from_slice(&tail);
        let mut cursor_buf = Vec::new();
        let expected = sample_hash_reader(
            std::io::Cursor::new(cursor_bytes),
            covered + 1,
            window,
            &mut cursor_buf,
        )
        .unwrap();
        assert_eq!(scripted, expected);
        assert_eq!(scripted.size, covered + 1);
    });

    timed_test!(fault_store_proxies_put_and_entry_count, 30, {
        let dir = tmp_dir("fault-proxy");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        let fault = FaultStore::new(store);
        let record = make(0, 11, Some([3u8; 32]), b"a.bin");
        fault
            .put_batch(&[(identity_key(9, 1), record.encode())])
            .unwrap();
        assert!(fault.entry_count().unwrap() >= 1);
        assert!(fault.get(&identity_key(9, 1)).unwrap().is_some());
        fault.remove_batch(&[identity_key(9, 1)]).unwrap();
        assert!(fault.get(&identity_key(9, 1)).unwrap().is_none());
    });

    // ---- sample backfill plumbing (cursor, key, resume scan) ----

    timed_test!(identity_path_decodes_the_os_projection, 30, {
        let source = Path::new(if cfg!(windows) {
            "C:\\x\\文件.bin"
        } else {
            "/x/文件.bin"
        });
        let rec = make(0, 0, None, source.as_os_str().as_encoded_bytes());
        assert_eq!(identity_path(&rec), source);

        #[cfg(unix)]
        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            let raw = OsStr::from_bytes(b"/x/\xFF\xFE.bin");
            let rec = make(0, 0, None, raw.as_encoded_bytes());
            assert_eq!(identity_path(&rec).as_os_str(), raw);
        }
    });

    timed_test!(sample_backfill_cursor_codec_rejects_corruption, 30, {
        let cursor = SampleBackfillCursor {
            next_object_id: u64::MAX,
            done: true,
        };
        let bytes = cursor.encode();
        assert_eq!(bytes.len(), 9);
        assert_eq!(&bytes[..8], &u64::MAX.to_be_bytes());
        assert_eq!(bytes[8], 1);
        assert_eq!(SampleBackfillCursor::decode(&bytes), Some(cursor));
        assert_eq!(SampleBackfillCursor::decode(&bytes[..8]), None);
        assert_eq!(SampleBackfillCursor::decode(&[0u8; 10]), None);
        let mut bad_flag = bytes;
        bad_flag[8] = 2;
        assert_eq!(SampleBackfillCursor::decode(&bad_flag), None);
        let zero = SampleBackfillCursor::decode(&SampleBackfillCursor::default().encode());
        assert_eq!(zero, Some(SampleBackfillCursor::default()));
    });

    timed_test!(sample_backfill_key_is_root_scoped_and_prefixed, 30, {
        let one = sample_backfill_key(1);
        let max = sample_backfill_key(u64::MAX);
        assert_eq!(one.len(), 9);
        assert_eq!(one[0], SAMPLE_BACKFILL_PREFIX);
        assert_eq!(&one[1..], &1u64.to_be_bytes());
        assert_ne!(one, max, "each root owns its own cursor");
        assert_ne!(SAMPLE_BACKFILL_PREFIX, IDENTITY_PREFIX);
        assert_ne!(SAMPLE_BACKFILL_PREFIX, b'r');
        assert_ne!(SAMPLE_BACKFILL_PREFIX, b'c');
        assert_ne!(SAMPLE_BACKFILL_PREFIX, b'h');
        assert_ne!(SAMPLE_BACKFILL_PREFIX, b'D');
        assert_ne!(SAMPLE_BACKFILL_PREFIX, b'f');
        assert_ne!(SAMPLE_BACKFILL_PREFIX, b'n');
        assert_ne!(SAMPLE_BACKFILL_PREFIX, b'x');
        assert_ne!(SAMPLE_BACKFILL_PREFIX, HEAVY_BACKFILL_PREFIX);
    });

    timed_test!(
        sample_backfill_get_reads_cursor_and_restarts_on_corruption,
        30,
        {
            let dir = tmp_dir("backfill-cursor");
            let store = open_state_store(StateBackend::Redb, &dir).unwrap();
            assert_eq!(sample_backfill_get(store.as_ref(), 7).unwrap(), None);
            let cursor = SampleBackfillCursor {
                next_object_id: 42,
                done: false,
            };
            store
                .put_batch(&[(sample_backfill_key(7), cursor.encode().to_vec())])
                .unwrap();
            assert_eq!(
                sample_backfill_get(store.as_ref(), 7).unwrap(),
                Some(cursor)
            );
            store
                .put_batch(&[(sample_backfill_key(7), vec![9])])
                .unwrap();
            assert_eq!(
                sample_backfill_get(store.as_ref(), 7).unwrap(),
                None,
                "a corrupt cursor restarts the sweep"
            );
        }
    );

    // ---- SimHash re-fingerprint backfill plumbing (cursor, key) ----

    timed_test!(simhash_backfill_cursor_codec_rejects_corruption, 30, {
        let cursor = SimHashBackfillCursor {
            next_object_id: u64::MAX,
            done: true,
        };
        let bytes = cursor.encode();
        assert_eq!(bytes.len(), 9);
        assert_eq!(&bytes[..8], &u64::MAX.to_be_bytes());
        assert_eq!(bytes[8], 1);
        assert_eq!(SimHashBackfillCursor::decode(&bytes), Some(cursor));
        assert_eq!(SimHashBackfillCursor::decode(&bytes[..8]), None);
        assert_eq!(SimHashBackfillCursor::decode(&[0u8; 10]), None);
        let mut bad_flag = bytes;
        bad_flag[8] = 2;
        assert_eq!(SimHashBackfillCursor::decode(&bad_flag), None);
        let zero = SimHashBackfillCursor::decode(&SimHashBackfillCursor::default().encode());
        assert_eq!(zero, Some(SimHashBackfillCursor::default()));
    });

    timed_test!(simhash_backfill_key_is_root_scoped_and_prefixed, 30, {
        let one = simhash_backfill_key(1);
        let max = simhash_backfill_key(u64::MAX);
        assert_eq!(one.len(), 9);
        assert_eq!(one[0], SIMHASH_BACKFILL_PREFIX);
        assert_eq!(&one[1..], &1u64.to_be_bytes());
        assert_ne!(one, max, "each root owns its own cursor");
        assert_ne!(SIMHASH_BACKFILL_PREFIX, IDENTITY_PREFIX);
        assert_ne!(SIMHASH_BACKFILL_PREFIX, SAMPLE_BACKFILL_PREFIX);
        assert_ne!(SIMHASH_BACKFILL_PREFIX, HEAVY_BACKFILL_PREFIX);
        assert_ne!(SIMHASH_BACKFILL_PREFIX, b'D');
        assert_ne!(SIMHASH_BACKFILL_PREFIX, b'R');
        assert_ne!(SIMHASH_BACKFILL_PREFIX, b'C');
        assert_ne!(SIMHASH_BACKFILL_PREFIX, b'G');
    });

    timed_test!(
        simhash_backfill_get_reads_cursor_and_restarts_on_corruption,
        30,
        {
            let dir = tmp_dir("simhash-backfill-cursor");
            let store = open_state_store(StateBackend::Redb, &dir).unwrap();
            assert_eq!(simhash_backfill_get(store.as_ref(), 7).unwrap(), None);
            let cursor = SimHashBackfillCursor {
                next_object_id: 42,
                done: false,
            };
            store
                .put_batch(&[(simhash_backfill_key(7), cursor.encode().to_vec())])
                .unwrap();
            assert_eq!(
                simhash_backfill_get(store.as_ref(), 7).unwrap(),
                Some(cursor)
            );
            store
                .put_batch(&[(simhash_backfill_key(7), vec![9])])
                .unwrap();
            assert_eq!(
                simhash_backfill_get(store.as_ref(), 7).unwrap(),
                None,
                "a corrupt cursor restarts the sweep"
            );
        }
    );

    // ---- heavy backfill plumbing (cursor, key) ----

    timed_test!(heavy_backfill_cursor_codec_rejects_corruption, 30, {
        let cursor = HeavyBackfillCursor {
            next_object_id: u64::MAX,
            done: true,
        };
        let bytes = cursor.encode();
        assert_eq!(bytes.len(), 9);
        assert_eq!(&bytes[..8], &u64::MAX.to_be_bytes());
        assert_eq!(bytes[8], 1);
        assert_eq!(HeavyBackfillCursor::decode(&bytes), Some(cursor));
        assert_eq!(HeavyBackfillCursor::decode(&bytes[..8]), None);
        assert_eq!(HeavyBackfillCursor::decode(&[0u8; 10]), None);
        let mut bad_flag = bytes;
        bad_flag[8] = 2;
        assert_eq!(HeavyBackfillCursor::decode(&bad_flag), None);
        let zero = HeavyBackfillCursor::decode(&HeavyBackfillCursor::default().encode());
        assert_eq!(zero, Some(HeavyBackfillCursor::default()));
    });

    timed_test!(heavy_backfill_key_is_root_scoped_and_prefixed, 30, {
        let one = heavy_backfill_key(1);
        let max = heavy_backfill_key(u64::MAX);
        assert_eq!(one.len(), 9);
        assert_eq!(one[0], HEAVY_BACKFILL_PREFIX);
        assert_eq!(&one[1..], &1u64.to_be_bytes());
        assert_ne!(one, max, "each root owns its own cursor");
        assert_ne!(HEAVY_BACKFILL_PREFIX, IDENTITY_PREFIX);
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'r');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'c');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'h');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'D');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'R');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'S');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'f');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'n');
        assert_ne!(HEAVY_BACKFILL_PREFIX, b'x');
        // The key itself must stay out of the `h..i` pending scan and the
        // `D..E` completion scan (both are byte-ranged).
        assert!(one.as_slice() < crate::state::heavy_pending_scan_start());
        assert!(one.as_slice() > crate::state::heavy_done_scan_end());
    });

    timed_test!(
        heavy_backfill_get_reads_cursor_and_restarts_on_corruption,
        30,
        {
            let dir = tmp_dir("heavy-backfill-cursor");
            let store = open_state_store(StateBackend::Redb, &dir).unwrap();
            assert_eq!(heavy_backfill_get(store.as_ref(), 7).unwrap(), None);
            let cursor = HeavyBackfillCursor {
                next_object_id: 42,
                done: false,
            };
            store
                .put_batch(&[(heavy_backfill_key(7), cursor.encode().to_vec())])
                .unwrap();
            assert_eq!(heavy_backfill_get(store.as_ref(), 7).unwrap(), Some(cursor));
            store
                .put_batch(&[(heavy_backfill_key(7), vec![9])])
                .unwrap();
            assert_eq!(
                heavy_backfill_get(store.as_ref(), 7).unwrap(),
                None,
                "a corrupt cursor restarts the sweep"
            );
        }
    );

    timed_test!(video_cover_backfill_cursor_round_trips, 30, {
        let one = video_cover_backfill_key(1);
        assert_eq!(one.len(), 9);
        assert_eq!(one[0], VIDEO_COVER_BACKFILL_PREFIX);
        assert_ne!(one, video_cover_backfill_key(u64::MAX));
        assert_ne!(VIDEO_COVER_BACKFILL_PREFIX, IDENTITY_PREFIX);
        assert_ne!(VIDEO_COVER_BACKFILL_PREFIX, HEAVY_BACKFILL_PREFIX);
        assert_ne!(VIDEO_COVER_BACKFILL_PREFIX, b'R');
        assert_ne!(VIDEO_COVER_BACKFILL_PREFIX, b'D');

        let dir = tmp_dir("video-cover-cursor");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        assert_eq!(video_cover_backfill_get(store.as_ref(), 7).unwrap(), None);
        let cursor = VideoCoverBackfillCursor {
            next_object_id: u64::MAX,
            done_at_ms: 1_700_000_000_123,
        };
        store
            .put_batch(&[(video_cover_backfill_key(7), cursor.encode().to_vec())])
            .unwrap();
        assert_eq!(
            video_cover_backfill_get(store.as_ref(), 7).unwrap(),
            Some(cursor)
        );
        store
            .put_batch(&[(video_cover_backfill_key(7), vec![9])])
            .unwrap();
        assert_eq!(
            video_cover_backfill_get(store.as_ref(), 7).unwrap(),
            None,
            "a corrupt cursor restarts the sweep"
        );
    });

    timed_test!(
        identity_scan_starting_at_resumes_and_zero_chunk_scans_one,
        30,
        {
            let dir = tmp_dir("scan-starting-at");
            let store = open_state_store(StateBackend::Redb, &dir).unwrap();
            for obj in [1u64, 5, 9] {
                put(store.as_ref(), 4, obj, &make(0, obj, None, b"x"));
            }
            // A zero chunk would look like an empty page; it must scan one row.
            let mut scan = IdentityScan::starting_at(store.as_ref(), 4, 0, 0);
            assert_eq!(scan.next_row().unwrap().map(|(id, _)| id), Some(1));
            // Resuming past id 5 skips both 1 and 5.
            let mut scan = IdentityScan::starting_at(store.as_ref(), 4, 6, 8);
            let mut ids = Vec::new();
            while let Some((id, _)) = scan.next_row().unwrap() {
                ids.push(id);
            }
            assert_eq!(ids, vec![9]);
        }
    );
}
