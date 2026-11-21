//! 4B-1 subtitle lane (doc §72 search evidence, "subtitle first"): a
//! video's dialogue text is the primary searchable content — indexed
//! before any decode-based lane (keyframes, ASR).
//!
//! Sources, cheapest first:
//! 1. sidecar files next to the video (`movie.mkv` → `movie.srt`,
//!    `.ass`, `.vtt`, and the common `movie.<lang>.srt` patterns) —
//!    zero child processes;
//! 2. embedded subtitle streams via a DYNAMIC `ffmpeg` child
//!    (stream copy `-c:s srt`, no video decode — cost is proportional
//!    to the text volume, like ffprobe facts).
//!
//! Everything is bounded: sidecar reads respect a byte budget, embedded
//! stdout is capped mid-read (child killed on overrun), parsers cap the
//! emitted dialogue text. The lane never panics a daemon — any failure
//! degrades the video to metadata-only evidence.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Hard byte budget for ONE video's subtitle text (sidecar read cap and
/// embedded-extraction cap are both derived from this). Real dialogue
/// tracks live an order of magnitude below (2 h ≈ 30–60 KiB); the cap
/// keeps a pathological sidecar from minting unbounded segments.
pub const SUBTITLE_TEXT_BUDGET_BYTES: usize = 512 * 1024;

/// Embedded-extraction stdout cap: budget + overhead slack, then the
/// child dies before buffering grows further.
const EMBED_OUTPUT_CAP: usize = SUBTITLE_TEXT_BUDGET_BYTES + 64 * 1024;

/// 64 KiB stdout pump chunk (read loop granularity).
const PUMP_CHUNK: usize = 64 * 1024;

/// Wall-clock budget for one embedded-subtitle child. Stream copy normally
/// completes with the text volume; a hung mux or decoder must not hold the
/// media worker and its stdout pipe open indefinitely.
pub const EMBEDDED_SUBTITLE_WALL: Duration = Duration::from_secs(20);

/// Sidecar subtitle extensions, cheapest-first dispatch order.
const SIDECAR_EXTS: [&str; 3] = ["srt", "vtt", "ass"];

/// Common language-qualified sidecar patterns (`movie.zh.srt` → these
/// cover zh/chs/cht/en/eng/jp/jpn/chi/ko…; anything else stays a
/// different file per the deterministic scan).
const SIDECAR_LANGS: [&str; 9] = ["zh", "chs", "cht", "en", "eng", "jp", "jpn", "chi", "ko"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubtitleError {
    /// No extractor on this system / no sidecar found.
    Missing,
    /// The container/extractor rejected the file.
    Unreadable,
    /// Text volume exceeded the budget.
    Oversize,
}

impl core::fmt::Display for SubtitleError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            SubtitleError::Missing => write!(f, "subtitle source missing"),
            SubtitleError::Unreadable => write!(f, "subtitle extraction failed"),
            SubtitleError::Oversize => write!(
                f,
                "subtitle text exceeds the {SUBTITLE_TEXT_BUDGET_BYTES}-byte budget"
            ),
        }
    }
}

impl std::error::Error for SubtitleError {}

/// All plausible sidecar candidates, deterministic order: plain name
/// first (`.srt` etc.), then `<stem>.<lang>.<ext>` (same ext order).
/// Missing extensions and directories are NOT filtered here — callers
/// check `is_file()`, so this stays pure + testable.
#[must_use]
pub fn sidecar_paths(video: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(stem) = video.file_stem().and_then(|stem| stem.to_str()) else {
        return out;
    };
    let Some(parent) = video.parent() else {
        return out;
    };
    for ext in SIDECAR_EXTS {
        out.push(parent.join(format!("{stem}.{ext}")));
    }
    for lang in SIDECAR_LANGS {
        for ext in SIDECAR_EXTS {
            out.push(parent.join(format!("{stem}.{lang}.{ext}")));
        }
    }
    out
}

/// Reads the FIRST existing sidecar and returns normalized dialogue lines.
/// `None` when no sidecar exists; `Some(Err)` when it does but reading
/// or the budget fails (the engine surfaces a per-video degrade).
pub fn read_sidecar_lines(
    video: &Path,
    budget: usize,
) -> Option<Result<Vec<String>, SubtitleError>> {
    read_sidecar_source(video, budget).map(|source| {
        let (candidate, raw) = source?;
        let lines = match candidate.extension().and_then(|e| e.to_str()) {
            Some("srt") => parse_srt(&raw),
            Some("vtt") => parse_vtt(&raw),
            Some("ass") | Some("ssa") => parse_ass(&raw),
            _ => return Err(SubtitleError::Unreadable),
        };
        Ok(lines)
    })
}

/// Timed variant of [`read_sidecar_lines`]: same source selection and
/// budget, cues instead of bare lines (doc §71 Batch 4C scene layer).
#[must_use]
pub fn read_sidecar_cues(
    video: &Path,
    budget: usize,
) -> Option<Result<Vec<SubtitleCue>, SubtitleError>> {
    read_sidecar_source(video, budget).map(|source| {
        let (candidate, raw) = source?;
        let cues = match candidate.extension().and_then(|e| e.to_str()) {
            Some("srt") => parse_srt_cued(&raw),
            Some("vtt") => parse_vtt_cued(&raw),
            Some("ass") | Some("ssa") => parse_ass_cued(&raw),
            _ => return Err(SubtitleError::Unreadable),
        };
        Ok(cues)
    })
}

fn read_sidecar_source(
    video: &Path,
    budget: usize,
) -> Option<Result<(PathBuf, Vec<u8>), SubtitleError>> {
    for candidate in sidecar_paths(video) {
        if !candidate.is_file() {
            continue;
        }
        match read_bounded_file(&candidate, budget) {
            Ok(raw) => return Some(Ok((candidate, raw))),
            Err(err) => return Some(Err(err)),
        }
    }
    None
}

fn read_bounded_file(path: &Path, budget: usize) -> Result<Vec<u8>, SubtitleError> {
    let limit = u64::try_from(budget).map_err(|_| SubtitleError::Unreadable)?;
    let file = File::open(path).map_err(|_| SubtitleError::Unreadable)?;
    let mut raw = Vec::with_capacity(PUMP_CHUNK.min(budget.saturating_add(1)));
    file.take(limit.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|_| SubtitleError::Unreadable)?;
    if raw.len() > budget {
        return Err(SubtitleError::Oversize);
    }
    Ok(raw)
}

/// SRT cues → dialogue lines: skip cue indices and timing lines
/// (`00:00:01,000 --> ...` is guaranteed not to parse numeric-index).
/// Delegates to [`parse_srt_cued`] — one code path, two shapes.
#[must_use]
pub fn parse_srt(bytes: &[u8]) -> Vec<String> {
    parse_srt_cued(bytes)
        .into_iter()
        .map(|cue| cue.text)
        .collect()
}

/// WebVTT: like SRT plus the `WEBVTT` header line; also skips cue
/// identifier lines (non-digit ids) that appear before timings.
/// Delegates to [`parse_vtt_cued`].
#[must_use]
pub fn parse_vtt(bytes: &[u8]) -> Vec<String> {
    parse_vtt_cued(bytes)
        .into_iter()
        .map(|cue| cue.text)
        .collect()
}

/// ASS/SSA `.ass`/`.ssa`: only `Dialogue:` lines, splitn(10) so commas
/// inside the text field survive; strip `{\...}` override blocks.
/// Delegates to [`parse_ass_cued`].
#[must_use]
pub fn parse_ass(bytes: &[u8]) -> Vec<String> {
    parse_ass_cued(bytes)
        .into_iter()
        .map(|cue| cue.text)
        .collect()
}

/// One timed subtitle cue (doc §71 Batch 4C "Movie → Scene"): the start
/// second is the ONLY grouping key the scene layer needs — cues arrive
/// in stream order, so monotonic starts are assumed as the format
/// guarantees (never re-sorted here; grouping is a single pass).
///
/// `start_s` saturates at `u32::MAX` for absurd timestamps — grouping
/// only ever compares it upstream, so saturation is harmless.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_s: u32,
    pub text: String,
}

/// One scene: cues grouped by ≥ [`SCENE_GAP_S`] dialogue gaps (or the
/// scene-text cap forcing an earlier break). `index` is 1-based and
/// contiguous; `start_s` is the first cue's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneSeg {
    pub index: u32,
    pub start_s: u32,
    pub text: String,
}

/// Scene gap: dialogue silence of at least this many seconds starts a
/// new scene. 90 s covers most train/fight montage cuts while keeping
/// ordinary cross-fades in one scene (4C v1 constant, tuned by probe).
pub const SCENE_GAP_S: u32 = 90;

/// Hard segment cap per video: scenes beyond this are dropped (the
/// lane stays bounded; MAX_SEGMENTS_PER_FILE on the engine side is the
/// second bound in the chain).
pub const SCENE_MAX_SCENES: usize = 512;

/// Scene text cap in chars: a scene is never merged with the NEXT one
/// merely to drain text — hitting the cap starts a new scene, so no
/// dialogue text is lost to truncation.
pub const SCENE_MAX_TEXT_CHARS: usize = 4 * 1024;

/// Parses `hh:mm:ss[,.,]fraction` (SRT comma, VTT dot, ASS dot/center
/// forms like `0:00:01.00`) into whole seconds. Saturating: the second
/// fields clamp at `u32::MAX` rather than erroring — grouping only
/// compares starts, so a clamped absurd stamp simply sits at the end.
/// `None` = not a timestamp at all.
#[must_use]
fn parse_timestamp_s(raw: &str) -> Option<u32> {
    let (h, rest) = raw.split_once(':')?;
    let (m, s_rest) = rest.split_once(':')?;
    let h: u32 = h.trim().parse().ok()?;
    let m: u32 = m.trim().parse().ok()?;
    // Drop the fraction part — commas (SRT) and dots (VTT/ASS) both.
    let s_str = s_rest.split([',', '.']).next().unwrap_or(s_rest);
    let s: u32 = s_str.trim().parse().ok()?;
    // Saturating, never checked: an absurd stamp must NOT void the cue's
    // text (lossy formats keep text at a rolling start); clamping to
    // u32::MAX puts it last, which is where a 999999999-hour stamp
    // belongs anyway.
    let secs = h
        .saturating_mul(3600)
        .saturating_add(m.saturating_mul(60))
        .saturating_add(s);
    Some(secs)
}

/// SRT cues → timed cues. Payload lines are emitted as their own cues
/// sharing the block's start (legacy `parse_srt` line granularity is
/// preserved exactly through `parse_srt`). Blocks without a usable
/// timestamp keep the last seen stamp, 0 initially — lossy formats
/// never lose text.
#[must_use]
pub fn parse_srt_cued(bytes: &[u8]) -> Vec<SubtitleCue> {
    let text = utf8_lossy_bounded(bytes);
    let mut out = Vec::new();
    let mut current_start = 0u32;
    for cue_block in text.split("\n\n") {
        let block_start = cue_block.lines().find_map(|line| {
            let line = line.trim();
            line.split_once("-->")
                .and_then(|(start_field, _)| parse_timestamp_s(start_field.trim()))
        });
        for line in cue_block.lines() {
            let line = line.trim();
            if line.is_empty() || line.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if line.contains("-->") {
                continue;
            }
            let stripped = strip_subtitle_markup(line);
            if !stripped.is_empty() {
                let start_s = block_start.unwrap_or(current_start);
                current_start = start_s;
                out.push(SubtitleCue {
                    start_s,
                    text: stripped,
                });
            }
        }
    }
    out
}

/// WebVTT cues → timed cues: same timestamp grammar as SRT (dot
/// fraction); the header cue is rung out of the busy path.
#[must_use]
pub fn parse_vtt_cued(bytes: &[u8]) -> Vec<SubtitleCue> {
    let text = utf8_lossy_bounded(bytes);
    let mut out = Vec::new();
    let mut current_start = 0u32;
    for cue_block in text.split("\n\n") {
        if cue_block.trim_start().starts_with("WEBVTT") {
            continue;
        }
        let mut start: Option<u32> = None;
        let mut payload = String::new();
        let mut timed = false;
        for line in cue_block.lines() {
            let line = line.trim();
            if let Some((start_field, _rest)) = line.split_once("-->") {
                if let Some(parsed) = parse_timestamp_s(start_field.trim()) {
                    start = Some(parsed);
                }
                timed = true;
                continue;
            }
            if timed {
                let stripped = strip_subtitle_markup(line);
                if !stripped.is_empty() {
                    payload.push_str(&stripped);
                    payload.push('\n');
                }
            }
        }
        let trimmed = payload.trim();
        if trimmed.is_empty() {
            continue;
        }
        let start_s = start.unwrap_or(current_start);
        current_start = start_s;
        out.push(SubtitleCue {
            start_s,
            text: trimmed.to_owned(),
        });
    }
    out
}

/// ASS/SSA → timed cues: `Dialogue:` field 1 is the start stamp
/// (`0:00:01.00`), field 9 the text. Malformed fields keep the text
/// with the rolling start, exactly like SRT.
#[must_use]
pub fn parse_ass_cued(bytes: &[u8]) -> Vec<SubtitleCue> {
    let text = utf8_lossy_bounded(bytes);
    let mut out = Vec::new();
    let mut current_start = 0u32;
    for line in text.lines() {
        let Some(dialogue) = line.strip_prefix("Dialogue:") else {
            continue;
        };
        let mut fields = dialogue.splitn(10, ',');
        let _layer = fields.next();
        // ASS field 1 is the start stamp (`0:00:01.00`); after
        // consuming layer + start, `nth(7)` lands on field 9 (text).
        let raw_start = fields.next().unwrap_or("");
        let text_field = fields.nth(7);
        let Some(text_field) = text_field else {
            continue;
        };
        let stripped = strip_subtitle_markup(text_field);
        if stripped.is_empty() {
            continue;
        }
        let start_s = parse_timestamp_s(raw_start.trim()).unwrap_or(current_start);
        current_start = start_s;
        out.push(SubtitleCue {
            start_s,
            text: stripped,
        });
    }
    out
}

/// Groups timed cues into scenes (doc §71 Batch 4C "Movie → Scene"):
/// a gap of ≥ `gap_s` seconds between consecutive cue STARTS opens a
/// new scene, as does a scene whose text hit `max_text_chars` (text
/// never truncates mid-scene — the next cue simply starts the next
/// scene). More than `max_scenes` scenes: further cues are DROPPED
/// (bounded segment minting; the engine-side segment cap is the second
/// bound). Ordering follows input; `index` is 1-based contiguous.
///
/// Cues whose start did NOT advance (timeloss formats, malformed
/// stamps) stay in the current scene — they can never open a gap.
#[must_use]
pub fn scene_group_cues(
    cues: &[SubtitleCue],
    max_text_chars: usize,
    gap_s: u32,
    max_scenes: usize,
) -> Vec<SceneSeg> {
    let max_text_chars = max_text_chars.max(1);
    let mut scenes: Vec<SceneSeg> = Vec::new();
    let mut current_text = String::new();
    let mut current_start = 0u32;
    let mut last_start: Option<u32> = None;
    let flush = |scenes: &mut Vec<SceneSeg>, text: &mut String, start: &mut u32| {
        let trimmed = text.trim();
        if !trimmed.is_empty() && scenes.len() < max_scenes {
            let index = u32::try_from(scenes.len() + 1).unwrap_or(u32::MAX);
            scenes.push(SceneSeg {
                index,
                start_s: *start,
                text: trimmed.to_owned(),
            });
        }
        text.clear();
    };
    for cue in cues {
        let gap_opened = last_start.is_some_and(|last| cue.start_s.saturating_sub(last) >= gap_s)
            && !current_text.is_empty();
        if gap_opened || current_text.chars().count() >= max_text_chars {
            flush(&mut scenes, &mut current_text, &mut current_start);
        }
        if scenes.len() >= max_scenes {
            return scenes;
        }
        if current_text.is_empty() {
            current_start = cue.start_s;
        } else {
            current_text.push(' ');
        }
        current_text.push_str(&cue.text);
        last_start = Some(cue.start_s);
    }
    flush(&mut scenes, &mut current_text, &mut current_start);
    scenes
}

/// Formats + subtitle markup: `<tags>` (i/b/font), `{\prop}` overrides,
/// `\N` hard-breaks — two passes, idempotent by construction.
#[must_use]
pub fn strip_subtitle_markup(line: &str) -> String {
    // {\-style} blocks and \N hard-breaks
    let mut text = String::with_capacity(line.len());
    let mut depth = 0usize;
    for c in line.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => text.push(c),
            _ => {}
        }
    }
    let text = text.replace("\\N", " ").replace(['\r', '\n'], " ");
    // <html-style> tags
    let mut html = String::with_capacity(text.len());
    depth = 0;
    for c in text.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => html.push(c),
            _ => {}
        }
    }
    html.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Groups dialogue lines into ≤ max_chars segments (one per line-idiom
/// boundary preserved: each cue is atomic; a segment only ever ends when
/// the NEXT full cue would overflow). Empty results yield no segments.
#[must_use]
pub fn dialogue_segments(lines: &[String], max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(1);
    let mut segments = Vec::new();
    let mut current = String::new();
    for line in lines {
        // A single line longer than the cap stays its own (capped, clean)
        // segment — an (old-era) subtitle data never gates search.
        let line = strip_subtitle_markup(line);
        if line.is_empty() {
            continue;
        }
        let truncated = if line.chars().count() > max_chars {
            line.chars().take(max_chars).collect::<String>()
        } else {
            line
        };
        let next_len = current.chars().count() + truncated.chars().count() + 1;
        if !current.is_empty() && next_len > max_chars {
            segments.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(&truncated);
    }
    if !current.is_empty() {
        segments.push(current);
    }
    segments
}

/// Windows-side ffmpeg cannot open inputs containing `\.\`/`\..\`
/// segments (observed: "Output file does not contain any stream"). Our
/// discovery/test layers legitimately build such paths (Env join ..\..),
/// so every spawn uses a cheap lexical normalization — no fs round-trip,
/// no verbatim `\\?\` churn.
pub(crate) fn lexically_normalized(video: &Path) -> PathBuf {
    use std::path::Component;
    let mut normalized = PathBuf::with_capacity(video.as_os_str().len());
    for component in video.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            part => normalized.push(part.as_os_str()),
        }
    }
    normalized
}

/// UTF-8 decode with lossy fallback — subtitle formats carry no valid
/// encoding guarantee (GBK/Big5 sidecars happen). \r\n normalizes to \n
/// here: every parser downstream splits on \n-sequence only, so mixed
/// CRLF payloads keep their cue boundaries.
fn utf8_lossy_bounded(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// Dynamic ffmpeg subtitle extraction backend (doc §31 MediaBackend
/// family). Discovery mirrors ffprobe: PATH then fixed system paths,
/// cold cost only.
#[derive(Debug, Clone)]
pub struct FfmpegSubtitleBackend {
    binary: PathBuf,
    wall: Duration,
}

impl FfmpegSubtitleBackend {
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
                            wall: EMBEDDED_SUBTITLE_WALL,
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
            wall: EMBEDDED_SUBTITLE_WALL,
        }
    }

    /// Overrides the embedded child wall budget (tests and tuned lanes).
    #[must_use]
    pub fn with_wall(mut self, wall: Duration) -> Self {
        self.wall = wall;
        self
    }

    /// Path to the binary (tests and diagnostics only).
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// Streams the first container subtitle track to SRT text (stream
    /// COPY: fast, no video decode) and parses it into dialogue lines.
    /// stdout is capped mid-read: on overrun the child is killed and the
    /// extraction degrades to Oversize.
    pub fn embedded_lines(&self, video: &Path) -> Result<Vec<String>, SubtitleError> {
        Ok(self
            .embedded_cues(video)?
            .into_iter()
            .map(|cue| cue.text)
            .collect())
    }

    /// Timed variant of [`embedded_lines`]: the streamed SRT is the
    /// same; scenes group on the start stamps (doc §71 Batch 4C).
    pub fn embedded_cues(&self, video: &Path) -> Result<Vec<SubtitleCue>, SubtitleError> {
        let stdout = self.spawn_and_cap(video)?;
        if stdout.len() > SUBTITLE_TEXT_BUDGET_BYTES {
            return Err(SubtitleError::Oversize);
        }
        Ok(parse_srt_cued(&stdout))
    }

    fn spawn_and_cap(&self, video: &Path) -> Result<Vec<u8>, SubtitleError> {
        let video = lexically_normalized(video);
        let mut cmd = Command::new(&self.binary);
        cmd.args(["-v", "quiet", "-i"])
            .arg(&video)
            .args(["-map", "0:s:0", "-f", "srt", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        ps_exec::hide_console(&mut cmd);
        let mut child = cmd.spawn().map_err(|_| SubtitleError::Missing)?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SubtitleError::Unreadable);
        };

        // The reader owns the pipe and the watchdog owns the process. The
        // watchdog can terminate a child whose stdout read is blocked, while
        // the reader still bounds stdout before any process wait can deadlock.
        let terminate = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let reader_terminate = Arc::clone(&terminate);
        let reader_timed_out = Arc::clone(&timed_out);
        let (tx, rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut stdout = stdout;
            let mut capped = Vec::with_capacity(PUMP_CHUNK);
            let mut chunk = vec![0u8; PUMP_CHUNK];
            loop {
                match stdout.read(&mut chunk) {
                    Ok(0) => {
                        let result = if reader_timed_out.load(Ordering::SeqCst) {
                            Err(SubtitleError::Unreadable)
                        } else {
                            Ok(capped)
                        };
                        let _ = tx.send(result);
                        return;
                    }
                    Ok(n) => {
                        if capped.len() + n > EMBED_OUTPUT_CAP {
                            reader_terminate.store(true, Ordering::SeqCst);
                            let _ = tx.send(Err(SubtitleError::Oversize));
                            return;
                        }
                        capped.extend_from_slice(&chunk[..n]);
                    }
                    Err(_) => {
                        reader_terminate.store(true, Ordering::SeqCst);
                        let _ = tx.send(Err(SubtitleError::Unreadable));
                        return;
                    }
                }
            }
        });
        let watchdog_terminate = Arc::clone(&terminate);
        let watchdog_timed_out = Arc::clone(&timed_out);
        let wall = self.wall;
        let watchdog = thread::spawn(move || -> Result<(), SubtitleError> {
            let deadline = Instant::now() + wall;
            loop {
                if watchdog_timed_out.load(Ordering::SeqCst) || Instant::now() >= deadline {
                    watchdog_timed_out.store(true, Ordering::SeqCst);
                    watchdog_terminate.store(true, Ordering::SeqCst);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SubtitleError::Unreadable);
                }
                if watchdog_terminate.load(Ordering::SeqCst) {
                    let _ = child.kill();
                    return match child.wait() {
                        Ok(status) if status.success() => Ok(()),
                        Ok(_) => Err(SubtitleError::Unreadable),
                        Err(_) => Err(SubtitleError::Unreadable),
                    };
                }
                match child.try_wait() {
                    Ok(Some(status)) => {
                        return if status.success() {
                            Ok(())
                        } else {
                            Err(SubtitleError::Unreadable)
                        };
                    }
                    Ok(None) => {}
                    Err(_) => {
                        watchdog_terminate.store(true, Ordering::SeqCst);
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(SubtitleError::Unreadable);
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
        });

        let read_result: Result<Vec<u8>, SubtitleError> =
            rx.recv().map_err(|_| SubtitleError::Unreadable)?;
        terminate.store(true, Ordering::SeqCst);
        let status_result = watchdog.join().unwrap_or(Err(SubtitleError::Unreadable));
        let _ = reader.join();

        match (read_result, status_result) {
            (Ok(stdout), Ok(())) if stdout.len() <= SUBTITLE_TEXT_BUDGET_BYTES => Ok(stdout),
            (Ok(_), Ok(())) => Err(SubtitleError::Oversize),
            (Err(err), _) => Err(err),
            (Ok(_), Err(err)) => Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-media")
            .join(format!(
                "{name}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `b"..."` cannot carry non-ASCII; CJK payloads go through this.
    fn c_str(text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    #[test]
    fn parse_srt_skips_index_and_timings_strips_markup() {
        let raw = c_str(
            "1\r\n00:00:01,000 --> 00:00:02,000\r\n鲨鱼巡逻<i>珊瑚礁</i>\r\n第二行文本\r\n\r\n2\r\n00:00:02,500 --> 00:00:03,000\r\n黑边字幕\r\n",
        );
        let lines = parse_srt(&raw);
        assert_eq!(
            lines,
            vec![
                "鲨鱼巡逻珊瑚礁".to_owned(),
                "第二行文本".to_owned(),
                "黑边字幕".to_owned(),
            ]
        );
        // empty never panics; a mid-timing cut may surface partial tokens but
        // must stay panic-free (degradation contract, not parse rejection)
        assert!(parse_srt(b"").is_empty());
        let _cut = parse_srt(b"1\r\n00:0");
        // pure-noise payload (no timings) still yields its text lines
        let noisy = parse_srt(b"1\nrandom text\n");
        assert_eq!(noisy, vec!["random text".to_owned()]);
        // fuzzer corpus regression (AGENTS §8): invalid UTF-8 bytes become
        // U+FFFD via lossy decoding — output may expand up to 3x input but
        // must stay panic-free and line-bounded.
        let lossy = parse_srt(&[b'\n', 0xA5]);
        assert!(lossy.len() <= 2);
        assert!(lossy.iter().map(|l| l.len()).sum::<usize>() <= 3 * 2);
    }

    #[test]
    fn parse_vtt_skips_header_and_notes() {
        let raw = c_str(
            "WEBVTT\r\n\r\nNOTE this is a comment track\r\n\r\ncue-id-1\r\n00:01.000 --> 00:02.000\r\n<admin>斑马</admin> 慢镜头\r\n",
        );
        let lines = parse_vtt(&raw);
        assert_eq!(lines, vec!["斑马 慢镜头".to_owned()]);
        assert!(parse_vtt(b"WEBVTT\n\n").is_empty());
    }

    #[test]
    fn parse_ass_dialogue_only_commas_survive() {
        let raw = c_str(
            "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,一头 {\\an8}老虎，斑马尽在\\N草地上\nComment: 0,0:00:05.00,0:00:06.00,Default,,0,0,0,,不要这条注释\nDialogue: 0,0:00:03.00,0:00:04.00,Default,,0,0,0,,三行短句\n",
        );
        let lines = parse_ass(&raw);
        assert_eq!(
            lines,
            vec![
                "一头 老虎，斑马尽在 草地上".to_owned(),
                "三行短句".to_owned(),
            ]
        );
    }

    #[test]
    fn strip_markup_is_idempotent_and_never_panic() {
        let once = strip_subtitle_markup("<i>文本</i>{\\pos(1,2)}尾");
        assert_eq!(once, "文本尾");
        assert_eq!(strip_subtitle_markup(&once), once);
    }

    #[test]
    fn dialogue_segments_preserve_cue_atomicity_and_caps() {
        let lines: Vec<String> = vec![
            "一二三四五".to_owned(),
            "甲乙丙丁".to_owned(),
            "A".to_owned(),
        ];
        let segments = dialogue_segments(&lines, 10);
        // cue-atomic: "一二三四五 甲乙丙丁" = 10 chars fits; "A" overflows alone
        assert_eq!(
            segments,
            vec!["一二三四五 甲乙丙丁".to_owned(), "A".to_owned()]
        );
        // oversized single cue is capped, never dropped
        let huge = "斑".repeat(40);
        let capped = dialogue_segments(&[huge], 10);
        assert_eq!(capped, vec!["斑".repeat(10)]);
        assert!(dialogue_segments(&[], 10).is_empty());
        assert_eq!(
            dialogue_segments(&["单行".to_owned()], 0).len(),
            1,
            "chunk cap never zero-panics"
        );
    }

    #[test]
    fn sidecar_paths_cover_plain_and_lang_variants() {
        let dir = tmp_dir("sidecar");
        let video = dir.join("电影.mkv");
        let paths = sidecar_paths(&video);
        assert_eq!(paths[0], dir.join("电影.srt"));
        assert!(paths.contains(&dir.join("电影.vtt")));
        assert!(paths.contains(&dir.join("电影.zh.srt")));
        assert!(paths.contains(&dir.join("电影.eng.ass")));
        // non-file stem still yields deterministic same-parent candidates
        let weird = dir.join("");
        let weird_paths = sidecar_paths(&weird);
        assert!(
            !weird_paths.is_empty() && weird_paths[0].to_string_lossy().ends_with(".srt"),
            "empty-stem candidates stay legal names: {weird_paths:?}"
        );
    }

    #[test]
    fn read_sidecar_picks_first_existing_and_enforces_budget() {
        let dir = tmp_dir("sidecar-read");
        let video = dir.join("movie.mkv");
        std::fs::write(
            dir.join("movie.vtt"),
            "WEBVTT\n\n00:01.000 --> 00:02.000\r\nvtt 对白\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("movie.srt"),
            "1\n00:00:01,000 --> 00:00:02,000\nsrt 对白\n",
        )
        .unwrap();
        let lines = read_sidecar_lines(&video, SUBTITLE_TEXT_BUDGET_BYTES)
            .expect("sidecar exists")
            .expect("budget ok");
        assert_eq!(
            lines,
            vec!["srt 对白".to_owned()],
            "srt outranks vtt in dispatch order"
        );
        // budget refusal is structured, never a panic
        let oversized = read_sidecar_lines(&video, 5);
        assert_eq!(oversized, Some(Err(SubtitleError::Oversize)));
        // absent family → None (caller keeps metadata-only rules)
        let lonely = dir.join("no-subs.mkv");
        assert!(read_sidecar_lines(&lonely, SUBTITLE_TEXT_BUDGET_BYTES).is_none());
    }

    #[test]
    fn sidecar_budget_boundary_is_inclusive() {
        let dir = tmp_dir("sidecar-budget-boundary");
        let video = dir.join("movie.mkv");
        std::fs::write(dir.join("movie.srt"), b"1234567890").unwrap();

        assert_eq!(
            read_sidecar_lines(&video, 9),
            Some(Err(SubtitleError::Oversize))
        );
        assert_eq!(read_sidecar_lines(&video, 10), Some(Ok(Vec::new())));
        assert_eq!(read_sidecar_lines(&video, 11), Some(Ok(Vec::new())));
        assert_eq!(
            read_sidecar_cues(&video, 9),
            Some(Err(SubtitleError::Oversize))
        );
        assert_eq!(read_sidecar_cues(&video, 10), Some(Ok(Vec::new())));
    }

    #[cfg(unix)]
    #[test]
    fn embedded_child_wall_deadline_terminates_hung_extractor() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tmp_dir("embed-hang");
        let script = dir.join("hang.sh");
        std::fs::write(&script, "#!/bin/sh\nwhile :; do :; done\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let backend = FfmpegSubtitleBackend::new(script).with_wall(Duration::from_millis(150));
        let started = Instant::now();
        assert_eq!(
            backend.embedded_lines(&dir.join("missing.mkv")),
            Err(SubtitleError::Unreadable)
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "hung child must hit the wall deadline"
        );
    }

    #[test]
    fn lexical_normalization_resolves_relative_segments() {
        // This crate's manifest dir is crates/ps-media — env-style path with .. inside
        let upstream = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("x.txt");
        let normalized = lexically_normalized(&upstream);
        assert!(
            !normalized.as_os_str().to_string_lossy().contains(".."),
            "{normalized:?}"
        );
        assert!(normalized.ends_with("_tmp\\x.txt") || normalized.ends_with("_tmp/x.txt"));
        assert!(
            path_absolutisted(&normalized),
            "no drive prefix lost: {normalized:?}"
        );
        assert!(!lexically_normalized(Path::new("rel\\..\\b")).is_absolute());
        if cfg!(windows) {
            // Backslash folds lexically ONLY on the platform that defines
            // it as a separator.
            assert_eq!(
                lexically_normalized(Path::new("a\\..\\b")),
                lexically_normalized(Path::new("b"))
            );
        } else {
            // Unix: a backslash is a legal filename byte; lexical folding
            // must not reinterpret it (doc §34 — no lossy cross-platform
            // path identity).
            assert_eq!(
                lexically_normalized(Path::new("a\\..\\b")).as_os_str(),
                std::ffi::OsStr::new("a\\..\\b")
            );
        }
    }

    fn path_absolutisted(path: &Path) -> bool {
        use std::path::Component;
        path.components()
            .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
    }

    /// Embedded extraction with the real ffmpeg binary (stream copy of an
    /// srt track out of a generated mkv). Skips clean when ffmpeg is absent.
    #[test]
    fn embedded_lines_extracts_srt_track_via_real_ffmpeg() {
        let Some(backend) = FfmpegSubtitleBackend::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let dir = tmp_dir("embed");
        let cue = dir.join("cue.srt");
        std::fs::write(&cue, "1\n00:00:00,000 --> 00:00:00,500\n鲨鱼, 夜里\n").unwrap();
        let mkv = dir.join("tiny.mkv");
        let mux = Command::new(backend.binary())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=64x64:d=1",
                "-i",
            ])
            .arg(&cue)
            .args([
                "-map", "0:v", "-map", "1:s:0", "-c:v", "ffv1", "-c:s", "srt", "-y",
            ])
            .arg(&mkv)
            .stdin(Stdio::null())
            .output()
            .expect("ffmpeg spawn");
        assert!(
            mux.status.success(),
            "mux failed: {}",
            String::from_utf8_lossy(&mux.stderr)
        );
        let lines = backend.embedded_lines(&mkv).expect("embedded srt extracts");
        assert!(
            lines.iter().any(|line| line.contains("鲨鱼")),
            "embedded dialogue must flow: {lines:?}"
        );
        // no subtitle stream → the extraction is a structured Unreadable
        let no_subs = dir.join("bare.mkv");
        Command::new(backend.binary())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=64x64:d=1",
                "-c:v",
                "ffv1",
                "-y",
            ])
            .arg(&no_subs)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .expect("bare mkv mux");
        assert_eq!(
            backend.embedded_lines(&no_subs),
            Err(SubtitleError::Unreadable),
        );
    }

    /// Real-video smoke. Fixtures live in the user-managed
    /// `testfile_but_nocommit/` staging dir (gitignored, NEVER touched or
    /// cleaned by tests) — a prior wipe accident against a shared test
    /// fixture dir cost a user-supplied file, so tests only read here.
    /// The artifact in place ships no subtitle track, so extraction must
    /// end structured — never hang, never panic, and finish fast. When a
    /// subbed artifact replaces it, Ok(lines) passes the same contract.
    #[test]
    fn embedded_lines_real_video_artifact_degrades_structured() {
        use std::fs::read_dir;
        let staging = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testfile_but_nocommit");
        let artifact = match read_dir(&staging) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .find(|path| {
                    matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "ts")
                    )
                }),
            Err(_) => None,
        };
        let Some(artifact) = artifact else {
            eprintln!("skip: no real-video artifact in testfile_but_nocommit/");
            return;
        };
        let Some(backend) = FfmpegSubtitleBackend::discover() else {
            eprintln!("skip: ffmpeg absent");
            return;
        };
        let started = std::time::Instant::now();
        let outcome = backend.embedded_lines(&artifact);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "no-subtitle artifact must fail fast (stream-copy route)"
        );
        match outcome {
            Err(SubtitleError::Unreadable) => {} // current fixture: no subtitle stream
            Ok(lines) => assert!(
                lines.len() <= SUBTITLE_TEXT_BUDGET_BYTES / 8,
                "line count stays bounded: {}",
                lines.len()
            ),
            Err(other) => panic!("structured errors only, got: {other:?}"),
        }
    }

    // ---- 4C scene layer: cued parsers + grouping ------------------------

    #[test]
    fn parse_timestamp_s_normal_forms_across_formats() {
        // SRT comma, VTT dot, ASS short-hour — all whole seconds.
        assert_eq!(super::parse_timestamp_s("00:00:01,500"), Some(1));
        assert_eq!(super::parse_timestamp_s("00:59:59,999"), Some(3599));
        assert_eq!(super::parse_timestamp_s("01:00:00.000"), Some(3600));
        assert_eq!(super::parse_timestamp_s("01:02:03.45"), Some(3723));
        assert_eq!(super::parse_timestamp_s("0:00:07.00"), Some(7));
        // boundary: zero and "just before first stamp"
        assert_eq!(super::parse_timestamp_s("00:00:00,000"), Some(0));
        // invalid shapes → None (text keeps rolling start)
        assert_eq!(super::parse_timestamp_s("abc"), None);
        assert_eq!(super::parse_timestamp_s("00:00"), None);
        assert_eq!(super::parse_timestamp_s("aa:bb:cc,dd"), None);
        assert_eq!(super::parse_timestamp_s(""), None);
        // saturating absurdity: hours beyond u32::MAX seconds clamp, no panic
        assert_eq!(
            super::parse_timestamp_s("999999999:59:59,999"),
            Some(u32::MAX)
        );
    }

    #[test]
    fn parse_srt_cued_blocks_carry_start_and_lines_stay_atomic() {
        let srt = c_str(
            "1\n00:00:01,000 --> 00:00:02,000\n第一句\npick up\n\n2\n00:03:00,000 --> 00:03:01,000\n第二句\n",
        );
        let cues = parse_srt_cued(srt.as_slice());
        // two payload lines of cue 1 → two cues sharing start 1 (legacy
        // per-line granularity, START preserved at block level)
        assert_eq!(cues.len(), 3);
        assert_eq!(
            cues[0],
            SubtitleCue {
                start_s: 1,
                text: "第一句".into()
            }
        );
        assert_eq!(
            cues[1],
            SubtitleCue {
                start_s: 1,
                text: "pick up".into()
            }
        );
        assert_eq!(
            cues[2],
            SubtitleCue {
                start_s: 180,
                text: "第二句".into()
            }
        );
        // legacy shape unchanged through delegation
        assert_eq!(
            parse_srt(srt.as_slice()),
            vec!["第一句", "pick up", "第二句"]
        );
    }

    #[test]
    fn parse_srt_cued_lossy_blocks_keep_text_at_rolling_start() {
        // block without a timestamp inherits the last seen stamp (0 first)
        let srt = b"headless line\n\n1\n00:00:42,000 --> 00:00:43,000\nstamped\n\nheadless again\n";
        let cues = parse_srt_cued(srt);
        assert_eq!(
            cues,
            vec![
                SubtitleCue {
                    start_s: 0,
                    text: "headless line".into()
                },
                SubtitleCue {
                    start_s: 42,
                    text: "stamped".into()
                },
                // malformed-timestamp guard: text survives, start rolls
                SubtitleCue {
                    start_s: 42,
                    text: "headless again".into()
                },
            ]
        );
        assert!(parse_srt_cued(b"").is_empty());
        // truncated tail: the all-digit index line drops, the malformed
        // fragment "00:0" is NOT a timing line → legacy keeps it as text
        // at rolling start (parity with parse_srt asserted below).
        let cut = b"1\r\n00:0";
        assert_eq!(
            parse_srt_cued(cut),
            vec![SubtitleCue {
                start_s: 0,
                text: "00:0".into()
            }]
        );
        assert_eq!(parse_srt(cut), vec!["00:0".to_owned()]);
    }

    #[test]
    fn parse_vtt_cued_skips_header_keeps_block_text() {
        let vtt = c_str(
            "WEBVTT\n\n00:00:05.000 --> 00:00:06.000\n字幕一\n字幕二\n\n1\n00:02:00.000 --> 00:02:01.000\nlater\n",
        );
        let cues = parse_vtt_cued(&vtt);
        // block-level: one cue per timed block; text keeps internal breaks
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_s, 5);
        assert_eq!(cues[0].text, "字幕一\n字幕二");
        assert_eq!(cues[1].start_s, 120);
        // legacy shape unchanged
        assert_eq!(
            parse_vtt(&vtt),
            vec!["字幕一\n字幕二".to_owned(), "later".to_owned()]
        );
        // header-only → empty
        assert!(parse_vtt_cued(b"WEBVTT\n\n").is_empty());
    }

    #[test]
    fn parse_ass_cued_reads_dialogue_start_and_text() {
        let ass = b"[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:08.00,0:00:09.00,Default,,0,0,0,,open with\\Nline two\nDialogue: 0,00:45:00.00,00:45:01.00,Default,,0,0,0,,late scene\nDialogue: malformed\nDialogue: 0,bad,stamp,Default,,0,0,0,,rolling keeps text\n";
        let cues = parse_ass_cued(ass.as_slice());
        assert_eq!(
            cues[0],
            SubtitleCue {
                start_s: 8,
                text: "open with line two".into()
            }
        );
        assert_eq!(cues[1].start_s, 45 * 60);
        // malformed stamps roll forward, text never lost
        assert_eq!(cues[2].start_s, 45 * 60);
        // legacy shape unchanged
        assert_eq!(parse_ass(ass).len(), 3);
    }

    #[test]
    fn scene_group_gap_boundary_at_90_seconds() {
        let mk = |start_s: u32, text: &str| SubtitleCue {
            start_s,
            text: text.into(),
        };
        // gaps: 89 (stay, boundary below), 90 (SPLIT, boundary exactly
        // at), 89 (stay) → two scenes
        let cues = vec![mk(0, "a"), mk(89, "b"), mk(179, "c"), mk(268, "d")];
        let scenes = scene_group_cues(&cues, SCENE_MAX_TEXT_CHARS, SCENE_GAP_S, SCENE_MAX_SCENES);
        assert_eq!(scenes.len(), 2);
        assert_eq!(scenes[0].index, 1);
        assert_eq!(scenes[0].start_s, 0);
        assert_eq!(scenes[0].text, "a b");
        assert_eq!(scenes[1].index, 2);
        assert_eq!(
            scenes[1].start_s, 179,
            "starts at the first cue of the scene"
        );
        assert_eq!(scenes[1].text, "c d");
    }

    #[test]
    fn scene_group_text_cap_forces_break_without_loss() {
        let cues = vec![
            SubtitleCue {
                start_s: 0,
                text: "x".repeat(SCENE_MAX_TEXT_CHARS),
            },
            // no time gap, but the previous scene is full → new scene
            SubtitleCue {
                start_s: 1,
                text: "tail".into(),
            },
        ];
        let scenes = scene_group_cues(&cues, SCENE_MAX_TEXT_CHARS, SCENE_GAP_S, SCENE_MAX_SCENES);
        assert_eq!(scenes.len(), 2);
        assert_eq!(scenes[0].text.chars().count(), SCENE_MAX_TEXT_CHARS);
        assert_eq!(scenes[1].text, "tail");
        assert_eq!(scenes[1].start_s, 1);
    }

    #[test]
    fn scene_group_scene_cap_drops_overflow_and_indexes_are_contiguous() {
        let cues: Vec<SubtitleCue> = (0..(SCENE_MAX_SCENES + 7) as u32)
            .map(|i| SubtitleCue {
                start_s: i * (SCENE_GAP_S * 2),
                text: format!("cue{i}"),
            })
            .collect();
        let scenes = scene_group_cues(&cues, SCENE_MAX_TEXT_CHARS, SCENE_GAP_S, SCENE_MAX_SCENES);
        assert_eq!(scenes.len(), SCENE_MAX_SCENES, "overflow cues dropped");
        for (window, scene) in scenes.iter().enumerate() {
            assert_eq!(scene.index as usize, window + 1, "1-based contiguous");
        }
        assert_eq!(
            scenes.last().unwrap().text,
            format!("cue{}", SCENE_MAX_SCENES - 1)
        );
    }

    #[test]
    fn scene_group_empty_and_min_bounds() {
        assert!(
            scene_group_cues(&[], SCENE_MAX_TEXT_CHARS, SCENE_GAP_S, SCENE_MAX_SCENES).is_empty()
        );
        // min clamp: max_text_chars = 0 must not spin → treated as 1.
        // A single sub-cap overshoot stays one scene (no lossy char
        // split, no flush churn); the forced break only fires when a
        // NEW cue arrives and the current text is at/over the cap.
        let one = vec![SubtitleCue {
            start_s: 0,
            text: "ab".into(),
        }];
        let scenes = scene_group_cues(&one, 0, SCENE_GAP_S, SCENE_MAX_SCENES);
        assert_eq!(scenes.len(), 1);
        assert_eq!(scenes[0].text, "ab");
        // multi-cue at cap 1: every new cue forces a flush → per-cue scenes
        let two = vec![
            SubtitleCue {
                start_s: 0,
                text: "a".into(),
            },
            SubtitleCue {
                start_s: 1,
                text: "b".into(),
            },
        ];
        let scenes = scene_group_cues(&two, 0, SCENE_GAP_S, SCENE_MAX_SCENES);
        assert_eq!(scenes.len(), 2);
        assert_eq!(scenes[0].text, "a");
        assert_eq!(scenes[1].start_s, 1);
        // zero cues stay empty regardless of clamps
        assert!(scene_group_cues(&[], 0, 0, 0).is_empty());
    }

    #[test]
    fn read_sidecar_cues_matches_lines_reader_on_same_source() {
        let dir = tmp_dir("sidecar-cues");
        let video = dir.join("film.mkv");
        std::fs::write(
            dir.join("film.srt"),
            "1\n00:00:01,500 --> 00:00:02,500\n字幕\n",
        )
        .unwrap();
        let cues = read_sidecar_cues(&video, SUBTITLE_TEXT_BUDGET_BYTES)
            .expect("sidecar exists")
            .expect("budget ok");
        assert_eq!(
            cues,
            vec![SubtitleCue {
                start_s: 1,
                text: "字幕".into()
            }]
        );
        // same dispatch order + budget semantics as the line reader
        std::fs::remove_file(dir.join("film.srt")).unwrap();
        std::fs::write(dir.join("film.vtt"), "WEBVTT\n").unwrap();
        std::fs::write(
            dir.join("film.zh.srt"),
            c_str("1\n00:00:09,000 --> 00:00:09,500\n语"),
        )
        .unwrap();
        // vtt outranks zh.srt by ext order; header-only → Some(empty)
        // (dispatch selects first EXISTING sidecar, even if cueless)
        let header_only = read_sidecar_cues(&video, SUBTITLE_TEXT_BUDGET_BYTES)
            .expect("vtt exists")
            .expect("budget ok");
        assert!(header_only.is_empty());
        std::fs::remove_file(dir.join("film.vtt")).unwrap();
        let cues = read_sidecar_cues(&video, SUBTITLE_TEXT_BUDGET_BYTES)
            .expect("sidecar exists")
            .expect("budget ok");
        assert_eq!(
            cues,
            vec![SubtitleCue {
                start_s: 9,
                text: "语".into()
            }]
        );
        let oversized = read_sidecar_cues(&video, 3);
        assert_eq!(oversized, Some(Err(SubtitleError::Oversize)));
        std::fs::remove_file(dir.join("film.zh.srt")).unwrap();
        assert!(read_sidecar_cues(&video, SUBTITLE_TEXT_BUDGET_BYTES).is_none());
    }

    #[test]
    fn subtitle_error_display_is_stable() {
        assert_eq!(
            SubtitleError::Missing.to_string(),
            "subtitle source missing"
        );
        assert_eq!(
            SubtitleError::Unreadable.to_string(),
            "subtitle extraction failed"
        );
        assert_eq!(
            SubtitleError::Oversize.to_string(),
            format!("subtitle text exceeds the {SUBTITLE_TEXT_BUDGET_BYTES}-byte budget")
        );
    }

    #[test]
    fn sidecar_paths_empty_without_stem_or_parent() {
        assert!(sidecar_paths(Path::new("/")).is_empty());
    }

    #[test]
    fn lexical_normalization_drops_current_and_pops_parent() {
        let path = Path::new("/a/./b/../c");
        assert_eq!(lexically_normalized(path), PathBuf::from("/a/c"));
    }

    #[test]
    fn read_sidecar_lines_ignores_directory_candidates() {
        let dir = tmp_dir("sidecar-directory");
        let video = dir.join("film.mkv");
        std::fs::write(&video, b"not a video").unwrap();
        std::fs::create_dir(dir.join("film.srt")).unwrap();
        assert!(read_sidecar_lines(&video, SUBTITLE_TEXT_BUDGET_BYTES).is_none());
    }
}
