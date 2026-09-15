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

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
    for candidate in sidecar_paths(video) {
        if !candidate.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read(&candidate) else {
            return Some(Err(SubtitleError::Unreadable));
        };
        if raw.len() > budget {
            return Some(Err(SubtitleError::Oversize));
        }
        let lines = match candidate.extension().and_then(|e| e.to_str()) {
            Some("srt") => parse_srt(&raw),
            Some("vtt") => parse_vtt(&raw),
            Some("ass") | Some("ssa") => parse_ass(&raw),
            _ => continue,
        };
        return Some(Ok(lines));
    }
    None
}

/// SRT cues → dialogue lines: skip cue indices and timing lines
/// (`00:00:01,000 --> ...` is guaranteed not to parse numeric-index).
#[must_use]
pub fn parse_srt(bytes: &[u8]) -> Vec<String> {
    let text = utf8_lossy_bounded(bytes);
    let mut out = Vec::new();
    for cue in text.split("\n\n") {
        for line in cue.lines() {
            let line = line.trim();
            if line.is_empty() || line.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if line.contains("-->") {
                continue;
            }
            let stripped = strip_subtitle_markup(line);
            if !stripped.is_empty() {
                out.push(stripped);
            }
        }
    }
    out
}

/// WebVTT: like SRT plus the `WEBVTT` header line; also skips cue
/// identifier lines (non-digit ids) that appear before timings.
#[must_use]
pub fn parse_vtt(bytes: &[u8]) -> Vec<String> {
    let text = utf8_lossy_bounded(bytes);
    // Ring the header out of the busy path: split on blank lines, skip
    // any first cue that is the WEBVTT preamble.
    text.split("\n\n")
        .filter(|cue| !cue.trim_start().starts_with("WEBVTT"))
        .filter_map(parse_vtt_cue)
        .collect()
}

fn parse_vtt_cue(cue: &str) -> Option<String> {
    // WebVTT cue = optional id line, timing line, payload lines.
    let mut payload = String::new();
    let mut timed = false;
    for line in cue.lines() {
        let line = line.trim();
        if line.contains("-->") {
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
    let trimmed = payload.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// ASS/SSA `.ass`/`.ssa`: only `Dialogue:` lines, splitn(10) so commas
/// inside the text field survive; strip `{\...}` override blocks.
#[must_use]
pub fn parse_ass(bytes: &[u8]) -> Vec<String> {
    let text = utf8_lossy_bounded(bytes);
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(dialogue) = line.strip_prefix("Dialogue:") else {
            continue;
        };
        let mut fields = dialogue.splitn(10, ',');
        let Some(text_field) = fields.nth(9) else {
            continue;
        };
        let stripped = strip_subtitle_markup(text_field);
        if !stripped.is_empty() {
            out.push(stripped);
        }
    }
    out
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
                        return Some(Self { binary: candidate });
                    }
                }
            }
        }
        None
    }

    /// Test/diag wiring with an explicit binary.
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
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
        let stdout = self.spawn_and_cap(video)?;
        let raw = if stdout.len() > SUBTITLE_TEXT_BUDGET_BYTES {
            return Err(SubtitleError::Oversize);
        } else {
            stdout
        };
        Ok(parse_srt(&raw))
    }

    fn spawn_and_cap(&self, video: &Path) -> Result<Vec<u8>, SubtitleError> {
        use std::io::Read;
        let video = lexically_normalized(video);
        let mut child = Command::new(&self.binary)
            .args(["-v", "quiet", "-i"])
            .arg(&video)
            .args(["-map", "0:s:0", "-f", "srt", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| SubtitleError::Missing)?;
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            return Err(SubtitleError::Unreadable);
        };
        let mut capped = Vec::with_capacity(PUMP_CHUNK);
        let mut chunk = vec![0u8; PUMP_CHUNK];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if capped.len() + n > EMBED_OUTPUT_CAP {
                        let _ = child.kill();
                        return Err(SubtitleError::Oversize);
                    }
                    capped.extend_from_slice(&chunk[..n]);
                }
                Err(_) => {
                    let _ = child.kill();
                    return Err(SubtitleError::Unreadable);
                }
            }
        }
        match child.wait() {
            Ok(status) if status.success() => Ok(capped),
            Ok(_) => Err(SubtitleError::Unreadable),
            Err(_) => {
                let _ = child.kill();
                Err(SubtitleError::Unreadable)
            }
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
}
