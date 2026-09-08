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
/// (docx/pptx/xlsx) containers.
pub const PARSER_VERSION: u32 = 2;

/// File kinds handled by the built-in plain/text renderer.
pub const PLAINTEXT_EXTENSIONS: [&str; 5] = ["txt", "md", "log", "htm", "html"];

/// File kinds with extractable text today (plain + registry-declared
/// container formats). Derived, never hand-maintained in two places.
pub fn supported_extensions() -> Vec<&'static str> {
    let mut all = PLAINTEXT_EXTENSIONS.to_vec();
    all.extend(crate::office::OFFICE_FORMATS.iter().map(|f| f.ext));
    all
}

#[derive(Debug, Clone, Copy)]
pub struct ContentLimits {
    pub max_file_bytes: u64,
    pub chunk_chars: usize,
}

impl ContentLimits {
    fn validate(&self) -> Result<(), ContentError> {
        if self.chunk_chars == 0 {
            return Err(ContentError::Config("chunk_chars must be > 0".into()));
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
}

pub struct Extracted {
    /// Paragraph-coherent chunks, each `<= chunk_chars` chars.
    pub segments: Vec<String>,
    /// True when the file exceeded `max_file_bytes` and was cut.
    pub truncated: bool,
}

/// Extension dispatch; empty text extensions still produce everything.
#[must_use]
pub fn ext_supported(ext: &str) -> bool {
    let lowered = ext.to_ascii_lowercase();
    PLAINTEXT_EXTENSIONS.contains(&lowered.as_str())
        || crate::office::format_for(&lowered).is_some()
}

/// Extracts bounded text chunks from the file at `path`.
pub fn extract(path: &Path, ext: &str, limits: &ContentLimits) -> Result<Extracted, ContentError> {
    limits.validate()?;
    let mut file = File::open(path)?;
    // take(limit+1): one extra byte detects truncation; reading stays
    // input-capped at max_file_bytes+1, never attacker-controlled (doc §58).
    let mut bytes = Vec::new();
    (&mut file)
        .take(limits.max_file_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let truncated = u64::try_from(bytes.len())
        .map_err(|_| ContentError::Config("file exceeds usize".into()))?
        > limits.max_file_bytes;
    if truncated {
        bytes.truncate(usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lowered = ext.to_ascii_lowercase();
    let (plain, text_truncated) = if lowered == "htm" || lowered == "html" {
        (html_to_text(&text), false)
    } else if let Some(_format) = crate::office::format_for(&lowered) {
        // registry-driven container kinds: budget = the same鲜 cap as the
        // container read, chars (not bytes) since output is text
        let budget = usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX);
        crate::office::extract_office(&bytes, &lowered, budget)?
    } else {
        (text.into_owned(), false)
    };
    Ok(Extracted {
        segments: chunk_paragraphs(&plain, limits.chunk_chars),
        truncated: truncated || text_truncated,
    })
}

/// Converts HTML to text: drops <script>/<style> subtrees, removes tags and
/// comments, decodes the common named and numeric entities, normalizes
/// whitespace. Streamed as a single pass over the bounded input.
fn html_to_text(input: &str) -> String {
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
        if name == "script" || name == "style" {
            if !tag.is_void {
                swallow = Some(tag.name.clone());
            }
            push_sep(&mut out, &mut last_was_space);
            continue;
        }
        push_sep(&mut out, &mut last_was_space);
    }
    out.trim().to_string()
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
    use std::fs;
    use std::path::PathBuf;

    fn tmp_file(name: &str, content: &[u8]) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-engine-content")
            .join(format!(
                "{name}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        fs::create_dir_all(&dir).unwrap();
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

    #[test]
    fn txt_small_roundtrip() {
        // paragraphs coalesce with single-space joins; blank lines separate
        let file = tmp_file("plain.txt", b"alpha beta\ngamma delta\ngamma");
        let got = extract(&file, "txt", &limits(1024, 200)).unwrap();
        assert_eq!(got.segments.len(), 1);
        assert!(!got.truncated);
        assert_eq!(got.segments[0], "alpha beta gamma delta gamma".to_string());
    }

    #[test]
    fn html_structures_and_entities() {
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
    }

    #[test]
    fn oversize_file_is_truncated_not_failed() {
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
    }

    #[test]
    fn non_utf8_accepted_with_lossy_text() {
        let file = tmp_file("bin.md", b"a\xffb\xfe beta");
        let got = extract(&file, "md", &limits(1024, 50)).unwrap();
        assert!(got.segments[0].contains("beta"));
        assert!(!got.truncated);
    }

    #[test]
    fn empty_file_yields_no_segments() {
        let file = tmp_file("empty.txt", b"");
        let got = extract(&file, "txt", &limits(1024, 200)).unwrap();
        assert!(got.segments.is_empty());
    }

    #[test]
    fn missing_file_is_error_not_panic() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(extract(&dir.join("_no_such_.txt"), "txt", &limits(10, 1)).is_err());
    }

    #[test]
    fn chunking_caps_and_paragraph_integrity() {
        // one long paragraph hard-splits at the cap; short ones stay intact
        let long = "x".repeat(500);
        let text = format!("{long}\n\n尾部短句");
        let chunks = chunk_paragraphs(&text, 200);
        assert!(chunks.iter().all(|c| c.chars().count() <= 200));
        assert!(chunks.iter().any(|c| c.ends_with("尾部短句")));
        assert_eq!(chunks.concat().chars().filter(|c| *c == 'x').count(), 500);
    }

    #[test]
    fn chunking_char_boundary_is_respected() {
        let text = "旗".repeat(90);
        let chunks = chunk_paragraphs(&text, 50);
        assert!(chunks.iter().all(|c| c.chars().count() <= 50));
        assert_eq!(
            chunks.concat().chars().count(),
            90,
            "no unicode loss at boundaries"
        );
    }

    #[test]
    fn unsupported_ext_passthrough_still_text() {
        let file = tmp_file("raw.nfo", b"plain text works");
        let got = extract(&file, "nfo", &limits(64, 32)).unwrap();
        assert_eq!(got.segments, vec!["plain text works".to_string()]);
        assert!(!ext_supported("nfo"));
        assert!(ext_supported("TXT") && ext_supported("Html"));
    }

    #[test]
    fn zero_chunk_chars_rejected() {
        let file = tmp_file("zero.txt", b"x");
        assert!(matches!(
            extract(&file, "txt", &limits(64, 0)),
            Err(ContentError::Config(_))
        ));
    }
}
