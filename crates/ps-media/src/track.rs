//! Batch 4B-4 video audio track (doc §72): one ffmpeg process demuxes
//! and decodes the container's audio track to bounded 16 kHz mono f32 —
//! exactly the SpeechPlane input shape. The pump holds the sample cap
//! (seconds × rate) and kills the child at the bound; a junk container
//! or a video without an audio track degrades to a structured error.
//!
//! ffmpeg decodes instead of symphonia here: mkv/webm containers (the
//! video majority) have no symphonia demuxer, while mp4/aac lands on the
//! same code path anyway.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Bounded f32 samples for the SpeechPlane (cap seconds × 16 kHz).
pub const TRACK_SAMPLE_RATE: u32 = 16_000;

/// Total de-mux budget per video (doc §4B-4): the ASR lane never decodes
/// a full 24-min episode by default; DeepVisionScheduler backfill may
/// revisit this once the background budget exists.
pub const TRACK_MAX_SECONDS_DEFAULT: u64 = 600;

/// Hard upper clamp for the config knob (configs above this clamp down).
pub const TRACK_MAX_SECONDS_CEILING: u64 = 3_600;

/// Wall bound per decode run (a 10-min audio decode is ordinarily fast).
pub const TRACK_WALL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackError {
    /// No ffmpeg found on this system.
    Missing,
    /// ffmpeg rejected the file, the track vanished mid-read, or the
    /// video carries no audio stream at all.
    Unreadable,
    /// Stall past the wall bound (storage or decoder hang).
    Deadline,
}

impl std::fmt::Display for TrackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            TrackError::Missing => "no ffmpeg binary available",
            TrackError::Unreadable => "video audio track unreadable or absent",
            TrackError::Deadline => "audio track decode exceeded wall bound",
        };
        f.write_str(text)
    }
}

impl std::error::Error for TrackError {}

/// Discovers the ffmpeg binary for track extraction (same probe family
/// as the frame subtitle extractors; callers store it once).
pub fn discover_binary() -> Option<PathBuf> {
    const NAMES: &[&str] = if cfg!(windows) {
        &["ffmpeg.exe", "ffmpeg"]
    } else {
        &["ffmpeg"]
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in NAMES {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Decoded bounded audio track: mono f32 at [`TRACK_SAMPLE_RATE`].
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedTrack {
    pub samples: Vec<f32>,
    pub target_rate: u32,
    /// true when the cap stopped the demux before the container ended.
    pub truncated: bool,
}

/// Streams ≤ `max_seconds` of the first audio track as 16 kHz mono f32,
/// starting `start_seconds` in (fast container seek: pre-input `-ss`).
pub fn audio_track_f32(
    video: &Path,
    binary: &Path,
    start_seconds: u64,
    max_seconds: u64,
) -> Result<DecodedTrack, TrackError> {
    audio_track_f32_bounded(video, binary, start_seconds, max_seconds, TRACK_WALL)
}

pub fn audio_track_f32_bounded(
    video: &Path,
    binary: &Path,
    start_seconds: u64,
    max_seconds: u64,
    wall: Duration,
) -> Result<DecodedTrack, TrackError> {
    if max_seconds == 0 {
        return Err(TrackError::Unreadable);
    }
    let video = crate::subtitle::lexically_normalized(video);
    let cap_samples = (max_seconds.saturating_mul(u64::from(TRACK_SAMPLE_RATE))) as usize;
    let deadline = Instant::now() + wall;
    // -ss BEFORE -i = fast container seek (no decode of skipped video).
    // -map 0:a:0 fails fast when the container has no audio track; the
    // bounded pump is the resource guard, not ffmpeg flags.
    let mut command = Command::new(binary);
    command
        .args(["-v", "error", "-ss", &start_seconds.to_string(), "-i"])
        .arg(&video)
        .args([
            "-vn",
            "-map",
            "0:a:0",
            "-ac",
            "1",
            "-ar",
            &TRACK_SAMPLE_RATE.to_string(),
            "-f",
            "f32le",
            "-",
        ]);
    ps_exec::hide_console(&mut command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| TrackError::Missing)?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        return Err(TrackError::Unreadable);
    };
    let mut samples: Vec<f32> = Vec::with_capacity(cap_samples.min(16_000 * 60));
    // byte remainder: reads may split a 4-byte f32 across chunks
    let mut rem: Vec<u8> = Vec::with_capacity(4);
    let mut chunk = vec![0u8; 64 * 1024];
    let mut truncated = false;
    let mut io_fail = false;
    loop {
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err(TrackError::Deadline);
        }
        if samples.len() >= cap_samples {
            truncated = true;
            break;
        }
        match stdout.read(&mut chunk) {
            Ok(0) => break, // container ended
            Ok(n) => {
                // assemble full 4-float groups only; the tail (0-3 bytes)
                // waits for the next chunk and is dropped on EOF
                rem.extend_from_slice(&chunk[..n]);
                let whole = rem.len() - rem.len() % 4;
                let floats = whole / 4;
                let available = cap_samples.saturating_sub(samples.len());
                let take = floats.min(available);
                if take > 0 {
                    for f32_bytes in rem[..take * 4].as_chunks::<4>().0 {
                        samples.push(f32::from_le_bytes(*f32_bytes));
                    }
                }
                rem.drain(..take * 4);
            }
            Err(_) => {
                io_fail = true;
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if io_fail {
        return Err(TrackError::Unreadable);
    }
    // ffmpeg already resamples to 16 kHz; an empty stream means the map
    // found no audio (child exit status lost with kill) or silence-only
    // track — both degrade the lane the same way.
    if samples.is_empty() {
        return Err(TrackError::Unreadable);
    }
    Ok(DecodedTrack {
        samples,
        target_rate: TRACK_SAMPLE_RATE,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ffmpeg_binary() -> Option<PathBuf> {
        crate::frames::FfmpegFrames::discover().map(|b| b.binary().to_path_buf())
    }

    fn synth_video_with_audio(dir: &Path, name: &str, secs: u32) -> PathBuf {
        let binary = ffmpeg_binary().expect("ffmpeg must be on PATH for the track tests");
        let path = dir.join(name);
        // lavfi sources ignore the `-t` input option: durations MUST live
        // inside the source expressions (a bare `sine` runs forever and
        // this exact bug once wrote a 661 MB mp4 inside a test run).
        // Both streams come from their OWN lavfi input: `-map 1:v` with a
        // single input makes ffmpeg exit "Invalid input file index: 1.",
        // which previously made every decode test skip itself silently.
        let video_src = format!("testsrc=duration={secs}:size=64x64:rate=5");
        let audio_src = format!("sine=frequency=440:duration={secs}");
        let out = Command::new(&binary)
            .args([
                "-hide_banner",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &video_src,
                "-f",
                "lavfi",
                "-i",
                &audio_src,
            ])
            .args([
                "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "5",
                "-c:a", "aac", "-y",
            ])
            .arg(&path)
            .stdin(Stdio::null())
            .output()
            .expect("spawn ffmpeg to build the track fixture");
        assert!(
            out.status.success(),
            "track fixture mux failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(path.is_file(), "track fixture missing");
        path
    }

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn tmp_dir(name: &str) -> TempTestDir {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-media")
            .join(format!("{name}-{}-{run_id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempTestDir(dir)
    }

    #[test]
    fn track_decode_caps_samples_and_flags_truncation() {
        let binary = ffmpeg_binary().expect("ffmpeg must be on PATH for the track tests");
        let dir = tmp_dir("track-cap");
        let video = synth_video_with_audio(dir.path(), "with-audio.mp4", 3);
        // cap 1s < 3s source: exactly the cap, flagged truncated
        let decoded = audio_track_f32_bounded(&video, &binary, 0, 1, Duration::from_secs(10))
            .expect("decode");
        assert_eq!(decoded.samples.len(), 16000, "1s cap = 16000 samples");
        assert!(decoded.truncated);
        assert_eq!(decoded.target_rate, TRACK_SAMPLE_RATE);
        // cap above source: EOF wins, not truncated
        let full = audio_track_f32_bounded(&video, &binary, 0, 30, Duration::from_secs(15))
            .expect("decode");
        assert!(full.samples.len() > 16000);
        assert!(!full.truncated);
    }

    #[test]
    fn track_no_audio_and_junk_fail_structured() {
        let binary = ffmpeg_binary().expect("ffmpeg must be on PATH for the track tests");
        let dir = tmp_dir("track-fail");
        // video-only container
        let bare = dir.path().join("bare.mp4");
        let mux = Command::new(&binary)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=32x32:rate=5",
            ])
            .args(["-c:v", "libx264", "-y"])
            .arg(&bare)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .expect("mux");
        assert!(mux.status.success(), "bare mux");
        assert_eq!(
            audio_track_f32_bounded(&bare, &binary, 0, 5, Duration::from_secs(10)),
            Err(TrackError::Unreadable)
        );

        // junk bytes
        let junk = dir.path().join("junk.mp4");
        std::fs::write(&junk, vec![0u8; 128]).unwrap();
        assert_eq!(
            audio_track_f32_bounded(&junk, &binary, 0, 5, Duration::from_secs(10)),
            Err(TrackError::Unreadable)
        );

        // zero budget is a rejection, not a decode attempt
        assert_eq!(
            audio_track_f32_bounded(&bare, &binary, 0, 0, Duration::from_secs(10)),
            Err(TrackError::Unreadable)
        );
    }

    #[test]
    fn track_offset_seek_reads_tail_window() {
        let binary = ffmpeg_binary().expect("ffmpeg must be on PATH for the track tests");
        let dir = tmp_dir("track-seek");
        let video = synth_video_with_audio(dir.path(), "with-audio.mp4", 3);
        // start 1s, cap 1s: a mid-container window of exactly the cap
        let mid =
            audio_track_f32_bounded(&video, &binary, 1, 1, Duration::from_secs(10)).expect("seek");
        assert_eq!(mid.samples.len(), 16000);
        assert!(mid.truncated, "cap still rules at offset");
        // a start beyond the stream degrades structured (empty decode)
        assert_eq!(
            audio_track_f32_bounded(&video, &binary, 3600, 1, Duration::from_secs(10)),
            Err(TrackError::Unreadable)
        );
    }
}
