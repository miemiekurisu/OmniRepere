//! Content extraction (Batch 1D, authority doc §27): Rust-native parsing for
//! plaintext / Markdown / HTML. Bounded at every step (doc §58):
//! - read at most `max_file_bytes` (larger files truncate, not fail);
//! - chunks are hard-capped at `chunk_chars`;
//! - a corrupt/hostile file can never OOM or crash the parser pool.
//!
//! Unlimited `read_to_end` is deliberately absent — input size is
//! controlled, so peak memory is input-capped, not attacker-capped.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use thiserror::Error;

/// Bumped on any extraction-incompatible change; stale extractions are then
/// recomputed lazily (doc §59 parser version tracking). v2 added OOXML
/// (docx/pptx/xlsx) containers. v3 added born-digital PDF extraction and EPUB.
pub const PARSER_VERSION: u32 = 3;

/// File kinds handled by the built-in plain/text renderer.
///
/// `srt` rides along by decision (real-media batch 2026-09-16): subtitle
/// sidecars whose stem does NOT match the video (the common download-site
/// pattern) must still be searchable as standalone text documents; the
/// matching-stem case ALSO routes through the subtitle lane (§71 4C), so
/// matched subtitles exist both as scene docs on the video parent and as
/// their own text doc.
pub const PLAINTEXT_EXTENSIONS: [&str; 6] = ["txt", "md", "log", "htm", "html", "srt"];

/// File kinds with extractable text today (plain + registry-declared
/// container formats). Derived, never hand-maintained in two places.
pub fn supported_extensions() -> Vec<&'static str> {
    let mut all = PLAINTEXT_EXTENSIONS.to_vec();
    all.extend(crate::office::OFFICE_FORMATS.iter().map(|f| f.ext));
    all.push("pdf");
    all.push("epub");
    all
}
/// Default per-file read cap shared by indexing and the on-demand preview
/// re-parse lane; one constant keeps the two paths from drifting apart.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;

/// Hard ceiling for [`ContentLimits::max_file_bytes`].
///
/// Text extraction holds the capped file plus at least one converted copy
/// (lossy UTF-8 text, office XML, PDF text) live at once, so `max_file_bytes`
/// is a direct multiplier on peak heap. A limit without a ceiling is an
/// unbounded allocation with extra steps: a 4 GiB value would let one
/// document request 4 GiB. 64 MiB is far past the largest real-world document
/// we index (the default stays 25 MiB) while keeping the worst case inside
/// the commit budget of an 8 GB machine. `read_prefix` also clamps to this
/// constant, so a caller that skips [`ContentLimits::validate`] still cannot
/// read past it.
pub const CONTENT_MAX_FILE_BYTES_CEILING: u64 = 64 * 1024 * 1024;

/// Default segment size in chars for extraction.
pub const DEFAULT_CHUNK_CHARS: usize = 1_200;

#[derive(Debug, Clone, Copy)]
pub struct ContentLimits {
    pub max_file_bytes: u64,
    pub chunk_chars: usize,
}

impl Default for ContentLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            chunk_chars: DEFAULT_CHUNK_CHARS,
        }
    }
}

impl ContentLimits {
    fn validate(&self) -> Result<(), ContentError> {
        if self.chunk_chars == 0 {
            return Err(ContentError::Config("chunk_chars must be > 0".into()));
        }
        if self.max_file_bytes == 0 {
            return Err(ContentError::Config("max_file_bytes must be > 0".into()));
        }
        if self.max_file_bytes > CONTENT_MAX_FILE_BYTES_CEILING {
            return Err(ContentError::Config(format!(
                "max_file_bytes {} exceeds the {CONTENT_MAX_FILE_BYTES_CEILING}-byte ceiling",
                self.max_file_bytes
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum ContentError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("limit config error: {0}")]
    Config(String),
    #[error("office container: {0}")]
    Office(#[from] crate::office::OfficeError),
    #[error("pdf: {0}")]
    Pdf(#[from] crate::pdf::PdfError),
    #[error("ebook: {0}")]
    Ebook(#[from] crate::ebook::EbookError),
}

/// §59 error classification: drives the parser-failure retry policy.
/// - `Io` is transient (network disk, file busy) → Retryable with backoff.
/// - corrupt / unsupported / parse failures are Permanent: re-parsing the
///   same bytes cannot succeed; only a parser upgrade (Stale) re-arms them.
/// - limit/config failures are Config: a config change re-plans the file.
#[must_use]
pub fn classify_extract_error(error: &ContentError) -> crate::state::ParseErrorClass {
    use crate::state::ParseErrorClass::{Config, Permanent, Retryable};
    match error {
        ContentError::Io(_) => Retryable,
        ContentError::Config(_) => Config,
        ContentError::Pdf(crate::pdf::PdfError::Parse(_)) => Permanent,
        ContentError::Pdf(crate::pdf::PdfError::Limit) => Config,
        ContentError::Office(crate::office::OfficeError::Corrupt(_)) => Permanent,
        ContentError::Office(crate::office::OfficeError::Unsupported(_)) => Permanent,
        ContentError::Ebook(crate::ebook::EbookError::Container(office)) => match office {
            crate::office::OfficeError::Corrupt(_) => Permanent,
            crate::office::OfficeError::Unsupported(_) => Permanent,
        },
        ContentError::Ebook(crate::ebook::EbookError::Xml(_))
        | ContentError::Ebook(crate::ebook::EbookError::Path(_))
        | ContentError::Ebook(crate::ebook::EbookError::Corrupt(_)) => Permanent,
        ContentError::Ebook(crate::ebook::EbookError::Limit(_)) => Config,
    }
}

/// A container parser handed only the first `limit` bytes cannot call the file corrupt: the bytes
/// it rejected were never the whole file (KI-2026-11-18-06).  A parse failure raised over a
/// truncated read is therefore a limit condition -- raising the cap re-plans the file -- while an
/// I/O failure keeps its retryable class.
fn map_capped_parse<T, E>(
    truncated: bool,
    limit: u64,
    result: Result<T, E>,
) -> Result<T, ContentError>
where
    ContentError: From<E>,
    E: std::fmt::Display,
{
    match result {
        Ok(value) => Ok(value),
        Err(err) if truncated => Err(ContentError::Config(format!(
            "file exceeds the {limit}-byte content cap; its prefix did not parse: {err}"
        ))),
        Err(err) => Err(ContentError::from(err)),
    }
}

pub struct Extracted {
    /// Paragraph-coherent chunks, each `<= chunk_chars` chars.
    pub segments: Vec<String>,
    /// Hierarchical labels parallel to `segments` (doc §71 Batch 4C),
    /// `""` when the chunk is flat: `chapter-N[:title]` when the text
    /// carried ≥2 headings, else empty strings only. Same length as
    /// `segments` by construction — engine-side `zip` is total.
    pub sections: Vec<String>,
    /// True when the file exceeded `max_file_bytes` and was cut.
    pub truncated: bool,
}

/// Extension dispatch; empty text extensions still produce everything.
#[must_use]
pub fn ext_supported(ext: &str) -> bool {
    let lowered = ext.to_ascii_lowercase();
    PLAINTEXT_EXTENSIONS.contains(&lowered.as_str())
        || lowered == "pdf"
        || lowered == "epub"
        || crate::office::format_for(&lowered).is_some()
}

/// Reads at most `cap + 1` bytes from `file` with explicit, fallible buffer
/// growth.
///
/// `Read::read_to_end` on a bare `Vec` grows geometrically and can end with a
/// capacity above the cap it was handed; because `cap` comes from limit
/// config, that would let one oversized document drive an unbounded
/// allocation and an infallible `raw_vec` abort. Every growth step here is
/// `try_reserve_exact`, capacity never passes `cap + 1`, and an allocation
/// failure surfaces as a structured `Config` error (the file re-plans when the
/// config changes) rather than a process abort. `cap` is clamped to
/// [`CONTENT_MAX_FILE_BYTES_CEILING`] and to at least one byte, so even a
/// caller that skipped [`ContentLimits::validate`] cannot exceed the
/// structural ceiling.
pub(crate) fn read_prefix<R: Read>(reader: &mut R, cap: u64) -> Result<Vec<u8>, ContentError> {
    const INITIAL_BYTES: usize = 64 * 1024;
    let cap = cap.clamp(1, CONTENT_MAX_FILE_BYTES_CEILING);
    // `cap` is at most 64 MiB, which fits `usize` on every supported target
    // (32-bit included). `unwrap_or` keeps the function total and failing
    // instead of panicking should that ever stop being true.
    let limit = usize::try_from(cap).unwrap_or(usize::MAX).saturating_add(1);
    let mut buf: Vec<u8> = Vec::new();
    let mut want = limit.min(INITIAL_BYTES);
    let mut filled = 0usize;
    loop {
        buf.try_reserve_exact(want.saturating_sub(buf.len()))
            .map_err(|_| {
                ContentError::Config(format!("cannot allocate {want} bytes to read a file"))
            })?;
        buf.resize(want, 0);
        while filled < want {
            match reader.read(&mut buf[filled..want]) {
                Ok(0) => {
                    buf.truncate(filled);
                    return Ok(buf);
                }
                Ok(n) => filled += n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(ContentError::Io(error)),
            }
        }
        if filled >= limit {
            buf.truncate(limit);
            return Ok(buf);
        }
        want = limit.min(want.saturating_mul(2));
    }
}

/// Extracts bounded text chunks from the file at `path`.
pub fn extract(path: &Path, ext: &str, limits: &ContentLimits) -> Result<Extracted, ContentError> {
    limits.validate()?;
    let mut file = File::open(path)?;
    // Capped at max_file_bytes + 1 (the extra byte detects truncation) and
    // never attacker-controlled (doc §58); see `read_prefix` for why buffer
    // growth is explicit and fallible here.
    let mut bytes = read_prefix(&mut file, limits.max_file_bytes)?;
    let truncated = u64::try_from(bytes.len())
        .map_err(|_| ContentError::Config("file exceeds usize".into()))?
        > limits.max_file_bytes;
    if truncated {
        bytes.truncate(usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX));
    }
    let lowered = ext.to_ascii_lowercase();
    // `page_starts` is only `Some` for PDFs: byte offsets in `plain` where
    // each PDF page's text starts (1-based page N at index N-1), so the
    // page lane can mint `page-N` sections and the GUI can show the hit
    // page (doc §12.2/§18.3). Other lanes chunk hierarchically as before.
    let mut office_ordered: Option<Vec<HiChunk>> = None;
    let (plain, text_truncated, page_starts) = if lowered == "htm" || lowered == "html" {
        let text = String::from_utf8_lossy(&bytes);
        (html_to_text(&text), false, None)
    } else if lowered == "pdf" {
        let budget = usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX);
        let extracted = map_capped_parse(
            truncated,
            limits.max_file_bytes,
            crate::pdf::extract_pdf_text(&bytes, budget),
        )?;
        let page_starts = (!extracted.page_starts.is_empty()).then_some(extracted.page_starts);
        (extracted.text, extracted.truncated, page_starts)
    } else if lowered == "epub" {
        let budget = usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX);
        let extracted = map_capped_parse(
            truncated,
            limits.max_file_bytes,
            crate::ebook::extract_epub(&bytes, budget),
        )?;
        (extracted.text, extracted.truncated, None)
    } else if crate::office::format_for(&lowered).is_some() {
        // registry-driven container kinds: budget = the same cap as the
        // container read, chars (not bytes) since output is text
        let budget = usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX);
        let (sections, sections_truncated) = map_capped_parse(
            truncated,
            limits.max_file_bytes,
            crate::office::extract_office_sections(&bytes, &lowered, budget),
        )?;
        if sections.iter().any(|section| !section.section.is_empty()) {
            // Ordered lanes: each slide/sheet/heading section is chunked on
            // its own so no chunk crosses a boundary, and every chunk carries
            // its author-declared locator — `slide-N` / `SheetN!<cell>` from a
            // verified manifest order, or the DOCX heading text (PR-5.3).
            // Empty slides, chartsheet slots, and DOCX preamble keep their
            // position in the flow but mint no labeled chunk.
            let mut ordered: Vec<HiChunk> = Vec::new();
            for section in sections {
                ordered.extend(
                    chunk_paragraphs(&section.text, limits.chunk_chars)
                        .into_iter()
                        .map(|body| HiChunk {
                            section: section.section.clone(),
                            body,
                        }),
                );
            }
            office_ordered = Some(ordered);
            (String::new(), sections_truncated, None)
        } else {
            let mut text = String::new();
            for section in &sections {
                text.push_str(&section.text);
            }
            (text, sections_truncated, None)
        }
    } else {
        let text = String::from_utf8_lossy(&bytes);
        (text.into_owned(), false, None)
    };
    let hierarchical = if let Some(ordered) = office_ordered {
        ordered
    } else {
        match page_starts {
            Some(starts) => pdf_page_chunks(&plain, &starts, limits.chunk_chars),
            None => chunk_hierarchical(&plain, limits.chunk_chars),
        }
    };
    let (segments, sections): (Vec<String>, Vec<String>) = hierarchical
        .into_iter()
        .map(|chunk| (chunk.body, chunk.section))
        .unzip();
    Ok(Extracted {
        segments,
        sections,
        truncated: truncated || text_truncated,
    })
}

/// PDF page lane (doc §12.2/§18.3): each PDF page is chunked on its own so
/// no chunk crosses a page boundary, and every chunk carries its exact
/// `page-N` section. Pages that produced no text keep their slot (page
/// numbering stays truthful) but mint no chunks.
#[must_use]
fn pdf_page_chunks(text: &str, page_starts: &[usize], chunk_chars: usize) -> Vec<HiChunk> {
    let mut out: Vec<HiChunk> = Vec::new();
    for (page_no, &start) in page_starts.iter().enumerate() {
        let end = page_starts.get(page_no + 1).copied().unwrap_or(text.len());
        if start > end || end > text.len() {
            continue;
        }
        let page_text = text[start..end].trim();
        if page_text.is_empty() {
            continue;
        }
        let section = format!("page-{}", page_no + 1);
        out.extend(
            chunk_paragraphs(page_text, chunk_chars)
                .into_iter()
                .map(|body| HiChunk {
                    section: section.clone(),
                    body,
                }),
        );
    }
    out
}

/// One hierarchical chunk: `section` is the 4C label (`chapter-N[:title]`)
/// or `""` for a flat chunk; `body` is the search text.
#[derive(Debug, Clone, PartialEq)]
pub struct HiChunk {
    pub section: String,
    pub body: String,
}

/// Chapter cap per heading-heavy file: section docs beyond this drop to
/// flat paragraphs of the REMAINDER — a 10k-heading TOC file mints one
/// flat chunk, not 10k labels (engine `MAX_SEGMENTS_PER_FILE` remains
/// the second bound in the chain).
pub const MAX_CHAPTERS: usize = 512;

/// Title chars carried into the section label.
pub const SECTION_TITLE_CHARS: usize = 64;

/// A chapter body up to `4 × chunk_chars` stays ONE section doc; larger
/// chapters fall back to paragraph chunks that all carry the chapter
/// label (recall is never traded for hierarchy).
pub const CHAPTER_SUBCHUNK_MULT: usize = 4;

/// Markdown ATX heading (`#`..`######` + space/blank) — the SAME form
/// html_to_text emits for `<h1..h6`, so md/html share one detector.
#[must_use]
fn heading_level(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &trimmed[hashes..];
    (after.is_empty() || after.starts_with(' ')).then_some(hashes)
}

/// Hierarchical chunking (doc §71 Batch 4C "Book → Chapter → Chunk").
///
/// `< 2` headings → flat: chunks match [`chunk_paragraphs`] exactly
/// with empty sections (`""`). `>= 2` headings → chapters: each heading
/// captures its body until the next heading; small chapters stay one
/// section doc, oversized ones re-chunk via [`chunk_paragraphs`] all
/// carrying the chapter label; a heading-only chapter yields its title
/// doc. Heading-free trailing text (preamble before the first heading)
/// forms a flat `""` chunk. Sections are `chapter-N[:title]` in
/// document order, N 1-based contiguous.
#[must_use]
pub fn chunk_hierarchical(text: &str, chunk_chars: usize) -> Vec<HiChunk> {
    let mut out: Vec<HiChunk> = Vec::new();
    let mut chapters: Vec<(String, String)> = Vec::new(); // (title, body)
    let mut preamble = String::new();
    // The chapter currently taking lines; a heading places the previous
    // one into `chapters` (its body is complete at that point).
    let mut current: Option<(String, String)> = None;
    for line in text.split('\n') {
        if let Some(level) = heading_level(line) {
            if let Some(done) = current.take() {
                chapters.push(done);
            }
            let after = &line.trim_start()[level..];
            let title = strip_md_emphasis(after.trim());
            let title = if title.chars().count() > SECTION_TITLE_CHARS {
                title.chars().take(SECTION_TITLE_CHARS).collect()
            } else {
                title
            };
            current = Some((title, String::new()));
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match &mut current {
            Some((_title, body)) => {
                if !body.is_empty() {
                    body.push('\n');
                }
                body.push_str(line);
            }
            None => {
                if !preamble.is_empty() {
                    preamble.push('\n');
                }
                preamble.push_str(line);
            }
        }
    }
    if let Some(done) = current.take() {
        chapters.push(done);
    }
    if chapters.len() < 2 {
        // flat text (0 or 1 headings): legacy shape, empty sections; the
        // ORIGINAL text re-chunks as a whole so the 1-heading case keeps
        // its chapter body in the flat flow
        return chunk_paragraphs(text, chunk_chars)
            .into_iter()
            .map(|body| HiChunk {
                section: String::new(),
                body,
            })
            .collect();
    }
    if !preamble.is_empty() {
        out.extend(
            chunk_paragraphs(&preamble, chunk_chars)
                .into_iter()
                .map(|body| HiChunk {
                    section: String::new(),
                    body,
                }),
        );
    }
    for (chapter_no, (title, body)) in chapters.into_iter().enumerate() {
        let full_body = if title.is_empty() {
            body
        } else {
            format!("{title}\n{body}")
        };
        let full_body = full_body.trim_end().to_owned();
        let n = chapter_no + 1;
        let label = if title.is_empty() {
            format!("chapter-{n}")
        } else {
            format!("chapter-{n}:{title}")
        };
        if full_body.chars().count() > chunk_chars.saturating_mul(CHAPTER_SUBCHUNK_MULT) {
            out.extend(
                chunk_paragraphs(&full_body, chunk_chars)
                    .into_iter()
                    .map(|piece| HiChunk {
                        section: label.clone(),
                        body: piece,
                    }),
            );
        } else {
            out.push(HiChunk {
                section: label,
                body: full_body,
            });
        }
        if out.len() >= MAX_CHAPTERS {
            break;
        }
    }
    // unreachable-guard NOT needed: ≥2 chapters ⇒ the loop mint ≥ 1
    // section chunk plus any preamble pieces, so `out` is never empty.
    out
}

/// Cosmetic `*emphasis*`/`**bold**` removal for section titles only —
/// body text keeps its characters (deterministic, no markdown engine).
#[must_use]
fn strip_md_emphasis(title: &str) -> String {
    title
        .replace("**", "")
        .replace('*', "")
        .replace("__", "")
        .replace('_', "")
}

/// Converts HTML to text: drops <script>/<style> subtrees, removes tags and
/// comments, decodes the common named and numeric entities, normalizes
/// whitespace. Streamed as a single pass over the bounded input.
pub(crate) fn html_to_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_was_space = true;
    let mut chars = input.chars().peekable();
    // swallowing raw <script>/<style> content until the matching close tag
    let mut swallow: Option<String> = None;

    while let Some(c) = chars.next() {
        if c != '<' {
            if swallow.is_some() {
                continue;
            }
            match c {
                '&' => push_text(&mut out, &mut last_was_space, &read_entity(&mut chars)),
                '\n' | '\r' | '\t' | ' ' => {
                    if !last_was_space {
                        out.push(' ');
                        last_was_space = true;
                    }
                }
                other => {
                    out.push(other);
                    last_was_space = false;
                }
            }
            continue;
        }

        if chars.peek().is_some_and(|&c| c == '!') && skip_comment(&mut chars) {
            last_was_space = if out.is_empty() { true } else { last_was_space };
            continue;
        }
        let tag = read_tag(&mut chars);
        let name = tag.name.as_str();
        if let Some(expected) = &swallow {
            if tag.is_closing && name == expected {
                swallow = None;
            }
            continue;
        }
        // Block-level elements get newline boundaries (doc §71 Batch 4C):
        // heading markers MUST start their own line and chapter bodies
        // must not bleed into the heading text. Inline elements (a, em,
        // span…) keep the whitespace normalization.
        if !tag.is_closing
            && heading_tag_level(name).is_none()
            && matches!(
                name,
                "p" | "div"
                    | "li"
                    | "ul"
                    | "ol"
                    | "table"
                    | "tr"
                    | "td"
                    | "th"
                    | "section"
                    | "article"
                    | "blockquote"
                    | "pre"
            )
        {
            out.push('\n');
            last_was_space = true;
        }
        if name == "script" || name == "style" {
            if !tag.is_void {
                swallow = Some(tag.name.clone());
            }
            push_sep(&mut out, &mut last_was_space);
            continue;
        }
        // Heading markers survive the strip as markdown-style ATX lines
        // (doc §71 Batch 4C "Book → Chapter"): `# `..`###### ` so the
        // SAME heading detection drives md/html/htm downstream. The
        // heading text itself flows through the normal text path.
        if !tag.is_closing
            && let Some(level) = heading_tag_level(name)
        {
            out.push('\n');
            out.push_str(&"#".repeat(level));
            out.push(' ');
            last_was_space = true;
            continue;
        }
        // Closing block tags close the line as well (heading text keep
        // their own line; body coalesces paragraph-wise downstream).
        if tag.is_closing
            && (heading_tag_level(name).is_some()
                || matches!(
                    name,
                    "p" | "div"
                        | "li"
                        | "ul"
                        | "ol"
                        | "table"
                        | "tr"
                        | "td"
                        | "th"
                        | "section"
                        | "article"
                        | "blockquote"
                        | "pre"
                ))
        {
            out.push('\n');
            last_was_space = true;
        } else {
            push_sep(&mut out, &mut last_was_space);
        }
    }
    out.trim().to_string()
}

/// `h1`..`h6` → 1..6; everything else → `None`.
#[must_use]
fn heading_tag_level(name_lowercased: &str) -> Option<usize> {
    let num = name_lowercased.strip_prefix('h')?;
    let level: usize = num.parse().ok()?;
    (1..=6).contains(&level).then_some(level)
}

/// Consumes `<!-- ... -->` after the `<` and `!` were already seen: the '!' is
/// consumed here. Returns false for any other '<!' construct (doctype etc.),
/// letting read_tag treat it as a normal tag.
fn skip_comment(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    chars.next(); // '!'
    for _ in 0..2 {
        if !matches!(chars.next(), Some('-')) {
            return false;
        }
    }
    let mut prev2 = char::MIN;
    let mut prev1 = char::MIN;
    for c in chars.by_ref() {
        if prev2 == '-' && prev1 == '-' && c == '>' {
            return true;
        }
        prev2 = prev1;
        prev1 = c;
    }
    false
}

struct Tag {
    name: String,
    is_void: bool,
    is_closing: bool,
}

fn read_tag(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Tag {
    let mut raw = String::new();
    for c in chars.by_ref() {
        if c == '>' {
            break;
        }
        raw.push(c);
    }
    let trimmed = raw.trim();
    let is_closing = trimmed.starts_with('/');
    let name = tag_name_of(trimmed).to_ascii_lowercase();
    // void list is html5-small: br img hr input meta link are enough here
    let is_void = matches!(
        name.as_str(),
        "br" | "img" | "hr" | "input" | "meta" | "link"
    ) || trimmed.ends_with('/');
    Tag {
        name,
        is_void,
        is_closing,
    }
}

fn tag_name_of(raw_tag: &str) -> String {
    let cleaned = raw_tag.trim_start_matches('/');
    cleaned
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn push_sep(out: &mut String, last_was_space: &mut bool) {
    if !out.is_empty() && !*last_was_space {
        out.push(' ');
        *last_was_space = true;
    }
}

fn push_text(out: &mut String, last_was_space: &mut bool, text: &str) {
    for c in text.chars() {
        if c == ' ' || c == '\n' {
            if !*last_was_space && !out.is_empty() {
                out.push(' ');
                *last_was_space = true;
            }
        } else {
            out.push(c);
            *last_was_space = false;
        }
    }
}

pub(crate) fn read_entity(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut raw = String::from("&");
    while let Some(&c) = chars.peek() {
        if c == ';' {
            chars.next();
            break;
        }
        if !(c.is_ascii_alphanumeric() || c == '#') || raw.len() > 12 {
            // not an entity after all: emit literally and stop
            return raw;
        }
        raw.push(c);
        chars.next();
    }
    decode_entity(&raw)
}

fn decode_entity(raw: &str) -> String {
    let named = match raw {
        "&amp" | "&amp;" => "&",
        "&lt" | "&lt;" => "<",
        "&gt" | "&gt;" => ">",
        "&quot" | "&quot;" => "\"",
        "&apos" | "&apos;" | "&#39" | "&#39;" => "'",
        "&nbsp" | "&nbsp;" => "\u{00a0}",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    let digits = raw
        .trim_start_matches('&')
        .trim_end_matches(';')
        .trim_start_matches('#');
    let num = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        digits.parse::<u32>().ok()
    };
    num.and_then(char::from_u32)
        .map(|c| c.to_string())
        .unwrap_or_else(|| raw.to_string())
}

/// Greedy paragraph wrap: consecutive paragraphs accumulate into one chunk
/// until the next paragraph would overflow `chunk_chars` (one space joins
/// them), then a fresh chunk starts at the paragraph boundary. A single
/// paragraph longer than the cap is hard-split into standalone `<= chunk`
/// pieces — no coalescing with the previous carry-over. Blank lines always
/// end the current paragraph.
pub fn chunk_paragraphs(text: &str, chunk_chars: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    let flush = |chunks: &mut Vec<String>, current: &mut String, current_chars: &mut usize| {
        if !current.is_empty() {
            chunks.push(std::mem::take(current));
            *current_chars = 0;
        }
    };
    for paragraph in text.split('\n') {
        let paragraph = paragraph.trim();
        if paragraph.is_empty() {
            flush(&mut chunks, &mut current, &mut current_chars);
            continue;
        }
        let paragraph_chars = paragraph.chars().count();
        if paragraph_chars > chunk_chars {
            // hard-split on char boundaries; pieces stand alone
            flush(&mut chunks, &mut current, &mut current_chars);
            let mut start = 0usize;
            while start < paragraph.len() {
                let mut end = (start.saturating_add(chunk_chars)).min(paragraph.len());
                while end > start && !paragraph.is_char_boundary(end) {
                    end -= 1;
                }
                if end == start {
                    // chunk_chars missing a whole code point: step by chars
                    let mut next = start + 1;
                    while next < paragraph.len() && !paragraph.is_char_boundary(next) {
                        next += 1;
                    }
                    start = next;
                    continue;
                }
                chunks.push(paragraph[start..end].to_string());
                start = end;
            }
            continue;
        }
        let spacer = usize::from(!current.is_empty());
        if current_chars + spacer + paragraph_chars <= chunk_chars {
            if spacer == 1 {
                current.push(' ');
            }
            current.push_str(paragraph);
            current_chars += spacer + paragraph_chars;
        } else {
            flush(&mut chunks, &mut current, &mut current_chars);
            current.push_str(paragraph);
            current_chars = paragraph_chars;
        }
    }
    flush(&mut chunks, &mut current, &mut current_chars);
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timed_test;
    use std::fs;
    use std::path::PathBuf;

    fn tmp_file(name: &str, content: &[u8]) -> PathBuf {
        // shared runner: registered for the timed_test! RunDrainer wipe.
        let dir = crate::test_support::tmp_dir("ps-engine-content", name);
        let file = dir.join(name);
        fs::write(&file, content).unwrap();
        file
    }

    fn limits(max: u64, chunk: usize) -> ContentLimits {
        ContentLimits {
            max_file_bytes: max,
            chunk_chars: chunk,
        }
    }

    timed_test!(txt_small_roundtrip, 30, {
        // paragraphs coalesce with single-space joins; blank lines separate
        let file = tmp_file("plain.txt", b"alpha beta\ngamma delta\ngamma");
        let got = extract(&file, "txt", &limits(1024, 200)).unwrap();
        assert_eq!(got.segments.len(), 1);
        assert!(!got.truncated);
        assert_eq!(got.segments[0], "alpha beta gamma delta gamma".to_string());
    });

    timed_test!(html_structures_and_entities, 30, {
        let page = "<html>
             <head><style>.x{color:red}</style></head>
             <body>
               <h1>Fett &amp; 旗帜</h1>
               <script>alert(\"ignored\");</script>
               <p>Twelve&#39;s &lt;tag&gt; &quot;quoted&quot;</p>
               <!-- hidden comment &lt; -->
               <img src=\"x\"/><br/>
               <p>after images</p>
             </body></html>";
        let file = tmp_file("page.html", page.as_bytes());
        let got = extract(&file, "html", &limits(4096, 200)).unwrap();
        let all = got.segments.join("\n");
        assert!(all.contains("Fett & 旗帜"), "named entity + CJK: {all}");
        assert!(all.contains("Twelve's <tag> \"quoted\""), "{all}");
        assert!(all.contains("after images"), "{all}");
        assert!(!all.contains("alert"), "script swallowed: {all}");
        assert!(!all.contains("color:red"), "style swallowed: {all}");
        assert!(!all.contains("hidden comment"), "comment dropped: {all}");
    });

    timed_test!(pdf_born_digital_text_is_extracted_and_supported, 30, {
        let bytes = crate::pdf::test_minimal_pdf("Hello PDF 搜索");
        let file = tmp_file("sample.pdf", &bytes);
        assert!(ext_supported("PDF"));
        assert!(supported_extensions().contains(&"pdf"));
        let got = extract(&file, "pdf", &limits(4096, 200)).unwrap();
        assert!(
            got.segments
                .iter()
                .any(|segment| segment.contains("Hello PDF")),
            "pdf text missing: {:?}",
            got.segments
        );
        assert!(!got.truncated);
    });

    timed_test!(epub_spine_text_is_extracted_and_supported, 30, {
        let opf = r#"<?xml version="1.0"?><package><manifest><item id="c" href="chapter.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
        let bytes = crate::test_support::TestZipBuilder::new()
            .add_stored("mimetype", b"application/epub+zip")
            .add_stored(
                "META-INF/container.xml",
                br#"<container><rootfile full-path="content.opf"/></container>"#,
            )
            .add_stored("content.opf", opf.as_bytes())
            .add_stored(
                "chapter.xhtml",
                "<html><body><h1>标题</h1><p>epub body</p></body></html>".as_bytes(),
            )
            .finish();
        let file = tmp_file("sample.epub", &bytes);
        assert!(ext_supported("EPUB"));
        assert!(supported_extensions().contains(&"epub"));
        let got = extract(&file, "epub", &limits(4096, 200)).unwrap();
        assert!(
            got.segments
                .iter()
                .any(|segment| segment.contains("epub body")),
            "{:?}",
            got.segments
        );
        assert!(!got.truncated);
    });

    // ---- PPTX playback-order lane (PR-4) ------------------------------

    const PPTX_REL_TYPE: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";

    fn pptx_slide_xml(text: &str) -> String {
        format!(
            "<p:sld xmlns:p=\"ns\" xmlns:a=\"ns\"><p:cSld><p:spTree><p:txBody>\
             <a:p><a:t>{text}</a:t></a:p></p:txBody></p:spTree></p:cSld></p:sld>"
        )
    }

    /// Deck whose slides are given in playback order; `slide-N` members are
    /// numbered in the same order, so only locators are under test here.
    fn pptx_deck(slides: &[&str]) -> Vec<u8> {
        let mut ids = String::new();
        let mut rels = String::new();
        for slot in 0..slides.len() {
            let rid = format!("rId{}", slot + 1);
            ids.push_str(&format!("<p:sldId id=\"{}\" r:id=\"{rid}\"/>", 256 + slot));
            rels.push_str(&format!(
                "<Relationship Id=\"{rid}\" Type=\"{PPTX_REL_TYPE}\" \
                 Target=\"slides/slide{}.xml\"/>",
                slot + 1
            ));
        }
        let presentation = format!(
            "<p:presentation xmlns:p=\"ns\" xmlns:r=\"ns\">\
             <p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"
        );
        let rels_xml = format!("<Relationships xmlns=\"ns\">{rels}</Relationships>");
        let mut builder = crate::test_support::TestZipBuilder::new();
        for (slot, text) in slides.iter().enumerate() {
            builder = builder.add_deflated(
                &format!("ppt/slides/slide{}.xml", slot + 1),
                pptx_slide_xml(text).as_bytes(),
            );
        }
        builder
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated("ppt/_rels/presentation.xml.rels", rels_xml.as_bytes())
            .finish()
    }

    timed_test!(pptx_slides_get_playback_order_locators, 30, {
        let bytes = pptx_deck(&["first slide", "second slide"]);
        let file = tmp_file("deck.pptx", &bytes);
        let got = extract(&file, "pptx", &limits(4096, 200)).unwrap();
        assert_eq!(
            got.sections,
            vec!["slide-1".to_string(), "slide-2".to_string()]
        );
        assert!(
            got.segments[0].contains("first slide"),
            "{:?}",
            got.segments
        );
        assert!(
            got.segments[1].contains("second slide"),
            "{:?}",
            got.segments
        );
    });

    timed_test!(pptx_chunks_never_cross_slide_boundaries, 30, {
        let first = "alpha ".repeat(40);
        let second = "beta ".repeat(40);
        let bytes = pptx_deck(&[&first, &second]);
        let file = tmp_file("long.pptx", &bytes);
        let got = extract(&file, "pptx", &limits(4096, 40)).unwrap();
        assert!(got.segments.len() >= 4, "{:?}", got.segments);
        assert_eq!(got.segments.len(), got.sections.len());
        for (segment, section) in got.segments.iter().zip(got.sections.iter()) {
            match section.as_str() {
                "slide-1" => assert!(!segment.contains("beta"), "{segment}"),
                "slide-2" => assert!(!segment.contains("alpha"), "{segment}"),
                other => panic!("unexpected section {other}"),
            }
        }
    });

    timed_test!(pptx_without_manifest_falls_back_to_flat_text, 30, {
        let bytes = crate::test_support::TestZipBuilder::new()
            .add_deflated(
                "ppt/slides/slide1.xml",
                pptx_slide_xml("orphan slide").as_bytes(),
            )
            .finish();
        let file = tmp_file("orphan.pptx", &bytes);
        let got = extract(&file, "pptx", &limits(4096, 200)).unwrap();
        assert_eq!(got.sections.len(), 1);
        assert!(got.sections[0].is_empty(), "{:?}", got.sections);
        assert!(
            got.segments.join(" ").contains("orphan slide"),
            "{:?}",
            got.segments
        );
    });

    timed_test!(pptx_empty_slide_keeps_later_numbering, 30, {
        let bytes = pptx_deck(&["one", "", "three"]);
        let file = tmp_file("emptyslide.pptx", &bytes);
        let got = extract(&file, "pptx", &limits(4096, 200)).unwrap();
        assert_eq!(
            got.sections,
            vec!["slide-1".to_string(), "slide-3".to_string()]
        );
        assert!(got.segments[0].contains("one"), "{:?}", got.segments);
        assert!(got.segments[1].contains("three"), "{:?}", got.segments);
    });

    // ---- DOCX heading lane (PR-5.3) ------------------------------------

    fn docx_heading(text: &str, style_id: &str) -> String {
        format!(
            "<w:p><w:pPr><w:pStyle w:val=\"{style_id}\"/></w:pPr>\
             <w:r><w:t>{text}</w:t></w:r></w:p>"
        )
    }

    fn docx_p(text: &str) -> String {
        format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
    }

    fn docx_file(body: &str) -> Vec<u8> {
        let document = format!("<w:document xmlns:w=\"ns\"><w:body>{body}</w:body></w:document>");
        crate::test_support::TestZipBuilder::new()
            .add_deflated("word/document.xml", document.as_bytes())
            .finish()
    }

    timed_test!(docx_headings_get_their_own_locators, 30, {
        let body = format!(
            "{}{}{}{}",
            docx_heading("引言", "Heading1"),
            docx_p("正文一"),
            docx_heading("方法", "Heading2"),
            docx_p("正文二"),
        );
        let file = tmp_file("headings.docx", &docx_file(&body));
        let got = extract(&file, "docx", &limits(4096, 200)).unwrap();
        assert_eq!(got.sections, vec!["引言".to_string(), "方法".to_string()]);
        assert_eq!(got.segments.len(), got.sections.len());
        assert!(got.segments[0].contains("正文一"), "{:?}", got.segments);
        assert!(got.segments[1].contains("正文二"), "{:?}", got.segments);
    });

    timed_test!(docx_chunks_never_cross_heading_boundaries, 30, {
        let body = format!(
            "{}{}{}{}",
            docx_heading("第一节", "Heading1"),
            docx_p(&"alpha ".repeat(40)),
            docx_heading("第二节", "Heading2"),
            docx_p(&"beta ".repeat(40)),
        );
        let file = tmp_file("split.docx", &docx_file(&body));
        let got = extract(&file, "docx", &limits(4096, 20)).unwrap();
        assert_eq!(got.segments.len(), got.sections.len());
        for (segment, section) in got.segments.iter().zip(got.sections.iter()) {
            match section.as_str() {
                "第一节" => assert!(!segment.contains("beta"), "{segment}"),
                "第二节" => assert!(!segment.contains("alpha"), "{segment}"),
                other => panic!("unexpected section {other}"),
            }
        }
    });

    timed_test!(docx_single_heading_stays_flat, 30, {
        let body = format!("{}{}", docx_heading("引言", "Heading1"), docx_p("正文"));
        let file = tmp_file("single.docx", &docx_file(&body));
        let got = extract(&file, "docx", &limits(4096, 200)).unwrap();
        assert_eq!(got.segments.len(), got.sections.len());
        assert!(got.sections.iter().all(|section| section.is_empty()));
        assert!(
            got.segments.iter().any(|segment| segment.contains("正文")),
            "{:?}",
            got.segments
        );
    });

    timed_test!(docx_preamble_keeps_empty_locator, 30, {
        let body = format!(
            "{}{}{}{}",
            docx_p("前言正文"),
            docx_heading("引言", "Heading1"),
            docx_p("正文一"),
            docx_heading("方法", "Heading2"),
        );
        let file = tmp_file("preamble.docx", &docx_file(&body));
        let got = extract(&file, "docx", &limits(4096, 200)).unwrap();
        assert_eq!(
            got.sections,
            vec!["".to_string(), "引言".to_string(), "方法".to_string()]
        );
        assert!(got.segments[0].contains("前言正文"), "{:?}", got.segments);
    });

    // ---- XLSX sheet-order lane (PR-5.1) -------------------------------

    const XLSX_WORKSHEET_REL: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
    const XLSX_CHARTSHEET_REL: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet";

    fn xlsx_book(sheets: &[(&str, bool, &str)]) -> Vec<u8> {
        let mut workbook = String::from("<workbook xmlns:r=\"ns\"><sheets>");
        let mut rels = String::from("<Relationships xmlns=\"ns\">");
        let mut builder = crate::test_support::TestZipBuilder::new();
        for (slot, (xml, chart, member)) in sheets.iter().enumerate() {
            let rid = format!("rId{}", slot + 1);
            workbook.push_str(&format!(
                "<sheet name=\"name{slot}\" sheetId=\"{}\" r:id=\"{rid}\"/>",
                slot + 1
            ));
            let kind = if *chart {
                XLSX_CHARTSHEET_REL
            } else {
                XLSX_WORKSHEET_REL
            };
            rels.push_str(&format!(
                "<Relationship Id=\"{rid}\" Type=\"{kind}\" Target=\"{}\"/>",
                member.strip_prefix("xl/").unwrap_or(member)
            ));
            if !xml.is_empty() {
                builder = builder.add_deflated(member, xml.as_bytes());
            }
        }
        workbook.push_str("</sheets></workbook>");
        rels.push_str("</Relationships>");
        builder
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .finish()
    }

    fn xlsx_sheet(cells: &str) -> String {
        format!("<worksheet><sheetData><row>{cells}</row></sheetData></worksheet>")
    }

    timed_test!(xlsx_sheets_get_their_own_locators_in_manifest_order, 30, {
        let first = xlsx_sheet("<c t=\"inlineStr\"><is><t>first sheet</t></is></c>");
        let second = xlsx_sheet("<c t=\"inlineStr\"><is><t>second sheet</t></is></c>");
        let bytes = xlsx_book(&[
            (&first, false, "xl/worksheets/sheet2.xml"),
            (&second, false, "xl/worksheets/sheet1.xml"),
        ]);
        let file = tmp_file("order.xlsx", &bytes);
        let got = extract(&file, "xlsx", &limits(4096, 200)).unwrap();
        assert_eq!(
            got.sections,
            vec!["Sheet1!A1".to_string(), "Sheet2!A1".to_string()]
        );
        assert!(
            got.segments[0].contains("first sheet"),
            "{:?}",
            got.segments
        );
        assert!(
            got.segments[1].contains("second sheet"),
            "{:?}",
            got.segments
        );
    });

    timed_test!(xlsx_chunks_never_cross_sheet_boundaries, 30, {
        let first = xlsx_sheet("<c t=\"inlineStr\"><is><t>alpha alpha alpha alpha</t></is></c>");
        let second = xlsx_sheet("<c t=\"inlineStr\"><is><t>beta beta beta beta</t></is></c>");
        let bytes = xlsx_book(&[
            (&first, false, "xl/worksheets/sheet1.xml"),
            (&second, false, "xl/worksheets/sheet2.xml"),
        ]);
        let file = tmp_file("split.xlsx", &bytes);
        let got = extract(&file, "xlsx", &limits(4096, 10)).unwrap();
        assert_eq!(got.segments.len(), got.sections.len());
        for (segment, section) in got.segments.iter().zip(got.sections.iter()) {
            match section.as_str() {
                "Sheet1!A1" => assert!(!segment.contains("beta"), "{segment}"),
                "Sheet2!A1" => assert!(!segment.contains("alpha"), "{segment}"),
                other => panic!("unexpected section {other}"),
            }
        }
    });

    timed_test!(xlsx_chartsheet_keeps_later_sheet_numbering, 30, {
        let real = xlsx_sheet("<c t=\"inlineStr\"><is><t>real</t></is></c>");
        let bytes = xlsx_book(&[
            ("", true, "xl/chartsheets/chart1.xml"),
            (&real, false, "xl/worksheets/sheet1.xml"),
        ]);
        let file = tmp_file("chart.xlsx", &bytes);
        let got = extract(&file, "xlsx", &limits(4096, 200)).unwrap();
        assert_eq!(got.sections, vec!["Sheet2!A1".to_string()]);
        assert!(got.segments[0].contains("real"), "{:?}", got.segments);
    });

    timed_test!(corrupt_pdf_degrades_without_panicking, 30, {
        let file = tmp_file("corrupt.pdf", b"%PDF-1.7\r\n%%EOF");
        assert!(matches!(
            extract(&file, "pdf", &limits(1024, 100)),
            Err(ContentError::Pdf(_))
        ));
    });

    timed_test!(oversize_file_is_truncated_not_failed, 30, {
        let big = vec![b'a'; 1_024];
        let file = tmp_file("big.log", &big);
        let got = extract(
            &file,
            "log",
            &ContentLimits {
                max_file_bytes: 512,
                chunk_chars: 200,
            },
        )
        .unwrap();
        assert!(got.truncated);
        assert!(got.segments.iter().all(|s| s.chars().count() <= 200));
    });

    timed_test!(non_utf8_accepted_with_lossy_text, 30, {
        let file = tmp_file("bin.md", b"a\xffb\xfe beta");
        let got = extract(&file, "md", &limits(1024, 50)).unwrap();
        assert!(got.segments[0].contains("beta"));
        assert!(!got.truncated);
    });

    timed_test!(empty_file_yields_no_segments, 30, {
        let file = tmp_file("empty.txt", b"");
        let got = extract(&file, "txt", &limits(1024, 200)).unwrap();
        assert!(got.segments.is_empty());
    });

    timed_test!(missing_file_is_error_not_panic, 30, {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(extract(&dir.join("_no_such_.txt"), "txt", &limits(10, 1)).is_err());
    });

    timed_test!(chunking_caps_and_paragraph_integrity, 30, {
        // one long paragraph hard-splits at the cap; short ones stay intact
        let long = "x".repeat(500);
        let text = format!("{long}\n\n尾部短句");
        let chunks = chunk_paragraphs(&text, 200);
        assert!(chunks.iter().all(|c| c.chars().count() <= 200));
        assert!(chunks.iter().any(|c| c.ends_with("尾部短句")));
        assert_eq!(chunks.concat().chars().filter(|c| *c == 'x').count(), 500);
    });

    timed_test!(chunking_char_boundary_is_respected, 30, {
        let text = "旗".repeat(90);
        let chunks = chunk_paragraphs(&text, 50);
        assert!(chunks.iter().all(|c| c.chars().count() <= 50));
        assert_eq!(
            chunks.concat().chars().count(),
            90,
            "no unicode loss at boundaries"
        );
    });

    timed_test!(unsupported_ext_passthrough_still_text, 30, {
        let file = tmp_file("raw.nfo", b"plain text works");
        let got = extract(&file, "nfo", &limits(64, 32)).unwrap();
        assert_eq!(got.segments, vec!["plain text works".to_string()]);
        assert!(!ext_supported("nfo"));
        assert!(ext_supported("TXT") && ext_supported("Html"));
    });

    timed_test!(srt_indexed_as_plain_text_with_cues_intact, 30, {
        // Decision (real-media batch): .srt is a plaintext extension. A
        // sidecar whose stem does NOT match its video (download-site
        // pattern) must still be searchable as a standalone text doc.
        // Cues keep their raw shape (timecodes/ASS tags ride the body;
        // dialogue text stays searchable) — lossy UTF-8 never panics.
        let srt = "\u{feff}1\n00:00:41,890 --> 00:00:45,832\n{\\1c&HFFE1C4&}(1969\u{5e74}\u{ff0c}\u{4eba}\u{7c7b}\u{767b}\u{9646}\u{6708}\u{7403})\n\n2\n00:00:45,992 --> 00:00:48,498\n{\\1c&HFFE1C4&}(2153\u{5e74}\u{ff0c}\u{53d1}\u{73b0}\u{884c}\u{661f}\u{5766}\u{5c3c}\u{65af})\n";
        let file = tmp_file("subs.chs.srt", srt.as_bytes());
        assert!(ext_supported("SRT"));
        let got = extract(&file, "srt", &limits(4096, 512)).unwrap();
        assert!(!got.segments.is_empty(), "srt body must produce chunks");
        let joined = got.segments.join("\n");
        assert!(
            joined.contains("\u{5766}\u{5c3c}\u{65af}"),
            "dialogue must survive: {joined}"
        );
    });

    timed_test!(zero_chunk_chars_rejected, 30, {
        let file = tmp_file("zero.txt", b"x");
        assert!(matches!(
            extract(&file, "txt", &limits(64, 0)),
            Err(ContentError::Config(_))
        ));
    });
    // ---- input caps: the structural ceiling and the fallible reader ------

    timed_test!(zero_max_file_bytes_rejected, 30, {
        let file = tmp_file("zero-cap.txt", b"x");
        assert!(matches!(
            extract(&file, "txt", &limits(0, 16)),
            Err(ContentError::Config(_))
        ));
    });

    timed_test!(max_file_bytes_ceiling_boundaries, 30, {
        let file = tmp_file("ceiling.txt", b"x");
        assert!(
            extract(&file, "txt", &limits(CONTENT_MAX_FILE_BYTES_CEILING, 16)).is_ok(),
            "the ceiling itself is a legal configuration"
        );
        assert!(matches!(
            extract(
                &file,
                "txt",
                &limits(CONTENT_MAX_FILE_BYTES_CEILING.saturating_add(1), 16)
            ),
            Err(ContentError::Config(_))
        ));
    });

    timed_test!(read_prefix_longer_input_keeps_one_truncation_byte, 30, {
        let mut source = std::io::repeat(b'x');
        let bytes = read_prefix(&mut source, 3).expect("read");
        assert_eq!(bytes.len(), 4, "cap + 1 carries the truncation evidence");
    });

    timed_test!(read_prefix_stops_at_eof_below_cap, 30, {
        let mut source = std::io::Cursor::new(vec![b'a'; 10]);
        assert_eq!(
            read_prefix(&mut source, 1024).expect("read"),
            vec![b'a'; 10]
        );
    });

    timed_test!(read_prefix_cap_equal_to_input_is_exact, 30, {
        let mut source = std::io::Cursor::new(vec![b'a'; 64]);
        assert_eq!(read_prefix(&mut source, 64).expect("read").len(), 64);
    });

    timed_test!(read_prefix_cap_one_below_input_and_extract_truncates, 30, {
        let mut source = std::io::Cursor::new(vec![b'a'; 64]);
        assert_eq!(read_prefix(&mut source, 63).expect("read").len(), 64);
        let file = tmp_file("cap-63.txt", &[b'a'; 64]);
        let got = extract(&file, "txt", &limits(63, 16)).expect("extract");
        assert!(got.truncated);
        assert_eq!(got.segments.concat().len(), 63);
    });

    timed_test!(read_prefix_zero_cap_is_clamped_to_one_byte, 30, {
        let mut source = std::io::repeat(b'x');
        // `cap` clamps up to 1, and the read still keeps the +1 truncation
        // sentinel byte, so an infinite source yields exactly 2 bytes.
        assert_eq!(read_prefix(&mut source, 0).expect("read").len(), 2);
    });

    timed_test!(read_prefix_cap_is_clamped_to_the_ceiling, 120, {
        let mut source = std::io::repeat(0u8);
        let bytes = read_prefix(&mut source, u64::MAX).expect("read");
        assert_eq!(
            u64::try_from(bytes.len()).expect("len"),
            CONTENT_MAX_FILE_BYTES_CEILING + 1
        );
    });

    struct InterruptOnce<'a> {
        body: &'a [u8],
        pos: usize,
        interrupted: bool,
    }

    impl std::io::Read for InterruptOnce<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
            }
            let n = out.len().min(self.body.len() - self.pos);
            out[..n].copy_from_slice(&self.body[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    timed_test!(read_prefix_retries_interrupted_reads, 30, {
        let body = b"hello";
        let mut source = InterruptOnce {
            body,
            pos: 0,
            interrupted: false,
        };
        assert_eq!(read_prefix(&mut source, 64).expect("read"), body.to_vec());
    });

    struct FailingReader;

    impl std::io::Read for FailingReader {
        fn read(&mut self, _out: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk fell over"))
        }
    }

    timed_test!(read_prefix_io_error_is_structured, 30, {
        let mut source = FailingReader;
        assert!(matches!(
            read_prefix(&mut source, 64),
            Err(ContentError::Io(_))
        ));
    });

    // ---- 4C: hierarchical chunking (Book → Chapter → Chunk) -------------

    fn hi(text: &str, chunk: usize) -> Vec<HiChunk> {
        chunk_hierarchical(text, chunk)
    }

    timed_test!(hierarchical_flat_when_fewer_than_two_headings, 30, {
        // zero headings: legacy shape, empty sections
        let flat = hi("alpha beta\ngamma", 32);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].section, "");
        assert_eq!(flat[0].body, "alpha beta gamma");
        // one heading: still flat, chapter body stays in the flow
        let single = hi(
            "# 有标题\n正文第一段。\n\n正文第二段。\n\n正文第三tail",
            200,
        );
        assert!(single.iter().all(|other| other.section.is_empty()));
        let joined = single
            .iter()
            .map(|chunk| chunk.body.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("有标题") && joined.contains("第三tail"),
            "{joined}"
        );
        assert!(hi("", 8).is_empty());
    });

    // ---- PDF page lane (doc §12.2/§18.3) ------------------------------

    timed_test!(pdf_page_chunks_mint_page_sections_per_page, 30, {
        let text = "第一页正文\n第二页正文";
        let page2 = text.find("第二页正文").expect("page 2 present");
        let starts = vec![0, page2];
        let chunks = pdf_page_chunks(text, &starts, 64);
        assert_eq!(chunks.len(), 2, "{chunks:?}");
        assert_eq!(chunks[0].section, "page-1");
        assert!(chunks[0].body.contains("第一页正文"), "{chunks:?}");
        assert_eq!(chunks[1].section, "page-2");
        assert!(chunks[1].body.contains("第二页正文"), "{chunks:?}");
    });

    timed_test!(
        pdf_page_chunks_keep_true_page_numbers_across_empty_pages,
        30,
        {
            // Page 2 carries no text: its slot keeps page numbering truthful
            // (page-3 below must NOT become page-2).
            let text = "第一页\n第三页";
            let page3 = text.find("第三页").expect("page 3 present");
            let starts = vec![0, page3, page3];
            let chunks = pdf_page_chunks(text, &starts, 64);
            assert_eq!(chunks.len(), 2, "{chunks:?}");
            assert_eq!(chunks[0].section, "page-1");
            assert_eq!(chunks[1].section, "page-3", "{chunks:?}");
        }
    );

    timed_test!(
        pdf_page_chunks_split_oversized_pages_and_guard_offsets,
        30,
        {
            // One oversized paragraph hard-splits but every piece keeps the page
            // label; corrupt offsets degrade to no chunks instead of panicking.
            let long = "词".repeat(40);
            let text = format!("{long}\n短尾");
            let tail = text.find("短尾").expect("tail present");
            let starts = vec![0, tail];
            let chunks = pdf_page_chunks(&text, &starts, 16);
            assert!(chunks.len() >= 2, "{chunks:?}");
            let page1: Vec<&HiChunk> = chunks
                .iter()
                .filter(|chunk| chunk.section == "page-1")
                .collect();
            assert!(page1.len() > 1, "{chunks:?}");
            assert!(
                page1.iter().all(|chunk| chunk.body.chars().count() <= 16),
                "{chunks:?}"
            );
            assert!(
                chunks.iter().any(|chunk| chunk.section == "page-2"),
                "{chunks:?}"
            );
            assert!(
                pdf_page_chunks(&text, &[999], 16).is_empty(),
                "out-of-range start degrades to empty"
            );
            assert!(pdf_page_chunks("", &[], 16).is_empty());
        }
    );

    timed_test!(hierarchical_two_headings_mint_labeled_chapters, 30, {
        let text = "开头无标题文字\n# 初雪\n雪落无声\n漫天皆白\n# 转折\n风向变了\n";
        let chunks = hi(text, 100);
        assert_eq!(chunks.len(), 3, "preamble + 2 chapters");
        assert_eq!(chunks[0].section, "");
        assert_eq!(chunks[0].body, "开头无标题文字");
        assert_eq!(chunks[1].section, "chapter-1:初雪");
        assert_eq!(chunks[1].body, "初雪\n雪落无声\n漫天皆白");
        assert_eq!(chunks[2].section, "chapter-2:转折");
        assert_eq!(chunks[2].body, "转折\n风向变了");
    });

    timed_test!(
        hierarchical_oversized_chapter_refalls_back_to_labeled_pieces,
        30,
        {
            // chapter body > 4 × chunk_chars → paragraph pieces carry the label
            let para = "a".repeat(20);
            let filler = (0..30)
                .map(|_| para.clone())
                .collect::<Vec<_>>()
                .join("\n\n");
            let text = format!("# 长章\n{filler}\n# 短章\n尾巴\n");
            let chunks = hi(&text, 10);
            let long: Vec<&HiChunk> = chunks
                .iter()
                .filter(|chunk| chunk.section == "chapter-1:长章")
                .collect();
            assert!(
                long.len() > 1,
                "oversized chapter re-chunks: {}",
                long.len()
            );
            for chunk in &long {
                assert!(
                    chunk.body.chars().count() <= 10,
                    "pieces stay ≤ chunk_chars"
                );
            }
            // concat loses nothing: content chars preserved (structural
            // blank-line separators are not text and never were —
            // chunk_paragraphs joins with spaces the same way)
            let total: usize = long.iter().map(|chunk| chunk.body.chars().count()).sum();
            assert!(total >= para.chars().count() * 30, "no body loss: {total}");
            let short = chunks.last().expect("short chapter present");
            assert_eq!(short.section, "chapter-2:短章");
            assert_eq!(short.body, "短章\n尾巴");
        }
    );

    timed_test!(
        hierarchical_heading_only_chapter_and_markdown_emphasis,
        30,
        {
            let text = "# 一\n内容\n## **加粗标题**\n\n# 三级前空标题\n";
            let chunks = hi(text, 64);
            // chapters: 一(+body), 加粗标题(empty body → title-only doc), 三级前空标题
            assert_eq!(chunks[1].section, "chapter-2:加粗标题");
            assert_eq!(chunks[1].body, "加粗标题");
            assert_eq!(chunks[2].section, "chapter-3:三级前空标题");
            assert_eq!(chunks[2].body, "三级前空标题");
        }
    );

    timed_test!(
        hierarchical_html_headings_map_to_atx_via_html_to_text,
        30,
        {
            let file = tmp_file(
            "book.html",
            b"<html><body><h2>Chapter One</h2><p>words one</p><H3>Chapter Two</H3><p>words two</p></body></html>",
        );
            let got = extract(&file, "html", &limits(4096, 32)).unwrap();
            // no preamble (body starts at the first heading); block-tag
            // newline boundaries keep heading text out of the chapter body
            assert_eq!(
                got.sections,
                vec!["chapter-1:Chapter One", "chapter-2:Chapter Two"]
            );
            assert!(
                got.segments[0].contains("words one"),
                "{:?}",
                got.segments[0]
            );
            // uppercase tag handled (H3 lower-cased at read)
        }
    );

    timed_test!(hierarchical_title_cap_and_chapter_cap, 30, {
        // title cap: 64 chars kept, more dropped
        let long_title = "题".repeat(80);
        let text = format!("# {long_title}还有尾部\nx\n# 尾章\ny\n");
        let chunks = hi(&text, 16);
        let label = &chunks[1].section;
        let title_part = label.split_once(':').expect("title present").1;
        assert_eq!(title_part.chars().count(), SECTION_TITLE_CHARS, "{label}");
        assert!(title_part.ends_with("题"));
        assert!(!title_part.contains("尾"));
        // chapter cap: > MAX_CHAPTERS headings → remaining labels dropped,
        // total segment count stays bounded
        let many = (0..MAX_CHAPTERS + 40)
            .map(|i| format!("# 章標{i}\n内容{i}\n\n"))
            .collect::<String>();
        let chunks = hi(&many, 16);
        assert!(chunks.len() <= MAX_CHAPTERS + 1, "{}", chunks.len()); // +1 leniency: last listing mid-flight
        assert_eq!(
            chunks.last().expect("last").section,
            format!("chapter-{MAX_CHAPTERS}:章標{}", MAX_CHAPTERS - 1)
        );
    });

    timed_test!(extracted_sections_parallel_segments_invariant, 30, {
        let file = tmp_file(
            "book.md",
            "# 甲\n段落一。\n\n段落二。\n# 乙\n段落三。\n".as_bytes(),
        );
        let got = extract(&file, "md", &limits(1024, 64)).unwrap();
        assert_eq!(
            got.segments.len(),
            got.sections.len(),
            "parallel by construction"
        );
        assert_eq!(got.sections, vec!("chapter-1:甲", "chapter-2:乙"));
        assert!(got.segments[0].contains("段落一"), "{:?}", got.segments[0]);
        // legacy .md extension dispatch unchanged (md is plaintext family)
    });

    timed_test!(classify_extract_error_maps_every_variant, 30, {
        use crate::state::ParseErrorClass::{Config, Permanent, Retryable};
        use std::io;
        // transient IO stays retryable
        assert_eq!(
            classify_extract_error(&ContentError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "nas unreachable"
            ))),
            Retryable
        );
        // config limits need a config change, not a retry
        assert_eq!(
            classify_extract_error(&ContentError::Config("max_file_bytes".into())),
            Config
        );
        // pdf: parse = permanent (re-parsing the same bytes fails), limit = config
        assert_eq!(
            classify_extract_error(&ContentError::Pdf(crate::pdf::PdfError::Parse(
                "xref".into()
            ))),
            Permanent
        );
        assert_eq!(
            classify_extract_error(&ContentError::Pdf(crate::pdf::PdfError::Limit)),
            Config
        );
        // office: corrupt/unsupported are permanent
        assert_eq!(
            classify_extract_error(&ContentError::Office(crate::office::OfficeError::Corrupt(
                "zip".into()
            ))),
            Permanent
        );
        assert_eq!(
            classify_extract_error(&ContentError::Office(
                crate::office::OfficeError::Unsupported("encryption".into())
            )),
            Permanent
        );
        // ebook: container delegates to office classification; xml/path/corrupt
        // are permanent; limit is config
        assert_eq!(
            classify_extract_error(&ContentError::Ebook(crate::ebook::EbookError::Container(
                crate::office::OfficeError::Corrupt("zip".into())
            ))),
            Permanent
        );
        assert_eq!(
            classify_extract_error(&ContentError::Ebook(crate::ebook::EbookError::Container(
                crate::office::OfficeError::Unsupported("encryption".into())
            ))),
            Permanent
        );
        assert_eq!(
            classify_extract_error(&ContentError::Ebook(crate::ebook::EbookError::Xml(
                "bad xml".into()
            ))),
            Permanent
        );
        assert_eq!(
            classify_extract_error(&ContentError::Ebook(crate::ebook::EbookError::Path(
                "..".into()
            ))),
            Permanent
        );
        assert_eq!(
            classify_extract_error(&ContentError::Ebook(crate::ebook::EbookError::Corrupt(
                "opf".into()
            ))),
            Permanent
        );
        assert_eq!(
            classify_extract_error(&ContentError::Ebook(crate::ebook::EbookError::Limit(
                "sections".into()
            ))),
            Config
        );
    });

    // ---- truncation classification (KI-2026-11-18-06) ------------------

    fn truncated_prefix(bytes: &[u8]) -> &[u8] {
        // Half a container: the central directory is gone, so the zip reader
        // rejects the prefix rather than the file the person actually has.
        &bytes[..bytes.len() / 2]
    }

    timed_test!(
        truncated_container_prefix_failure_is_a_limit_not_corruption,
        30,
        {
            let full = docx_file(&docx_p("正文"));
            let cut = truncated_prefix(&full);
            let file = tmp_file("capped.docx", cut);
            // One byte under the file size: the read is cut, then the parser sees a prefix.
            let cap = u64::try_from(cut.len()).unwrap() - 1;
            let err = match extract(&file, "docx", &limits(cap, 200)) {
                Ok(got) => panic!("prefix parsed as a whole document: {:?}", got.segments),
                Err(err) => err,
            };
            assert!(matches!(err, ContentError::Config(_)), "got {err:?}");
            assert_eq!(
                classify_extract_error(&err),
                crate::state::ParseErrorClass::Config
            );
        }
    );

    timed_test!(intact_container_corruption_stays_permanent, 30, {
        let full = docx_file(&docx_p("正文"));
        let cut = truncated_prefix(&full);
        let file = tmp_file("corrupt.docx", cut);
        let err = match extract(&file, "docx", &limits(4096, 200)) {
            Ok(got) => panic!("corrupt document parsed: {:?}", got.segments),
            Err(err) => err,
        };
        assert!(matches!(err, ContentError::Office(_)), "got {err:?}");
        assert_eq!(
            classify_extract_error(&err),
            crate::state::ParseErrorClass::Permanent
        );
    });

    timed_test!(raising_the_cap_reads_the_whole_container, 30, {
        let full = docx_file(&docx_p("正文"));
        let file = tmp_file("whole.docx", &full);
        let cap = u64::try_from(full.len()).unwrap();
        let got = extract(&file, "docx", &limits(cap, 200)).unwrap();
        assert!(got.segments.iter().any(|segment| segment.contains("正文")));
        assert!(!got.truncated);
    });
}
