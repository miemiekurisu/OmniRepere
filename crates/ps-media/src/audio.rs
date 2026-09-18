//! Batch 2D audio metadata (doc §30): probe-only scan via Symphonia 0.6.
//!
//! Contracts:
//! - container headers only; `next_packet` is never called, so no audio
//!   payload flows through the engine (bounded CPU, no decode loop);
//! - probe failure maps to `AudioError::Unreadable` and the indexer
//!   degrades to a photo-free-style row (media chip can never kill an
//!   upsert) — same policy as the 2C photo path;
//! - byte-identical lossless identity is already exact via the 2A BLAKE3
//!   plane; acoustic fingerprinting across re-encodes is a §31 video
//!   batch concern and stays out of phase 2 audio.

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::GenericAudioBufferRef;
use symphonia::core::codecs::audio::AudioCodecId;
use symphonia::core::codecs::audio::well_known as wk;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::probe::Probe;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::{MetadataOptions, StandardTag};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioError {
    /// Probe failed: truncated, corrupt, or a container symphonia did
    /// not enable.
    Unreadable,
    Io(std::io::ErrorKind),
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AudioError::Unreadable => write!(f, "audio container unreadable"),
            AudioError::Io(kind) => write!(f, "audio io error: {kind:?}"),
        }
    }
}

impl std::error::Error for AudioError {}

/// Technical stream facts straight from the container.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioHeader {
    pub duration_ms: Option<u64>,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: Option<u16>,
    pub lossless: bool,
    pub codec: Option<&'static str>,
}

/// Small query-relevant subset of standard tags.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub date: Option<String>,
    pub year: Option<u16>,
    pub track: Option<u16>,
    pub disc: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioInfo {
    pub header: Option<AudioHeader>,
    pub tags: AudioTags,
}

/// Extension gate (doc §30 allowlist, minus `mkv`, which is a video
/// container owned by the 2E batch).
pub fn is_audio_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mp3"
            | "flac"
            | "wav"
            | "wave"
            | "ogg"
            | "oga"
            | "opus"
            | "m4a"
            | "m4b"
            | "aac"
            | "aiff"
            | "aif"
            | "caf"
            | "mka"
    )
}

/// Probe-only scan; header reads stay bounded by the container's own
/// metadata sizes (probe depth cap is symphonia's own 1 MiB budget).
pub fn audio_info(path: &Path) -> Result<AudioInfo, AudioError> {
    let file = File::open(path).map_err(|e| AudioError::Io(e.kind()))?;
    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(ext) = path_extension(path) {
        hint.with_extension(&ext);
    }
    let mut probed = get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|_| AudioError::Unreadable)?;

    let mut info = AudioInfo::default();
    let mut header = AudioHeader::default();
    for track in probed.tracks() {
        let Some(params) = track.codec_params.as_ref().and_then(|c| c.audio()) else {
            continue;
        };
        header.sample_rate = params.sample_rate.unwrap_or(0);
        header.channels =
            u16::try_from(params.channels.as_ref().map_or(0, |c| c.count())).unwrap_or(0);
        header.bit_depth = params.bits_per_sample.and_then(|b| u16::try_from(b).ok());
        header.lossless = is_lossless(&params.codec);
        header.codec = codec_name(&params.codec);
        // Prefer container-stated duration (timebase-accurate); fall back
        // to frames/samplerate only when the rate is trustworthy.
        header.duration_ms = track
            .duration
            .and_then(|d| track.time_base.and_then(|tb| tb.calc_duration(d)))
            .and_then(|t| u64::try_from(t.as_millis()).ok());
        if header.duration_ms.is_none()
            && header.sample_rate > 0
            && let Some(frames) = track.num_frames
        {
            header.duration_ms = Some(frames.saturating_mul(1000) / u64::from(header.sample_rate));
        }
        break; // first audio track carries the identity facts
    }
    if header.sample_rate != 0 || header.channels != 0 || header.codec.is_some() {
        info.header = Some(header);
    }

    if let Some(rev) = probed.metadata().current() {
        for tag in &rev.media.tags {
            apply_tag(&mut info.tags, tag);
        }
    }
    Ok(info)
}

fn get_probe() -> &'static Probe {
    symphonia::default::get_probe()
}

/// Lossless means the container stores a reversible representation
/// (uncompressed PCM or a lossless codec). WAV rips and FLAC/ALAC twins
/// both land here; AAC/MP3/Opus/Vorbis are transcoded-lossy.
fn is_lossless(codec: &AudioCodecId) -> bool {
    matches!(
        *codec,
        wk::CODEC_ID_PCM_S32LE
            | wk::CODEC_ID_PCM_S32LE_PLANAR
            | wk::CODEC_ID_PCM_S32BE
            | wk::CODEC_ID_PCM_S32BE_PLANAR
            | wk::CODEC_ID_PCM_S24LE
            | wk::CODEC_ID_PCM_S24LE_PLANAR
            | wk::CODEC_ID_PCM_S24BE
            | wk::CODEC_ID_PCM_S24BE_PLANAR
            | wk::CODEC_ID_PCM_S16LE
            | wk::CODEC_ID_PCM_S16LE_PLANAR
            | wk::CODEC_ID_PCM_S16BE
            | wk::CODEC_ID_PCM_S16BE_PLANAR
            | wk::CODEC_ID_PCM_S8
            | wk::CODEC_ID_PCM_S8_PLANAR
            | wk::CODEC_ID_PCM_U32LE
            | wk::CODEC_ID_PCM_U32LE_PLANAR
            | wk::CODEC_ID_PCM_U32BE
            | wk::CODEC_ID_PCM_U32BE_PLANAR
            | wk::CODEC_ID_PCM_U24LE
            | wk::CODEC_ID_PCM_U24LE_PLANAR
            | wk::CODEC_ID_PCM_U24BE
            | wk::CODEC_ID_PCM_U24BE_PLANAR
            | wk::CODEC_ID_PCM_U16LE
            | wk::CODEC_ID_PCM_U16LE_PLANAR
            | wk::CODEC_ID_PCM_U16BE
            | wk::CODEC_ID_PCM_U16BE_PLANAR
            | wk::CODEC_ID_PCM_U8
            | wk::CODEC_ID_PCM_U8_PLANAR
            | wk::CODEC_ID_PCM_F32LE
            | wk::CODEC_ID_PCM_F32LE_PLANAR
            | wk::CODEC_ID_PCM_F32BE
            | wk::CODEC_ID_PCM_F32BE_PLANAR
            | wk::CODEC_ID_PCM_F64LE
            | wk::CODEC_ID_PCM_F64LE_PLANAR
            | wk::CODEC_ID_PCM_F64BE
            | wk::CODEC_ID_PCM_F64BE_PLANAR
            | wk::CODEC_ID_FLAC
            | wk::CODEC_ID_ALAC
    )
}

fn codec_name(codec: &AudioCodecId) -> Option<&'static str> {
    match *codec {
        wk::CODEC_ID_PCM_S32LE
        | wk::CODEC_ID_PCM_S32LE_PLANAR
        | wk::CODEC_ID_PCM_S32BE
        | wk::CODEC_ID_PCM_S32BE_PLANAR
        | wk::CODEC_ID_PCM_S24LE
        | wk::CODEC_ID_PCM_S24LE_PLANAR
        | wk::CODEC_ID_PCM_S24BE
        | wk::CODEC_ID_PCM_S24BE_PLANAR
        | wk::CODEC_ID_PCM_S16LE
        | wk::CODEC_ID_PCM_S16LE_PLANAR
        | wk::CODEC_ID_PCM_S16BE
        | wk::CODEC_ID_PCM_S16BE_PLANAR
        | wk::CODEC_ID_PCM_S8
        | wk::CODEC_ID_PCM_S8_PLANAR => Some("pcm/s"),
        wk::CODEC_ID_PCM_U32LE
        | wk::CODEC_ID_PCM_U32LE_PLANAR
        | wk::CODEC_ID_PCM_U32BE
        | wk::CODEC_ID_PCM_U32BE_PLANAR
        | wk::CODEC_ID_PCM_U24LE
        | wk::CODEC_ID_PCM_U24LE_PLANAR
        | wk::CODEC_ID_PCM_U24BE
        | wk::CODEC_ID_PCM_U24BE_PLANAR
        | wk::CODEC_ID_PCM_U16LE
        | wk::CODEC_ID_PCM_U16LE_PLANAR
        | wk::CODEC_ID_PCM_U16BE
        | wk::CODEC_ID_PCM_U16BE_PLANAR
        | wk::CODEC_ID_PCM_U8
        | wk::CODEC_ID_PCM_U8_PLANAR => Some("pcm/u"),
        wk::CODEC_ID_PCM_F32LE
        | wk::CODEC_ID_PCM_F32LE_PLANAR
        | wk::CODEC_ID_PCM_F32BE
        | wk::CODEC_ID_PCM_F32BE_PLANAR => Some("pcm/f32"),
        wk::CODEC_ID_PCM_F64LE
        | wk::CODEC_ID_PCM_F64LE_PLANAR
        | wk::CODEC_ID_PCM_F64BE
        | wk::CODEC_ID_PCM_F64BE_PLANAR => Some("pcm/f64"),
        wk::CODEC_ID_FLAC => Some("flac"),
        wk::CODEC_ID_ALAC => Some("alac"),
        wk::CODEC_ID_VORBIS => Some("vorbis"),
        wk::CODEC_ID_OPUS => Some("opus"),
        wk::CODEC_ID_MP3 => Some("mp3"),
        wk::CODEC_ID_AAC => Some("aac"),
        _ => None,
    }
}

fn apply_tag(tags: &mut AudioTags, tag: &symphonia::core::meta::Tag) {
    let Some(std) = &tag.std else { return };
    match std {
        StandardTag::TrackTitle(v) => tags.title = Some((**v).clone()),
        StandardTag::Artist(v) => tags.artist = Some((**v).clone()),
        StandardTag::Album(v) => tags.album = Some((**v).clone()),
        StandardTag::Genre(v) => tags.genre = Some((**v).clone()),
        StandardTag::ReleaseDate(v)
        | StandardTag::RecordingDate(v)
        | StandardTag::OriginalReleaseDate(v)
        | StandardTag::TaggingDate(v)
            if tags.date.is_none() =>
        {
            tags.date = Some((**v).clone());
        }
        StandardTag::ReleaseYear(v)
        | StandardTag::RecordingYear(v)
        | StandardTag::OriginalReleaseYear(v) => tags.year = Some(*v),
        StandardTag::TrackNumber(v) => {
            tags.track = u16::try_from(*v).ok();
        }
        StandardTag::DiscNumber(v) => tags.disc = u16::try_from(*v).ok(),
        _ => {}
    }
}

fn path_extension(path: &Path) -> Option<String> {
    path.extension()
        .map(|ext| ext.to_string_lossy().into_owned())
}

/// Batch 3E speech front-end: decode to mono f32 at a fixed target rate
/// capped at `cap_samples` (bounded memory; the decode loop stops the
/// moment the cap is reached and reports `truncated: true`).
///
/// Contracts:
/// - tail quality: branded linear-interpolation resampler, exact
///   passthrough when source and target rates are equal; ASR/VAD
///   features, not measurement-grade DSP;
/// - decode policy follows symphonia's docs: bad packets are skipped
///   (up to `MAX_BAD_PACKETS` in a row), `ResetRequired` converts to
///   reset, a mid-stream sample-rate change stops the stream early
///   (reported as truncation, never mixed clocks);
/// - the caller decides the VAD/ASR split (ps-model `SileroVad::scan`
///   + ps-asr `DolphinBackend`); this function never touches model IO.
pub struct DecodedMono {
    pub target_rate: u32,
    pub samples: Vec<f32>,
    /// True when the source carried more audio than `cap_samples`.
    pub truncated: bool,
}

/// Consecutive undecodable packets tolerated before the file is
/// declared unreadable (per-stream, not cumulative).
pub const MAX_BAD_PACKETS: u32 = 64;

pub fn decode_to_mono_f32(
    path: &Path,
    target_rate: u32,
    cap_samples: usize,
) -> Result<DecodedMono, AudioError> {
    if target_rate == 0 || cap_samples == 0 {
        return Err(AudioError::Unreadable);
    }
    let file = File::open(path).map_err(|e| AudioError::Io(e.kind()))?;
    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(ext) = path_extension(path) {
        hint.with_extension(&ext);
    }
    let mut probed = get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|_| AudioError::Unreadable)?;
    let track = probed
        .tracks()
        .iter()
        .find(|t| t.codec_params.as_ref().and_then(|c| c.audio()).is_some())
        .ok_or(AudioError::Unreadable)?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|c| c.audio())
        .ok_or(AudioError::Unreadable)?;
    if params.sample_rate.unwrap_or(0) == 0 {
        return Err(AudioError::Unreadable);
    }
    let mut decoder = get_codecs()
        .make_audio_decoder(params, &Default::default())
        .map_err(|_| AudioError::Unreadable)?;

    let mut out: Vec<f32> = Vec::with_capacity(cap_samples.min(1 << 17));
    let mut scratch: Vec<f32> = Vec::new();
    let mut bad: u32 = 0;
    let mut st = DecodeState::new(target_rate, cap_samples);
    let src_rate: u32 = params.sample_rate.unwrap_or(0);
    let target = u64::from(target_rate);

    while let Some(packet) = match probed.next_packet() {
        Ok(Some(p)) => Some(p),
        Ok(None) => None,
        Err(SymphError::ResetRequired) => {
            // Bounded: a hostile file must not ping-pong resets forever.
            bad += 1;
            if bad > MAX_BAD_PACKETS {
                return Err(AudioError::Unreadable);
            }
            decoder.reset();
            None
        }
        Err(SymphError::DecodeError(_)) => {
            bad += 1;
            if bad > MAX_BAD_PACKETS {
                return Err(AudioError::Unreadable);
            }
            None
        }
        // Truncated stream: keep what was decoded so far.
        Err(SymphError::IoError(_)) => None,
        Err(_) => return Err(AudioError::Unreadable),
    } {
        let decoded: GenericAudioBufferRef<'_> = match decoder.decode(&packet) {
            Ok(buf) => {
                bad = 0;
                buf
            }
            Err(SymphError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymphError::DecodeError(_) | SymphError::IoError(_)) => {
                bad += 1;
                if bad > MAX_BAD_PACKETS {
                    return Err(AudioError::Unreadable);
                }
                continue;
            }
            Err(_) => return Err(AudioError::Unreadable),
        };
        let spec = decoded.spec();
        let frames = u64::try_from(decoded.frames()).map_err(|_| AudioError::Unreadable)?;
        if frames == 0 {
            continue;
        }
        let rate = spec.rate();
        let channels = usize::from(spec.channels().count().max(1) as u16);
        if rate == 0 {
            return Err(AudioError::Unreadable);
        }
        if rate != src_rate || channels == 0 {
            // Mid-stream clock change: never mix resampler bases; stop.
            st.truncated = true;
            break;
        }
        scratch.clear();
        decoded.copy_to_vec_interleaved(&mut scratch);
        resample_stream(&scratch, channels, rate, &mut st, &mut out);
        if st.truncated {
            break;
        }
    }
    // Finalize: when the source ended normally and the next output
    // position lands exactly on the final frame, hold it (losing the
    // last sample off-by-one would shift VAD boundaries).
    if !st.truncated
        && st.frames_passed > 0
        && (st.resampler.produced * u64::from(src_rate)).is_multiple_of(target)
        && st.resampler.produced * u64::from(src_rate) / target == st.frames_passed - 1
        && out.len() < st.cap_samples
        && let Some(last) = st.resampler.prev_last
    {
        out.push(last);
    }
    Ok(DecodedMono {
        target_rate,
        samples: out,
        truncated: st.truncated,
    })
}

fn get_codecs() -> &'static CodecRegistry {
    symphonia::default::get_codecs()
}

/// Streaming pieces of a linear resampler. State carried across chunks:
/// `frames_passed` (source clock), `produced` (output clock) and
/// `prev_last` (boundary tap). Both floors derive from the output index;
/// exact integer mapping when `src == dst`.
/// One decode pass's mutable state: resampler clock + source counter +
/// the cap/truncation family, bundled so the per-packet call keeps a
/// small arity.
struct ResampleState {
    dst_rate: u64,
    prev_last: Option<f32>,
    produced: u64,
}

impl ResampleState {
    fn new(dst_rate: u32) -> Self {
        Self {
            dst_rate: u64::from(dst_rate),
            prev_last: None,
            produced: 0,
        }
    }
}

struct DecodeState {
    resampler: ResampleState,
    frames_passed: u64,
    truncated: bool,
    cap_samples: usize,
}

impl DecodeState {
    fn new(target_rate: u32, cap_samples: usize) -> Self {
        Self {
            resampler: ResampleState::new(target_rate),
            frames_passed: 0,
            truncated: false,
            cap_samples,
        }
    }
}

fn resample_stream(
    interleaved: &[f32],
    channels: usize,
    src_rate: u32,
    st: &mut DecodeState,
    out: &mut Vec<f32>,
) {
    if st.truncated {
        return;
    }
    let src = u64::from(src_rate);
    let dst = st.resampler.dst_rate;
    let chunk_frames = (interleaved.len() / channels.max(1)) as u64;
    // Downmix by straight mean (of each frame's channels) so the
    // resampler walks a mono stream; gains stay irrelevant for ASR/VAD.
    let mut mono: Vec<f32> = Vec::with_capacity(chunk_frames as usize);
    for frame in 0..chunk_frames {
        let base = (frame * channels as u64) as usize;
        let mut sum = 0f32;
        for cell in &interleaved[base..base + channels.max(1)] {
            sum += cell.clamp(-1.0, 1.0);
        }
        mono.push(sum / channels.max(1) as f32);
    }
    let total = st.frames_passed + chunk_frames;
    loop {
        let pos = st.resampler.produced * src;
        let whole = pos / dst;
        let frac = pos % dst;
        // The second tap must exist; otherwise wait for more input or
        // finalize.
        if whole + 1 >= total {
            break;
        }
        let s0 = if whole >= st.frames_passed {
            mono[(whole - st.frames_passed) as usize]
        } else {
            match st.resampler.prev_last {
                Some(s) => s,
                None => break,
            }
        };
        let s1 = mono[(whole + 1 - st.frames_passed) as usize];
        out.push(s0 + (s1 - s0) * (frac as f64 / dst as f64) as f32);
        st.resampler.produced += 1;
        if out.len() >= st.cap_samples {
            st.truncated = true;
            break;
        }
    }
    st.resampler.prev_last = mono.last().copied();
    st.frames_passed = total;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use symphonia::core::formats::probe::ProbeOptions;
    use symphonia::core::meta::{RawTag, RawValue, Tag};

    fn wav_bytes() -> Vec<u8> {
        // RIFF WAVE, PCM 16-bit mono 8000 Hz, 40 samples ramp.
        let sample_rate = 8000u32;
        let samples: Vec<i16> = (0..40i32).map(|i| i.wrapping_mul(317) as i16).collect();
        let data_bytes = (samples.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36u32 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes()); // byte rate == sr
        out.extend_from_slice(&2u16.to_le_bytes()); // block align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    fn tmp_root(name: &str) -> std::path::PathBuf {
        // Per-generation fixture dirs (no fixed-path remove_dir_all — see
        // the same guard in video.rs tests).
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let base = "_tmp/tests/ps-media";
        let _ = std::fs::create_dir_all(base);
        let path = std::path::Path::new(base).join(format!("{name}-{run_id}"));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn audio_ext_gate() {
        for ok in ["mp3", "flac", "wav", "ogg", "opus", "m4a", "aiff", "mka"] {
            assert!(is_audio_ext(ok), "{ok} should count as audio");
        }
        for no in ["", "jpg", "txt", "mkv", "mp4", "webp"] {
            assert!(!is_audio_ext(no), "{no} must not count as audio");
        }
    }

    #[test]
    fn wav_header_and_no_decode() {
        let root = tmp_root("audio-wav");
        let path = root.join("tone.wav");
        std::fs::write(&path, wav_bytes()).unwrap();
        let info = audio_info(&path).expect("wav parses via probe");
        let header = info.header.expect("wav has header");
        assert_eq!(header.sample_rate, 8000);
        assert_eq!(header.channels, 1);
        assert_eq!(header.bit_depth, Some(16));
        assert!(header.lossless);
        assert_eq!(header.codec, Some("pcm/s"));
        assert_eq!(header.duration_ms, Some(5)); // 40 samples @8000Hz
        assert_eq!(info.tags.title, None);
    }

    #[test]
    fn garbage_and_missing_fail_clean() {
        let root = tmp_root("audio-garbage");
        let path = root.join("noise.wav");
        std::fs::write(&path, vec![0u8; 256]).unwrap();
        assert!(matches!(
            audio_info(&path),
            Err(AudioError::Unreadable) | Err(AudioError::Io(_))
        ));
        let missing = root.join("missing.wav");
        assert!(
            matches!(audio_info(&missing), Err(AudioError::Io(_))),
            "missing file maps to io error kind"
        );
    }

    #[test]
    fn lossless_table_and_names() {
        assert!(is_lossless(&wk::CODEC_ID_FLAC));
        assert!(is_lossless(&wk::CODEC_ID_ALAC));
        assert!(is_lossless(&wk::CODEC_ID_PCM_S16LE));
        assert!(!is_lossless(&wk::CODEC_ID_MP3));
        assert!(!is_lossless(&wk::CODEC_ID_AAC));
        assert!(!is_lossless(&wk::CODEC_ID_OPUS));
        assert!(!is_lossless(&wk::CODEC_ID_VORBIS));
        assert_eq!(codec_name(&wk::CODEC_ID_FLAC), Some("flac"));
        assert_eq!(codec_name(&wk::CODEC_ID_MP3), Some("mp3"));
        assert_eq!(codec_name(&wk::CODEC_ID_OPUS), Some("opus"));
        assert_eq!(codec_name(&wk::CODEC_ID_SPEEX), None);
    }

    #[test]
    fn tag_mapping_direct_and_fallbacks() {
        let mut tags = AudioTags::default();
        let mk = |value: RawValue, std: Option<StandardTag>| Tag {
            raw: RawTag {
                key: "k".to_owned(),
                value,
                sub_fields: None,
            },
            std,
        };
        apply_tag(
            &mut tags,
            &mk(
                RawValue::String(Arc::new("sonata".to_owned())),
                Some(StandardTag::TrackTitle(Arc::new("sonata".to_owned()))),
            ),
        );
        apply_tag(
            &mut tags,
            &mk(
                RawValue::String(Arc::new("2021-03-04".to_owned())),
                Some(StandardTag::ReleaseDate(Arc::new("2021-03-04".to_owned()))),
            ),
        );
        apply_tag(
            &mut tags,
            &mk(RawValue::UnsignedInt(7), Some(StandardTag::TrackNumber(7))),
        );
        apply_tag(
            &mut tags,
            &mk(RawValue::UnsignedInt(2), Some(StandardTag::DiscNumber(2))),
        );
        // Unknown/untagged standard variants ignore integers in strings
        apply_tag(&mut tags, &mk(RawValue::Flag, None));
        assert_eq!(tags.title.as_deref(), Some("sonata"));
        assert_eq!(tags.date.as_deref(), Some("2021-03-04"));
        // date without a Year standard tag yields no numeric year
        assert_eq!(tags.year, None);
        assert_eq!(tags.track, Some(7));
        assert_eq!(tags.disc, Some(2));
    }

    #[test]
    fn probe_options_bounds_documented() {
        // The default 1 MiB probe depth guards runaway header reads.
        let opts = ProbeOptions::default();
        assert_eq!(opts.max_probe_depth, 1024 * 1024);
        assert_eq!(opts.max_score_depth, 16 * 1024);
    }

    fn write_mono_wav(name: &str, sample_rate: u32, samples: &[i16]) -> std::path::PathBuf {
        let data_bytes = samples.len() * 2;
        let mut out = Vec::with_capacity(44 + data_bytes);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&u32::try_from(36 + data_bytes).unwrap().to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate.to_le_bytes());
        let byte_rate = sample_rate * 2;
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&u32::try_from(data_bytes).unwrap().to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        let root = tmp_root(&format!("decode-mono-{name}"));
        let path = root.join(name);
        std::fs::write(&path, out).unwrap();
        path
    }

    fn write_stereo_wav(name: &str, sample_rate: u32, l: &[i16], r: &[i16]) -> std::path::PathBuf {
        assert_eq!(l.len(), r.len(), "stereo test needs equal planes");
        let data_bytes = l.len() * 4;
        let mut out = Vec::with_capacity(44 + data_bytes);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&u32::try_from(36 + data_bytes).unwrap().to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&2u16.to_le_bytes()); // stereo
        out.extend_from_slice(&sample_rate.to_le_bytes());
        let byte_rate = sample_rate * 4;
        out.extend_from_slice(&byte_rate.to_le_bytes());
        let block_align = 4u16;
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&u32::try_from(data_bytes).unwrap().to_le_bytes());
        for (a, b) in l.iter().zip(r.iter()) {
            out.extend_from_slice(&a.to_le_bytes());
            out.extend_from_slice(&b.to_le_bytes());
        }
        let root = tmp_root(&format!("decode-stereo-{name}"));
        let path = root.join(name);
        std::fs::write(&path, out).unwrap();
        path
    }

    #[test]
    fn decode_same_rate_passthrough_is_exact_and_uncapped() {
        // 4 ramp samples @ 8k into target 8k, cap well above: exact copy
        // (integer mapping path, no interpolation), not truncated.
        let path = write_mono_wav("same-rate.wav", 8_000, &[100, -4000, 8192, 32767]);
        let got = decode_to_mono_f32(&path, 8_000, 1_000).expect("decodes");
        assert_eq!(got.target_rate, 8_000);
        assert!(!got.truncated);
        let raw: [i16; 4] = [100, -4000, 8192, 32767];
        let want: Vec<f32> = raw.iter().map(|s| f32::from(*s) / 32768.0).collect();
        assert_eq!(got.samples.len(), 4);
        for (got, want) in got.samples.iter().zip(want.iter()) {
            assert!((got - want).abs() < 1e-6, "sample {got} vs {want}");
        }
    }

    #[test]
    fn decode_upsample_2x_is_exact_integer_mapping() {
        // 40 ramp samples @ 8k -> 16k (factor 2): even output indexes map
        // to whole source positions exactly; odd indexes interpolate the
        // midpoints; the last source frame is held once.
        let samples: Vec<i16> = (0..40i32).map(|i| i.wrapping_mul(317) as i16).collect();
        let path = write_mono_wav("up2x.wav", 8_000, &samples);
        let got = decode_to_mono_f32(&path, 16_000, 10_000).expect("decodes");
        assert!(!got.truncated);
        assert_eq!(got.samples.len(), 79, "78 taps + held final frame");
        for (k, sample) in got.samples.iter().enumerate() {
            let want = if k % 2 == 0 {
                f32::from(samples[k / 2]) / 32768.0
            } else {
                (f32::from(samples[k.div_ceil(2) - 1]) + f32::from(samples[k.div_ceil(2)]))
                    / 65536.0
            };
            assert!((sample - want).abs() < 1e-6, "idx {k}: {sample} vs {want}");
        }
    }

    #[test]
    fn decode_stereo_downmix_mean_and_downsample() {
        // 8 frames of stereo @ 4 Hz? no: 8000Hz; right plane inverted:
        // mono mean should cancel to zero everywhere.
        let l: Vec<i16> = (0..8i32).map(|i| (i * 4100) as i16).collect();
        let r: Vec<i16> = l.iter().map(|v| -v).collect();
        let path = write_stereo_wav("stereo.wav", 8_000, &l, &r);
        let got = decode_to_mono_f32(&path, 4_000, 1_000).expect("decodes");
        assert_eq!(got.target_rate, 4_000);
        // 8 src frames @8k -> 4 out @4k (positions 0,2,4,6; the odd
        // positions cancel; the final frame falls between taps).
        assert_eq!(got.samples.len(), 4);
        assert!(got.samples.iter().all(|s| s.abs() < 1e-6));
    }

    #[test]
    fn decode_cap_boundary_and_truncated_flag() {
        let samples: Vec<i16> = (0..24i32).map(|i| i.wrapping_mul(1301) as i16).collect();
        let path = write_mono_wav("cap.wav", 8_000, &samples);
        // same-rate mapping: exactly-cap == whole file (incl. held final
        // frame), no truncation reported
        let at = decode_to_mono_f32(&path, 8_000, 24).expect("cap at limit");
        assert_eq!(at.samples.len(), 24);
        assert!(!at.truncated);
        // cap-1: the file carries more audio than the cap fits
        let below = decode_to_mono_f32(&path, 8_000, 23).expect("below cap");
        assert_eq!(below.samples.len(), 23);
        assert!(below.truncated);
        // cap+1: file exhausted before the cap never lies
        let above = decode_to_mono_f32(&path, 8_000, 25).expect("above cap");
        assert_eq!(above.samples.len(), 24);
        assert!(!above.truncated);
    }

    #[test]
    fn decode_garbage_and_missing_fail_clean() {
        let root = tmp_root("decode-garbage");
        let bad = root.join("bad.wav");
        std::fs::write(&bad, vec![0u8; 220]).unwrap();
        assert!(matches!(
            decode_to_mono_f32(&bad, 16_000, 100),
            Err(AudioError::Unreadable) | Err(AudioError::Io(_))
        ));
        let missing = root.join("nope.wav");
        assert!(matches!(
            decode_to_mono_f32(&missing, 16_000, 100),
            Err(AudioError::Io(_))
        ));
    }

    #[test]
    fn decode_rejects_zero_target_and_zero_cap() {
        let samples: Vec<i16> = vec![0, 1, 2, 3];
        let path = write_mono_wav("rate-zero.wav", 8_000, &samples);
        assert!(decode_to_mono_f32(&path, 0, 100).is_err(), "rate 0");
        assert!(decode_to_mono_f32(&path, 16_000, 0).is_err(), "cap 0");
    }

    #[test]
    fn audio_error_display_is_stable() {
        assert_eq!(
            AudioError::Unreadable.to_string(),
            "audio container unreadable"
        );
        assert_eq!(
            AudioError::Io(std::io::ErrorKind::PermissionDenied).to_string(),
            "audio io error: PermissionDenied"
        );
    }
}
