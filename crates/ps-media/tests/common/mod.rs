//! Shared helpers for the `ps-media` integration tests.
//!
//! Real components only (AGENTS.md section 11 / section 18): every media
//! fixture is a real file written under the repository `_tmp` tree
//! (AGENTS.md section 15) by the real ffmpeg binary, or a real byte buffer
//! crafted in memory.  Nothing here is committed (section 16) and deleting
//! `_tmp` never affects the build.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Remove-on-success scratch directory; failures keep their artifacts.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Create a scratch run directory named after the test (section 15.2).
    pub fn new_named(name: &str) -> Self {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the unix epoch")
            .as_nanos();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-media")
            .join(format!("{name}-{}-{run_id}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the per-test scratch directory under _tmp");
        TempDir { path: dir }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// `<repo>/_tmp/tests/ps-media/<test-name>/<run-id>` (AGENTS.md section 15.2).
pub fn tmp_dir(name: &str) -> TempDir {
    TempDir::new_named(name)
}

/// Clear a PATH override for one process-local test.
///
/// # Safety
/// Process-wide mutation; callers must be the only test in the binary.
pub fn clear_path() {
    // SAFETY: each binary that uses this guard is built so that it contains a
    // single test, so no other thread observes the mutation, and the value is
    // restored by `PathGuard` before the process exits.
    unsafe { std::env::set_var("PATH", "") };
}

/// Restores the previous `PATH` when dropped.
pub struct PathGuard(Option<std::ffi::OsString>);

impl PathGuard {
    pub fn clear() -> Self {
        let previous = std::env::var_os("PATH");
        clear_path();
        Self(previous)
    }

    /// Replace `PATH` for the lifetime of the guard.
    pub fn set<T: AsRef<std::ffi::OsStr>>(value: T) -> Self {
        let previous = std::env::var_os("PATH");
        // SAFETY: single-test process, see `clear_path`.
        unsafe { std::env::set_var("PATH", value.as_ref()) };
        Self(previous)
    }
}

impl Drop for PathGuard {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => {
                // SAFETY: single-test process, see `clear_path`.
                unsafe { std::env::set_var("PATH", value) };
            }
            None => {
                // SAFETY: single-test process, see `clear_path`.
                unsafe { std::env::remove_var("PATH") };
            }
        }
    }
}

pub fn ffmpeg() -> PathBuf {
    ps_media::frames::FfmpegFrames::discover()
        .map(|backend| backend.binary().to_path_buf())
        .expect("ffmpeg must be discoverable on PATH for the ps-media integration tests")
}

pub fn ffprobe() -> PathBuf {
    ps_media::video::FfprobeBackend::discover()
        .map(|backend| backend.binary().to_path_buf())
        .expect("ffprobe must be discoverable on PATH for the ps-media integration tests")
}

/// Full ffmpeg invocation with caller-controlled inputs.
pub fn ffmpeg_output(binary: &Path, args: &[&str]) -> Output {
    Command::new(binary)
        .args(["-hide_banner", "-v", "error"])
        .args(args)
        .arg("-y")
        .stdin(Stdio::null())
        .output()
        .expect("spawn ffmpeg")
}

/// Run ffmpeg to produce `out`, asserting success (no silent skips).
pub fn ffmpeg_mux(binary: &Path, args: &[&str], out: &Path) -> PathBuf {
    let out_str = out.to_string_lossy();
    let output = ffmpeg_output(binary, &[args, &[out_str.as_ref()]].concat());
    assert!(
        output.status.success(),
        "ffmpeg fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let len = std::fs::metadata(out)
        .unwrap_or_else(|e| panic!("fixture {} missing: {e}", out.display()))
        .len();
    assert!(len > 0, "ffmpeg wrote an empty fixture");
    out.to_path_buf()
}

/// Encode one second of sine tone with caller-selected codec/muxer flags.
pub fn synth_audio(dir: &TempDir, name: &str, codec_args: &[&str]) -> PathBuf {
    let args = [
        &["-f", "lavfi", "-i", "sine=frequency=440:duration=1"][..],
        codec_args,
    ]
    .concat();
    ffmpeg_mux(&ffmpeg(), &args, &dir.file(name))
}

/// Video **and** audio in one container.  lavfi sources ignore `-t` as an
/// input option, so the durations MUST stay inside the source expressions
/// (a bare `sine` runs forever and once wrote a 661 MB file in a test run).
pub fn synth_video_with_audio(dir: &TempDir, name: &str, secs: u32) -> PathBuf {
    ffmpeg_mux(
        &ffmpeg(),
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc=duration={secs}:size=64x64:rate=5"),
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=440:duration={secs}"),
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "5",
            "-c:a",
            "aac",
        ],
        &dir.file(name),
    )
}

/// Video-only container (no audio stream at all).
pub fn synth_video_only(dir: &TempDir, name: &str, secs: u32) -> PathBuf {
    ffmpeg_mux(
        &ffmpeg(),
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc=duration={secs}:size=64x64:rate=5"),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "5",
        ],
        &dir.file(name),
    )
}

/// Tall noisy video: every frame is a keyframe and the JPEG per frame is
/// large, which is how the frame-lane byte caps get exercised for real.
/// `alls` is capped at 100 by the ffmpeg noise filter.
pub fn synth_noisy_video(dir: &TempDir, name: &str, size: &str, seconds: f64, gop: u32) -> PathBuf {
    let source = format!(
        "nullsrc=size={size}:duration={seconds}:rate=2,format=rgb24,noise=alls=100:allf=t+u"
    );
    ffmpeg_mux(
        &ffmpeg(),
        &[
            "-f",
            "lavfi",
            "-i",
            &source,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            &gop.to_string(),
            "-pix_fmt",
            "yuv420p",
        ],
        &dir.file(name),
    )
}

/// Write an ffmetadata file whose tags are `tag_len` bytes each, `count` of
/// them; muxing it into a container makes ffprobe emit > 4 MiB of JSON.
pub fn write_ffmetadata_flood(dir: &TempDir, name: &str, tag_len: usize, count: usize) -> PathBuf {
    let value = "A".repeat(tag_len);
    let mut text = String::from(";FFMEDIADATA=\n[METADATA]\n");
    for index in 0..count {
        text.push_str(&format!("tag{index}={value}\n"));
    }
    text.push_str("[/METADATA]\n");
    write_file(&dir.file(name), text.as_bytes())
}

/// Real container whose ffprobe JSON is deliberately larger than 4 MiB.
pub fn synth_oversized_probe_video(dir: &TempDir, seconds: u32) -> PathBuf {
    let meta = write_ffmetadata_flood(dir, "flood.txt", 131_072, 48);
    let meta_str = meta.to_string_lossy().to_string();
    ffmpeg_mux(
        &ffmpeg(),
        &[
            "-f",
            "ffmetadata",
            "-i",
            &meta_str,
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc=duration={seconds}:size=64x64:rate=5"),
            "-map",
            "1:v",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
        &dir.file("bloated.mkv"),
    )
}
/// Write `bytes` to `path`, creating parent directories.
pub fn write_file(path: &Path, bytes: &[u8]) -> PathBuf {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create fixture parent directory");
    }
    std::fs::write(path, bytes).expect("write fixture file");
    path.to_path_buf()
}

/// Read a whole fixture back from disk.
pub fn read_file(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("read fixture file")
}

/// Truncate an existing fixture to `len` bytes (section 23 truncated inputs).
pub fn truncate_to(path: &Path, len: usize) {
    let bytes = read_file(path);
    assert!(len <= bytes.len(), "truncate_to beyond end of file");
    write_file(path, &bytes[..len]);
}

pub struct Rng {
    state: u64,
    pub seed: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed | 1,
            seed,
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() % u64::try_from(bound).expect("bound fits in u64")) as usize
        }
    }

    pub fn byte(&mut self) -> u8 {
        (self.next_u64() >> 24) as u8
    }
}

/// Minimal failing-input reporter for the property helpers (section 7).
#[track_caller]
pub fn fail_with_seed(seed: u64, case: &str, detail: &str) -> ! {
    panic!("property failed seed={seed} case={case} detail={detail}");
}
/// Write a PPM (P6) raster of pure PRNG noise.
///
/// A single image file is a valid ffmpeg input with exactly one keyframe, so
/// the frame lane can be driven to a precise JPEG size (and therefore to a
/// precise byte-cap boundary) without encoding a multi-megabyte video.
pub fn synth_ppm(dir: &TempDir, name: &str, width: usize, height: usize, seed: u64) -> PathBuf {
    let header = format!("P6\n{width} {height}\n255\n");
    let mut rng = Rng::new(seed);
    let pixels = width
        .checked_mul(height)
        .and_then(|v| v.checked_mul(3))
        .expect("fixture pixel count fits");
    let head_len = header.len();
    let mut bytes = header.into_bytes();
    bytes.resize(pixels + head_len, 0);
    for slot in bytes[head_len..].iter_mut() {
        *slot = rng.byte();
    }
    write_file(&dir.file(name), &bytes)
}

/// Encode a PRNG-noise raster to JPEG with the real encoder.
pub fn synth_jpeg_noise(
    dir: &TempDir,
    name: &str,
    width: usize,
    height: usize,
    seed: u64,
) -> PathBuf {
    let stem = name
        .strip_suffix(".jpg")
        .or_else(|| name.strip_suffix(".jpeg"))
        .unwrap_or(name);
    let ppm = synth_ppm(dir, &format!("{stem}.ppm"), width, height, seed);
    let out = dir.file(name);
    let ppm_str = ppm.to_string_lossy().to_string();
    let out_str = out.to_string_lossy().to_string();
    let output = ffmpeg_output(&ffmpeg(), &["-i", &ppm_str, "-frames:v", "1", &out_str]);
    assert!(
        output.status.success(),
        "ffmpeg jpeg fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(out.is_file(), "ffmpeg wrote no JPEG fixture");
    out
}
