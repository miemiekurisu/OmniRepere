//! Batch 4B single-demux media fan-out.
//!
//! FFmpeg remains a separate child process (doc §31 process-isolation
//! ruling), while one invocation performs the sequential demux/decode and
//! writes three bounded outputs: keyframe JPEGs, an embedded-subtitle SRT,
//! and a bounded 16 kHz mono f32 audio track.  The decoded outputs are then
//! consumed by the existing photo, subtitle, and speech planes.

use std::io::Read;
use std::io::Seek as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::frames::{FRAMES_OUTPUT_CAP, FrameJpeg, VIDEO_FRAMES_MAX};
use crate::subtitle::{SubtitleCue, parse_srt_cued};
use crate::track::{DecodedTrack, TRACK_MAX_SECONDS_CEILING, TRACK_SAMPLE_RATE};

/// Hard disk ceiling for all pipeline scratch files, including the bounded
/// ffmpeg stderr capture that makes a rejected command diagnosable.
pub const PIPELINE_OUTPUT_CAP: usize = FRAMES_OUTPUT_CAP
    + crate::subtitle::SUBTITLE_TEXT_BUDGET_BYTES
    + TRACK_OUTPUT_CAP
    + PIPELINE_STDERR_CAP;

const SUBTITLE_OUTPUT_CAP: usize = crate::subtitle::SUBTITLE_TEXT_BUDGET_BYTES;
const TRACK_OUTPUT_CAP: usize = TRACK_MAX_SECONDS_CEILING as usize * TRACK_SAMPLE_RATE as usize * 4;
/// Minimum wall allowance for one fan-out pass.
const PIPELINE_WALL: std::time::Duration = std::time::Duration::from_secs(30);
/// Hard ceiling for one pass: a slow but still-progressing child (remote
/// share) may run up to here, then whatever it wrote is salvaged.
const PIPELINE_HARD_MAX: std::time::Duration = std::time::Duration::from_secs(300);
/// Outputs grew by nothing for this long (once the minimum wall passed):
/// the child is stuck, so it is killed instead of being punished for being
/// slow. Progress resets this clock, which is why a 1.45 GB file served at
/// 16 MB/s and one served at 60 MB/s are both allowed to finish.
const PIPELINE_STALL: std::time::Duration = std::time::Duration::from_secs(20);
/// Poll cadence for the child wait loop.
const PIPELINE_TICK: std::time::Duration = std::time::Duration::from_millis(50);
/// Bounded scratch for the child's stderr: a rejected command is diagnosable
/// without an unbounded log sink.
const PIPELINE_STDERR_CAP: usize = 1024 * 1024;
/// How much of that scratch is re-read once the child is gone.
const PIPELINE_STDERR_READ_BYTES: u64 = 2048;
/// How much stderr travels back to the caller's log line.
pub const PIPELINE_STDERR_TAIL_CHARS: usize = 400;
/// Name of the bounded stderr scratch inside one lane directory.
const STDERR_NAME: &str = "ffmpeg.stderr.log";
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

/// Which optional feed a fan-out lane carries. Used only for reporting:
/// a lane the container does not have is absence, not damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneKind {
    Frames,
    Subtitles,
    Audio,
}

impl LaneKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Frames => "frames",
            Self::Subtitles => "subtitles",
            Self::Audio => "audio",
        }
    }
}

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

/// What one fan-out pass produced, and how much of it is trustworthy.
#[derive(Debug, Default)]
pub struct PipelineOutcome {
    pub bundle: VideoBundle,
    /// Some lane produced partial bytes: the child exited non-zero, hit its
    /// deadline, or was killed on a stall. A lane the container simply does
    /// not have is reported through [`Self::absent_lanes`] instead -- that is
    /// a routine absence, not degraded output.
    pub degraded: bool,
    /// Tail of the child's stderr (bounded, single-lined) for the caller.
    pub stderr_tail: Option<String>,
    /// Requested lanes the container has no stream for, in request order.
    /// Bounded to one entry per lane (three at most).
    pub absent_lanes: Vec<LaneKind>,
}

/// One bounded ffmpeg process generates all three requested lane feeds.
///
/// An optional lane the container does not actually have (`0:s:0?` against a
/// file with no subtitle track, which is how a sidecar-`.srt` library looks)
/// makes ffmpeg reject the WHOLE command while it sets its outputs up: no
/// keyframes, no audio, nothing. That rejection happens before the input is
/// read, so it costs ~150 ms even for a multi-GB file on a remote share.
/// Because it is that cheap, a degraded multi-lane pass is retried once per
/// lane, and whatever the lanes did produce is kept.
#[allow(clippy::too_many_arguments)]
pub fn extract_video_bundle(
    video: &Path,
    ffmpeg: &Path,
    scratch_dir: &Path,
    max_frames: usize,
    max_audio_seconds: u64,
    include_subtitles: bool,
) -> Result<PipelineOutcome, PipelineError> {
    if max_frames == 0 && max_audio_seconds == 0 && !include_subtitles {
        return Ok(PipelineOutcome::default());
    }
    let work = unique_scratch(scratch_dir)?;
    let combined = extract_into_work(
        video,
        ffmpeg,
        &work,
        max_frames,
        max_audio_seconds,
        include_subtitles,
    );
    let lanes = usize::from(max_frames > 0)
        + usize::from(max_audio_seconds > 0)
        + usize::from(include_subtitles);
    // A degraded multi-lane pass is worth retrying per lane, including a pass
    // that produced nothing at all and therefore surfaced as Unreadable: that
    // is exactly what a container missing one mapped stream looks like.
    let splittable = lanes > 1
        && match &combined {
            Ok(outcome) => outcome.degraded,
            Err(PipelineError::Unreadable) => true,
            Err(_) => false,
        };
    let outcome = if splittable {
        split_lanes(
            video,
            ffmpeg,
            &work,
            max_frames,
            max_audio_seconds,
            include_subtitles,
        )
    } else {
        combined
    };
    remove_scratch(&work);
    outcome
}

/// One ffmpeg attempt for a chosen set of lanes.
///
/// Any lane that yielded nothing while the child was degraded stays
/// disengaged, so a partial pass never masquerades as a complete one.
fn extract_into_work(
    video: &Path,
    ffmpeg: &Path,
    work: &Path,
    max_frames: usize,
    max_audio_seconds: u64,
    include_subtitles: bool,
) -> Result<PipelineOutcome, PipelineError> {
    let video = crate::subtitle::lexically_normalized(video);
    let frames_path = work.join("frames.jpeg");
    let subtitle_path = work.join("subtitles.srt");
    let audio_path = work.join("audio.raw");
    let stderr_path = work.join(STDERR_NAME);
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
    // stderr goes to bounded scratch, not to a pipe and not to null: an
    // undrained pipe deadlocks the child once the OS buffer fills, and null
    // destroys the only record of *why* a command was rejected.
    let stderr_file = std::fs::File::create(&stderr_path).map_err(|_| PipelineError::Io)?;
    ps_exec::hide_console(&mut command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .map_err(|_| PipelineError::Missing)?;
    let status = wait_for_progress(
        &mut child,
        &[&frames_path, &subtitle_path, &audio_path],
        &stderr_path,
    );
    let degraded = !matches!(status, Some(status) if status.success());
    let stderr_tail = read_stderr_tail(&stderr_path);

    let mut bundle = VideoBundle::default();
    if max_frames > 0 {
        let keyframes = frames_from_stream(
            read_bounded_file(&frames_path, FRAMES_OUTPUT_CAP)?.unwrap_or_default(),
        );
        if !degraded || !keyframes.is_empty() {
            bundle.keyframes = Some(keyframes);
        }
    }
    if include_subtitles {
        let cues = read_bounded_file(&subtitle_path, SUBTITLE_OUTPUT_CAP)?
            .map(|bytes| parse_srt_cued(&bytes));
        if !degraded || cues.as_ref().is_some_and(|cues| !cues.is_empty()) {
            bundle.subtitle_engaged = true;
            bundle.cues = cues;
        }
    }
    if max_audio_seconds > 0 {
        let track = read_bounded_file(&audio_path, TRACK_OUTPUT_CAP)?.map(track_from_stream);
        if !degraded
            || track
                .as_ref()
                .is_some_and(|track| !track.samples.is_empty())
        {
            bundle.audio_engaged = true;
            bundle.track = track;
        }
    }
    if degraded && bundle.is_empty() {
        return Err(PipelineError::Unreadable);
    }
    Ok(PipelineOutcome {
        bundle,
        degraded,
        stderr_tail,
        absent_lanes: Vec::new(),
    })
}

/// Retries a rejected multi-lane command one lane at a time and keeps what
/// each lane yields. A container that lacks one of the mapped streams no
/// longer costs the other two. Bounded: at most one attempt per lane.
fn split_lanes(
    video: &Path,
    ffmpeg: &Path,
    work: &Path,
    max_frames: usize,
    max_audio_seconds: u64,
    include_subtitles: bool,
) -> Result<PipelineOutcome, PipelineError> {
    let plans = [
        (LaneKind::Frames, max_frames, 0_u64, false),
        (LaneKind::Audio, 0, max_audio_seconds, false),
        (LaneKind::Subtitles, 0, 0, include_subtitles),
    ];
    let mut merged = VideoBundle::default();
    let mut stderr_tail: Option<String> = None;
    let mut absent_lanes: Vec<LaneKind> = Vec::new();
    let mut partial = false;
    let mut produced = false;
    for (index, (kind, frames, audio, subtitles)) in plans.into_iter().enumerate() {
        if frames == 0 && audio == 0 && !subtitles {
            continue;
        }
        // A private scratch per lane: the output names are fixed, so a lane
        // must never re-read a leftover file written by the lane before it.
        let lane = work.join(format!("lane-{index}"));
        if std::fs::create_dir_all(&lane).is_err() {
            return Err(PipelineError::Io);
        }
        let attempt = extract_into_work(video, ffmpeg, &lane, frames, audio, subtitles);
        let outcome = match attempt {
            Ok(outcome) => outcome,
            // A lane the container does not have is absence, not damage.
            Err(PipelineError::Unreadable) => {
                // The rejected lane is still the best explanation on offer.
                if stderr_tail.is_none() {
                    stderr_tail = read_stderr_tail(&lane.join(STDERR_NAME));
                }
                absent_lanes.push(kind);
                continue;
            }
            Err(error) => return Err(error),
        };
        partial = partial || outcome.degraded;
        if stderr_tail.is_none() {
            stderr_tail = outcome.stderr_tail;
        }
        if !outcome.bundle.is_empty() {
            produced = true;
        }
        if let Some(keyframes) = outcome.bundle.keyframes {
            merged.keyframes = Some(keyframes);
        }
        if outcome.bundle.subtitle_engaged {
            merged.subtitle_engaged = true;
            merged.cues = outcome.bundle.cues;
        }
        if outcome.bundle.audio_engaged {
            merged.audio_engaged = true;
            merged.track = outcome.bundle.track;
        }
    }
    if !produced {
        return Err(PipelineError::Unreadable);
    }
    Ok(PipelineOutcome {
        bundle: merged,
        degraded: partial,
        stderr_tail,
        absent_lanes,
    })
}

/// Bounded child wait. The child is killed at the hard ceiling, once stderr
/// floods past its cap, or once the outputs have been silent for
/// [`PIPELINE_STALL`] after the minimum wall; new output bytes reset the
/// stall clock, so slowness alone never destroys a pass.
fn wait_for_progress(
    child: &mut std::process::Child,
    outputs: &[&Path],
    stderr_path: &Path,
) -> Option<std::process::ExitStatus> {
    let started = std::time::Instant::now();
    let mut last_progress = started;
    let mut written = 0_usize;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(started);
        if elapsed >= PIPELINE_HARD_MAX {
            break;
        }
        let produced = outputs
            .iter()
            .fold(0_usize, |total, path| total.saturating_add(file_size(path)));
        if produced > written {
            written = produced;
            last_progress = now;
        }
        let stalled =
            elapsed >= PIPELINE_WALL && now.duration_since(last_progress) >= PIPELINE_STALL;
        if file_size(stderr_path) > PIPELINE_STDERR_CAP || stalled {
            break;
        }
        std::thread::sleep(PIPELINE_TICK);
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Current size of a scratch file; absent or unreadable counts as empty.
fn file_size(path: &Path) -> usize {
    let bytes = std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// Tail of the ffmpeg stderr scratch, single-lined so one degraded pass
/// stays one log line. `None` when the child said nothing.
fn read_stderr_tail(path: &Path) -> Option<String> {
    let len = std::fs::metadata(path).ok()?.len();
    if len == 0 {
        return None;
    }
    let skip = len.saturating_sub(PIPELINE_STDERR_READ_BYTES);
    let want = len - skip;
    let mut file = std::fs::File::open(path).ok()?;
    if skip > 0 && file.seek(std::io::SeekFrom::Start(skip)).is_err() {
        return None;
    }
    let mut raw = Vec::with_capacity(usize::try_from(want).unwrap_or(0));
    file.take(want).read_to_end(&mut raw).ok()?;
    let flat: String = String::from_utf8_lossy(&raw)
        .chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect();
    let trimmed = flat.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(tail_chars(trimmed, PIPELINE_STDERR_TAIL_CHARS))
}

/// Last `max_chars` characters, always on a character boundary.
fn tail_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    text.char_indices()
        .nth(count - max_chars)
        .map_or_else(|| text.to_owned(), |(index, _)| text[index..].to_owned())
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
        let outcome = extract_video_bundle(&video, backend.binary(), &scratch, 2, 1, true)
            .expect("bounded media fan-out");
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
        let bundle = outcome.bundle;
        let keyframes = bundle.keyframes.expect("frame lane engaged");
        assert!(!keyframes.is_empty() && keyframes.len() <= 2);
        assert!(bundle.audio_engaged);
        // An embedded subtitle lane is only "engaged" when the container
        // really has a subtitle stream; the artifact library is sidecar-only,
        // so absence here is a valid outcome rather than a failed pass.
        let _ = bundle.subtitle_engaged;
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
            .expect("audio-bearing fan-out")
            .bundle;
        let track = bundle.track.expect("audio lane engaged");
        assert!(!track.samples.is_empty());
        assert!(bundle.keyframes.as_ref().is_some_and(|f| !f.is_empty()));
        let _ = std::fs::remove_dir_all(&input_dir);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// Muxes a deterministic video + audio container with NO subtitle stream.
    fn mux_streamless_video(dir: &Path, ffmpeg: &Path) -> PathBuf {
        let video = dir.join("no-subs.mp4");
        let mux = std::process::Command::new(ffmpeg)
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
            .expect("subtitle-less fixture mux");
        assert!(
            mux.status.success(),
            "fixture: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        video
    }

    #[test]
    fn subtitle_less_container_still_yields_keyframes_and_audio() {
        let Some(backend) = crate::frames::FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let input_dir = scratch_dir("pipeline-nosub-input");
        std::fs::create_dir_all(&input_dir).expect("input scratch");
        let video = mux_streamless_video(&input_dir, backend.binary());
        let scratch = scratch_dir("pipeline-nosub");
        // Regression (2026-10-20): the requested subtitle stream did not
        // exist, ffmpeg rejected the whole command at output-setup time, and
        // keyframes plus audio were discarded with it -- after which every
        // per-lane fallback re-read the multi-GB file again.
        let outcome = extract_video_bundle(&video, backend.binary(), &scratch, 1, 1, true)
            .expect("a missing optional lane must not cost the other lanes");
        assert!(
            !outcome.degraded,
            "a lane the container never had is absence, not damage"
        );
        assert_eq!(
            outcome.absent_lanes,
            vec![LaneKind::Subtitles],
            "the absent lane must still be reportable"
        );
        assert!(
            outcome
                .stderr_tail
                .as_deref()
                .is_some_and(|tail| !tail.is_empty()),
            "the child's reason must reach the caller"
        );
        let bundle = outcome.bundle;
        assert!(bundle.keyframes.as_ref().is_some_and(|f| !f.is_empty()));
        assert!(bundle.audio_engaged);
        assert!(
            bundle
                .track
                .as_ref()
                .is_some_and(|track| !track.samples.is_empty())
        );
        assert!(!bundle.subtitle_engaged, "an absent lane stays disengaged");
        assert!(
            !std::fs::read_dir(&scratch)
                .expect("scratch exists")
                .any(|entry| entry.is_ok())
        );
        let _ = std::fs::remove_dir_all(&input_dir);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// Muxes a deterministic video + audio container with a real embedded
    /// `mov_text` subtitle stream.
    fn mux_subtitled_video(dir: &Path, ffmpeg: &Path) -> PathBuf {
        let cues = dir.join("cue.srt");
        std::fs::write(
            &cues,
            "1\n00:00:00,000 --> 00:00:00,400\n\u{4f60}\u{597d}\u{4e16}\u{754c}\n\n2\n00:00:00,500 --> 00:00:00,900\n\u{6d4b}\u{8bd5}\u{5b57}\u{5e55}\n",
        )
        .expect("subtitle fixture");
        let video = dir.join("with-subs.mp4");
        let mux = std::process::Command::new(ffmpeg)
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
                "-i",
            ])
            .arg(&cues)
            .args([
                "-map", "0:v:0", "-map", "1:a:0", "-map", "2:0", "-c:v", "libx264", "-c:a", "aac",
                "-c:s", "mov_text", "-y",
            ])
            .arg(&video)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("subtitled fixture mux");
        assert!(
            mux.status.success(),
            "fixture: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        video
    }

    #[test]
    fn embedded_subtitle_stream_yields_cues() {
        let Some(backend) = crate::frames::FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let input_dir = scratch_dir("pipeline-subs-input");
        std::fs::create_dir_all(&input_dir).expect("input scratch");
        let video = mux_subtitled_video(&input_dir, backend.binary());
        let scratch = scratch_dir("pipeline-subs");
        // KI-2026-11-02-18: the 2026-11-02 run saw `cues=0` on every video.
        // That was a container without a subtitle stream, not a broken lane;
        // a container that really carries one must produce real cues.
        let outcome = extract_video_bundle(&video, backend.binary(), &scratch, 1, 1, true)
            .expect("subtitle-bearing fan-out");
        assert!(
            outcome.absent_lanes.is_empty(),
            "every requested lane exists: {:?}",
            outcome.absent_lanes
        );
        assert!(!outcome.degraded, "a complete pass is not degraded");
        let bundle = outcome.bundle;
        assert!(bundle.subtitle_engaged, "subtitle lane engaged");
        let cues = bundle.cues.as_ref().expect("cues present");
        assert_eq!(cues.len(), 2);
        assert!(
            cues.iter()
                .any(|cue| cue.text.contains("\u{4f60}\u{597d}\u{4e16}\u{754c}"))
        );
        assert!(cues.iter().all(|cue| !cue.text.is_empty()));
        assert!(bundle.keyframes.as_ref().is_some_and(|f| !f.is_empty()));
        assert!(bundle.audio_engaged);
        let _ = std::fs::remove_dir_all(&input_dir);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn no_lane_requested_never_touches_scratch() {
        let scratch = scratch_dir("pipeline-no-lanes");
        let outcome = extract_video_bundle(
            Path::new("_tmp/never.mp4"),
            Path::new("definitely-not-ffmpeg"),
            &scratch,
            0,
            0,
            false,
        )
        .expect("an empty request short-circuits");
        assert!(outcome.bundle.is_empty());
        assert!(!outcome.degraded);
        assert!(outcome.stderr_tail.is_none());
        assert!(!scratch.exists(), "no request means no scratch dir");
    }

    #[test]
    fn missing_binary_is_reported_as_missing() {
        let scratch = scratch_dir("pipeline-missing-binary");
        let error = extract_video_bundle(
            Path::new("_tmp/never.mp4"),
            Path::new("definitely-not-ffmpeg"),
            &scratch,
            1,
            0,
            false,
        )
        .expect_err("a missing tool cannot extract");
        assert!(matches!(error, PipelineError::Missing));
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn stderr_tail_is_capped_and_single_line() {
        let dir = scratch_dir("pipeline-stderr");
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join(STDERR_NAME);
        std::fs::write(&path, "first line\nsecond line with a reason\n".repeat(200))
            .expect("write stderr scratch");
        let tail = read_stderr_tail(&path).expect("tail");
        assert!(tail.chars().count() <= PIPELINE_STDERR_TAIL_CHARS);
        assert!(!tail.contains('\n') && !tail.contains('\r'));
        std::fs::write(&path, "").expect("truncate");
        assert!(read_stderr_tail(&path).is_none(), "silence is not a tail");
        std::fs::write(&path, "   \n").expect("whitespace");
        assert!(
            read_stderr_tail(&path).is_none(),
            "whitespace-only stderr is not a tail"
        );
        assert!(read_stderr_tail(Path::new("_tmp/absent.log")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_chars_cuts_on_character_boundaries() {
        assert_eq!(tail_chars("abc", 3), "abc");
        assert_eq!(tail_chars("abc", 4), "abc");
        assert_eq!(tail_chars("abc", 2), "bc");
        assert_eq!(tail_chars("", 0), "");
        // A multi-byte sequence at the cut point must not panic.
        assert_eq!(tail_chars("a\u{7167}\u{7247}", 2), "\u{7167}\u{7247}");
    }

    #[test]
    fn temp_probe_video_only_single_lane_frames() {
        let Some(backend) = crate::frames::FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let dir = scratch_dir("temp-probe-input");
        std::fs::create_dir_all(&dir).expect("input scratch");
        let video = dir.join("clip2.mp4");
        let mux = std::process::Command::new(backend.binary())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=64x64:rate=5",
                "-c:v",
                "libx264",
                "-y",
            ])
            .arg(&video)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("mux");
        assert!(
            mux.status.success(),
            "mux: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        let legacy = backend.keyframes(&video, 8).expect("legacy keyframes");
        let scratch = scratch_dir("temp-probe");
        let outcome = extract_video_bundle(&video, backend.binary(), &scratch, 8, 0, false)
            .expect("frames-only lane");
        let count = outcome.bundle.keyframes.as_ref().map_or(999, Vec::len);
        let legacy_lens: Vec<usize> = legacy.iter().map(|f| f.jpeg.len()).collect();
        let new_lens: Vec<usize> = outcome
            .bundle
            .keyframes
            .as_ref()
            .map(|frames| frames.iter().map(|f| f.jpeg.len()).collect())
            .unwrap_or_default();
        let hash_of = |frames: &[crate::frames::FrameJpeg]| -> Vec<u64> {
            frames
                .iter()
                .filter_map(|f| {
                    crate::frames::decode_rgb_frame(
                        &f.jpeg,
                        crate::photo::PHOTO_DECODE_MAX_PIXELS,
                        crate::photo::PHOTO_DECODE_MAX_AXIS,
                    )
                    .ok()
                    .and_then(|decoded| decoded.into_metrics())
                    .and_then(|metrics| metrics.phash)
                })
                .collect()
        };
        eprintln!(
            "PROBE legacy={} {:?} new={} {:?} hashes={:?}/{:?} degraded={} stderr={:?}",
            legacy.len(),
            legacy_lens,
            count,
            new_lens,
            hash_of(&legacy),
            outcome
                .bundle
                .keyframes
                .as_ref()
                .map_or_else(Vec::new, |f| hash_of(f)),
            outcome.degraded,
            outcome.stderr_tail
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&scratch);
    }
    #[test]
    fn file_size_counts_absent_paths_as_zero() {
        assert_eq!(file_size(Path::new("_tmp/absent-file")), 0);
        let dir = scratch_dir("pipeline-size");
        std::fs::create_dir_all(&dir).expect("scratch");
        std::fs::write(dir.join("x"), b"12345").expect("write");
        assert_eq!(file_size(&dir.join("x")), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lane_kind_labels_cover_every_variant() {
        assert_eq!(LaneKind::Frames.as_str(), "frames");
        assert_eq!(LaneKind::Subtitles.as_str(), "subtitles");
        assert_eq!(LaneKind::Audio.as_str(), "audio");
    }
}
