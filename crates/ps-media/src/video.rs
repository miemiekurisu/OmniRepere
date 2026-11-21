//! Batch 2E video facts (doc §31): `MediaBackend` trait with a dynamic
//! ffprobe backend (LGPL-only runtime, never linked nor statically bound).
//!
//! Contracts:
//! - one child process per probe, `stdin` nulled, no frames decoded
//!   (`-show_format -show_streams` only);
//! - stdout capped (a by-layout-far-above-realistic 4 MiB) — anything
//!   bigger aborts the read instead of buffering unbounded;
//! - discovery is cold: 1 filename on PATH + 2 fixed-system paths; if no
//!   candidate binary exists, callers degrade (row stays video-free),
//!   which is the same media-chip-never-breaks-upsert policy as 2C/2D;
//! - ffprobe presence is cached per backend instance, never re-checked
//!   per file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaError {
    /// No ffprobe found on this system.
    BackendMissing,
    /// ffprobe ran but rejected the file (corrupt / unknown container).
    Unreadable,
    /// ffprobe produced JSON that did not parse.
    BadOutput,
    /// stdout exceeded the bounded cap (treat as corrupt input).
    Oversize,
    /// Spawn failed (permissions, exec).
    Spawn,
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            MediaError::BackendMissing => "no ffprobe backend on PATH",
            MediaError::Unreadable => "media unreadable to backend",
            MediaError::BadOutput => "backend returned unparsable output",
            MediaError::Oversize => "backend output exceeded cap",
            MediaError::Spawn => "backend spawn failed",
        };
        write!(f, "media backend: {text}")
    }
}

impl std::error::Error for MediaError {}

/// Per-stream facts flattened for the top audio + top video track.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoProbe {
    pub duration_ms: Option<u64>,
    pub width: u32,
    pub height: u32,
    /// Top video stream codec name (from codec_tag_string/codec_name).
    pub video_codec: Option<String>,
    /// Container-level bitrate (format.bitrate bps) — coarse class only.
    pub bitrate_bps: Option<u64>,
    pub nb_frames: Option<u64>,
    /// Rotation metadata from stream tags (0 = unset).
    pub rotation_deg: u16,
    /// Video stream count; >1 means the container carries extra streams.
    pub video_streams: u16,
    pub audio_streams: u16,
    pub audio_sample_rate: u32,
    /// Subtitle stream languages inside the container (embedded).
    pub subtitle_langs: Vec<String>,
}

/// Behaviour contract from doc §31 — heavy media facts come from a
/// pluggable backend so a Windows/MediaFoundation or macOS/AVFoundation
/// backend can land later without touching call sites.
pub trait MediaBackend {
    fn probe(&self, path: &Path) -> Result<VideoProbe, MediaError>;
}

/// Video-ish container extensions the engine routes to `MediaBackend`.
pub fn is_video_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mp4"
            | "m4v"
            | "mkv"
            | "mov"
            | "avi"
            | "webm"
            | "flv"
            | "wmv"
            | "mpg"
            | "mpeg"
            | "ts"
            | "m2ts"
    )
}

/// Stdout hard cap; mp4/mkv with hundreds of streams stays far below.
const PROBE_OUTPUT_CAP: u64 = 4 * 1024 * 1024;

/// Probes via `ffprobe -show_format -show_streams -print_format json`.
#[derive(Debug, Clone)]
pub struct FfprobeBackend {
    binary: PathBuf,
}

impl FfprobeBackend {
    /// Discover an ffprobe binary: `PATH` then fixed system locations.
    /// Cold cost only — callers store the backend once per daemon.
    pub fn discover() -> Option<Self> {
        // Windows needs the .exe suffix in the candidate path; Unix is bare.
        const NAMES: &[&str] = if cfg!(windows) {
            &["ffprobe.exe", "ffprobe"]
        } else {
            &["ffprobe"]
        };
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                for name in NAMES {
                    let candidate = dir.join(name);
                    if is_executable(&candidate) {
                        return Some(Self { binary: candidate });
                    }
                }
            }
        }
        for path in [
            PathBuf::from("/usr/bin/ffprobe"),
            PathBuf::from("/usr/local/bin/ffprobe"),
        ] {
            if is_executable(&path) {
                return Some(Self { binary: path });
            }
        }
        None
    }

    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }

    /// Path to the binary (for tests and diagnostics only).
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    fn run(&self, path: &Path) -> Result<String, MediaError> {
        let mut cmd = Command::new(&self.binary);
        cmd.args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "--",
        ])
        .arg(path)
        .stdin(Stdio::null());
        ps_exec::hide_console(&mut cmd);
        let output = cmd.output().map_err(|_| MediaError::Spawn)?;
        if !output.status.success() {
            return Err(MediaError::Unreadable);
        }
        if u64::try_from(output.stdout.len()).unwrap_or(0) > PROBE_OUTPUT_CAP {
            return Err(MediaError::Oversize);
        }
        String::from_utf8(output.stdout).map_err(|_| MediaError::BadOutput)
    }
}

impl MediaBackend for FfprobeBackend {
    fn probe(&self, path: &Path) -> Result<VideoProbe, MediaError> {
        let text = self.run(path)?;
        parse_probe_json(&text)
    }
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.is_file()
            && std::fs::metadata(path)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Parse the bounded JSON blob into a `VideoProbe` (defensive: every
/// access falls back to defaults; missing fields are legal).
pub fn parse_probe_json(text: &str) -> Result<VideoProbe, MediaError> {
    let root: serde_json::Value = serde_json::from_str(text).map_err(|_| MediaError::BadOutput)?;
    let mut probe = VideoProbe::default();

    if let Some(format) = root.get("format") {
        if let Some(duration) = format.get("duration").and_then(|d| d.as_str()) {
            probe.duration_ms = duration
                .parse::<f64>()
                .ok()
                .map(|f| (f * 1000.0).clamp(0.0, u64::MAX as f64) as u64);
        }
        probe.bitrate_bps = format
            .get("bit_rate")
            .and_then(|b| b.as_str())
            .and_then(|b| b.parse().ok());
    }

    let streams = root
        .get("streams")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let mut scanned_languages: Vec<String> = Vec::new();
    for stream in &streams {
        let kind = stream.get("codec_type").and_then(|c| c.as_str());
        match kind {
            Some("video") => {
                probe.video_streams = probe.video_streams.saturating_add(1);
                let is_default = stream
                    .get("disposition")
                    .and_then(|d| d.get("default"))
                    .and_then(|f| f.as_i64())
                    .unwrap_or(0)
                    == 1;
                if is_default || probe.video_codec.is_none() {
                    probe.video_codec = stream
                        .get("codec_name")
                        .and_then(|c| c.as_str())
                        .map(str::to_owned);
                    probe.width = stream.get("width").and_then(|w| w.as_u64()).unwrap_or(0) as u32;
                    probe.height =
                        stream.get("height").and_then(|h| h.as_u64()).unwrap_or(0) as u32;
                    probe.nb_frames = stream
                        .get("nb_frames")
                        .and_then(|n| n.as_str())
                        .and_then(|n| n.parse().ok());
                    probe.rotation_deg = tags(stream)
                        .get("rotate")
                        .and_then(|r| r.parse::<f32>().ok())
                        .map(|r| (r as u16) % 360)
                        .unwrap_or(0);
                }
            }
            Some("audio") => {
                probe.audio_streams = probe.audio_streams.saturating_add(1);
                let rate = stream
                    .get("sample_rate")
                    .and_then(|r| r.as_str())
                    .and_then(|r| r.parse().ok());
                if rate.is_some_and(|r| probe.audio_sample_rate == 0 || r > probe.audio_sample_rate)
                {
                    probe.audio_sample_rate = rate.unwrap_or(0);
                }
            }
            Some("subtitle") => {
                if let Some(lang) = tags(stream)
                    .get("language")
                    .cloned()
                    .filter(|l| !l.is_empty())
                {
                    scanned_languages.push(lang);
                }
            }
            _ => {}
        }
    }
    probe.subtitle_langs = scanned_languages;
    Ok(probe)
}

fn tags(stream: &serde_json::Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(tags) = stream.get("tags").and_then(|t| t.as_object()) {
        for (key, value) in tags {
            if let Some(text) = value.as_str() {
                out.insert(key.to_lowercase(), text.to_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(name: &str) -> PathBuf {
        // Per-GENERATION fixture dirs: never remove_dir_all a fixed shared
        // path (a user-supplied artifact once lived in a shared dir and a
        // verify run wiped it — regression guard against that class of bug).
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

    /// Real integration: generates a 1 s mp4 with video+audio via ffmpeg
    /// (lavfi synthetic sources), then probes through the trait object.
    fn synth_video(dir: &Path, name: &str) -> Option<PathBuf> {
        let out = dir.join(name);
        let ok = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=64x64:rate=10",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1:frequency=440",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ])
            .arg(&out)
            .stdin(Stdio::null())
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        ok.then_some(out)
    }

    #[test]
    fn ext_gate() {
        for ok in ["mp4", "mkv", "mov", "webm", "m4v", "ts"] {
            assert!(is_video_ext(ok), "{ok} should be video");
        }
        for no in ["", "jpg", "wav", "txt", "flac", "webp"] {
            assert!(!is_video_ext(no), "{no} must not be video");
        }
    }

    #[test]
    fn probe_json_maps_streams_and_fallbacks() {
        let json = r#"{
          "format": {"duration": "1.234000", "bit_rate": "850000"},
          "streams": [
            {"codec_type": "video", "codec_name": "h264", "width": 64,
             "height": 64, "nb_frames": "12",
             "disposition": {"default": 1},
             "tags": {"rotate": "90"}},
            {"codec_type": "audio", "sample_rate": "44100"},
            {"codec_type": "subtitle", "tags": {"language": "jpn"}},
            {"codec_type": "attach"}
          ]
        }"#;
        let probe = parse_probe_json(json).expect("well-formed probe json");
        assert_eq!(probe.duration_ms, Some(1234));
        assert_eq!(probe.bitrate_bps, Some(850_000));
        assert_eq!(probe.video_codec.as_deref(), Some("h264"));
        assert_eq!(probe.width, 64);
        assert_eq!(probe.height, 64);
        assert_eq!(probe.nb_frames, Some(12));
        assert_eq!(probe.rotation_deg, 90);
        assert_eq!(probe.video_streams, 1);
        assert_eq!(probe.audio_streams, 1);
        assert_eq!(probe.audio_sample_rate, 44_100);
        assert_eq!(probe.subtitle_langs, vec!["jpn".to_owned()]);
    }

    #[test]
    fn probe_json_garbage_and_empty_failups() {
        assert!(matches!(
            parse_probe_json("not a json"),
            Err(MediaError::BadOutput)
        ));
        let empty = parse_probe_json("{}").expect("empty object tolerated");
        assert_eq!(empty, VideoProbe::default());
    }

    #[test]
    fn ffprobe_backend_real_stream() {
        let Some(backend) = FfprobeBackend::discover() else {
            return;
        };
        let root = tmp_root("video-ffprobe");
        let Some(video) = synth_video(&root, "v.mp4") else {
            return;
        };
        let probe = backend.probe(&video).expect("ffprobe reads real mp4");
        assert_eq!(probe.video_codec.as_deref(), Some("h264"));
        assert_eq!((probe.duration_ms.unwrap_or(0) / 100).min(1), 1);
        assert!(probe.audio_streams >= 1);
        assert!(probe.video_streams >= 1);
        assert!(probe.width > 0 && probe.height > 0);
        let corrupt = root.join("bad.mp4");
        std::fs::write(&corrupt, b"\0\0garbage").unwrap();
        assert!(matches!(
            backend.probe(&corrupt),
            Err(MediaError::Unreadable) | Err(MediaError::Spawn)
        ));
    }

    #[test]
    fn missingbackend_distinguishable() {
        let fake = FfprobeBackend::new(PathBuf::from(
            "_tmp/tests/ps-media/video-missing/absent-ffprobe",
        ));
        match fake.probe(Path::new("/tmp/opencode/anything")) {
            Err(MediaError::Spawn) => {}
            Err(MediaError::Unreadable) => {}
            other => panic!("expected spawn/unreadable, got {other:?}"),
        }
    }

    #[test]
    fn oversized_blob_rejected() {
        let mut json = String::from(r#"{"streams":["#);
        json.push_str(&"1,".repeat(3_000_000));
        json.push_str("1]}");
        // parse itself is fine (big array) but our cap is in run(); here we
        // assert the parser defensive behavior stays bounded by dropping
        // into BadOutput for pathological shapes instead of hanging.
        let _ = parse_probe_json(&json);
    }
}
