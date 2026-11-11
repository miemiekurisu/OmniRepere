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

use std::collections::HashMap;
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

/// True when no archive member's path element traverses `..`; `_rels`
/// relationship parts are rejected too unless the caller reads them by
/// name (PPTX playback order). Relationship parts are only ever read,
/// never written, so allowing them adds no zip-slip surface.
fn member_path_is_safe(name: &[u8], allow_rels: bool) -> bool {
    let mut segment = Vec::new();
    for &b in name {
        match b {
            b'\\' => return false,
            b'/' => {
                if !segment_is_safe(&segment, allow_rels) {
                    return false;
                }
                segment.clear();
            }
            _ => segment.push(b),
        }
    }
    segment_is_safe(&segment, allow_rels)
}

fn segment_is_safe(segment: &[u8], allow_rels: bool) -> bool {
    !segment.eq(b"..") && (allow_rels || !segment.starts_with(b"_rels"))
}

/// Extracts normalized plain text from an OOXML container. Returns the
/// text and whether the shared character budget truncated the content.
pub fn extract_office(
    bytes: &[u8],
    ext: &str,
    max_text_chars: usize,
) -> Result<(String, bool), OfficeError> {
    let (sections, truncated) = extract_office_sections(bytes, ext, max_text_chars)?;
    let mut out = String::new();
    for section in sections {
        out.push_str(&section.text);
    }
    Ok((out, truncated))
}

/// One ordered text unit of an OOXML container. `section` is the verified
/// locator (`slide-N`, 1-based presentation order) or empty for flat kinds
/// (docx/xlsx, and a pptx whose presentation order cannot be proven);
/// `text` is its body.
#[derive(Debug, Clone, PartialEq)]
pub struct OfficeSection {
    pub section: String,
    pub text: String,
}

/// Extracts ordered text sections from an OOXML container. PPTX follows the
/// presentation part's playback order; every other kind — and a PPTX whose
/// order cannot be verified — returns one flat, label-less section, so a
/// corrupt manifest degrades to text recall instead of a fabricated `slide-N`.
pub fn extract_office_sections(
    bytes: &[u8],
    ext: &str,
    max_text_chars: usize,
) -> Result<(Vec<OfficeSection>, bool), OfficeError> {
    let format = format_for(ext).ok_or_else(|| {
        OfficeError::Unsupported(format!("no registered OOXML format for .{ext}"))
    })?;
    if format.ext == "pptx"
        && let Some(ordered) = extract_pptx_sections(bytes, format, max_text_chars)?
    {
        return Ok(ordered);
    }
    let (text, truncated) = extract_office_flat(bytes, format, max_text_chars)?;
    Ok((
        vec![OfficeSection {
            section: String::new(),
            text,
        }],
        truncated,
    ))
}

fn extract_office_flat(
    bytes: &[u8],
    format: &DocumentFormat,
    max_text_chars: usize,
) -> Result<(String, bool), OfficeError> {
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

// -- PPTX presentation order (PR-4) --------------------------------------
//
// `ppt/slides/slideN.xml` numbering is NOT playback order: PowerPoint may
// reorder, hide, or duplicate slides without renumbering parts. Playback
// order lives in `ppt/presentation.xml` (`p:sldIdLst`) as relationship ids
// that `ppt/_rels/presentation.xml.rels` maps to slide parts. Only that
// mapping mints `slide-N`; when it cannot be proven the file falls back to
// flat archive-order text, never to a guessed position.

/// Presentation manifest cap: the part holds ids only, never slide text.
const PRESENTATION_PART_CAP: u64 = 4 * 1024 * 1024;
/// Presentation relationship-part cap (one record per package part).
const PRESENTATION_RELS_CAP: u64 = 4 * 1024 * 1024;
/// Hard cap on ordered slides carried out of one manifest.
const MAX_SLIDES: usize = 4_096;

/// Reads the presentation manifest and returns ordered slide sections, or
/// `None` when the order cannot be verified (missing/oversized manifest or
/// relationship part, unmapped id, unsafe target, missing slide member).
fn extract_pptx_sections(
    bytes: &[u8],
    format: &DocumentFormat,
    max_text_chars: usize,
) -> Result<Option<(Vec<OfficeSection>, bool)>, OfficeError> {
    let entries = all_zip_entries_allow_rels(bytes)?;
    let (Some(presentation), Some(rels)) = (
        find_zip_entry(&entries, "ppt/presentation.xml"),
        find_zip_entry(&entries, "ppt/_rels/presentation.xml.rels"),
    ) else {
        return Ok(None);
    };
    let (presentation_body, presentation_cut) =
        entry_bytes(bytes, presentation, PRESENTATION_PART_CAP)?;
    let (rels_body, rels_cut) = entry_bytes(bytes, rels, PRESENTATION_RELS_CAP)?;
    if presentation_cut || rels_cut {
        return Ok(None);
    }
    let presentation_xml = String::from_utf8_lossy(&presentation_body);
    let rels_xml = String::from_utf8_lossy(&rels_body);
    let Some(ids) = slide_relationship_ids(&presentation_xml) else {
        return Ok(None);
    };
    if ids.is_empty() {
        // A presentation with no slides is legible: zero sections, no text.
        return Ok(Some((Vec::new(), false)));
    }
    let targets = slide_relationship_targets(&rels_xml);
    let mut ordered: Vec<&ZipEntry<'_>> = Vec::with_capacity(ids.len());
    for id in &ids {
        let Some(target) = targets.get(id.as_str()) else {
            return Ok(None);
        };
        let Some(path) = resolve_slide_target(target) else {
            return Ok(None);
        };
        let Some(entry) = find_zip_entry(&entries, &path) else {
            return Ok(None);
        };
        ordered.push(entry);
    }
    let mut out: Vec<OfficeSection> = Vec::with_capacity(ordered.len());
    let mut truncated = false;
    let mut used = 0usize;
    for (index, entry) in ordered.iter().enumerate() {
        let budget = max_text_chars.saturating_sub(used);
        let body_budget = budget.saturating_add(usize::try_from(XML_SLACK).unwrap_or(usize::MAX));
        let (body, cut) =
            entry_bytes(bytes, entry, u64::try_from(body_budget).unwrap_or(u64::MAX))?;
        let xml = String::from_utf8_lossy(&body);
        let mut scanner = XmlScanner::new(&xml, budget);
        scanner.scan_text(format.break_tags);
        let (text, capped) = scanner.into_text();
        used = used.saturating_add(text.chars().count());
        // An empty slide keeps its slot: dropping it would renumber every
        // later `slide-N` and the locator would name the wrong slide
        // (the PDF page lane keeps empty pages the same way).
        out.push(OfficeSection {
            section: format!("slide-{}", index.saturating_add(1)),
            text,
        });
        if capped || cut {
            truncated = true;
            break;
        }
        if used >= max_text_chars && index.saturating_add(1) < ordered.len() {
            // Budget spent with slides left: later slides keep no slot, so
            // report truncation rather than pretending the deck ended.
            truncated = true;
            break;
        }
    }
    Ok(Some((out, truncated)))
}

/// `p:sldIdLst/p:sldId` relationship ids in manifest order. The prefixed
/// `r:id` attribute is the relationship reference; the bare numeric `id`
/// attribute on the same element is not. Returns `None` when the manifest
/// exceeds [`MAX_SLIDES`]; duplicate ids are collapsed (a duplicated
/// playlist entry would otherwise mint the same slide twice).
fn slide_relationship_ids(xml: &str) -> Option<Vec<String>> {
    let mut ids: Vec<String> = Vec::new();
    let mut list_seen = false;
    let mut in_list = false;
    let mut pos = 0usize;
    while let Some(tag) = next_tag(xml, &mut pos) {
        let local = local_name(tag.name);
        if local == "sldIdLst" {
            // <p:sldIdLst/>, <p:sldIdLst></p:sldIdLst> and an opening
            // tag with entries all prove the manifest's slide list exists:
            // only a *missing* list means the order is unverifiable.
            if !tag.closing {
                list_seen = true;
            }
            in_list = !tag.closing && !tag.self_closing;
            continue;
        }
        if !in_list || tag.closing || local != "sldId" {
            continue;
        }
        let mut attr_pos = 0usize;
        let mut id: Option<&str> = None;
        while let Some((name, value)) = next_attribute(tag.attrs, &mut attr_pos) {
            if relationship_attr(name) {
                id = Some(value);
                break;
            }
        }
        // A `sldId` without a relationship reference names no part: the
        // manifest does not describe this position, so the caller must
        // fall back instead of emitting a slide slot with missing text.
        let id = id?;
        if id.is_empty() {
            return None;
        }
        if !ids.iter().any(|existing| existing == id) {
            if ids.len() >= MAX_SLIDES {
                return None;
            }
            ids.push(id.to_owned());
        }
    }
    // No `sldIdLst` means no proven positions (an empty list is an explicit
    // zero-slide deck; a missing list may hide unlisted slide parts).
    if !list_seen {
        return None;
    }
    Some(ids)
}

/// Slide relationships from `presentation.xml.rels`: `Id` → `Target` for
/// every `Type` ending in `/slide`.
fn slide_relationship_targets(xml: &str) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut pos = 0usize;
    while let Some(tag) = next_tag(xml, &mut pos) {
        if tag.closing || local_name(tag.name) != "Relationship" || out.len() >= MAX_SLIDES {
            continue;
        }
        let mut id = None;
        let mut target = None;
        let mut is_slide = false;
        let mut attr_pos = 0usize;
        while let Some((name, value)) = next_attribute(tag.attrs, &mut attr_pos) {
            match name {
                "Id" => id = Some(value.to_owned()),
                "Target" => target = Some(value.to_owned()),
                "Type" => is_slide = value.ends_with("/slide"),
                _ => {}
            }
        }
        if is_slide && let (Some(id), Some(target)) = (id, target) {
            out.entry(id).or_insert(target);
        }
    }
    out
}

/// Resolves an OPC relationship target into a plain `ppt/slides/<name>.xml`
/// member path. Targets are relative to the part's directory (`ppt/`);
/// absolute package paths are allowed by OPC and resolved from the root.
/// Anything outside the slide shape — `..` traversal, `_rels` parts, nested
/// directories, other extensions — is unverifiable and yields `None`.
fn resolve_slide_target(target: &str) -> Option<String> {
    let target = target.trim();
    if target.is_empty() || target.contains('\\') || target.contains(':') {
        return None;
    }
    let absolute = target.starts_with('/');
    let mut segments: Vec<&str> = if absolute { Vec::new() } else { vec!["ppt"] };
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => return None,
            part if part.starts_with("_rels") => return None,
            part => segments.push(part),
        }
    }
    if segments.len() != 3 || segments[0] != "ppt" || segments[1] != "slides" {
        return None;
    }
    let name = segments[2];
    if name.len() <= 4 || !name.ends_with(".xml") {
        return None;
    }
    Some(segments.join("/"))
}

/// One XML element tag without its text nodes.
struct RawTag<'a> {
    name: &'a str,
    closing: bool,
    self_closing: bool,
    attrs: &'a str,
}

/// Quote-aware search for the `>` that closes a tag.
fn find_tag_end(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == b'"' || c == b'\'' {
            quote = Some(c);
        } else if c == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Reads the next element tag at or after `*pos`, skipping comments and
/// declarations. `None` at end of input or when the input ends inside a
/// tag — callers treat an unreadable manifest as unverified order.
fn next_tag<'a>(src: &'a str, pos: &mut usize) -> Option<RawTag<'a>> {
    let bytes = src.as_bytes();
    while *pos < bytes.len() {
        if bytes[*pos] != b'<' {
            *pos += 1;
            continue;
        }
        let mut i = *pos + 1;
        if i >= bytes.len() {
            *pos = bytes.len();
            return None;
        }
        if bytes[i] == b'!' {
            if bytes.get(i + 1) == Some(&b'-') && bytes.get(i + 2) == Some(&b'-') {
                let close = bytes[i + 3..]
                    .windows(3)
                    .position(|window| window == b"-->")
                    .map(|offset| i + 3 + offset + 3)?;
                *pos = close;
                continue;
            }
            let end = find_tag_end(bytes, i)?;
            *pos = end + 1;
            continue;
        }
        if bytes[i] == b'?' {
            let end = find_tag_end(bytes, i)?;
            *pos = end + 1;
            continue;
        }
        let closing = bytes[i] == b'/';
        if closing {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
            i += 1;
        }
        let name_end = i;
        let end = find_tag_end(bytes, i)?;
        let self_closing = end > name_end && bytes[end - 1] == b'/';
        let attrs_end = if self_closing { end - 1 } else { end };
        *pos = end + 1;
        if name_end == name_start {
            continue;
        }
        return Some(RawTag {
            name: &src[name_start..name_end],
            closing,
            self_closing,
            attrs: &src[name_end..attrs_end],
        });
    }
    None
}

/// Reads one `name="value"` / `name='value'` / `name=value` attribute from
/// a raw tag-attribute slice. Values stay raw — slide targets are compared
/// byte-for-byte and never need entity decoding.
fn next_attribute<'a>(attrs: &'a str, pos: &mut usize) -> Option<(&'a str, &'a str)> {
    let bytes = attrs.as_bytes();
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n' | b'/') {
        *pos += 1;
    }
    if *pos >= bytes.len() {
        return None;
    }
    let name_start = *pos;
    while *pos < bytes.len() && !matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n' | b'=') {
        *pos += 1;
    }
    let name = &attrs[name_start..*pos];
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
    if *pos >= bytes.len() || bytes[*pos] != b'=' {
        return if name.is_empty() {
            None
        } else {
            Some((name, ""))
        };
    }
    *pos += 1;
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
    if *pos >= bytes.len() {
        return Some((name, ""));
    }
    let quote = bytes[*pos];
    if quote != b'"' && quote != b'\'' {
        let value_start = *pos;
        while *pos < bytes.len() && !matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        }
        return Some((name, &attrs[value_start..*pos]));
    }
    *pos += 1;
    let value_start = *pos;
    while *pos < bytes.len() && bytes[*pos] != quote {
        *pos += 1;
    }
    let value = &attrs[value_start..*pos];
    if *pos < bytes.len() {
        *pos += 1;
    }
    Some((name, value))
}

/// True for a prefixed `*:id` attribute (`r:id`); the bare numeric `id`
/// on `p:sldId` is deliberately excluded.
fn relationship_attr(name: &str) -> bool {
    match name.rsplit_once(':') {
        Some((prefix, local)) => !prefix.is_empty() && local == "id",
        None => false,
    }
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
pub(crate) struct ZipEntry<'a> {
    pub name: &'a [u8],
    method: u16,
    crc: u32,
    compressed: u64,
    uncompressed: u64,
    local_offset: u64,
}

/// Iterates the central directory and returns every safe member in archive
/// order. The Office reader filters this list to its own parts; ebook
/// extraction needs names for manifest-driven lookup.
pub(crate) fn all_zip_entries(bytes: &[u8]) -> Result<Vec<ZipEntry<'_>>, OfficeError> {
    zip_entries(bytes, false)
}

/// Like [`all_zip_entries`] but keeps `_rels` relationship parts, which the
/// PPTX manifest resolver must read by name.
fn all_zip_entries_allow_rels(bytes: &[u8]) -> Result<Vec<ZipEntry<'_>>, OfficeError> {
    zip_entries(bytes, true)
}

fn zip_entries(bytes: &[u8], allow_rels: bool) -> Result<Vec<ZipEntry<'_>>, OfficeError> {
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
    let mut entries = Vec::with_capacity(count.min(4_096));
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
        if member_path_is_safe(name, allow_rels) {
            entries.push(ZipEntry {
                name,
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

fn target_entries<'a>(
    bytes: &'a [u8],
    format: &DocumentFormat,
) -> Result<Vec<ZipEntry<'a>>, OfficeError> {
    Ok(all_zip_entries(bytes)?
        .into_iter()
        .filter(|entry| format.text_members.matches(entry.name))
        .collect())
}

#[must_use]
pub(crate) fn find_zip_entry<'a>(
    entries: &'a [ZipEntry<'a>],
    path: &str,
) -> Option<&'a ZipEntry<'a>> {
    entries.iter().find(|entry| entry.name == path.as_bytes())
}

/// Reads and inflates one archive entry, verifying CRC when fully read.
/// Authoritative sizes come from the central directory (data descriptors
/// in local headers are ignored). Returns `(body, cut_by_hard_budget)`:
///
/// - produced beyond the declared size = size lie / deflate bomb → error;
/// - produced cut by `hard_cap` = documents larger than the budget
///   truncate like oversized plaintext (CRC check skipped for the prefix);
/// - produced short of the declared size = stream lies → error.
pub(crate) fn entry_bytes(
    bytes: &[u8],
    entry: &ZipEntry<'_>,
    hard_cap: u64,
) -> Result<(Vec<u8>, bool), OfficeError> {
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
                '/' if self.chars.peek() == Some(&'>') => {
                    self.chars.next();
                    return true;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestZipBuilder as ZipWriter;

    const DOCX_XML: &str = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<w:document xmlns:w="ns"><w:body>"#,
        r#"<w:p><w:r><w:t>信用卡合同须知</w:t><w:t>注意免责条款</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">AlphaBeta &amp;&lt;tag&gt;</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:tab/><w:t>after tab</w:t></w:r></w:p>"#,
        r#"</w:body></w:document>"#
    );

    const PPTX_REL_TYPE: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";

    fn pptx_slide_xml(text: &str) -> String {
        format!(
            "<p:sld xmlns:p=\"ns\" xmlns:a=\"ns\"><p:cSld><p:spTree><p:txBody>\
             <a:p><a:t>{text}</a:t></a:p></p:txBody></p:spTree></p:cSld></p:sld>"
        )
    }

    /// One-slide deck with a caller-chosen relationship `Target`, so the
    /// resolver's rejection paths can be exercised directly.
    fn pptx_deck_one(target: &str) -> Vec<u8> {
        let presentation = "<p:presentation xmlns:p=\"ns\" xmlns:r=\"ns\">\
                            <p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/></p:sldIdLst>\
                            </p:presentation>";
        let rels = format!(
            "<Relationships xmlns=\"ns\"><Relationship Id=\"rId1\" \
             Type=\"{PPTX_REL_TYPE}\" Target=\"{target}\"/></Relationships>"
        );
        ZipWriter::new()
            .add_deflated(
                "ppt/slides/slide1.xml",
                pptx_slide_xml("guarded").as_bytes(),
            )
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated("ppt/_rels/presentation.xml.rels", rels.as_bytes())
            .finish()
    }

    /// Deck whose playback order is `order` (indices into `parts`), so the
    /// manifest order can differ from the ZIP member numbers.
    fn pptx_deck(parts: &[(&str, &str)], order: &[usize]) -> Vec<u8> {
        let mut ids = String::new();
        let mut rels = String::new();
        for (slot, part) in order.iter().enumerate() {
            let rid = format!("rId{}", slot + 1);
            ids.push_str(&format!("<p:sldId id=\"{}\" r:id=\"{rid}\"/>", 256 + slot));
            rels.push_str(&format!(
                "<Relationship Id=\"{rid}\" Type=\"{PPTX_REL_TYPE}\" \
                 Target=\"slides/{}\"/>",
                parts[*part].0
            ));
        }
        let presentation = format!(
            "<p:presentation xmlns:p=\"ns\" xmlns:r=\"ns\">\
             <p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"
        );
        let rels_xml = format!("<Relationships xmlns=\"ns\">{rels}</Relationships>");
        let mut builder = ZipWriter::new();
        for (member, text) in parts {
            let path = format!("ppt/slides/{member}");
            builder = builder.add_deflated(&path, pptx_slide_xml(text).as_bytes());
        }
        builder
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated("ppt/_rels/presentation.xml.rels", rels_xml.as_bytes())
            .finish()
    }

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

    /// PR-5 baseline. The xlsx lane reads exactly one member
    /// (`xl/sharedStrings.xml`), so a workbook's sheet names, cell
    /// references, inline strings and numeric cell values never reach the
    /// index. Pinning the loss here gives the PR-5 `sheet-cell` locator a
    /// measurable before-picture and turns an accidental behaviour change
    /// into a failing test.
    #[test]
    fn xlsx_sheet_cells_are_invisible_to_the_shared_string_lane() {
        let shared = "<sst><si><t>shared-only</t></si></sst>";
        let sheet = concat!(
            "<worksheet><sheetData><row r=\"1\">",
            "<c r=\"A1\" t=\"s\"><v>0</v></c>",
            "<c r=\"B1\" t=\"inlineStr\"><is><t>inline-cell</t></is></c>",
            "<c r=\"C1\"><v>12345</v></c>",
            "</row></sheetData></worksheet>"
        );
        let workbook = "<workbook><sheets><sheet name=\"sheet-name\" sheetId=\"1\" \
                        r:id=\"rId1\"/></sheets></workbook>";
        let container = ZipWriter::new()
            .add_deflated("xl/sharedStrings.xml", shared.as_bytes())
            .add_deflated("xl/worksheets/sheet1.xml", sheet.as_bytes())
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .finish();
        let (text, truncated) = extract_office(&container, "xlsx", 65536).unwrap();
        assert!(!truncated);
        // Only the shared-string table survives.
        assert_eq!(text, "shared-only ");
        assert!(!text.contains("inline-cell"));
        assert!(!text.contains("sheet-name"));
        assert!(!text.contains("12345"));
    }

    /// PR-5 baseline. DOCX carries no page layout of its own; only an
    /// explicit `w:br w:type="page"` marks a boundary, and the flat lane
    /// joins both paragraphs into one label-less section. A truthful
    /// `page-N` DOCX locator therefore needs a layout decision, not a
    /// parser tweak.
    #[test]
    fn docx_explicit_page_break_yields_no_page_locator_today() {
        let document = "<w:document><w:body>\
            <w:p><w:r><w:t>first page</w:t></w:r></w:p>\
            <w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>\
            <w:p><w:r><w:t>second page</w:t></w:r></w:p>\
            </w:body></w:document>";
        let container = ZipWriter::new()
            .add_deflated("word/document.xml", document.as_bytes())
            .finish();
        let (sections, truncated) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(sections.len(), 1, "docx must stay one flat section");
        assert_eq!(sections[0].section, "");
        assert!(sections[0].text.contains("first page"));
        assert!(sections[0].text.contains("second page"));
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
        let container = ZipWriter::new()
            .add_raw_with_method(
                "word/document.xml",
                DOCX_XML.as_bytes(),
                DOCX_XML.as_bytes(),
                12,
            )
            .finish();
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

    #[test]
    fn pptx_playback_order_wins_over_part_numbers() {
        // slide10.xml is the FIRST slide of the deck: the manifest decides,
        // not the file name and not the ZIP order.
        let container = pptx_deck(
            &[("slide2.xml", "alpha skin"), ("slide10.xml", "zulu bone")],
            &[1, 0],
        );
        let (sections, truncated) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(sections.len(), 2, "{sections:?}");
        assert_eq!(sections[0].section, "slide-1");
        assert!(sections[0].text.contains("zulu bone"), "{sections:?}");
        assert_eq!(sections[1].section, "slide-2");
        assert!(sections[1].text.contains("alpha skin"), "{sections:?}");
    }

    #[test]
    fn pptx_hidden_slides_keep_manifest_slots() {
        // A hidden slide is still a playback position, and skipped part
        // numbers must not renumber the deck.
        let container = pptx_deck(
            &[
                ("slide1.xml", "one"),
                ("slide9.xml", "nine"),
                ("slide5.xml", "five"),
            ],
            &[2, 0, 1],
        );
        let (sections, truncated) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert!(!truncated);
        let labels: Vec<&str> = sections.iter().map(|s| s.section.as_str()).collect();
        assert_eq!(labels, ["slide-1", "slide-2", "slide-3"]);
        assert!(sections[0].text.contains("five"), "{sections:?}");
        assert!(sections[1].text.contains("one"), "{sections:?}");
        assert!(sections[2].text.contains("nine"), "{sections:?}");
    }

    #[test]
    fn pptx_duplicate_relationship_id_is_collapsed() {
        let presentation = "<p:presentation xmlns:p=\"ns\" xmlns:r=\"ns\">\
                            <p:sldIdLst>\
                            <p:sldId id=\"256\" r:id=\"rId1\"/>\
                            <p:sldId id=\"257\" r:id=\"rId1\"/>\
                            </p:sldIdLst></p:presentation>";
        let rels = format!(
            "<Relationships xmlns=\"ns\"><Relationship Id=\"rId1\" \
             Type=\"{PPTX_REL_TYPE}\" Target=\"slides/slide1.xml\"/></Relationships>"
        );
        let container = ZipWriter::new()
            .add_deflated("ppt/slides/slide1.xml", pptx_slide_xml("once").as_bytes())
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated("ppt/_rels/presentation.xml.rels", rels.as_bytes())
            .finish();
        let (sections, _) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert_eq!(sections[0].section, "slide-1");
    }

    #[test]
    fn pptx_manifest_scanner_is_quote_aware() {
        // `>` inside an attribute value must not terminate the tag; a naive
        // scanner would lose the rest of the manifest and drop the order.
        let presentation = "<p:presentation xmlns:p=\"ns\" xmlns:r=\"ns\">\
                            <p:sldIdLst note=\"a>b\">\
                            <p:sldId id=\"256\" r:id=\"rId1\"/>\
                            </p:sldIdLst></p:presentation>";
        let rels = format!(
            "<Relationships xmlns=\"ns\"><Relationship Id=\"rId1\" \
             Type=\"{PPTX_REL_TYPE}\" Target=\"slides/slide1.xml\"/></Relationships>"
        );
        let container = ZipWriter::new()
            .add_deflated("ppt/slides/slide1.xml", pptx_slide_xml("quoted").as_bytes())
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated("ppt/_rels/presentation.xml.rels", rels.as_bytes())
            .finish();
        let (sections, _) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert_eq!(sections[0].section, "slide-1");
        assert!(sections[0].text.contains("quoted"), "{sections:?}");
    }

    #[test]
    fn pptx_missing_manifest_falls_back_to_flat_text() {
        let container = ZipWriter::new()
            .add_deflated("ppt/slides/slide7.xml", pptx_slide_xml("only").as_bytes())
            .finish();
        let (sections, _) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert!(sections[0].section.is_empty(), "{sections:?}");
        assert!(sections[0].text.contains("only"), "{sections:?}");
    }

    #[test]
    fn pptx_sld_id_without_relationship_reference_falls_back() {
        let presentation = "<p:presentation xmlns:p=\"ns\">\
                            <p:sldIdLst><p:sldId id=\"256\"/></p:sldIdLst></p:presentation>";
        let container = ZipWriter::new()
            .add_deflated(
                "ppt/slides/slide1.xml",
                pptx_slide_xml("unmapped").as_bytes(),
            )
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated(
                "ppt/_rels/presentation.xml.rels",
                b"<Relationships xmlns=\"ns\"/>",
            )
            .finish();
        let (sections, _) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert!(sections[0].section.is_empty(), "{sections:?}");
        assert!(sections[0].text.contains("unmapped"), "{sections:?}");
    }

    #[test]
    fn pptx_empty_slide_list_is_zero_sections() {
        let presentation = "<p:presentation xmlns:p=\"ns\">\
                            <p:sldIdLst></p:sldIdLst></p:presentation>";
        let container = ZipWriter::new()
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated(
                "ppt/_rels/presentation.xml.rels",
                b"<Relationships xmlns=\"ns\"/>",
            )
            .finish();
        let (sections, truncated) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert!(sections.is_empty(), "{sections:?}");
        assert!(!truncated);
    }

    #[test]
    fn pptx_self_closing_slide_list_is_zero_sections() {
        // Same deck as above, spelled <p:sldIdLst/>: the self-closing form
        // must not be mistaken for a missing list and fall back to flat text.
        let presentation = r#"<p:presentation xmlns:p="ns"><p:sldIdLst/></p:presentation>"#;
        let container = ZipWriter::new()
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated(
                "ppt/_rels/presentation.xml.rels",
                b"<Relationships xmlns=\"ns\"/>",
            )
            .finish();
        let (sections, truncated) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert!(sections.is_empty(), "{sections:?}");
        assert!(!truncated);
    }

    #[test]
    fn pptx_unsafe_relationship_targets_fall_back() {
        for target in [
            "../slides/slide1.xml",
            "_rels/slide1.xml",
            "/ppt/slides/_rels/slide1.xml",
            "/ppt/media/slide1.xml",
            "/ppt/slides/nested/slide1.xml",
            "slides/slide1.xml.exe",
            "C:/ppt/slides/slide1.xml",
            "",
        ] {
            let container = pptx_deck_one(target);
            let (sections, _) = extract_office_sections(&container, "pptx", 65536).unwrap();
            assert_eq!(sections.len(), 1, "target {target:?}: {sections:?}");
            assert!(
                sections[0].section.is_empty(),
                "target {target:?} must not mint a locator: {sections:?}"
            );
            assert!(sections[0].text.contains("guarded"), "target {target:?}");
        }
    }

    #[test]
    fn pptx_absolute_relationship_target_resolves() {
        let container = pptx_deck_one("/ppt/slides/slide1.xml");
        let (sections, _) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert_eq!(sections[0].section, "slide-1");
        assert!(sections[0].text.contains("guarded"));
    }

    #[test]
    fn pptx_budget_truncation_reports_and_stops() {
        let container = pptx_deck(
            &[("slide1.xml", "first body"), ("slide2.xml", "second body")],
            &[0, 1],
        );
        let (sections, truncated) = extract_office_sections(&container, "pptx", 6).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert_eq!(sections[0].section, "slide-1");
        assert!(sections[0].text.chars().count() <= 6, "{sections:?}");
    }

    #[test]
    fn pptx_zero_budget_mints_an_empty_slot_and_reports_truncation() {
        let container = pptx_deck(&[("slide1.xml", "text")], &[0]);
        let (sections, truncated) = extract_office_sections(&container, "pptx", 0).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert_eq!(sections[0].section, "slide-1");
        assert!(sections[0].text.is_empty(), "{sections:?}");
    }

    #[test]
    fn pptx_zip_slip_member_is_skipped_not_read() {
        let presentation = "<p:presentation xmlns:p=\"ns\" xmlns:r=\"ns\">\
                            <p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/></p:sldIdLst>\
                            </p:presentation>";
        let rels = format!(
            "<Relationships xmlns=\"ns\"><Relationship Id=\"rId1\" \
             Type=\"{PPTX_REL_TYPE}\" Target=\"slides/slide1.xml\"/></Relationships>"
        );
        let container = ZipWriter::new()
            .add_deflated(
                "ppt/slides/../evil.xml",
                pptx_slide_xml("evil body").as_bytes(),
            )
            .add_deflated(
                "ppt/slides/slide1.xml",
                pptx_slide_xml("safe body").as_bytes(),
            )
            .add_deflated("ppt/presentation.xml", presentation.as_bytes())
            .add_deflated("ppt/_rels/presentation.xml.rels", rels.as_bytes())
            .finish();
        let (sections, _) = extract_office_sections(&container, "pptx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert_eq!(sections[0].section, "slide-1");
        assert_eq!(sections[0].text.trim(), "safe body");
    }
}
