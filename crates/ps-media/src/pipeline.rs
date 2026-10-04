//! Batch 4B single-demux media fan-out.
//!
//! FFmpeg remains a separate child process (doc §31 process-isolation
//! ruling), while one invocation performs the sequential demux/decode and
//! writes three bounded outputs: keyframe JPEGs, an embedded-subtitle SRT,
//! and a bounded 16 kHz mono f32 audio track.  The decoded outputs are then
//! consumed by the existing photo, subtitle, and speech planes.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::frames::{FRAMES_OUTPUT_CAP, FrameJpeg, VIDEO_FRAMES_MAX};
use crate::subtitle::{SubtitleCue, parse_srt_cued};
use crate::track::{DecodedTrack, TRACK_MAX_SECONDS_CEILING, TRACK_SAMPLE_RATE};

/// Hard disk ceiling for all pipeline scratch files.
pub const PIPELINE_OUTPUT_CAP: usize =
    FRAMES_OUTPUT_CAP + crate::subtitle::SUBTITLE_TEXT_BUDGET_BYTES + TRACK_OUTPUT_CAP;

const SUBTITLE_OUTPUT_CAP: usize = crate::subtitle::SUBTITLE_TEXT_BUDGET_BYTES;
const TRACK_OUTPUT_CAP: usize = TRACK_MAX_SECONDS_CEILING as usize * TRACK_SAMPLE_RATE as usize * 4;
const PIPELINE_WALL: std::time::Duration = std::time::Duration::from_secs(30);
const PUMP_CHUNK: usize = 64 * 1024;
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineError {
    Missing,
    Unreadable,
    Oversize,
    Io,
}

impl std::fmt::Display for PipelineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Missing => "no ffmpeg binary available",
            Self::Unreadable => "media rejected by the single-pass extractor",
            Self::Oversize => "media fan-out exceeded bounded caps",
            Self::Io => "media fan-out scratch IO failed",
        };
        f.write_str(text)
    }
}

impl std::error::Error for PipelineError {}

#[derive(Debug, Default, Clone)]
pub struct VideoBundle {
    pub keyframes: Option<Vec<FrameJpeg>>,
    pub cues: Option<Vec<SubtitleCue>>,
    pub track: Option<DecodedTrack>,
    pub subtitle_engaged: bool,
    pub audio_engaged: bool,
}

impl VideoBundle {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keyframes.as_ref().is_none_or(Vec::is_empty)
            && self.cues.as_ref().is_none_or(Vec::is_empty)
            && self
                .track
                .as_ref()
                .is_none_or(|track| track.samples.is_empty())
    }
}

fn read_bounded_file(path: &Path, cap: usize) -> Result<Option<Vec<u8>>, PipelineError> {
    if !path.is_file() {
        return Ok(None);
    }
    let file = std::fs::File::open(path).map_err(|_| PipelineError::Io)?;
    let mut raw = Vec::with_capacity(PUMP_CHUNK.min(cap.saturating_add(1)));
    file.take(u64::try_from(cap.saturating_add(1)).unwrap_or(u64::MAX))
        .read_to_end(&mut raw)
        .map_err(|_| PipelineError::Io)?;
    if raw.len() > cap {
        return Err(PipelineError::Oversize);
    }
    Ok(if raw.is_empty() { None } else { Some(raw) })
}

fn unique_scratch(scratch_dir: &Path) -> Result<PathBuf, PipelineError> {
    std::fs::create_dir_all(scratch_dir).map_err(|_| PipelineError::Io)?;
    for _ in 0..64 {
        let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let candidate = scratch_dir.join(format!(
            "video-fanout-{}-{}-{}",
            std::process::id(),
            nanos,
            sequence
        ));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(PipelineError::Io),
        }
    }
    Err(PipelineError::Io)
}

fn remove_scratch(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

fn frames_from_stream(mut stream: Vec<u8>) -> Vec<FrameJpeg> {
    let mut out = Vec::new();
    while out.len() < VIDEO_FRAMES_MAX
        && let Some(jpeg) = crate::frames::split_jpeg(&mut stream)
    {
        out.push(FrameJpeg {
            index: out.len(),
            jpeg,
        });
    }
    out
}

fn track_from_stream(bytes: Vec<u8>) -> DecodedTrack {
    let sample_bytes = bytes.len() - bytes.len() % 4;
    let samples = bytes[..sample_bytes]
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect();
    DecodedTrack {
        samples,
        target_rate: TRACK_SAMPLE_RATE,
        truncated: false,
    }
}

/// One bounded ffmpeg process generates all three requested lane feeds.
#[allow(clippy::too_many_arguments)]
pub fn extract_video_bundle(
    video: &Path,
    ffmpeg: &Path,
    scratch_dir: &Path,
    max_frames: usize,
    max_audio_seconds: u64,
    include_subtitles: bool,
) -> Result<VideoBundle, PipelineError> {
    if max_frames == 0 && max_audio_seconds == 0 && !include_subtitles {
        return Ok(VideoBundle::default());
    }
    let work = unique_scratch(scratch_dir)?;
    let result = extract_into_work(
        video,
        ffmpeg,
        &work,
        max_frames,
        max_audio_seconds,
        include_subtitles,
    );
    remove_scratch(&work);
    result
}

fn extract_into_work(
    video: &Path,
    ffmpeg: &Path,
    work: &Path,
    max_frames: usize,
    max_audio_seconds: u64,
    include_subtitles: bool,
) -> Result<VideoBundle, PipelineError> {
    let video = crate::subtitle::lexically_normalized(video);
    let frames_path = work.join("frames.jpeg");
    let subtitle_path = work.join("subtitles.srt");
    let audio_path = work.join("audio.raw");
    let mut command = Command::new(ffmpeg);
    command
        .args([
            "-v",
            "error",
            "-y",
            "-nostdin",
            "-skip_frame",
            "nokey",
            "-i",
        ])
        .arg(&video);
    if max_frames > 0 {
        command
            .args([
                "-map",
                "0:v:0?",
                "-vf",
                "scale=w=512:h=-2:force_original_aspect_ratio=decrease",
                "-frames:v",
                &max_frames.clamp(1, VIDEO_FRAMES_MAX).to_string(),
                "-c:v",
                "mjpeg",
                "-q:v",
                "4",
                "-fs",
                &FRAMES_OUTPUT_CAP.to_string(),
                "-f",
                "image2pipe",
            ])
            .arg(&frames_path);
    }
    if include_subtitles {
        command
            .args([
                "-map",
                "0:s:0?",
                "-fs",
                &SUBTITLE_OUTPUT_CAP.to_string(),
                "-f",
                "srt",
            ])
            .arg(&subtitle_path);
    }
    if max_audio_seconds > 0 {
        command
            .args([
                "-map",
                "0:a:0?",
                "-vn",
                "-ac",
                "1",
                "-ar",
                &TRACK_SAMPLE_RATE.to_string(),
                "-t",
                &max_audio_seconds
                    .clamp(1, TRACK_MAX_SECONDS_CEILING)
                    .to_string(),
                "-fs",
                &TRACK_OUTPUT_CAP.to_string(),
                "-f",
                "f32le",
            ])
            .arg(&audio_path);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| PipelineError::Missing)?;
    let deadline = std::time::Instant::now() + PIPELINE_WALL;
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break Ok(status);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break Err(PipelineError::Unreadable);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    if !matches!(status, Ok(status) if status.success()) {
        return Err(PipelineError::Unreadable);
    }

    let mut bundle = VideoBundle::default();
    if max_frames > 0 {
        bundle.keyframes = Some(frames_from_stream(
            read_bounded_file(&frames_path, FRAMES_OUTPUT_CAP)?.unwrap_or_default(),
        ));
    }
    if include_subtitles {
        bundle.subtitle_engaged = true;
        bundle.cues = read_bounded_file(&subtitle_path, SUBTITLE_OUTPUT_CAP)?
            .map(|bytes| parse_srt_cued(&bytes));
    }
    if max_audio_seconds > 0 {
        bundle.audio_engaged = true;
        bundle.track = read_bounded_file(&audio_path, TRACK_OUTPUT_CAP)?.map(track_from_stream);
    }
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staging_video() -> Option<std::path::PathBuf> {
        let staging = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("testfile_but_nocommit");
        std::fs::read_dir(&staging)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                matches!(
                    path.extension().and_then(|ext| ext.to_str()),
                    Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "ts")
                )
            })
    }

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-media")
            .join(format!("{name}-{}", std::process::id()))
    }

    #[test]
    fn empty_bundle_is_detected() {
        assert!(VideoBundle::default().is_empty());
        let filled = VideoBundle {
            keyframes: Some(vec![FrameJpeg {
                index: 0,
                jpeg: vec![1],
            }]),
            ..VideoBundle::default()
        };
        assert!(!filled.is_empty());
    }

    #[test]
    fn track_stream_round_trips_little_endian() {
        let bytes = [1.0f32.to_le_bytes(), 0.0f32.to_le_bytes()].concat();
        let track = track_from_stream(bytes);
        assert_eq!(track.samples, vec![1.0, 0.0]);
        assert_eq!(track.target_rate, TRACK_SAMPLE_RATE);
    }

    #[test]
    fn split_jpeg_stream_is_bounded() {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x01, 0x02, 0xFF, 0xD9];
        bytes.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE0, 0x03, 0xFF, 0xD9]);
        let frames = frames_from_stream(bytes);
        assert_eq!(frames.len(), 2);
    }

    #[test]
    fn extract_video_bundle_fans_out_real_media_and_cleans_scratch() {
        let Some(backend) = crate::frames::FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let Some(video) = staging_video() else {
            eprintln!("skip: no real-video artifact");
            return;
        };
        let scratch = scratch_dir("pipeline-real");
        let started = std::time::Instant::now();
        let bundle = extract_video_bundle(&video, backend.binary(), &scratch, 2, 1, true)
            .expect("bounded media fan-out");
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
        let keyframes = bundle.keyframes.expect("frame lane engaged");
        assert!(!keyframes.is_empty() && keyframes.len() <= 2);
        assert!(bundle.subtitle_engaged);
        assert!(bundle.audio_engaged);
        let track = bundle.track.expect("audio lane engaged");
        assert!(track.samples.len() <= TRACK_SAMPLE_RATE as usize);
        assert!(!std::path::Path::new(&scratch.join("video-fanout")).exists());
        assert!(
            !std::fs::read_dir(&scratch)
                .expect("scratch exists")
                .any(|entry| entry.is_ok())
        );
    }

    #[test]
    fn extract_video_bundle_rejects_missing_media_and_cleans_scratch() {
        let Some(backend) = crate::frames::FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let scratch = scratch_dir("pipeline-missing");
        let result = extract_video_bundle(
            std::path::Path::new("_tmp/missing.mp4"),
            backend.binary(),
            &scratch,
            1,
            0,
            true,
        );
        assert!(matches!(result, Err(PipelineError::Unreadable)));
        assert!(
            !std::fs::read_dir(&scratch)
                .expect("scratch exists")
                .any(|entry| entry.is_ok())
        );
    }

    #[test]
    fn extract_video_bundle_decodes_audio_despite_keyframe_skip() {
        let Some(backend) = crate::frames::FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let input_dir = scratch_dir("pipeline-audio-input");
        std::fs::create_dir_all(&input_dir).expect("input scratch");
        let video = input_dir.join("audio.mp4");
        let mux = std::process::Command::new(backend.binary())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=64x64:rate=5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
                "-y",
            ])
            .arg(&video)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("audio fixture mux");
        assert!(
            mux.status.success(),
            "audio fixture failed: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        let scratch = scratch_dir("pipeline-audio");
        let bundle = extract_video_bundle(&video, backend.binary(), &scratch, 1, 1, false)
            .expect("audio-bearing fan-out");
        let track = bundle.track.expect("audio lane engaged");
        assert!(!track.samples.is_empty());
        assert!(bundle.keyframes.as_ref().is_some_and(|f| !f.is_empty()));
        let _ = std::fs::remove_dir_all(&input_dir);
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
