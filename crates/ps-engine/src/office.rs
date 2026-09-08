//! OOXML (Microsoft Word/PowerPoint/Excel) text extraction (Batch 1D).
//!
//! Structure (strategy + registry, no per-format code paths):
//! - [`DocumentFormat`] is the *only* place a container kind is declared:
//!   its extension, required text member, slide member layout, and XML
//!   break tags. Extraction logic is entirely data-driven from that
//!   registry entry.
//! - the zip reader validates every length/offset against the container
//!   and caps each entry's decompressed size (deflate bombs are errors,
//!   never OOMs); CRC32 decides on entry integrity.
//! - the XML text scanner consumes `break_tags` from the registry entry;
//!   budget-bounded emission with quote-aware attribute skipping.
//!
//! Bounded everywhere (authority doc §27/§58). Legacy OLE formats
//! (.doc/.ppt/.xls) and macro variants (.docm/…) stay object-only:
//! macros and obfuscation make them a separate later surface.

use std::io::{Cursor, Read};

use flate2::read::DeflateDecoder;

/// Maximum EOCD search window: comment (<= 65535) + fixed record (22) + slack.
pub(crate) const EOCD_WINDOW: usize = 65_791;
/// Central-directory header fixed-part length.
pub(crate) const CD_FIXED: usize = 46;
/// Local file header fixed-part length.
pub(crate) const LF_FIXED: usize = 30;
const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CD_SIGNATURE: u32 = 0x0201_4b50;
const LF_SIGNATURE: u32 = 0x0403_4b50;
const STORED_METHOD: u16 = 0;
const DEFLATE_METHOD: u16 = 8;
/// XML markup overhead allowance: an entry is cut only after clickable
/// text budget has been exhausted by tags too, so the bytes read per
/// member may exceed the residual text budget by this factor.
const XML_SLACK: u64 = 4;

#[derive(Debug, thiserror::Error)]
pub enum OfficeError {
    #[error("corrupt OOXML container: {0}")]
    Corrupt(String),
    #[error("unsupported OOXML container feature: {0}")]
    Unsupported(String),
}

/// Declares one OOXML document container kind. All variants share the same
/// extraction path; differences are pure data.
#[derive(Debug, Clone, Copy)]
pub struct DocumentFormat {
    pub ext: &'static str,
    /// How this kind locates its text-bearing zip members.
    pub text_members: TextMemberQuery,
    /// Local tag names (namespace-agnostic) whose close/open boundary
    /// emits a paragraph separator.
    pub break_tags: &'static [&'static str],
}

#[derive(Debug, Clone, Copy)]
pub enum TextMemberQuery {
    /// A single zip member by exact path.
    Exact(&'static str),
    /// Every member under a directory with an extension suffix.
    DirSuffix {
        dir: &'static str,
        suffix: &'static str,
    },
}

impl TextMemberQuery {
    fn matches(&self, name: &[u8]) -> bool {
        match *self {
            Self::Exact(path) => name == path.as_bytes(),
            Self::DirSuffix { dir, suffix } => {
                name.starts_with(dir.as_bytes()) && name.ends_with(suffix.as_bytes())
            }
        }
    }
}

// -- Format registry: the single declaration point for OOXML kinds. ------
pub const OFFICE_FORMATS: [DocumentFormat; 3] = [
    DocumentFormat {
        ext: "docx",
        text_members: TextMemberQuery::Exact("word/document.xml"),
        break_tags: &["p"],
    },
    DocumentFormat {
        ext: "pptx",
        text_members: TextMemberQuery::DirSuffix {
            dir: "ppt/slides/",
            suffix: ".xml",
        },
        break_tags: &["p"],
    },
    DocumentFormat {
        ext: "xlsx",
        text_members: TextMemberQuery::Exact("xl/sharedStrings.xml"),
        break_tags: &["si"],
    },
];

/// Looks up a format by file extension (case-insensitive).
#[must_use]
pub fn format_for(ext: &str) -> Option<&'static DocumentFormat> {
    let lowered = ext.to_ascii_lowercase();
    OFFICE_FORMATS
        .iter()
        .find(|format| format.ext == lowered.as_str())
}

/// True when no archive member's path elements traverse (`..`) or live
/// in a relationship directory (`_rels`). Path-safety applies to every
/// kind uniformly.
fn member_path_is_plain(name: &[u8]) -> bool {
    let mut segment = Vec::new();
    for &b in name {
        match b {
            b'\\' => return false,
            b'/' => {
                if segment == b".." || segment.starts_with(b"_rels") {
                    return false;
                }
                segment.clear();
            }
            _ => segment.push(b),
        }
    }
    !(segment == b".." || segment.starts_with(b"_rels"))
}

/// Extracts normalized plain text from an OOXML container. Returns the
/// text and whether the shared character budget truncated the content.
pub fn extract_office(
    bytes: &[u8],
    ext: &str,
    max_text_chars: usize,
) -> Result<(String, bool), OfficeError> {
    let format = format_for(ext).ok_or_else(|| {
        OfficeError::Unsupported(format!("no registered OOXML format for .{ext}"))
    })?;
    let entries = target_entries(bytes, format)?;
    // Exact-member kinds REQUIRE their part: a docx/xlsx without it is a
    // corrupt container, not empty text. Slide kinds may legibly have
    // zero slides.
    if matches!(format.text_members, TextMemberQuery::Exact(_)) && entries.is_empty() {
        return Err(OfficeError::Corrupt(
            "required text member missing from container".into(),
        ));
    }
    let mut out = String::new();
    let mut truncated = false;
    for entry in entries {
        let budget = max_text_chars.saturating_sub(out.chars().count());
        let body_budget = budget.saturating_add(usize::try_from(XML_SLACK).unwrap_or(usize::MAX));
        let (body, cut) = entry_bytes(
            bytes,
            &entry,
            u64::try_from(body_budget).unwrap_or(u64::MAX),
        )?;
        let xml = String::from_utf8_lossy(&body);
        let mut scanner = XmlScanner::new(&xml, budget);
        scanner.scan_text(format.break_tags);
        let (text, capped) = scanner.into_text();
        out.push_str(&text);
        if capped || cut {
            truncated = truncated || capped || cut;
            break; // budget exhausted: further members cannot fit either
        }
    }
    Ok((out, truncated))
}

/// Locates EOCD; returns (cd offset, cd size, entry count). ZIP64 is
/// rejected explicitly rather than partially guessed.
fn eocd(bytes: &[u8]) -> Result<(usize, usize, usize), OfficeError> {
    if bytes.len() < 22 {
        return Err(OfficeError::Corrupt("container shorter than EOCD".into()));
    }
    let window = &bytes[bytes.len().saturating_sub(EOCD_WINDOW)..];
    let mut i = window.len().saturating_sub(22);
    let rec = loop {
        if u32::from_le_bytes([window[i], window[i + 1], window[i + 2], window[i + 3]])
            == EOCD_SIGNATURE
        {
            break &window[i..];
        }
        if i == 0 {
            return Err(OfficeError::Corrupt("EOCD signature not found".into()));
        }
        i -= 1;
    };
    if u16::from_le_bytes([rec[4], rec[5]]) != 0 {
        return Err(OfficeError::Unsupported("multi-disk archive".into()));
    }
    if usize::from(u16::from_le_bytes([rec[20], rec[21]])) != rec.len() - 22 {
        return Err(OfficeError::Corrupt("EOCD comment length mismatch".into()));
    }
    let entries = u16::from_le_bytes([rec[10], rec[11]]);
    let cd_size = u64::from(u32::from_le_bytes([rec[12], rec[13], rec[14], rec[15]]));
    let cd_offset = u64::from(u32::from_le_bytes([rec[16], rec[17], rec[18], rec[19]]));
    if entries == 0xFFFF || cd_size == u64::from(u32::MAX) {
        return Err(OfficeError::Unsupported("zip64".into()));
    }
    let offset = usize::try_from(cd_offset)
        .map_err(|_| OfficeError::Corrupt("EOCD offsets exceed addressable".into()))?;
    let size = usize::try_from(cd_size)
        .map_err(|_| OfficeError::Corrupt("EOCD offsets exceed addressable".into()))?;
    Ok((offset, size, usize::from(entries)))
}

#[derive(Debug, Clone, Copy)]
enum Method {
    Stored,
    Deflated,
}

impl Method {
    fn from_u16(m: u16) -> Result<Self, OfficeError> {
        match m {
            STORED_METHOD => Ok(Self::Stored),
            DEFLATE_METHOD => Ok(Self::Deflated),
            other => Err(OfficeError::Unsupported(format!("method {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    method: u16,
    crc: u32,
    compressed: u64,
    uncompressed: u64,
    local_offset: u64,
}

/// Iterates the central directory, returning entries this document kind
/// needs, in archive order. Every length field is validated; cursor
/// advancement is overflow-checked.
fn target_entries(bytes: &[u8], format: &DocumentFormat) -> Result<Vec<Entry>, OfficeError> {
    let (cd_offset, cd_size, count) = eocd(bytes)?;
    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| OfficeError::Corrupt("central directory range overflow".into()))?;
    if cd_end > bytes.len() {
        return Err(OfficeError::Corrupt(
            "central directory exceeds container".into(),
        ));
    }
    let cd = &bytes[cd_offset..cd_end];
    let mut entries = Vec::new();
    let mut cursor = 0usize;
    for _ in 0..count {
        if cursor + CD_FIXED > cd.len() {
            return Err(OfficeError::Corrupt(
                "central directory truncated before all entries".into(),
            ));
        }
        let rec = &cd[cursor..];
        if u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]) != CD_SIGNATURE {
            return Err(OfficeError::Corrupt("bad central header signature".into()));
        }
        let method = u16::from_le_bytes([rec[10], rec[11]]);
        let crc = u32::from_le_bytes([rec[16], rec[17], rec[18], rec[19]]);
        let compressed = u64::from(u32::from_le_bytes([rec[20], rec[21], rec[22], rec[23]]));
        let uncompressed = u64::from(u32::from_le_bytes([rec[24], rec[25], rec[26], rec[27]]));
        let name_len = usize::from(u16::from_le_bytes([rec[28], rec[29]]));
        let extra_len = usize::from(u16::from_le_bytes([rec[30], rec[31]]));
        let comment_len = usize::from(u16::from_le_bytes([rec[32], rec[33]]));
        let local_offset = u64::from(u32::from_le_bytes([rec[42], rec[43], rec[44], rec[45]]));
        let step = cursor
            .checked_add(CD_FIXED)
            .and_then(|o| o.checked_add(name_len))
            .and_then(|o| o.checked_add(extra_len))
            .and_then(|o| o.checked_add(comment_len))
            .ok_or_else(|| OfficeError::Corrupt("entry lengths overflow".into()))?;
        if step > cd.len() {
            return Err(OfficeError::Corrupt("central entry out of range".into()));
        }
        let name = &cd[cursor + CD_FIXED..cursor + CD_FIXED + name_len];
        if compressed == u64::from(u32::MAX)
            || uncompressed == u64::from(u32::MAX)
            || local_offset == u64::from(u32::MAX)
        {
            return Err(OfficeError::Unsupported("zip64".into()));
        }
        if member_path_is_plain(name) && format.text_members.matches(name) {
            entries.push(Entry {
                method,
                crc,
                compressed,
                uncompressed,
                local_offset,
            });
        }
        cursor = step;
    }
    Ok(entries)
}

/// Reads and inflates one archive entry, verifying CRC when fully read.
/// Authoritative sizes come from the central directory (data descriptors
/// in local headers are ignored). Returns `(body, cut_by_hard_budget)`:
///
/// - produced beyond the declared size = size lie / deflate bomb → error;
/// - produced cut by `hard_cap` = documents larger than the budget
///   truncate like oversized plaintext (CRC check skipped for the prefix);
/// - produced short of the declared size = stream lies → error.
fn entry_bytes(bytes: &[u8], entry: &Entry, hard_cap: u64) -> Result<(Vec<u8>, bool), OfficeError> {
    let method = Method::from_u16(entry.method)?;
    let lhoff = usize::try_from(entry.local_offset)
        .map_err(|_| OfficeError::Corrupt("local offset exceeds addressable".into()))?;
    let fixed_end = lhoff
        .checked_add(LF_FIXED)
        .ok_or_else(|| OfficeError::Corrupt("local header range overflow".into()))?;
    if fixed_end > bytes.len() {
        return Err(OfficeError::Corrupt("local header out of range".into()));
    }
    let lh = &bytes[lhoff..];
    if u32::from_le_bytes([lh[0], lh[1], lh[2], lh[3]]) != LF_SIGNATURE {
        return Err(OfficeError::Corrupt("bad local header signature".into()));
    }
    let name_len = usize::from(u16::from_le_bytes([lh[26], lh[27]]));
    let extra_len = usize::from(u16::from_le_bytes([lh[28], lh[29]]));
    let data_off = fixed_end
        .checked_add(name_len)
        .and_then(|o| o.checked_add(extra_len))
        .ok_or_else(|| OfficeError::Corrupt("local header lengths overflow".into()))?;
    let data_size = usize::try_from(entry.compressed)
        .map_err(|_| OfficeError::Corrupt("compressed size exceeds addressable".into()))?;
    let data_end = data_off
        .checked_add(data_size)
        .ok_or_else(|| OfficeError::Corrupt("entry data range overflow".into()))?;
    if data_end > bytes.len() {
        return Err(OfficeError::Corrupt("entry data out of range".into()));
    }
    let data = &bytes[data_off..data_end];

    let hard = hard_cap.min(entry.uncompressed);
    // read one byte beyond the cap to detect truncation deterministically
    let probe = hard.saturating_add(1);
    let mut body = match method {
        Method::Stored => data.to_vec(),
        Method::Deflated => {
            let mut inflated = Vec::new();
            let mut reader = DeflateDecoder::new(Cursor::new(data)).take(probe);
            reader
                .read_to_end(&mut inflated)
                .map_err(|e| OfficeError::Corrupt(format!("deflate stream: {e}")))?;
            inflated
        }
    };
    let produced = u64::try_from(body.len()).unwrap_or(u64::MAX);
    if produced > entry.uncompressed {
        return Err(OfficeError::Corrupt(
            "decompressed entry exceeds declared size".into(),
        ));
    }
    if produced < entry.uncompressed && produced < probe {
        // deflate stream ended early AND under the hard budget: the
        // container lies about its own size — CRC of a prefix would be a
        // false-pass risk, so this stays a hard error
        return Err(OfficeError::Corrupt("entry shorter than declared".into()));
    }
    if produced > hard && hard < entry.uncompressed {
        // cut by the shared text budget: content truncation, treated like
        // oversized plaintext; a partial entry cannot be CRC-verified
        body.truncate(usize::try_from(hard).unwrap_or(usize::MAX));
        return Ok((body, true));
    }
    if crc32fast::hash(&body) != entry.crc {
        return Err(OfficeError::Corrupt("entry CRC mismatch".into()));
    }
    Ok((body, false))
}

/// Local name of a (possibly namespace-prefixed) XML tag name.
fn local_name(tag: &str) -> &str {
    match tag.rsplit_once(':') {
        Some((_, tail)) => tail,
        None => tag,
    }
}

/// Namespace-agnostic XML text scanner: text under `<*:t>` nodes;
/// paragraph breaks on close of `break_tags` local names and on
/// `<*:tab/>`/`<*:br/>`. Attribute values are skipped with quote-aware
/// scanning so a literal `>` or `<` inside an attribute cannot break the
/// parser. Consecutive `<t>` nodes concatenate (rich-text runs).
/// Bounded: emission stops after `budget` characters.
struct XmlScanner<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    out: String,
    remaining: usize,
    capped: bool,
    in_text: bool,
    last_was_space: bool,
}

impl<'a> XmlScanner<'a> {
    fn new(src: &'a str, budget: usize) -> Self {
        Self {
            chars: src.chars().peekable(),
            out: String::with_capacity(src.len().min(64 * 1024)),
            remaining: budget,
            capped: false,
            in_text: false,
            last_was_space: true,
        }
    }

    fn into_text(self) -> (String, bool) {
        (self.out, self.capped)
    }

    fn scan_text(&mut self, break_tags: &[&str]) {
        while let Some(c) = self.chars.next() {
            match c {
                '<' => self.handle_tag(break_tags),
                '&' => {
                    let decoded = crate::content::read_entity(&mut self.chars);
                    if self.in_text {
                        self.emit_text(&decoded);
                    }
                }
                other => {
                    if self.in_text {
                        self.emit_char(other);
                    }
                }
            }
            if self.remaining == 0 {
                self.capped = true;
                break;
            }
        }
    }

    fn handle_tag(&mut self, break_tags: &[&str]) {
        match self.chars.peek().copied() {
            Some('!') => {
                self.chars.next();
                if self.chars.peek() == Some(&'-') {
                    self.chars.next();
                    if self.chars.peek() == Some(&'-') {
                        self.chars.next();
                        self.skip_comment();
                    } else {
                        self.skip_to_close();
                    }
                } else {
                    self.skip_to_close();
                }
                self.in_text = false;
            }
            Some('?') => {
                self.chars.next();
                self.skip_to_close();
                self.in_text = false;
            }
            Some('/') => {
                self.chars.next();
                let name = self.read_tag_name();
                let _ = self.skip_to_close();
                if break_tags.contains(&local_name(&name)) {
                    self.push_break();
                }
                self.in_text = false;
            }
            _ => {
                let name = self.read_tag_name();
                if name.is_empty() {
                    self.skip_to_close();
                    return;
                }
                let local = local_name(&name);
                let self_closing = self.skip_to_close();
                if self_closing {
                    if matches!(local, "tab" | "br") {
                        self.push_break();
                    }
                    self.in_text = false;
                } else if local == "t" {
                    self.in_text = true;
                } else {
                    self.in_text = false;
                    if break_tags.contains(&local) {
                        self.push_break();
                    }
                }
            }
        }
    }

    fn read_tag_name(&mut self) -> String {
        let mut name = String::new();
        while let Some(&c) = self.chars.peek() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '>' | '/') {
                break;
            }
            name.push(c);
            self.chars.next();
        }
        name
    }

    fn skip_to_close(&mut self) -> bool {
        let mut quote: Option<char> = None;
        while let Some(c) = self.chars.next() {
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '"' | '\'' => quote = Some(c),
                '/' => {
                    if self.chars.peek() == Some(&'>') {
                        self.chars.next();
                        return true;
                    }
                }
                '>' => return false,
                _ => {}
            }
        }
        false
    }

    fn skip_comment(&mut self) {
        let (mut a, mut b) = (' ', ' ');
        for c in self.chars.by_ref() {
            if a == '-' && b == '-' && c == '>' {
                return;
            }
            a = b;
            b = c;
        }
    }

    fn emit_char(&mut self, c: char) {
        if self.remaining == 0 {
            self.capped = true;
            return;
        }
        match c {
            '\t' | '\n' | '\r' | ' ' => {
                if !self.last_was_space {
                    self.remaining -= 1;
                    self.out.push(' ');
                    self.last_was_space = true;
                }
            }
            other => {
                self.remaining -= 1;
                self.out.push(other);
                self.last_was_space = false;
            }
        }
    }

    fn emit_text(&mut self, s: &str) {
        for c in s.chars() {
            self.emit_char(c);
            if self.capped {
                return;
            }
        }
    }

    fn push_break(&mut self) {
        if self.out.is_empty() || self.last_was_space {
            return;
        }
        if self.remaining == 0 {
            self.capped = true;
            return;
        }
        self.remaining -= 1;
        self.out.push(' ');
        self.last_was_space = true;
    }
}

/// Single-source-of-truth test zip writer. Records keep raw AND packed
/// payloads together so the central directory never guesses sizes.
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct WEntry {
        name: String,
        raw: Vec<u8>,
        packed: Vec<u8>,
        method: u16,
        crc: u32,
    }

    struct ZipWriter {
        entries: Vec<WEntry>,
    }

    impl ZipWriter {
        fn new() -> Self {
            Self {
                entries: Vec::new(),
            }
        }

        fn add_stored(mut self, name: &str, raw: &[u8]) -> Self {
            self.push(name.to_owned(), raw.to_vec(), raw.to_vec(), STORED_METHOD);
            self
        }

        fn add_deflated(mut self, name: &str, raw: &[u8]) -> Self {
            let mut enc =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(raw).unwrap();
            let packed = enc.finish().unwrap();
            self.push(name.to_owned(), raw.to_vec(), packed, DEFLATE_METHOD);
            self
        }

        fn push(&mut self, name: String, raw: Vec<u8>, packed: Vec<u8>, method: u16) {
            let crc = crc32fast::hash(&raw);
            self.entries.push(WEntry {
                name,
                raw,
                packed,
                method,
                crc,
            });
        }

        fn finish(self) -> Vec<u8> {
            let mut bytes = Vec::new();
            let mut offsets = Vec::with_capacity(self.entries.len());
            for entry in &self.entries {
                offsets.push(bytes.len() as u64);
                bytes.extend_from_slice(&LF_SIGNATURE.to_le_bytes());
                bytes.extend_from_slice(&20u16.to_le_bytes());
                bytes.extend_from_slice(&0u16.to_le_bytes());
                bytes.extend_from_slice(&entry.method.to_le_bytes());
                bytes.extend_from_slice(&0u16.to_le_bytes()); // mtime
                bytes.extend_from_slice(&0u16.to_le_bytes()); // mdate
                bytes.extend_from_slice(&entry.crc.to_le_bytes());
                bytes.extend_from_slice(&(entry.packed.len() as u32).to_le_bytes());
                bytes.extend_from_slice(&(entry.raw.len() as u32).to_le_bytes());
                bytes.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
                bytes.extend_from_slice(&0u16.to_le_bytes()); // extra
                bytes.extend_from_slice(entry.name.as_bytes());
                bytes.extend_from_slice(&entry.packed);
            }
            let cd_offset = bytes.len();
            let mut cd = Vec::new();
            for (entry, offset) in self.entries.iter().zip(offsets.iter()) {
                cd.extend_from_slice(&CD_SIGNATURE.to_le_bytes());
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&entry.method.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&entry.crc.to_le_bytes());
                cd.extend_from_slice(&(entry.packed.len() as u32).to_le_bytes());
                cd.extend_from_slice(&(entry.raw.len() as u32).to_le_bytes());
                cd.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u32.to_le_bytes());
                cd.extend_from_slice(&(*offset as u32).to_le_bytes());
                cd.extend_from_slice(entry.name.as_bytes());
            }
            let cd_size = cd.len();
            bytes.extend_from_slice(&cd);
            bytes.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes()); // disk
            bytes.extend_from_slice(&0u16.to_le_bytes()); // cd disk
            bytes.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&(cd_size as u32).to_le_bytes());
            bytes.extend_from_slice(&(cd_offset as u32).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes()); // comment
            bytes
        }
    }

    const DOCX_XML: &str = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<w:document xmlns:w="ns"><w:body>"#,
        r#"<w:p><w:r><w:t>信用卡合同须知</w:t><w:t>注意免责条款</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">AlphaBeta &amp;&lt;tag&gt;</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:tab/><w:t>after tab</w:t></w:r></w:p>"#,
        r#"</w:body></w:document>"#
    );

    fn corrupt_crc_byte(container: &mut [u8]) {
        // flip one payload byte inside the FIRST local-entry data region
        let search = b"PK\x03\x04";
        let first_data = container
            .windows(4)
            .position(|w| w == search)
            .expect("local header");
        let name_len = {
            let off = first_data + 26;
            u16::from_le_bytes([container[off], container[off + 1]]) as usize
        };
        let extra_len = {
            let off = first_data + 28;
            u16::from_le_bytes([container[off], container[off + 1]]) as usize
        };
        let payload = first_data + 30 + name_len + extra_len;
        container[payload] ^= 0x10;
    }

    #[test]
    fn docx_deflate_extracts_text() {
        let container = ZipWriter::new()
            .add_deflated("word/document.xml", DOCX_XML.as_bytes())
            .add_stored("docProps/core.xml", b"<x/>")
            .finish();
        let (text, truncated) = extract_office(&container, "docx", 65536).unwrap();
        assert!(!truncated);
        // consecutive <t> concatenate; paragraphs/tabs/breaks add spaces
        assert_eq!(
            text,
            "信用卡合同须知注意免责条款 AlphaBeta &<tag> after tab "
        );
    }

    #[test]
    fn docx_stored_matches_deflate() {
        let stored = ZipWriter::new()
            .add_stored("word/document.xml", DOCX_XML.as_bytes())
            .finish();
        let deflated = ZipWriter::new()
            .add_deflated("word/document.xml", DOCX_XML.as_bytes())
            .finish();
        let (a, _) = extract_office(&stored, "docx", 65536).unwrap();
        let (b, _) = extract_office(&deflated, "docx", 65536).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn pptx_all_slides_in_archive_order() {
        let container = ZipWriter::new()
            .add_deflated("ppt/slides/slide2.xml", b"<a:p><a:t>slide-two</a:t></a:p>")
            .add_deflated("ppt/slides/slide10.xml", b"<a:p><a:t>slide-ten</a:t></a:p>")
            .add_deflated(
                "ppt/slides/_rels/slide2.xml.rels",
                b"<a:p><a:t>SHOULD-NOT-APPEAR</a:t></a:p>",
            )
            .finish();
        let (text, _) = extract_office(&container, "pptx", 65536).unwrap();
        assert_eq!(text, "slide-two slide-ten ");
    }

    #[test]
    fn xlsx_shared_strings_break_on_si() {
        let xml = concat!(
            "<sst><si><t>信贷</t></si>",
            "<si><t>合同</t><t>编号</t></si></sst>"
        );
        let container = ZipWriter::new()
            .add_deflated("xl/sharedStrings.xml", xml.as_bytes())
            .finish();
        let (text, _) = extract_office(&container, "xlsx", 65536).unwrap();
        assert_eq!(text, "信贷 合同编号 ");
    }

    #[test]
    fn crc_mismatch_is_corrupt_error() {
        let mut container = ZipWriter::new()
            .add_deflated("word/document.xml", DOCX_XML.as_bytes())
            .finish();
        corrupt_crc_byte(&mut container);
        assert!(matches!(
            extract_office(&container, "docx", 65536),
            Err(OfficeError::Corrupt(_))
        ));
    }

    #[test]
    fn truncated_container_reports_missing_eocd() {
        let container = ZipWriter::new()
            .add_deflated("word/document.xml", DOCX_XML.as_bytes())
            .finish();
        let cut = &container[..container.len() - 10];
        assert!(matches!(
            extract_office(cut, "docx", 65536),
            Err(OfficeError::Corrupt(_))
        ));
    }

    #[test]
    fn tight_body_budget_truncates_for_real() {
        let container = ZipWriter::new()
            .add_deflated("word/document.xml", DOCX_XML.as_bytes())
            .finish();
        let budget = 12;
        let (text, truncated) = extract_office(&container, "docx", budget).unwrap();
        assert!(truncated);
        // emission stops at `budget` visible characters (separators aside)
        let visible: usize = text.chars().filter(|c| *c != ' ').count();
        assert!(visible <= budget, "visible={visible} text={text:?}");
    }

    #[test]
    fn unsupported_methods_rejected() {
        // method 12 (bzip2): craft by editing the method field of the builder
        let mut writer = ZipWriter::new();
        writer.push(
            "word/document.xml".to_owned(),
            DOCX_XML.as_bytes().to_vec(),
            DOCX_XML.as_bytes().to_vec(),
            12,
        );
        let container = writer.finish();
        assert!(matches!(
            extract_office(&container, "docx", 65536),
            Err(OfficeError::Unsupported(_))
        ));
    }

    #[test]
    fn missing_required_member_is_an_error() {
        let container = ZipWriter::new()
            .add_stored("docProps/other.xml", b"<x/>")
            .finish();
        assert!(matches!(
            extract_office(&container, "docx", 65536),
            Err(OfficeError::Corrupt(_))
        ));
    }

    #[test]
    fn zip64_rejected() {
        let mut container = ZipWriter::new()
            .add_deflated("word/document.xml", DOCX_XML.as_bytes())
            .finish();
        // entries==0xFFFF lives at EOCD rec[10..12]
        let last = container.len() - 22 + 10;
        container[last] = 0xFF;
        container[last + 1] = 0xFF;
        assert!(matches!(
            extract_office(&container, "docx", 65536),
            Err(OfficeError::Unsupported(_))
        ));
    }
}
