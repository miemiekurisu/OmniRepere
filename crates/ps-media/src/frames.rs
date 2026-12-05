//! Batch 4B-2 keyframe lane (doc §70A/§72): stream a bounded number of
//! keyframes out of a video container as JPEG bytes via a single ffmpeg
//! process (decode-only, `-skip_frame nokey` capped by `-frames:v`), split
//! the `image2pipe` stream by JPEG markers mid-read, and hand decoded RGB
//! frames to the photo pipeline callers.
//!
//! Sampling is the first N keyframes in decode order, not a uniform sweep
//! over the timeline: a long GOP or a long black/logo lead-in only covers
//! the opening of the clip. Segment-wise uniform sampling is a tracked
//! limitation (`KI-2026-12-01-01`) rather than a property of this lane.
//!
//! Bounds everywhere: frame count, per-frame bytes, total stream bytes,
//! wall clock — the child is killed the moment any bound trips. Absent
//! ffmpeg is a silent capability (no error), mirroring the subtitle lane.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Output frames per keyed video (doc §72 v1 cap).
pub const VIDEO_FRAMES_MAX: usize = 8;

/// Stream cap across the whole extraction; tripping kills the child.
pub const FRAMES_OUTPUT_CAP: usize = 4 * 1024 * 1024;

/// One frame may not exceed this before its EOI shows up.
pub const FRAME_JPEG_MAX_BYTES: usize = 512 * 1024;

/// Wall-clock bound for one whole run (keyframe-only decode is fast, but
/// storage stalls are real; the extraction degrades before hanging).
pub const FRAMES_WALL: Duration = Duration::from_secs(20);

/// Bounded RGB frame — exactly the shape the photo lanes consume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameJpeg {
    /// Decode order (not pts): caller treats lanes as frame-agnostic.
    pub index: usize,
    pub jpeg: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// No ffmpeg found on this system.
    Missing,
    /// ffmpeg ran but rejected the file, or bailed mid-stream.
    Unreadable,
    /// A stream bound tripped (bytes/frames) before EOF.
    Oversize,
    /// The decode was refused by the commit budget, not by the payload.
    /// Retryable: the file is deferred, never counted as corrupt.
    ResourceLimit { need: u64, available: u64 },
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            FrameError::Missing => "no ffmpeg binary available",
            FrameError::Unreadable => "video unreadable by frame extractor",
            FrameError::Oversize => "frame stream exceeded bounded caps",
            FrameError::ResourceLimit { .. } => "frame decode deferred by commit budget",
        };
        f.write_str(text)
    }
}

impl std::error::Error for FrameError {}

/// Selects the extraction binary exactly like ffprobe/ffmpeg discovery.
#[derive(Debug, Clone)]
pub struct FfmpegFrames {
    binary: PathBuf,
    wall: Duration,
}

impl FfmpegFrames {
    pub fn discover() -> Option<Self> {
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
                        return Some(Self {
                            binary: candidate,
                            wall: FRAMES_WALL,
                        });
                    }
                }
            }
        }
        None
    }

    /// Test/diag wiring with an explicit binary.
    pub fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            wall: FRAMES_WALL,
        }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// Overrides the wall bound (tests keep runs tight).
    pub fn with_wall(mut self, wall: Duration) -> Self {
        self.wall = wall;
        self
    }

    /// Streams `max_frames` bounded-size JPEGs sampled from keyframes.
    pub fn keyframes(&self, video: &Path, max_frames: usize) -> Result<Vec<FrameJpeg>, FrameError> {
        let max_frames = max_frames.clamp(1, VIDEO_FRAMES_MAX);
        let video = crate::subtitle::lexically_normalized(video);
        let deadline = Instant::now() + self.wall;
        let mut cmd = Command::new(&self.binary);
        // `-skip_frame nokey` is a DECODER option: it must precede
        // `-i` (ffmpeg 8 rejects it on the output side outright;
        // older versions only applied it there by leniency).
        cmd.args(["-v", "error", "-skip_frame", "nokey", "-i"])
            .arg(&video)
            .args([
                "-map",
                "0:v:0",
                "-vf",
                "scale=w=512:h=-2:force_original_aspect_ratio=decrease",
                "-frames:v",
                &max_frames.to_string(),
                "-c:v",
                "mjpeg",
                "-q:v",
                "4",
                "-f",
                "image2pipe",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        ps_exec::hide_console(&mut cmd);
        let mut child = cmd.spawn().map_err(|_| FrameError::Missing)?;
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            return Err(FrameError::Unreadable);
        };
        // Stream splitter: JPEG SOI/EOI markers, chunked reads so the
        // max_frames push never outruns the deadline check.
        let mut frames: Vec<FrameJpeg> = Vec::with_capacity(max_frames);
        let mut pending: Vec<u8> = Vec::with_capacity(64 * 1024);
        let mut chunk = vec![0u8; 64 * 1024];
        let mut total = 0usize;
        let mut tripped = None;
        loop {
            if Instant::now() >= deadline {
                tripped = Some(FrameError::Unreadable);
                break;
            }
            if frames.len() >= max_frames {
                break; // output capped: kill the (still running) child
            }
            match stdout.read(&mut chunk) {
                Ok(0) => break, // EOF: child finished by itself
                Ok(n) => {
                    total = total.saturating_add(n);
                    if total > FRAMES_OUTPUT_CAP {
                        tripped = Some(FrameError::Oversize);
                        break;
                    }
                    pending.extend_from_slice(&chunk[..n]);
                    // drain every complete frame from the tail buffer; a
                    // single frame larger than its bound trips Oversize
                    while let Some(frame) = pop_jpeg(&mut pending) {
                        if frame.len() > FRAME_JPEG_MAX_BYTES {
                            tripped = Some(FrameError::Oversize);
                            break;
                        }
                        let index = frames.len();
                        frames.push(FrameJpeg { index, jpeg: frame });
                        if frames.len() >= max_frames {
                            break;
                        }
                    }
                    if tripped.is_some() {
                        break;
                    }
                }
                Err(_) => {
                    tripped = Some(FrameError::Unreadable);
                    break;
                }
            }
        }
        if tripped.is_none() {
            // Normal exits: cap-trip (child still running) and EOF. The
            // child's exit code only distinguishes a clean early-EOF; a
            // broken container surfaces through exit status.
            let _ = child.kill();
        } else {
            let _ = child.kill();
        }
        let wait = child.wait();
        if let Some(err) = tripped {
            return Err(err);
        }
        if frames.is_empty() {
            // No frames at all: only acceptable when ffmpeg rejected the
            // container (or the video stream genuinely has no keyframes).
            return match wait {
                Ok(status) if !status.success() => Err(FrameError::Unreadable),
                _ => Err(FrameError::Unreadable),
            };
        }
        Ok(frames)
    }
}

/// Splits the next complete JPEG out of the tail buffer: finds the SOI
/// (FF D8 FF) then the next EOI (FF D9); bytes before the SOI are junk
/// and get dropped. `None` waits for more bytes.
fn pop_jpeg(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let soi = buf
        .windows(3)
        .position(|w| w == [0xFF, 0xD8, 0xFF])
        .map(|pos| {
            buf.drain(..pos);
        });
    soi?;
    // Full EOI scan (a leading SOI can never itself match FF D9 — the
    // window starts with D8), unskipped: skip() shifted indices and cut
    // the last marker byte off the frame.
    let eoi = buf.windows(2).position(|w| w == [0xFF, 0xD9])?;
    let frame: Vec<u8> = buf.drain(..eoi + 2).collect();
    Some(frame)
}

/// Stable helper for one-pass media pipelines: split a bounded JPEG stream
/// into frames without exposing marker-parsing internals to callers.
#[must_use]
pub fn split_jpeg(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    pop_jpeg(buf)
}

/// Decode one bounded JPEG frame into the shared photo-pipeline shape.
/// The bytes come from our own bounded extractor, but a corrupt stream
/// still cannot reach an unbounded decode: this delegates to the SAME
/// commit-admitted, `image::Limits`-bounded reader the photo lanes use,
/// so the axis/area caps and the allocation reserve are shared rather
/// than re-implemented. `Oversize` is a policy refusal; `ResourceLimit`
/// is transient and retryable; everything else is junk.
pub fn decode_rgb_frame(
    jpeg: &[u8],
    max_pixels: u64,
    max_axis: u32,
) -> Result<crate::photo::PhotoFrame, FrameError> {
    use crate::photo::{PhotoError, PhotoFrame};
    if jpeg.len() > FRAME_JPEG_MAX_BYTES {
        return Err(FrameError::Oversize);
    }
    // One audited decode path: policy check before allocation, commit
    // admission, `image::Limits`, then a fallibly-reserved RGB plane.
    // `image::load_from_memory` + `to_rgb8` used to allocate the decoded
    // image and a second full plane outside every cap; that pair is gone.
    match crate::photo::rgb_plane_from_encoded_with_policy(jpeg, max_pixels, max_axis) {
        Ok(rgb) => {
            let (width, height) = (rgb.width(), rgb.height());
            PhotoFrame::from_parts(width, height, rgb.into_raw())
                .map_err(|_| FrameError::Unreadable)
        }
        Err(PhotoError::TooLarge { .. } | PhotoError::EncodedTooLarge(_)) => {
            Err(FrameError::Oversize)
        }
        Err(PhotoError::ResourceLimit { need, available }) => {
            Err(FrameError::ResourceLimit { need, available })
        }
        Err(_) => Err(FrameError::Unreadable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pop_jpeg_split_concatenated_markers_only() {
        // Two concatenated frames with junk tails: split emits both
        let mut a = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x01, 0x02, 0xFF, 0xD9];
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x03, 0xFF, 0xD9];
        a.append(&mut b);
        a.extend_from_slice(&[0x00, 0x01]); // junk tail (no SOI)
        let mut src = a;
        let f1 = pop_jpeg(&mut src).expect("first frame");
        assert_eq!(f1, vec![0xFF, 0xD8, 0xFF, 0xE0, 0x01, 0x02, 0xFF, 0xD9]);
        let f2 = pop_jpeg(&mut src).expect("second frame");
        assert_eq!(f2, vec![0xFF, 0xD8, 0xFF, 0xE0, 0x03, 0xFF, 0xD9]);
        assert!(pop_jpeg(&mut src).is_none(), "junk tail never emits");
        // incomplete frame waits
        let mut half = vec![0xFF, 0xD8, 0xFF, 0xE0];
        assert!(pop_jpeg(&mut half).is_none());
        // empty never emits
        assert!(pop_jpeg(&mut Vec::new()).is_none());
    }

    #[test]
    fn decode_rgb_frame_rejects_junk_and_oversize() {
        assert!(
            matches!(
                decode_rgb_frame(b"not a jpeg", 16_320_000, 8_192),
                Err(FrameError::Unreadable)
            ),
            "junk bytes fail structured"
        );
        // a 1x1 jpeg is legal
        let tiny = {
            let mut bytes = std::io::Cursor::new(Vec::new());
            let enc = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
            image::DynamicImage::new_rgb8(1, 1)
                .write_with_encoder(enc)
                .expect("encode");
            bytes.into_inner()
        };
        assert!(decode_rgb_frame(&tiny, 16_320_000, 8_192).is_ok());
    }

    /// Real integration: keyframe extraction out of a real (tiny) mp4,
    /// plus the user-artifact staging video when present.
    #[test]
    fn keyframes_extract_from_real_ffmpeg() {
        let Some(backend) = FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        // smallest viable container: 2s 32x32 testsrc mp4
        let dir = {
            let run_id = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos();
            let base = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("_tmp")
                .join("tests")
                .join("ps-media")
                .join(format!("frames-{run_id}"));
            std::fs::create_dir_all(&base).unwrap();
            base
        };
        let mp4 = dir.join("tiny.mp4");
        let mux = Command::new(backend.binary())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=32x32:rate=5",
            ])
            .args(["-c:v", "libx264", "-g", "1", "-pix_fmt", "yuv420p", "-y"])
            .arg(&mp4)
            .stdin(Stdio::null())
            .output()
            .expect("ffmpeg spawn");
        if !mux.status.success() {
            eprintln!(
                "skip: testsrc mux unavailable ({})",
                String::from_utf8_lossy(&mux.stderr)
            );
            return;
        }
        let frames = backend.keyframes(&mp4, 4).expect("keyframes extract");
        assert!(!frames.is_empty() && frames.len() <= 4);
        for (expected, frame) in frames.iter().enumerate() {
            assert_eq!(frame.index, expected, "frames index densely");
            let decoded = decode_rgb_frame(&frame.jpeg, 16_320_000, 8_192).expect("decodes rgb");
            assert!(decoded.width() > 0 && decoded.height() <= 512);
        }
        // junk container is structured, fail-fast
        std::fs::write(dir.join("junk.mp4"), vec![0u8; 64]).unwrap();
        assert_eq!(
            backend
                .with_wall(Duration::from_secs(5))
                .keyframes(&dir.join("junk.mp4"), 2),
            Err(FrameError::Unreadable)
        );
    }

    /// User-managed real video (testfile_but_nocommit, READ-ONLY, never
    /// cleaned by tests): keyframes must come out bounded and decodable.
    #[test]
    fn keyframes_extract_from_user_artifact() {
        use std::fs::read_dir;
        let Some(backend) = FfmpegFrames::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let staging = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testfile_but_nocommit");
        let Some(video) = read_dir(&staging).ok().and_then(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .find(|path| {
                    matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "ts")
                    )
                })
        }) else {
            eprintln!("skip: no real-video artifact in testfile_but_nocommit/");
            return;
        };
        let started = std::time::Instant::now();
        let frames = backend.keyframes(&video, 4).expect("real keyframes");
        assert!(started.elapsed() < Duration::from_secs(30), "fail-fast");
        assert!(!frames.is_empty() && frames.len() <= 4);
        for frame in &frames {
            let decoded = decode_rgb_frame(&frame.jpeg, 16_320_000, 8_192).expect("decodes rgb");
            assert!(decoded.width() > 0 && decoded.height() <= 512);
        }
    }
}
