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

use symphonia::core::codecs::audio::AudioCodecId;
use symphonia::core::codecs::audio::well_known as wk;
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
        | StandardTag::TaggingDate(v) => {
            if tags.date.is_none() {
                tags.date = Some((**v).clone());
            }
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
        let base = "_tmp/tests/ps-media";
        let _ = std::fs::create_dir_all(base);
        let path = std::path::Path::new(base).join(name);
        let _ = std::fs::remove_dir_all(&path);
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
}
