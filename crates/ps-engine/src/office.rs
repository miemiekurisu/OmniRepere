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

use std::collections::{HashMap, HashSet};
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
        // Sections come from independent parts (slides, sheets, headings);
        // without a separator the last word of one section would fuse into
        // the first word of the next. Parts that already end their text with
        // whitespace keep their historical exact spelling.
        if !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push('\n');
        }
        out.push_str(&section.text);
    }
    Ok((out, truncated))
}

/// One ordered text unit of an OOXML container. `section` is the verified
/// locator: `slide-N` in presentation order, `SheetN!B42` for a workbook
/// sheet (its 1-based position and the address of the first text-bearing
/// cell), or the author-declared DOCX heading text. It is empty for
/// flat kinds, for a pptx/xlsx whose order cannot be proven, and for the
/// DOCX preamble before the first heading. `text` is its body.
#[derive(Debug, Clone, PartialEq)]
pub struct OfficeSection {
    pub section: String,
    pub text: String,
}

/// Extracts ordered text sections from an OOXML container. PPTX follows the
/// presentation part's playback order, XLSX the workbook manifest order, and
/// DOCX its heading paragraphs when at least two are readable. A PPTX/XLSX
/// whose order cannot be verified, and a DOCX with fewer than two headings,
/// return one flat, label-less section, so a corrupt manifest degrades to
/// text recall instead of a fabricated `slide-N` / `SheetN!A1`.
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
    if format.ext == "xlsx"
        && let Some(ordered) = extract_xlsx_sections(bytes, max_text_chars)?
    {
        return Ok(ordered);
    }
    if format.ext == "docx"
        && let Some(ordered) = extract_docx_sections(bytes, max_text_chars)?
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

// -- DOCX heading sections (PR-5.3) --------------------------------------
//
// DOCX has no trustworthy page numbers: a page break in the XML reflects the
// author's original layout, not the reader's rendering. Minting `page-N` from
// it would name text the user cannot find in Word. Heading styles are the one
// stable, author-declared structure a DOCX carries, so only those become
// sections; a document with fewer than two readable headings stays flat.

/// Style-table part cap: definitions only, never document text.
const DOCX_STYLES_CAP: u64 = 4 * 1024 * 1024;
/// Hard cap on style definitions mapped from one table.
const MAX_DOCX_STYLES: usize = 4_096;
/// Hard cap on heading sections minted from one document.
const MAX_DOCX_HEADINGS: usize = 512;
/// Label budget: leaves room for a deterministic ` #N` duplicate suffix.
const DOCX_HEADING_TITLE_CHARS: usize = 48;

fn extract_docx_sections(
    bytes: &[u8],
    max_text_chars: usize,
) -> Result<Option<(Vec<OfficeSection>, bool)>, OfficeError> {
    let entries = all_zip_entries(bytes)?;
    let Some(document) = find_zip_entry_ci(&entries, "word/document.xml") else {
        return Ok(None);
    };
    let budget = max_text_chars.saturating_add(usize::try_from(XML_SLACK).unwrap_or(usize::MAX));
    let (body, cut) = entry_bytes(bytes, document, u64::try_from(budget).unwrap_or(u64::MAX))?;
    let styles = docx_heading_styles(bytes, &entries);
    let xml = String::from_utf8_lossy(&body);
    Ok(parse_docx_sections(&xml, &styles, max_text_chars, cut))
}

/// Maps `w:styleId` to its heading level from `word/styles.xml`. A missing,
/// corrupt, or unreadable table yields an empty map, which leaves style-id
/// spelling (`Heading2`) as the only signal; that is the honest fallback.
fn docx_heading_styles(bytes: &[u8], entries: &[ZipEntry<'_>]) -> HashMap<String, Option<u8>> {
    let Some(entry) = find_zip_entry_ci(entries, "word/styles.xml") else {
        return HashMap::new();
    };
    let Ok((body, cut)) = entry_bytes(bytes, entry, DOCX_STYLES_CAP) else {
        return HashMap::new();
    };
    // A partial style table cannot be trusted: the entry that was cut may be
    // the definition that marks a body style as outline level 9, so keeping
    // the prefix would silently promote body text to headings. Degrade to the
    // style-id spelling fallback instead.
    if cut {
        return HashMap::new();
    }
    parse_docx_style_map(&String::from_utf8_lossy(&body))
}

/// One paragraph-style definition being assembled.
struct DocxStyleEntry {
    id: String,
    paragraph: bool,
    name_level: Option<u8>,
    outline_seen: bool,
    outline_level: Option<u8>,
}

impl DocxStyleEntry {
    /// `outlineLvl` is authoritative when present: value 9 means body text,
    /// and a style must not resurrect a heading from its name afterwards.
    /// A `None` level is still recorded so a known body style blocks the
    /// style-id spelling fallback for the same id.
    fn into_style(self) -> Option<(String, Option<u8>)> {
        if !self.paragraph || self.id.is_empty() {
            return None;
        }
        let level = if self.outline_seen {
            self.outline_level
        } else {
            self.name_level
        };
        Some((self.id, level))
    }
}

fn parse_docx_style_map(xml: &str) -> HashMap<String, Option<u8>> {
    let mut map: HashMap<String, Option<u8>> = HashMap::new();
    let mut pos = 0usize;
    let mut current: Option<DocxStyleEntry> = None;
    let flush = |current: &mut Option<DocxStyleEntry>, map: &mut HashMap<String, Option<u8>>| {
        if let Some(done) = current.take()
            && let Some((id, level)) = done.into_style()
        {
            map.insert(id, level);
        }
    };
    while let Some(tag) = next_tag(xml, &mut pos) {
        let local = local_name(tag.name);
        if local == "style" {
            flush(&mut current, &mut map);
            if tag.closing || tag.self_closing {
                continue;
            }
            if map.len() >= MAX_DOCX_STYLES {
                break;
            }
            let id = xml_attribute_value(tag.attrs, "styleId").unwrap_or("");
            let paragraph = xml_attribute_value(tag.attrs, "type")
                .is_none_or(|kind| kind.eq_ignore_ascii_case("paragraph"));
            current = Some(DocxStyleEntry {
                id: id.to_owned(),
                paragraph,
                name_level: None,
                outline_seen: false,
                outline_level: None,
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        if tag.closing {
            continue;
        }
        match local {
            "name" => {
                if let Some(value) = xml_attribute_value(tag.attrs, "val") {
                    entry.name_level = docx_heading_level_from_name(value);
                }
            }
            "outlineLvl" => {
                if let Some(value) = xml_attribute_value(tag.attrs, "val") {
                    entry.outline_seen = true;
                    entry.outline_level = docx_heading_level_from_outline(value);
                }
            }
            _ => {}
        }
    }
    flush(&mut current, &mut map);
    map
}

/// Reads an attribute by name, accepting both the bare and the namespace-
/// prefixed spelling (`val` / `w:val`) case-insensitively.
fn xml_attribute_value<'a>(attrs: &'a str, wanted: &str) -> Option<&'a str> {
    let mut pos = 0usize;
    while let Some((name, value)) = next_attribute(attrs, &mut pos) {
        if name.eq_ignore_ascii_case(wanted) || local_name(name).eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
    }
    None
}

/// Recognizes the English and Chinese spellings Word writes for heading
/// styles: `Heading1`, `heading 1`, `HeadingLevel2`, `标题 1`, `H3`.
fn docx_heading_level_from_name(name: &str) -> Option<u8> {
    let mut prefix = String::new();
    let mut number = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_digit() || matches!(ch, '一' | '二' | '三' | '四' | '五' | '六') {
            number.push(ch);
        } else if !ch.is_whitespace() && ch != '-' && ch != '_' && ch != '.' {
            prefix.push(ch.to_ascii_lowercase());
        }
    }
    let level = match number.as_str() {
        "1" | "一" => 1,
        "2" | "二" => 2,
        "3" | "三" => 3,
        "4" | "四" => 4,
        "5" | "五" => 5,
        "6" | "六" => 6,
        _ => return None,
    };
    matches!(
        prefix.as_str(),
        "heading" | "headinglevel" | "h" | "title" | "标题" | "标题级别"
    )
    .then_some(level)
}

/// `w:outlineLvl` 0..=5 are Heading 1..6; 9 is body text and every other
/// value names a level this product does not surface.
fn docx_heading_level_from_outline(value: &str) -> Option<u8> {
    let level: u8 = value.trim().parse().ok()?;
    (level <= 5).then_some(level.saturating_add(1))
}

/// Returns the heading level the paragraph declares, read from its own
/// `w:pPr`: an explicit `w:outlineLvl` wins over a named style, and a named
/// style wins over the spelling of the style id itself.
fn docx_paragraph_heading_level(slice: &str, styles: &HashMap<String, Option<u8>>) -> Option<u8> {
    let mut pos = 0usize;
    let mut in_ppr = false;
    let mut style_id: Option<&str> = None;
    let mut outline_seen = false;
    let mut outline_level: Option<u8> = None;
    while let Some(tag) = next_tag(slice, &mut pos) {
        let local = local_name(tag.name);
        if local == "pPr" {
            in_ppr = !tag.closing && !tag.self_closing;
            continue;
        }
        // `w:pStyle` and `w:outlineLvl` carry only attributes, so Word
        // writes them self-closing. Rejecting self-closing tags here would
        // silently disable heading detection for every real document.
        if !in_ppr || tag.closing {
            continue;
        }
        match local {
            "pStyle" => {
                if let Some(value) = xml_attribute_value(tag.attrs, "val") {
                    style_id = Some(value);
                }
            }
            "outlineLvl" => {
                if let Some(value) = xml_attribute_value(tag.attrs, "val") {
                    outline_seen = true;
                    outline_level = docx_heading_level_from_outline(value);
                }
            }
            _ => {}
        }
    }
    if outline_seen {
        return outline_level;
    }
    let id = style_id?;
    match styles.get(id) {
        Some(level) => *level,
        None => docx_heading_level_from_name(id),
    }
}

fn push_docx_line(dest: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !dest.is_empty() {
        dest.push('\n');
    }
    dest.push_str(text);
}

/// True when a label starts with the prefix reserved by a machine anchor
/// lane (`page-N`, `slide-N`, `scene-N`). Such labels are never forwarded
/// as a `PreviewLocator::Section`, so a DOCX heading that spells one must be
/// renamed before it reaches the index.
fn docx_label_is_reserved(label: &str) -> bool {
    ["page-", "slide-", "scene-"]
        .iter()
        .any(|prefix| label.starts_with(prefix))
}

/// Accumulates one document's paragraphs into heading-delimited sections.
/// Every field is bounded: text by `max_text_chars`, labels by
/// [`MAX_DOCX_HEADINGS`], and the title text inside each label by
/// [`DOCX_HEADING_TITLE_CHARS`].
struct DocxSectionBuilder<'a> {
    styles: &'a HashMap<String, Option<u8>>,
    max_text_chars: usize,
    out: Vec<OfficeSection>,
    preamble: String,
    current: Option<(String, String)>,
    labels: HashMap<String, usize>,
    used_labels: HashSet<String>,
    headings: usize,
    used: usize,
    truncated: bool,
    stopped: bool,
}

impl<'a> DocxSectionBuilder<'a> {
    fn new(styles: &'a HashMap<String, Option<u8>>, max_text_chars: usize) -> Self {
        Self {
            styles,
            max_text_chars,
            out: Vec::new(),
            preamble: String::new(),
            current: None,
            labels: HashMap::new(),
            used_labels: HashSet::new(),
            headings: 0,
            used: 0,
            truncated: false,
            stopped: false,
        }
    }

    /// Deterministic duplicate disambiguation: the second `引言` becomes
    /// `引言 #2`, the third `引言 #3`, and the numbering never depends on
    /// hash iteration order.
    fn heading_label(&mut self, title: &str) -> String {
        let base: String = title.chars().take(DOCX_HEADING_TITLE_CHARS).collect();
        let mut base = base.trim().to_owned();
        // A heading that spells a machine anchor (`page-3`, `slide-2`,
        // `scene-1`) would be read as a typed locator and could navigate the
        // preview to a page the document does not have. Disambiguate it
        // deterministically instead of dropping the locator.
        if docx_label_is_reserved(&base) {
            // Appending a suffix is not enough: the wire lane drops every
            // label whose prefix is reserved, so the heading is prefixed
            // instead and keeps its text verbatim after the marker.
            base.insert_str(0, "标题：");
        }
        let count = self.labels.entry(base.clone()).or_insert(1);
        loop {
            let candidate = if *count == 1 {
                base.clone()
            } else {
                format!("{base} #{}", *count)
            };
            *count = count.saturating_add(1);
            if self.used_labels.insert(candidate.clone()) {
                return candidate;
            }
        }
    }

    fn flush_current(&mut self) {
        if let Some((label, body)) = self.current.take() {
            self.out.push(OfficeSection {
                section: label,
                text: body,
            });
        }
    }

    fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    /// Returns `false` when no further paragraph can be accepted.
    fn push_paragraph(&mut self, slice: &str) -> bool {
        if self.stopped {
            return false;
        }
        let remaining = self.max_text_chars.saturating_sub(self.used);
        if remaining == 0 {
            self.truncated = true;
            self.stopped = true;
            return false;
        }
        let mut scanner = XmlScanner::new(slice, remaining);
        scanner.scan_text(&[]);
        let (text, capped) = scanner.into_text();
        let text = text.trim().to_owned();
        self.used = self.used.saturating_add(text.chars().count());
        if capped {
            self.truncated = true;
        }
        match docx_paragraph_heading_level(slice, self.styles) {
            Some(_level) if !text.is_empty() => {
                if self.headings >= MAX_DOCX_HEADINGS {
                    self.truncated = true;
                    self.stopped = true;
                    return false;
                }
                self.flush_current();
                let label = self.heading_label(&text);
                self.headings = self.headings.saturating_add(1);
                self.current = Some((label, text));
            }
            // An empty heading names nothing: keeping it would mint a
            // duplicate of the previous section, so it is skipped.
            Some(_) => {}
            None if !text.is_empty() => match &mut self.current {
                Some((_, body)) => push_docx_line(body, &text),
                None => push_docx_line(&mut self.preamble, &text),
            },
            None => {}
        }
        if capped {
            self.stopped = true;
            return false;
        }
        true
    }

    fn finish(mut self) -> (Vec<OfficeSection>, bool) {
        self.flush_current();
        if !self.preamble.is_empty() {
            self.out.insert(
                0,
                OfficeSection {
                    section: String::new(),
                    text: std::mem::take(&mut self.preamble),
                },
            );
        }
        (self.out, self.truncated)
    }
}

/// Splits `word/document.xml` on heading paragraphs. Returns `None` when the
/// document carries fewer than two readable headings: one heading has no
/// boundary to section against, so the flat lane keeps the legacy shape.
fn parse_docx_sections(
    xml: &str,
    styles: &HashMap<String, Option<u8>>,
    max_text_chars: usize,
    cut: bool,
) -> Option<(Vec<OfficeSection>, bool)> {
    let mut builder = DocxSectionBuilder::new(styles, max_text_chars);
    let mut pos = 0usize;
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    while let Some(tag) = next_tag(xml, &mut pos) {
        if local_name(tag.name) != "p" {
            continue;
        }
        if tag.closing {
            if depth == 0 {
                continue;
            }
            depth -= 1;
            if depth == 0
                && let Some(begin) = start.take()
                && begin <= tag.start
                && xml.is_char_boundary(begin)
                && xml.is_char_boundary(tag.start)
                && !builder.push_paragraph(&xml[begin..tag.start])
            {
                break;
            }
            continue;
        }
        if tag.self_closing {
            continue;
        }
        if depth == 0 {
            start = Some(tag.end);
        }
        depth = depth.saturating_add(1);
    }
    // A tail paragraph without its closing tag means the XML was either cut
    // by the container budget or is malformed. Either way the text it does
    // carry is a usable prefix, exactly like an oversized plaintext, so it
    // is kept and the result is reported as truncated rather than silently
    // dropped (the flat lane would have kept it).
    if cut || start.is_some() {
        builder.mark_truncated();
    }
    if let Some(begin) = start
        && begin < xml.len()
        && xml.is_char_boundary(begin)
    {
        builder.push_paragraph(&xml[begin..]);
    }
    let (sections, truncated) = builder.finish();
    let headings = sections
        .iter()
        .filter(|section| !section.section.is_empty())
        .count();
    (headings >= 2).then_some((sections, truncated || cut))
}

fn extract_office_flat(
    bytes: &[u8],
    format: &DocumentFormat,
    max_text_chars: usize,
) -> Result<(String, bool), OfficeError> {
    let entries = target_entries(bytes, format)?;
    // Exact-member kinds REQUIRE their part: a docx without `word/document.xml`
    // is a corrupt container, not empty text. XLSX is the exception: its
    // `xl/sharedStrings.xml` part is optional (a workbook of inline strings
    // has none), so a missing member is empty text, not corruption. Slide
    // kinds may legibly have zero slides.
    if matches!(format.text_members, TextMemberQuery::Exact(_))
        && entries.is_empty()
        && format.ext != "xlsx"
    {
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

// -- XLSX sheet order and cells (PR-5.1) --------------------------------
//
// `xl/worksheets/sheetN.xml` numbering is NOT workbook order: Excel may
// reorder, insert or delete sheets without renumbering parts. Order lives in
// `xl/workbook.xml` (`sheets/sheet`) as relationship ids that
// `xl/_rels/workbook.xml.rels` maps to worksheet parts. Only that mapping
// mints `SheetN!<cell>`; when it cannot be proven the file falls back to the flat
// shared-string lane, never to a guessed position.

/// Workbook manifest cap: the part holds names and relationship ids only.
const WORKBOOK_PART_CAP: u64 = 4 * 1024 * 1024;
/// Workbook relationship-part cap (one record per package part).
const WORKBOOK_RELS_CAP: u64 = 4 * 1024 * 1024;
/// Shared-string table cap. A table cut by this cap cannot be trusted for
/// index lookups (a short read silently shifts every later string), so the
/// caller falls back to the flat lane instead.
const SHARED_STRINGS_CAP: u64 = 32 * 1024 * 1024;
/// Hard cap on order-preserving worksheet slots carried out of one
/// manifest. Chartsheets occupy a slot without contributing text.
const MAX_SHEETS: usize = 256;
/// Hard cap on relationships retained from `workbook.xml.rels`.
const MAX_RELATIONSHIPS: usize = 4_096;
/// Hard cap on cells visited in one worksheet.
const MAX_SHEET_CELLS: usize = 200_000;
/// Hard cap on characters of one cell's text (also the per-entry cap of a
/// shared string, matching the cell it can feed).
const MAX_CELL_CHARS: usize = 4_096;
/// Hard cap on shared-string entries materialized for index lookups.
const MAX_SHARED_STRINGS: usize = 1_000_000;
/// Hard cap on total shared-string characters materialized for lookups.
const MAX_SHARED_CHARS: usize = 8 * 1024 * 1024;
/// Total inflated worksheet bytes read for one workbook. Deflate allows a
/// tiny part to inflate enormously; this bounds the whole-file work.
const WORKSHEET_BYTES_BUDGET: u64 = 64 * 1024 * 1024;

/// Reads the workbook manifest and returns one ordered `SheetN!<cell>` section per sheet, or
/// `None` when the order cannot be verified (missing/oversized manifest or
/// relationship part, unmapped id, unsafe target, missing sheet member).
fn extract_xlsx_sections(
    bytes: &[u8],
    max_text_chars: usize,
) -> Result<Option<(Vec<OfficeSection>, bool)>, OfficeError> {
    let entries = all_zip_entries_allow_rels(bytes)?;
    let (Some(workbook), Some(rels)) = (
        find_zip_entry_ci(&entries, "xl/workbook.xml"),
        find_zip_entry_ci(&entries, "xl/_rels/workbook.xml.rels"),
    ) else {
        return Ok(None);
    };
    let (workbook_body, workbook_cut) = entry_bytes(bytes, workbook, WORKBOOK_PART_CAP)?;
    let (rels_body, rels_cut) = entry_bytes(bytes, rels, WORKBOOK_RELS_CAP)?;
    if workbook_cut || rels_cut {
        return Ok(None);
    }
    let workbook_xml = String::from_utf8_lossy(&workbook_body);
    let rels_xml = String::from_utf8_lossy(&rels_body);
    let Some((sheet_ids, over_cap)) = workbook_sheet_ids(&workbook_xml) else {
        return Ok(None);
    };
    if sheet_ids.is_empty() {
        // A workbook with no sheets is legible: zero sections, no text.
        return Ok(Some((Vec::new(), false)));
    }
    let targets = worksheet_relationship_targets(&rels_xml);
    let mut ordered: Vec<Option<&ZipEntry<'_>>> = Vec::with_capacity(sheet_ids.len());
    for id in &sheet_ids {
        match targets.get(id.as_str()) {
            // A chartsheet slot carries no cell text but still occupies a
            // position: dropping it would renumber every later `SheetN!`.
            Some(None) => ordered.push(None),
            Some(Some(target)) => {
                let Some(path) = resolve_worksheet_target(target) else {
                    return Ok(None);
                };
                let Some(entry) = find_zip_entry_ci(&entries, &path) else {
                    return Ok(None);
                };
                ordered.push(Some(entry));
            }
            None => return Ok(None),
        }
    }
    // The shared table is optional: a workbook of inline strings has none.
    let (shared, shared_capped) = match find_zip_entry_ci(&entries, "xl/sharedStrings.xml") {
        Some(entry) => {
            let (body, cut) = entry_bytes(bytes, entry, SHARED_STRINGS_CAP)?;
            if cut {
                return Ok(None);
            }
            match shared_strings(&String::from_utf8_lossy(&body)) {
                Some(table) => table,
                None => return Ok(None),
            }
        }
        None => (Vec::new(), false),
    };
    let mut out: Vec<OfficeSection> = Vec::with_capacity(ordered.len());
    let mut truncated = over_cap || shared_capped;
    let mut used = 0usize;
    let mut part_budget = WORKSHEET_BYTES_BUDGET;
    for (index, slot) in ordered.iter().enumerate() {
        let remaining = max_text_chars.saturating_sub(used);
        let mut text = String::new();
        let mut sheet_cut = false;
        let mut first_cell: Option<String> = None;
        if let Some(entry) = slot {
            if part_budget == 0 {
                truncated = true;
                break;
            }
            let cap = entry.uncompressed.min(part_budget);
            let (body, cut) = entry_bytes(bytes, entry, cap)?;

            part_budget = part_budget.saturating_sub(u64::try_from(body.len()).unwrap_or(u64::MAX));
            let sheet_xml = String::from_utf8_lossy(&body);
            // A workbook part cut by the shared budget still yields a usable
            // prefix: scan it and mark the sheet truncated, exactly like an
            // oversized plaintext file. Short-circuiting on `cut` would drop
            // every cell of a large first sheet.
            let scan_cut =
                scan_sheet_cells(&sheet_xml, &shared, remaining, &mut text, &mut first_cell);
            sheet_cut = cut || scan_cut;
        }
        used = used.saturating_add(text.chars().count());
        // The sheet number alone cannot tell a reader where in the sheet the
        // text sits; the first text-bearing cell can. An empty sheet or a
        // chartsheet slot still names a valid position honestly.
        let address = first_cell.as_deref().unwrap_or("A1");
        out.push(OfficeSection {
            section: format!("Sheet{}!{}", index.saturating_add(1), address),
            text,
        });
        if sheet_cut {
            truncated = true;
            break;
        }
        if used >= max_text_chars && index.saturating_add(1) < ordered.len() {
            // Budget spent with sheets left: later sheets keep no slot, so
            // report truncation rather than pretending the workbook ended.
            truncated = true;
            break;
        }
    }
    Ok(Some((out, truncated)))
}

/// `sheets/sheet` relationship ids in manifest order. Duplicate ids are
/// collapsed (a duplicated playlist entry would mint the same sheet twice);
/// ids past [`MAX_SHEETS`] set `over_cap` instead of being guessed away.
fn workbook_sheet_ids(xml: &str) -> Option<(Vec<String>, bool)> {
    let mut ids: Vec<String> = Vec::new();
    let mut over_cap = false;
    let mut sheets_seen = false;
    let mut sheets_closed = false;
    let mut in_sheets = false;
    let mut pos = 0usize;
    while let Some(tag) = next_tag(xml, &mut pos) {
        let local = local_name(tag.name);
        if local == "sheets" {
            if !tag.closing {
                sheets_seen = true;
            }
            if tag.closing || tag.self_closing {
                sheets_closed = true;
            }
            in_sheets = !tag.closing && !tag.self_closing;
            continue;
        }
        if !in_sheets || tag.closing || local != "sheet" {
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
        // A `sheet` without a relationship reference names no part: the
        // manifest does not describe this position, so the caller must fall
        // back instead of emitting a slot with missing text.
        let id = id?;
        if id.is_empty() {
            return None;
        }
        if ids.iter().any(|existing| existing == id) {
            continue;
        }
        if ids.len() >= MAX_SHEETS {
            over_cap = true;
            continue;
        }
        ids.push(id.to_owned());
    }
    // No `sheets` element means no proven positions (an empty element is an
    // explicit zero-sheet workbook). An unclosed element means the manifest
    // was cut off, so the ids seen so far cannot prove the full order.
    if !sheets_seen || !sheets_closed {
        return None;
    }
    Some((ids, over_cap))
}

/// Worksheet relationships from `xl/_rels/workbook.xml.rels`:
/// `Id` -> resolved target for worksheet parts, `Id` -> `None` for
/// chartsheets (a slot without cell text). Other relationship kinds
/// (styles, theme) are ignored.
fn worksheet_relationship_targets(xml: &str) -> HashMap<String, Option<String>> {
    let mut out: HashMap<String, Option<String>> = HashMap::new();
    let mut pos = 0usize;
    while let Some(tag) = next_tag(xml, &mut pos) {
        if tag.closing || local_name(tag.name) != "Relationship" {
            continue;
        }
        if out.len() >= MAX_RELATIONSHIPS {
            break;
        }
        let mut id = None;
        let mut target = None;
        let mut worksheet = false;
        let mut chartsheet = false;
        let mut attr_pos = 0usize;
        while let Some((name, value)) = next_attribute(tag.attrs, &mut attr_pos) {
            match name {
                "Id" => id = Some(value.to_owned()),
                "Target" => target = Some(value.to_owned()),
                "Type" => {
                    worksheet = value.ends_with("/worksheet");
                    chartsheet = value.ends_with("/chartsheet");
                }
                _ => {}
            }
        }
        let (Some(id), Some(target)) = (id, target) else {
            continue;
        };
        if worksheet {
            out.entry(id).or_insert(Some(target));
        } else if chartsheet {
            out.entry(id).or_insert(None);
        }
    }
    out
}

/// Resolves an OPC relationship target into a plain
/// `xl/worksheets/<name>.xml` member path. Targets are relative to the
/// part's directory (`xl/`); absolute package paths resolve from the root.
/// Anything outside the worksheet shape — `..` traversal, `_rels` parts,
/// nested directories, other extensions — is unverifiable and yields
/// `None`.
fn resolve_worksheet_target(target: &str) -> Option<String> {
    let target = target.trim();
    if target.is_empty() || target.contains('\\') || target.contains(':') {
        return None;
    }
    let absolute = target.starts_with('/');
    let mut segments: Vec<&str> = if absolute { Vec::new() } else { vec!["xl"] };
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => return None,
            part if part.starts_with("_rels") => return None,
            part => segments.push(part),
        }
    }
    if segments.len() != 3 || segments[0] != "xl" || segments[1] != "worksheets" {
        return None;
    }
    let name = segments[2];
    if name.len() <= 4 || !name.to_ascii_lowercase().ends_with(".xml") {
        return None;
    }
    Some(segments.join("/"))
}

/// Parses `xl/sharedStrings.xml` into index-addressable entries. Returns
/// `None` when the table exceeds the entry or character cap: a partial table
/// would silently shift every later index, so the caller falls back to the
/// flat lane instead. The `bool` reports per-entry character truncation.
fn shared_strings(xml: &str) -> Option<(Vec<String>, bool)> {
    let mut out: Vec<String> = Vec::new();
    let mut capped = false;
    let mut total_chars = 0usize;
    let mut pos = 0usize;
    while let Some(tag) = next_tag(xml, &mut pos) {
        if tag.closing || local_name(tag.name) != "si" {
            continue;
        }
        let close_start = if tag.self_closing {
            tag.end
        } else {
            let mut scan_pos = tag.end;
            let mut depth = 1u32;
            let mut found = None;
            while let Some(inner) = next_tag(xml, &mut scan_pos) {
                if local_name(inner.name) != "si" {
                    continue;
                }
                if inner.closing {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        found = Some(inner.start);
                        break;
                    }
                } else if !inner.self_closing {
                    depth = depth.saturating_add(1);
                }
            }
            let start = found?;
            pos = scan_pos;
            start
        };
        let body_start = tag.end;
        if out.len() >= MAX_SHARED_STRINGS {
            return None;
        }
        let (text, entry_capped) = shared_string_text(&xml[body_start..close_start]);
        capped = capped || entry_capped;
        total_chars = total_chars.saturating_add(text.chars().count());
        if total_chars > MAX_SHARED_CHARS {
            return None;
        }
        out.push(text.trim().to_owned());
    }
    Some((out, capped))
}

/// Collects one shared-string entry's visible text: every `<t>` run outside a
/// `<rPh>` phonetic block. Excel stores furigana/pinyin in `rPh`; indexing it
/// would pollute the cell text with readings the user never sees. Bounded by
/// [`MAX_CELL_CHARS`], the same cap the cell consuming this string applies.
fn shared_string_text(body: &str) -> (String, bool) {
    let bytes = body.as_bytes();
    let mut out = String::new();
    let mut used = 0usize;
    let mut capped = false;
    let mut rph_depth = 0u32;
    let mut in_text = false;
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] != b'<' {
            let start = pos;
            while pos < bytes.len() && bytes[pos] != b'<' {
                pos += 1;
            }
            if in_text && rph_depth == 0 {
                push_xml_run(&body[start..pos], &mut out, &mut used, &mut capped);
            }
            continue;
        }
        if bytes[pos..].starts_with(b"<!--") {
            // A comment is not a tag: the first `>` in `-->` would otherwise be
            // read as the tag end, and a comment with no inner `>` would look
            // like an unfinished tag and truncate the rest of the part.
            if let Some(offset) = body[pos + 4..].find("-->") {
                pos += 4 + offset + 3;
            } else {
                capped = true;
                break;
            }
            continue;
        }
        let Some(tag_end) = find_tag_end(bytes, pos + 1) else {
            capped = true;
            break;
        };
        let raw = &body[pos + 1..tag_end];
        pos = tag_end + 1;
        if raw.starts_with('!') || raw.starts_with('?') {
            continue;
        }
        let closing = raw.starts_with('/');
        let tag = if closing { &raw[1..] } else { raw };
        let self_closing = tag.ends_with('/');
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag.len());
        let name = &tag[..name_end];
        if name.is_empty() {
            continue;
        }
        match local_name(name) {
            "t" => in_text = !closing && !self_closing,
            "rPh" => {
                if closing {
                    rph_depth = rph_depth.saturating_sub(1);
                } else if !self_closing {
                    rph_depth = rph_depth.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    (out, capped)
}

/// Which element of the current cell supplies text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellCapture {
    None,
    Value,
    Text,
}

/// How a cell's captured text becomes index text: a shared-string index or
/// the literal cell body (inline string, string formula result, ISO date).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellValue {
    Shared,
    Literal,
    /// Excel stores numeric cells as machine text, but invoice numbers, order
    /// ids and amounts are real search targets (plan §3.1), so they join the
    /// lane. Only boolean and error cells stay out.
    Number,
    /// Boolean / error cells carry no searchable text.
    Skip,
}

/// Scans one worksheet part and appends its cell text to `out`. Returns
/// whether a hard cap (cells, characters, malformed XML) cut the sheet, and
/// records the address of the first cell that actually contributed text so
/// the caller can name a real position instead of a bare sheet number.
/// Bounded: at most [`MAX_SHEET_CELLS`] cells, [`MAX_CELL_CHARS`] per cell
/// and `budget` characters of output.
fn scan_sheet_cells(
    xml: &str,
    shared: &[String],
    budget: usize,
    out: &mut String,
    first_cell: &mut Option<String>,
) -> bool {
    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    let mut remaining = budget;
    let mut capped = false;
    let mut cells = 0usize;
    let mut in_cell = false;
    let mut cell = String::new();
    let mut cell_chars = 0usize;
    let mut cell_capped = false;
    let mut kind = CellValue::Literal;
    let mut capture = CellCapture::None;
    let mut rph_depth = 0u32;
    let mut cell_ref: Option<&str> = None;
    while pos < bytes.len() {
        if bytes[pos] != b'<' {
            let start = pos;
            while pos < bytes.len() && bytes[pos] != b'<' {
                pos += 1;
            }
            if in_cell && rph_depth == 0 && capture != CellCapture::None {
                push_xml_run(
                    &xml[start..pos],
                    &mut cell,
                    &mut cell_chars,
                    &mut cell_capped,
                );
            }
            continue;
        }
        if bytes[pos..].starts_with(b"<!--") {
            // Same as the shared-string scanner: skip the whole comment run
            // instead of letting `-->` look like a tag terminator.
            if let Some(offset) = xml[pos + 4..].find("-->") {
                pos += 4 + offset + 3;
            } else {
                capped = true;
                break;
            }
            continue;
        }
        let Some(tag_end) = find_tag_end(bytes, pos + 1) else {
            // Unterminated tag: the rest of the part is unreadable.
            capped = true;
            break;
        };
        let body = &xml[pos + 1..tag_end];
        pos = tag_end + 1;
        if body.starts_with('!') || body.starts_with('?') {
            continue;
        }
        let closing = body.starts_with('/');
        let tag = if closing { &body[1..] } else { body };
        let self_closing = tag.ends_with('/');
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag.len());
        let name = &tag[..name_end];
        if name.is_empty() {
            continue;
        }
        let attrs_raw = &tag[name_end..];
        let attrs = if self_closing {
            attrs_raw.strip_suffix('/').unwrap_or(attrs_raw)
        } else {
            attrs_raw
        };
        match local_name(name) {
            "c" => {
                if closing {
                    if in_cell {
                        // Only a cell that really contributed text can name
                        // the section: a boolean, error, or unresolvable shared
                        // index leaves the sheet anchor untouched.
                        let emitted = emit_cell(
                            out,
                            &mut remaining,
                            &mut capped,
                            kind,
                            &cell,
                            cell_capped,
                            shared,
                        );
                        if emitted {
                            record_first_cell(first_cell, cell_ref);
                        }
                        in_cell = false;
                    }
                    capture = CellCapture::None;
                    cell_ref = None;
                } else {
                    cells = cells.saturating_add(1);
                    if cells > MAX_SHEET_CELLS {
                        capped = true;
                        break;
                    }
                    if in_cell {
                        // Malformed nesting: keep the previous cell's text
                        // rather than discarding it, then start over.
                        let emitted = emit_cell(
                            out,
                            &mut remaining,
                            &mut capped,
                            kind,
                            &cell,
                            cell_capped,
                            shared,
                        );
                        if emitted {
                            record_first_cell(first_cell, cell_ref);
                        }
                    }
                    in_cell = !self_closing;
                    cell.clear();
                    cell_chars = 0;
                    cell_capped = false;
                    // The coordinate is read before the body: a part cut
                    // mid-cell loses tags, never an address already read.
                    cell_ref = if self_closing {
                        None
                    } else {
                        cell_address(attrs)
                    };
                    // Shared strings, inline strings, string formula results
                    // and ISO dates are text; numeric cells keep their machine
                    // text so id lookups work; booleans and errors stay out.
                    kind = match attribute_value(attrs, "t") {
                        Some("s") => CellValue::Shared,
                        Some("inlineStr") | Some("str") | Some("d") => CellValue::Literal,
                        Some("b") | Some("e") => CellValue::Skip,
                        Some("n") | None => CellValue::Number,
                        Some(_) => CellValue::Skip,
                    };
                    capture = CellCapture::None;
                    rph_depth = 0;
                }
            }
            "v" => {
                if in_cell {
                    capture = if closing || self_closing {
                        CellCapture::None
                    } else {
                        CellCapture::Value
                    };
                }
            }
            "t" => {
                if in_cell && rph_depth == 0 {
                    capture = if closing || self_closing {
                        CellCapture::None
                    } else {
                        CellCapture::Text
                    };
                }
            }
            "rPh" => {
                if closing {
                    rph_depth = rph_depth.saturating_sub(1);
                } else if !self_closing {
                    rph_depth = rph_depth.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    if in_cell {
        // A part that ends inside a cell is truncated, never complete.
        capped = true;
    }
    capped
}

/// Appends one cell's text, if it has any, and reports whether that text
/// landed in `out`. A cell whose body is dropped (boolean, error,
/// unresolvable shared index, or a budget already spent) reports `false`,
/// so it can never become the section locator.
fn emit_cell(
    out: &mut String,
    remaining: &mut usize,
    capped: &mut bool,
    kind: CellValue,
    cell: &str,
    cell_capped: bool,
    shared: &[String],
) -> bool {
    let before = out.len();
    if cell_capped {
        *capped = true;
    }
    match kind {
        CellValue::Shared => {
            // A truncated index cannot be trusted to name a string.
            if cell_capped {
                return false;
            }
            let Some(index) = cell.trim().parse::<usize>().ok() else {
                return false;
            };
            let Some(text) = shared.get(index) else {
                return false;
            };
            append_normalized(out, remaining, capped, text);
        }
        CellValue::Literal => append_normalized(out, remaining, capped, cell),
        CellValue::Number => {
            // A malformed cell can carry a non-numeric body; only keep bodies
            // that actually hold a digit so the lane never gains bare noise.
            if cell.chars().any(|c: char| c.is_ascii_digit()) {
                append_normalized(out, remaining, capped, cell);
            }
        }
        CellValue::Skip => {}
    }
    // A budget that ran out mid-cell can leave nothing but a separator,
    // which is not text the user could ever search for.
    out[before..].chars().any(|c| c != ' ')
}

/// Appends `text` with runs of whitespace collapsed to one space and a
/// single separator between cells. Stops at `remaining` and reports it.
fn append_normalized(out: &mut String, remaining: &mut usize, capped: &mut bool, text: &str) {
    // Cells are separate fields: without a separator two neighbouring cells
    // would fuse into a token neither of them contains.
    if text.chars().any(|c| !matches!(c, '\t' | '\n' | '\r' | ' '))
        && !out.is_empty()
        && !out.ends_with(' ')
    {
        if *remaining == 0 {
            *capped = true;
            return;
        }
        *remaining -= 1;
        out.push(' ');
    }
    for c in text.chars() {
        let c = if matches!(c, '\t' | '\n' | '\r' | ' ') {
            ' '
        } else {
            c
        };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        if *remaining == 0 {
            *capped = true;
            return;
        }
        *remaining -= 1;
        out.push(c);
    }
}

/// Appends one raw XML text run (entities decoded), capped per cell.
fn push_xml_run(run: &str, cell: &mut String, used: &mut usize, capped: &mut bool) {
    if !run.contains('&') {
        for c in run.chars() {
            push_cell_char(cell, used, capped, c);
        }
        return;
    }
    let mut chars = run.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            let decoded = crate::content::read_entity(&mut chars);
            for dc in decoded.chars() {
                push_cell_char(cell, used, capped, dc);
            }
        } else {
            push_cell_char(cell, used, capped, c);
        }
    }
}

fn push_cell_char(cell: &mut String, used: &mut usize, capped: &mut bool, c: char) {
    if *used >= MAX_CELL_CHARS {
        *capped = true;
        return;
    }
    *used += 1;
    cell.push(c);
}

/// Reads one bare attribute value from a raw tag-attribute slice.
fn attribute_value<'a>(attrs: &'a str, wanted: &str) -> Option<&'a str> {
    let mut pos = 0usize;
    while let Some((name, value)) = next_attribute(attrs, &mut pos) {
        if name == wanted {
            return Some(value);
        }
    }
    None
}

/// True when `raw` is a worksheet cell address: 1-3 uppercase column letters
/// followed by 1-7 digits naming a row in `1..=1_048_576`.
fn is_cell_address(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if !(2..=10).contains(&bytes.len()) {
        return false;
    }
    let mut letters = 0usize;
    while letters < bytes.len() && bytes[letters].is_ascii_uppercase() {
        letters += 1;
    }
    if letters == 0 || letters > 3 {
        return false;
    }
    let digits = &bytes[letters..];
    if digits.is_empty() || digits.len() > 7 {
        return false;
    }
    let mut row = 0u32;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return false;
        }
        row = row
            .saturating_mul(10)
            .saturating_add(u32::from(*digit - b'0'));
    }
    (1..=1_048_576).contains(&row)
}

/// `<c r="B42">` carries the cell's own coordinate. A value that is not a
/// well-formed address is treated as absent: it is copied verbatim into a
/// section label the UI shows, so it must never carry free text.
fn cell_address(attrs: &str) -> Option<&str> {
    let raw = attribute_value(attrs, "r")?;
    if is_cell_address(raw) {
        Some(raw)
    } else {
        None
    }
}

/// Records `cell_ref` as the sheet's leading text-bearing cell, once.
fn record_first_cell(first_cell: &mut Option<String>, cell_ref: Option<&str>) {
    if first_cell.is_none()
        && let Some(address) = cell_ref
    {
        *first_cell = Some(address.to_owned());
    }
}

/// True for a label this module mints for a workbook sheet: the current
/// `SheetN!B42` form, and the legacy `sheet-N` form written by earlier
/// builds. The preview re-parse gate uses this to refuse an XLSX section
/// request for a file of any other format.
pub(crate) fn is_xlsx_section_label(label: &str) -> bool {
    if label.starts_with("sheet-") {
        return true;
    }
    let Some(rest) = label.strip_prefix("Sheet") else {
        return false;
    };
    let Some((sheet, address)) = rest.split_once('!') else {
        return false;
    };
    !sheet.is_empty()
        && !sheet.starts_with('0')
        && sheet.len() <= 3
        && sheet.bytes().all(|c| c.is_ascii_digit())
        && is_cell_address(address)
}

/// One XML element tag without its text nodes.
struct RawTag<'a> {
    name: &'a str,
    closing: bool,
    self_closing: bool,
    attrs: &'a str,
    /// Byte offset of the opening `<` in the scanned source.
    start: usize,
    /// Byte offset one past the closing `>` in the scanned source.
    end: usize,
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
        let tag_start = *pos;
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
            start: tag_start,
            end: end + 1,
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

/// Like [`find_zip_entry`] but compares ASCII case-insensitively. OPC part
/// names are compared case-insensitively by consumers, so a package that
/// spells `XL/Workbook.XML` still resolves instead of silently degrading.
fn find_zip_entry_ci<'a>(entries: &'a [ZipEntry<'a>], path: &str) -> Option<&'a ZipEntry<'a>> {
    entries
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(path.as_bytes()))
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

    const XLSX_WORKSHEET_REL: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
    const XLSX_CHARTSHEET_REL: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet";

    const DOCX_XML: &str = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<w:document xmlns:w="ns"><w:body>"#,
        r#"<w:p><w:r><w:t>信用卡合同须知</w:t><w:t>注意免责条款</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">AlphaBeta &amp;&lt;tag&gt;</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:tab/><w:t>after tab</w:t></w:r></w:p>"#,
        r#"</w:body></w:document>"#
    );

    fn docx_p(text: &str) -> String {
        format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
    }

    fn docx_heading(text: &str, style_id: &str) -> String {
        format!(
            "<w:p><w:pPr><w:pStyle w:val=\"{style_id}\"/></w:pPr>\
             <w:r><w:t>{text}</w:t></w:r></w:p>"
        )
    }

    fn docx_outline_paragraph(text: &str, outline: u8) -> String {
        format!(
            "<w:p><w:pPr><w:outlineLvl w:val=\"{outline}\"/></w:pPr>\
             <w:r><w:t>{text}</w:t></w:r></w:p>"
        )
    }

    fn docx_document(body: &str) -> String {
        format!("<w:document xmlns:w=\"ns\"><w:body>{body}</w:body></w:document>")
    }

    fn docx_styles(entries: &[(&str, &str)]) -> String {
        let mut out = String::from("<w:styles xmlns:w=\"ns\">");
        for (id, name) in entries {
            out.push_str(&format!(
                "<w:style w:type=\"paragraph\" w:styleId=\"{id}\">\
                 <w:name w:val=\"{name}\"/></w:style>"
            ));
        }
        out.push_str("</w:styles>");
        out
    }

    fn docx_container(document_xml: &str, styles_xml: Option<&str>) -> Vec<u8> {
        let mut builder =
            ZipWriter::new().add_deflated("word/document.xml", document_xml.as_bytes());
        if let Some(styles) = styles_xml {
            builder = builder.add_deflated("word/styles.xml", styles.as_bytes());
        }
        builder.finish()
    }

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

    /// Builds a minimal XLSX container. `sheets` is manifest order; each row
    /// carries `(relationship id, member path, is-chartsheet, xml)`. A sheet
    /// with empty `xml` is a chartsheet slot (no part is added).
    fn xlsx_container(sheets: &[(&str, &str, bool, &str)], shared: Option<&str>) -> Vec<u8> {
        let mut workbook = String::from("<workbook xmlns:r=\"ns\"><sheets>");
        let mut rels = String::from("<Relationships xmlns=\"ns\">");
        let mut members: Vec<(String, String)> = Vec::new();
        for (slot, (rid, member, chart, xml)) in sheets.iter().enumerate() {
            workbook.push_str(&format!(
                "<sheet name=\"name{slot}\" sheetId=\"{}\" r:id=\"{rid}\"/>",
                slot + 1
            ));
            let kind = if *chart {
                XLSX_CHARTSHEET_REL
            } else {
                XLSX_WORKSHEET_REL
            };
            let target = member.strip_prefix("xl/").unwrap_or(member);
            rels.push_str(&format!(
                "<Relationship Id=\"{rid}\" Type=\"{kind}\" Target=\"{target}\"/>"
            ));
            if !xml.is_empty() {
                members.push(((*member).to_owned(), (*xml).to_owned()));
            }
        }
        workbook.push_str("</sheets></workbook>");
        rels.push_str("</Relationships>");
        let mut builder = ZipWriter::new()
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes());
        for (name, xml) in members {
            builder = builder.add_deflated(&name, xml.as_bytes());
        }
        if let Some(shared) = shared {
            builder = builder.add_deflated("xl/sharedStrings.xml", shared.as_bytes());
        }
        builder.finish()
    }

    /// The sheet lane indexes visible cell text in manifest order, keeps
    /// numeric cell bodies so id/amount lookups work, and drops boolean and
    /// error cells plus unreferenced shared strings.
    #[test]
    fn xlsx_sheet_cells_follow_manifest_order_and_keep_numeric_cells() {
        let first = concat!(
            "<worksheet><sheetData><row r=\"1\">",
            "<c r=\"A1\" t=\"s\"><v>0</v></c>",
            "<c r=\"B1\" t=\"inlineStr\"><is><t>inline-cell</t></is></c>",
            "<c r=\"C1\"><v>12345</v></c>",
            "<c r=\"D1\" t=\"b\"><v>1</v></c>",
            "<c r=\"E1\" t=\"e\"><v>#N/A</v></c>",
            "<c r=\"F1\" t=\"str\"><v>formula-text</v></c>",
            "<c r=\"G1\" t=\"d\"><v>2026-11-12</v></c>",
            "</row></sheetData></worksheet>"
        );
        let second = concat!(
            "<worksheet><sheetData><row r=\"1\">",
            "<c r=\"A1\" t=\"s\"><v>1</v></c>",
            "</row></sheetData></worksheet>"
        );
        let shared = concat!(
            "<sst><si><t>alpha</t></si><si><t>beta</t></si>",
            "<si><t>unused</t></si></sst>"
        );
        let container = xlsx_container(
            &[
                ("rId1", "xl/worksheets/first.xml", false, first),
                ("rId2", "xl/worksheets/second.xml", false, second),
            ],
            Some(shared),
        );
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].section, "Sheet1!A1");
        assert_eq!(
            sections[0].text,
            "alpha inline-cell 12345 formula-text 2026-11-12"
        );
        assert_eq!(sections[1].section, "Sheet2!A1");
        assert_eq!(sections[1].text, "beta");
        for section in &sections {
            assert!(!section.text.contains("#N/A"));
            assert!(!section.text.contains("unused"));
            assert!(!section.text.contains("name0"));
        }
        assert!(sections[0].text.contains("12345"));
    }

    /// `SheetN!<cell>` numbering follows the workbook manifest (playback order), not the
    /// `sheetN.xml` member number.
    #[test]
    fn xlsx_sheet_numbering_follows_manifest_not_member_names() {
        let played_first = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>played-first</t></is></c></row></sheetData></worksheet>"
        );
        let played_second = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>played-second</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[
                ("rId1", "xl/worksheets/sheet9.xml", false, played_first),
                ("rId2", "xl/worksheets/sheet1.xml", false, played_second),
            ],
            None,
        );
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections[0].section, "Sheet1!A1");
        assert!(sections[0].text.contains("played-first"));
        assert_eq!(sections[1].section, "Sheet2!A1");
        assert!(sections[1].text.contains("played-second"));
    }

    /// A chartsheet occupies a manifest position but carries no cells; the
    /// following worksheet must keep number 2.
    #[test]
    fn xlsx_chartsheet_keeps_its_slot_without_text() {
        let real = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>real-sheet</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[
                ("rId1", "xl/chartsheets/chart1.xml", true, ""),
                ("rId2", "xl/worksheets/sheet1.xml", false, real),
            ],
            None,
        );
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].section, "Sheet1!A1");
        assert!(sections[0].text.is_empty());
        assert_eq!(sections[1].section, "Sheet2!A1");
        assert_eq!(sections[1].text, "real-sheet");
    }
    /// The locator names a real position: the first cell that actually
    /// contributed text, so a reader is not sent to a bare sheet number.
    #[test]
    fn xlsx_section_names_the_first_text_bearing_cell() {
        let sheet = concat!(
            "<worksheet><sheetData><row r=\"42\">",
            "<c r=\"A42\" t=\"b\"><v>1</v></c>",
            "<c r=\"B42\" t=\"inlineStr\"><is><t>payload</t></is></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, sheet)], None);
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections[0].section, "Sheet1!B42");
        assert_eq!(sections[0].text, "payload");
    }

    /// A leading cell that resolves to no text (an out-of-range shared index)
    /// cannot become the anchor; the next text-bearing cell names the sheet.
    #[test]
    fn xlsx_section_skips_a_cell_that_contributes_no_text() {
        let sheet = concat!(
            "<worksheet><sheetData><row>",
            "<c r=\"A1\" t=\"s\"><v>9</v></c>",
            "<c r=\"C1\" t=\"inlineStr\"><is><t>after</t></is></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, sheet)],
            Some("<sst><si><t>only</t></si></sst>"),
        );
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections[0].section, "Sheet1!C1");
        assert_eq!(sections[0].text, "after");
    }

    /// A malformed `r` must never be echoed into a label the UI renders: it
    /// falls back to A1 instead.
    #[test]
    fn xlsx_invalid_cell_reference_falls_back_to_a1_without_echoing_raw_attributes() {
        for raw in ["b42", "A0", "A1048577", "A1 extra", "AAAA1"] {
            let sheet = format!(
                "<worksheet><sheetData><row><c r=\"{raw}\" t=\"inlineStr\">\
                 <is><t>body</t></is></c></row></sheetData></worksheet>"
            );
            let container = xlsx_container(
                &[("rId1", "xl/worksheets/sheet1.xml", false, sheet.as_str())],
                None,
            );
            let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
            assert_eq!(sections[0].section, "Sheet1!A1", "raw {raw}");
            assert_eq!(sections[0].text, "body");
        }
    }

    /// A sheet with no `r` on its cells still has a truthful anchor.
    #[test]
    fn xlsx_cells_without_a_reference_anchor_at_a1() {
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>no-ref</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, sheet)], None);
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections[0].section, "Sheet1!A1");
    }

    #[test]
    fn cell_address_accepts_the_full_excel_grid_and_nothing_else() {
        for ok in ["A1", "B42", "ZZ1", "AAA1048576"] {
            assert!(is_cell_address(ok), "{ok} must be accepted");
        }
        for bad in [
            "", "A", "1", "A0", "A1048577", "AAAA1", "XFE1x", "a1", "A 1", "A1\n",
        ] {
            assert!(!is_cell_address(bad), "{bad} must be rejected");
        }
    }

    #[test]
    fn xlsx_section_label_predicate_accepts_current_and_legacy_forms() {
        for ok in [
            "sheet-1",
            "sheet-12",
            "Sheet1!A1",
            "Sheet12!B42",
            "Sheet1!AAA1048576",
        ] {
            assert!(is_xlsx_section_label(ok), "{ok} must be accepted");
        }
        for bad in [
            "Sheet1!b42",
            "Sheet1!A0",
            "Sheet!A1",
            "Sheet01!A1",
            "Sheet1A1",
            "Sheet1!A1x",
            "sheet",
            "slide-1",
            "",
        ] {
            assert!(!is_xlsx_section_label(bad), "{bad} must be rejected");
        }
    }

    /// Inline strings need no shared table; a missing `sharedStrings.xml`
    /// must be empty text, never `Corrupt`.
    #[test]
    fn xlsx_inline_only_workbook_without_shared_table_is_text_not_corrupt() {
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>inline-only</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, sheet)], None);
        let (text, truncated) = extract_office(&container, "xlsx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(text, "inline-only");
    }

    /// Excel's furigana/pinyin live in `<rPh>`; indexing the reading would
    /// pollute the visible cell text.
    #[test]
    fn xlsx_shared_string_phonetic_runs_are_skipped() {
        let shared = concat!(
            "<sst><si><r><t>東京</t></r>",
            "<rPh sb=\"0\" eb=\"2\"><t>とうきょう</t></rPh></si></sst>"
        );
        let sheet = concat!(
            "<worksheet><sheetData><row>",
            "<c t=\"s\"><v>0</v></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, sheet)],
            Some(shared),
        );
        let (text, _) = extract_office(&container, "xlsx", 65536).unwrap();
        assert_eq!(text, "東京");
        assert!(!text.contains("とうきょう"));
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

    /// `<si/>` is a legal empty shared string. Skipping it would shift every
    /// later shared-string index, so a cell pointing at "second" would read
    /// the wrong text — silent mis-indexing rather than a parse failure.
    #[test]
    fn shared_string_self_closing_entries_keep_later_indices() {
        let sheet = concat!(
            "<worksheet><sheetData><row>",
            "<c t=\"s\"><v>1</v></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, sheet)],
            Some("<sst><si/><si><t>second</t></si></sst>"),
        );
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections[0].text, "second");
    }

    /// PR-5 baseline. The xlsx lane reads exactly one member
    /// (`xl/sharedStrings.xml`), so a workbook's sheet names and cell
    /// references never reach the index. Inline strings and numeric cell
    /// bodies do reach it, because order ids and amounts are search targets
    /// (plan 3.1); pinning both halves keeps an accidental behaviour change
    /// from passing silently.
    #[test]
    fn xlsx_sheet_cells_use_shared_and_inline_text_and_keep_numbers() {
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
            .add_deflated(
                "xl/_rels/workbook.xml.rels",
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
                     Target=\"worksheets/sheet1.xml\"/></Relationships>"
                )
                .as_bytes(),
            )
            .finish();
        let (text, truncated) = extract_office(&container, "xlsx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(text, "shared-only inline-cell 12345");
        assert!(!text.contains("sheet-name"));
    }

    /// Numeric cell bodies keep their machine text, including sign and
    /// decimal point; empty or non-numeric bodies and boolean/error cells
    /// stay out so the lane never gains bare noise.
    #[test]
    fn xlsx_numeric_cells_keep_sign_and_decimal_and_skip_empty_bodies() {
        let sheet = concat!(
            "<worksheet><sheetData><row r=\"1\">",
            "<c r=\"A1\" t=\"n\"><v>-12.5</v></c>",
            "<c r=\"B1\" t=\"n\"><v></v></c>",
            "<c r=\"C1\" t=\"n\"/>",
            "<c r=\"D1\" t=\"n\"><v>nan</v></c>",
            "<c r=\"E1\" t=\"b\"><v>0</v></c>",
            "<c r=\"F1\" t=\"e\"><v>#DIV/0!</v></c>",
            "<c r=\"G1\" t=\"str\"><v>42</v></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/first.xml", false, sheet)], None);
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].text, "-12.5 42");
        assert!(!sections[0].text.contains('#'));
        assert!(!sections[0].text.contains("nan"));
    }

    /// Without a verifiable manifest the flat lane (shared table) is still
    /// honest text recall.
    #[test]
    fn xlsx_missing_manifest_falls_back_to_the_flat_lane() {
        let container = ZipWriter::new()
            .add_deflated(
                "xl/sharedStrings.xml",
                b"<sst><si><t>flat-fallback</t></si></sst>",
            )
            .finish();
        let (text, truncated) = extract_office(&container, "xlsx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(text, "flat-fallback ");
    }

    /// Unsafe or unverifiable relationship targets degrade to the flat lane
    /// instead of fabricating a sheet position.
    #[test]
    fn xlsx_unsafe_relationship_target_falls_back() {
        let workbook =
            "<workbook><sheets><sheet name=\"s\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>";
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"../outside/sheet.xml\"/></Relationships>"
        );
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>unsafe</t></is></c></row></sheetData></worksheet>"
        );
        let container = ZipWriter::new()
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated(
                "xl/sharedStrings.xml",
                b"<sst><si><t>safe-text</t></si></sst>",
            )
            .add_deflated("xl/worksheets/sheet1.xml", sheet.as_bytes())
            .finish();
        let (text, _) = extract_office(&container, "xlsx", 65536).unwrap();
        assert_eq!(text, "safe-text ");
        assert!(!text.contains("unsafe"));
    }

    /// A relationship that names a worksheet part absent from the archive is
    /// unverifiable: fall back rather than emit an empty sheet.
    #[test]
    fn xlsx_missing_worksheet_member_falls_back() {
        let workbook =
            "<workbook><sheets><sheet name=\"s\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>";
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"worksheets/missing.xml\"/></Relationships>"
        );
        let container = ZipWriter::new()
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated(
                "xl/sharedStrings.xml",
                b"<sst><si><t>fallback</t></si></sst>",
            )
            .finish();
        let (text, _) = extract_office(&container, "xlsx", 65536).unwrap();
        assert_eq!(text, "fallback ");
    }

    /// A duplicated relationship id names one position, not two.
    #[test]
    fn xlsx_duplicate_relationship_ids_collapse() {
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>once</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[
                ("rId1", "xl/worksheets/sheet1.xml", false, sheet),
                ("rId1", "xl/worksheets/sheet1.xml", false, sheet),
            ],
            None,
        );
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].text, "once");
    }

    /// Part paths are matched case-insensitively on ASCII, like the OPC
    /// parts real producers emit with mixed case.
    #[test]
    fn xlsx_part_names_match_case_insensitively() {
        let workbook =
            "<workbook><sheets><sheet name=\"s\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>";
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"worksheets/SHEET1.XML\"/></Relationships>"
        );
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>mixed-case</t></is></c></row></sheetData></worksheet>"
        );
        let container = ZipWriter::new()
            .add_deflated("XL/Workbook.xml", workbook.as_bytes())
            .add_deflated("XL/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated("XL/Worksheets/Sheet1.xml", sheet.as_bytes())
            .finish();
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].text, "mixed-case");
    }

    #[test]
    fn resolve_worksheet_target_accepts_only_plain_worksheet_parts() {
        assert_eq!(
            resolve_worksheet_target("worksheets/sheet1.xml").as_deref(),
            Some("xl/worksheets/sheet1.xml")
        );
        assert_eq!(
            resolve_worksheet_target("/xl/worksheets/ab.xml").as_deref(),
            Some("xl/worksheets/ab.xml")
        );
        assert_eq!(
            resolve_worksheet_target("./worksheets/sheet1.xml").as_deref(),
            Some("xl/worksheets/sheet1.xml")
        );
        for bad in [
            "",
            "..",
            "../evil.xml",
            "worksheets/../sheet.xml",
            "worksheets/_rels/x.xml",
            "worksheets\\sheet1.xml",
            "C:/xl/worksheets/sheet1.xml",
            "worksheets/sub/sheet1.xml",
            "xl/worksheets/sheet1.xml",
            "worksheets/sheet1.txt",
            "worksheets/.xml",
            "chartsheets/chart1.xml",
        ] {
            assert_eq!(resolve_worksheet_target(bad), None, "target {bad:?}");
        }
    }

    #[test]
    fn workbook_sheet_ids_require_references_and_collapse_duplicates() {
        assert_eq!(
            workbook_sheet_ids("<workbook><sheets/></workbook>"),
            Some((Vec::new(), false))
        );
        assert_eq!(workbook_sheet_ids("<workbook/>"), None);
        // A manifest cut off inside `<sheets>` cannot prove the full order.
        assert_eq!(
            workbook_sheet_ids("<workbook><sheets><sheet r:id=\"rId1\"/>"),
            None
        );
        assert_eq!(
            workbook_sheet_ids("<workbook><sheets><sheet name=\"s\"/></sheets></workbook>"),
            None
        );
        assert_eq!(
            workbook_sheet_ids(
                "<workbook><sheets><sheet r:id=\"rId1\"/><sheet r:id=\"rId1\"/>\
                 <sheet r:id=\"rId2\"/></sheets></workbook>"
            ),
            Some((vec!["rId1".to_owned(), "rId2".to_owned()], false))
        );
        assert_eq!(
            workbook_sheet_ids(
                "<workbook><sheet r:id=\"rId9\"/><sheets><sheet r:id=\"rId1\"/></sheets></workbook>"
            ),
            Some((vec!["rId1".to_owned()], false))
        );
    }

    #[test]
    fn worksheet_relationship_targets_keep_first_mapping_per_id() {
        let xml = format!(
            "<Relationships>\
             <Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" Target=\"worksheets/a.xml\"/>\
             <Relationship Id=\"rId2\" Type=\"{XLSX_CHARTSHEET_REL}\" Target=\"chartsheets/c.xml\"/>\
             <Relationship Id=\"rId1\" Type=\"{XLSX_CHARTSHEET_REL}\" Target=\"chartsheets/d.xml\"/>\
             <Relationship Id=\"rId3\" Type=\".../styles\" Target=\"styles.xml\"/>\
             </Relationships>"
        );
        let targets = worksheet_relationship_targets(&xml);
        assert_eq!(targets.len(), 2);
        assert_eq!(
            targets.get("rId1").and_then(|target| target.clone()),
            Some("worksheets/a.xml".to_owned())
        );
        assert!(matches!(targets.get("rId2"), Some(None)));
        assert!(!targets.contains_key("rId3"));
    }

    #[test]
    fn xlsx_character_budget_truncates_and_reports() {
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>abcdef</t></is></c></row></sheetData></worksheet>"
        );
        let second = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>later</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[
                ("rId1", "xl/worksheets/sheet1.xml", false, sheet),
                ("rId2", "xl/worksheets/sheet2.xml", false, second),
            ],
            None,
        );
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 4).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].text, "abcd");
    }

    #[test]
    fn sheet_cells_cap_text_per_cell_and_report_truncation() {
        let long = "x".repeat(MAX_CELL_CHARS + 10);
        let sheet = format!(
            "<worksheet><sheetData><row><c t=\"inlineStr\"><is><t>{long}</t></is></c></row></sheetData></worksheet>"
        );
        let container =
            xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, &sheet)], None);
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert!(truncated);
        assert_eq!(sections[0].text.chars().count(), MAX_CELL_CHARS);
    }

    #[test]
    fn shared_string_char_cap_marks_the_entry_truncated() {
        let long = "y".repeat(MAX_CELL_CHARS + 1);
        let xml = format!("<sst><si><t>{long}</t></si></sst>");
        let (table, capped) = shared_strings(&xml).expect("table parses");
        assert!(capped);
        assert_eq!(table.len(), 1);
        assert_eq!(table[0].chars().count(), MAX_CELL_CHARS);
    }

    #[test]
    fn shared_strings_entry_cap_returns_none() {
        let mut xml = String::with_capacity((MAX_SHARED_STRINGS + 1) * 5 + 11);
        xml.push_str("<sst>");
        for _ in 0..=MAX_SHARED_STRINGS {
            xml.push_str("<si/>");
        }
        xml.push_str("</sst>");
        assert_eq!(shared_strings(&xml), None);
    }

    #[test]
    fn shared_strings_unclosed_entry_returns_none() {
        assert_eq!(shared_strings("<sst><si><t>x</t></sst>"), None);
    }

    /// A shared table past the total character budget cannot be trusted (a
    /// partial table shifts every later index), so the caller must fall back.
    #[test]
    fn shared_strings_beyond_the_total_char_budget_returns_none() {
        let entry = format!("<si><t>{}</t></si>", "z".repeat(MAX_CELL_CHARS));
        let needed = MAX_SHARED_CHARS / MAX_CELL_CHARS + 1;
        let mut xml = String::from("<sst>");
        for _ in 0..needed {
            xml.push_str(&entry);
        }
        xml.push_str("</sst>");
        assert_eq!(shared_strings(&xml), None);
    }

    #[test]
    fn shared_string_lookup_rejects_non_numeric_and_out_of_range_cells() {
        let sheet = concat!(
            "<worksheet><sheetData><row>",
            "<c t=\"s\"><v>not-a-number</v></c>",
            "<c t=\"s\"><v>7</v></c>",
            "<c t=\"s\"><v>-1</v></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, sheet)],
            Some("<sst><si><t>only</t></si></sst>"),
        );
        let (sections, _) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert!(sections[0].text.is_empty());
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
    fn docx_heading_styles_mint_sections() {
        let body = format!(
            "{}{}{}{}",
            docx_heading("引言", "Heading1"),
            docx_p("正文一"),
            docx_heading("方法", "Heading2"),
            docx_p("正文二"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, truncated) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(sections.len(), 2, "{sections:?}");
        assert_eq!(sections[0].section, "引言");
        assert!(sections[0].text.contains("正文一"), "{sections:?}");
        assert_eq!(sections[1].section, "方法");
        assert!(sections[1].text.contains("正文二"), "{sections:?}");
    }

    #[test]
    fn docx_no_headings_returns_flat_single_section() {
        let body = format!("{}{}", docx_p("第一段"), docx_p("第二段"));
        let container = docx_container(&docx_document(&body), None);
        let (sections, truncated) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(sections.len(), 1);
        assert!(sections[0].section.is_empty());
        assert!(sections[0].text.contains("第一段"));
        assert!(sections[0].text.contains("第二段"));
    }

    #[test]
    fn docx_styles_xml_maps_numeric_style_id_to_heading() {
        let body = format!(
            "{}{}{}{}",
            docx_heading("引言", "1"),
            docx_p("正文一"),
            docx_heading("方法", "2"),
            docx_p("正文二"),
        );
        let styles = docx_styles(&[("1", "heading 1"), ("2", "Heading 2")]);
        let container = docx_container(&docx_document(&body), Some(&styles));
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 2, "{sections:?}");
        assert_eq!(sections[0].section, "引言");
        assert_eq!(sections[1].section, "方法");
    }

    #[test]
    fn docx_truncated_style_table_falls_back_to_flat_lane() {
        // The style table is cut by DOCX_STYLES_CAP after both definitions.
        // Keeping the prefix would trust a table whose end was never read, so
        // the whole map must be discarded and the style ids lose their names.
        let body = format!(
            "{}{}{}{}",
            docx_heading("引言", "1"),
            docx_p("正文一"),
            docx_heading("方法", "2"),
            docx_p("正文二"),
        );
        let mut styles = docx_styles(&[("1", "heading 1"), ("2", "Heading 2")]);
        styles.push_str(&" ".repeat(usize::try_from(DOCX_STYLES_CAP).unwrap() + 1));
        let container = docx_container(&docx_document(&body), Some(&styles));
        let (sections, truncated) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert!(!truncated);
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert!(sections[0].section.is_empty());
        assert!(sections[0].text.contains("引言"));
        assert!(sections[0].text.contains("方法"));
    }

    #[test]
    fn docx_outline_level_heading_is_recognized() {
        let body = format!(
            "{}{}{}{}",
            docx_outline_paragraph("引言", 0),
            docx_p("正文一"),
            docx_outline_paragraph("方法", 1),
            docx_p("正文二"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 2, "{sections:?}");
        assert_eq!(sections[0].section, "引言");
        assert_eq!(sections[1].section, "方法");
    }

    #[test]
    fn docx_body_outline_level_overrides_heading_style_name() {
        // outlineLvl 9 is authoritative body text: the style name must not
        // resurrect it as a heading.
        let paragraph = |text: &str| {
            format!(
                "<w:p><w:pPr><w:pStyle w:val=\"Heading1\"/>\
                 <w:outlineLvl w:val=\"9\"/></w:pPr>\
                 <w:r><w:t>{text}</w:t></w:r></w:p>"
            )
        };
        let body = format!("{}{}", paragraph("普通段落一"), paragraph("普通段落二"));
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 1);
        assert!(sections[0].section.is_empty());
    }

    #[test]
    fn docx_heading_cap_and_truncation() {
        let mut body = String::new();
        for index in 0..(MAX_DOCX_HEADINGS + 50) {
            body.push_str(&docx_heading(&format!("标题{index}"), "Heading1"));
        }
        let container = docx_container(&docx_document(&body), None);
        let (sections, truncated) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert!(truncated);
        let labeled = sections
            .iter()
            .filter(|section| !section.section.is_empty())
            .count();
        assert_eq!(labeled, MAX_DOCX_HEADINGS);
    }

    #[test]
    fn docx_duplicate_heading_labels_are_disambiguated() {
        let body = format!(
            "{}{}{}{}{}",
            docx_heading("引言", "Heading1"),
            docx_p("一"),
            docx_heading("引言", "Heading1"),
            docx_p("二"),
            docx_heading("引言", "Heading1"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        let labels: Vec<&str> = sections.iter().map(|s| s.section.as_str()).collect();
        assert_eq!(labels, vec!["引言", "引言 #2", "引言 #3"]);
    }

    #[test]
    fn docx_heading_label_avoids_literal_suffix_collision() {
        let body = format!(
            "{}{}{}{}{}{}",
            docx_heading("引言 #2", "Heading1"),
            docx_p("一"),
            docx_heading("引言", "Heading1"),
            docx_p("二"),
            docx_heading("引言", "Heading1"),
            docx_p("三"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        let labels: Vec<&str> = sections.iter().map(|s| s.section.as_str()).collect();
        assert_eq!(labels, vec!["引言 #2", "引言", "引言 #3"]);
    }

    #[test]
    fn docx_heading_label_avoids_machine_anchor_prefix() {
        // A heading that spells `page-3` must not present itself as the typed
        // page anchor, or the preview would navigate to a page the document
        // does not have.
        let body = format!(
            "{}{}{}{}",
            docx_heading("page-3", "Heading1"),
            docx_p("正文一"),
            docx_heading("方法", "Heading2"),
            docx_p("正文二"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections[0].section, "标题：page-3");
        assert_eq!(
            crate::preview_locator_for_label(&sections[0].section),
            ps_ipc::PreviewLocator::Section("标题：page-3".to_owned())
        );
        assert_eq!(sections[1].section, "方法");
    }

    #[test]
    fn docx_heading_label_is_capped_at_docx_heading_title_chars() {
        let long = "长".repeat(DOCX_HEADING_TITLE_CHARS + 20);
        let body = format!(
            "{}{}{}",
            docx_heading(&long, "Heading1"),
            docx_p("一"),
            docx_heading("短", "Heading2"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(
            sections[0].section.chars().count(),
            DOCX_HEADING_TITLE_CHARS
        );
    }

    #[test]
    fn docx_heading_label_survives_the_ipc_section_cap() {
        // The label budget is characters while the wire cap is bytes: a
        // 4-byte-per-char title plus a duplicate suffix must still fit, or
        // the preview locator would silently degrade to `None`.
        let wide = "😀".repeat(DOCX_HEADING_TITLE_CHARS);
        let body = format!(
            "{}{}{}{}{}",
            docx_heading(&wide, "Heading1"),
            docx_p("一"),
            docx_heading(&wide, "Heading1"),
            docx_p("二"),
            docx_heading(&wide, "Heading1"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 3, "{sections:?}");
        for section in &sections {
            assert!(
                section.section.len() <= ps_ipc::MAX_EVIDENCE_SECTION_LEN,
                "label is {} bytes: {} chars",
                section.section.len(),
                section.section.chars().count()
            );
        }
    }
    #[test]
    fn docx_empty_heading_is_ignored() {
        let body = format!(
            "{}{}{}{}",
            docx_heading("引言", "Heading1"),
            docx_p("正文一"),
            docx_heading("", "Heading1"),
            docx_heading("方法", "Heading2"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        let labels: Vec<&str> = sections.iter().map(|s| s.section.as_str()).collect();
        assert_eq!(labels, vec!["引言", "方法"]);
    }

    #[test]
    fn docx_malformed_styles_falls_back_to_flat() {
        let body = format!(
            "{}{}{}{}",
            docx_heading("一", "1"),
            docx_p("正文一"),
            docx_heading("二", "2"),
            docx_p("正文二"),
        );
        let container = docx_container(&docx_document(&body), Some("<not-xml"));
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert!(sections[0].section.is_empty());
    }

    #[test]
    fn docx_single_heading_stays_flat() {
        let body = format!("{}{}", docx_heading("引言", "Heading1"), docx_p("正文"));
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 1);
        assert!(sections[0].section.is_empty());
        assert!(sections[0].text.contains("引言"));
        assert!(sections[0].text.contains("正文"));
    }

    #[test]
    fn docx_preamble_keeps_empty_section() {
        let body = format!(
            "{}{}{}{}",
            docx_p("前言正文"),
            docx_heading("引言", "Heading1"),
            docx_p("正文一"),
            docx_heading("方法", "Heading2"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 3, "{sections:?}");
        assert!(sections[0].section.is_empty());
        assert!(sections[0].text.contains("前言正文"));
        assert_eq!(sections[1].section, "引言");
        assert_eq!(sections[2].section, "方法");
    }

    #[test]
    fn docx_extract_office_separates_section_boundaries() {
        let body = format!(
            "{}{}{}{}",
            docx_heading("引言", "Heading1"),
            docx_p("正文一"),
            docx_heading("方法", "Heading2"),
            docx_p("正文二"),
        );
        let container = docx_container(&docx_document(&body), None);
        let (text, _) = extract_office(&container, "docx", 65536).unwrap();
        assert!(text.contains("正文一\n方法"), "{text:?}");
    }

    #[test]
    fn docx_text_budget_caps_and_reports_truncated() {
        // Call the splitter directly: the container reader's own byte budget
        // would cut the XML before any paragraph is visible.
        let xml = docx_document(&format!(
            "{}{}{}{}",
            docx_heading("引言", "Heading1"),
            docx_p("正文一"),
            docx_heading("方法", "Heading2"),
            docx_p("正文二"),
        ));
        let (sections, truncated) = parse_docx_sections(&xml, &HashMap::new(), 6, false).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 2, "{sections:?}");
    }

    #[test]
    fn docx_cut_tail_paragraph_is_kept() {
        let xml = format!(
            "<w:body>{}{}<w:p><w:pPr><w:pStyle w:val=\"Heading3\"/></w:pPr>\
             <w:r><w:t>尾部",
            docx_heading("引言", "Heading1"),
            docx_heading("方法", "Heading2"),
        );
        let (sections, truncated) =
            parse_docx_sections(&xml, &HashMap::new(), 65536, true).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 3, "{sections:?}");
        assert_eq!(sections[2].section, "尾部");
    }

    #[test]
    fn docx_malformed_tail_paragraph_is_kept_and_reported() {
        // No budget cut (`cut = false`): the missing `</w:p>` is malformed
        // XML, and its readable prefix must not vanish from recall.
        let xml = format!(
            "<w:body>{}{}<w:p><w:r><w:t>尾部正文",
            docx_heading("引言", "Heading1"),
            docx_heading("方法", "Heading2"),
        );
        let (sections, truncated) =
            parse_docx_sections(&xml, &HashMap::new(), 65536, false).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 2, "{sections:?}");
        assert_eq!(sections[1].section, "方法");
        assert!(sections[1].text.contains("尾部正文"), "{sections:?}");
    }
    #[test]
    fn docx_heading_level_from_name_recognizes_spellings() {
        assert_eq!(docx_heading_level_from_name("Heading1"), Some(1));
        assert_eq!(docx_heading_level_from_name("heading 1"), Some(1));
        assert_eq!(docx_heading_level_from_name("HeadingLevel2"), Some(2));
        assert_eq!(docx_heading_level_from_name("H3"), Some(3));
        assert_eq!(docx_heading_level_from_name("标题4"), Some(4));
        assert_eq!(docx_heading_level_from_name("标题级别5"), Some(5));
        assert_eq!(docx_heading_level_from_name("标题 六"), Some(6));
        assert_eq!(docx_heading_level_from_name("heading-2"), Some(2));
        assert_eq!(docx_heading_level_from_name("Normal"), None);
        assert_eq!(docx_heading_level_from_name("Heading7"), None);
        assert_eq!(docx_heading_level_from_name("Heading"), None);
        assert_eq!(docx_heading_level_from_name(""), None);
    }

    #[test]
    fn docx_heading_level_from_outline_maps_only_levels_zero_to_five() {
        assert_eq!(docx_heading_level_from_outline("0"), Some(1));
        assert_eq!(docx_heading_level_from_outline("5"), Some(6));
        assert_eq!(docx_heading_level_from_outline("6"), None);
        assert_eq!(docx_heading_level_from_outline("9"), None);
        assert_eq!(docx_heading_level_from_outline("x"), None);
    }

    #[test]
    fn docx_style_map_skips_non_paragraph_and_unnamed_styles() {
        let xml = concat!(
            "<w:styles>",
            "<w:style w:type=\"paragraph\" w:styleId=\"Body\">",
            "<w:name w:val=\"heading 1\"/><w:pPr><w:outlineLvl w:val=\"9\"/></w:pPr></w:style>",
            "<w:style w:type=\"character\" w:styleId=\"Char\">",
            "<w:name w:val=\"heading 1\"/></w:style>",
            "<w:style w:type=\"paragraph\" w:styleId=\"\">",
            "<w:name w:val=\"heading 2\"/></w:style>",
            "</w:styles>"
        );
        let map = parse_docx_style_map(xml);
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("Body"), Some(&None));
        assert!(!map.contains_key("Char"));
    }

    #[test]
    fn docx_known_body_style_blocks_heading_spelling_fallback() {
        let styles = concat!(
            "<w:styles>",
            "<w:style w:type=\"paragraph\" w:styleId=\"Heading1\">",
            "<w:pPr><w:outlineLvl w:val=\"9\"/></w:pPr></w:style>",
            "</w:styles>"
        );
        let body = format!(
            "{}{}",
            docx_heading("正文一", "Heading1"),
            docx_heading("正文二", "Heading1")
        );
        let container = docx_container(&docx_document(&body), Some(styles));
        let (sections, _) = extract_office_sections(&container, "docx", 65536).unwrap();
        assert_eq!(sections.len(), 1, "{sections:?}");
        assert!(sections[0].section.is_empty());
        assert!(sections[0].text.contains("正文一"));
        assert!(sections[0].text.contains("正文二"));
    }

    #[test]
    fn docx_style_map_stops_at_the_style_cap() {
        let mut xml = String::from("<w:styles>");
        for index in 0..(MAX_DOCX_STYLES + 10) {
            xml.push_str(&format!(
                "<w:style w:type=\"paragraph\" w:styleId=\"s{index}\">\
                 <w:name w:val=\"heading 1\"/></w:style>"
            ));
        }
        xml.push_str("</w:styles>");
        assert_eq!(parse_docx_style_map(&xml).len(), MAX_DOCX_STYLES);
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

    /// Inline strings carry XML entities like shared strings; the index must
    /// see decoded text, never the raw entity spelling.
    #[test]
    fn sheet_inline_text_decodes_xml_entities() {
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\"><is>",
            "<t>a&amp;b&#x4E2D;</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, sheet)], None);
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert!(!truncated);
        assert_eq!(sections[0].text, "a&b中");
    }

    /// Comments, processing instructions and declarations inside a worksheet
    /// are structural noise. A comment with no inner `>` must not be read as
    /// an unfinished tag: that would drop every cell after it.
    #[test]
    fn sheet_cells_skip_comments_declarations_and_empty_tags() {
        let sheet = concat!(
            "<worksheet><!-- plain comment --><?xml-stylesheet href=\"a\"?>",
            "<!DOCTYPE sheet><sheetData></><row><v>stray</v>",
            "<c t=\"inlineStr\"><is><t>before</t></is></c><c t=\"inlineStr\"/>",
            "<c t=\"inlineStr\"><is><t>after</t></is></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, sheet)], None);
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert!(!truncated);
        assert_eq!(sections[0].text, "before after");
    }

    /// Malformed nesting keeps the earlier cell's text and starts a new cell
    /// rather than discarding work already done.
    #[test]
    fn sheet_cells_keep_previous_text_on_nested_cell_tag() {
        let sheet = concat!(
            "<worksheet><sheetData><c t=\"inlineStr\"><is><t>first</t>",
            "<c t=\"inlineStr\"><is><t>second</t></is></c>",
            "</sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, sheet)], None);
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert!(!truncated);
        assert_eq!(sections[0].text, "first second");
    }

    /// Phonetic (`rPh`) runs inside a worksheet cell are readings, not visible
    /// text; self-closing blocks must not leak their depth to later tags.
    #[test]
    fn sheet_cells_skip_phonetic_runs_and_empty_phonetic_blocks() {
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\"><is>",
            "<rPh><t>reading</t></rPh><rPh/><t>visible</t></is></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, sheet)], None);
        let (sections, _) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert_eq!(sections[0].text, "visible");
    }

    /// Every truncation entry point reports `truncated`: an unclosed comment,
    /// a dangling `<`, and a part ending inside a cell.
    #[test]
    fn sheet_cells_report_each_truncation_entry_point() {
        let mut out = String::new();
        let mut first_cell: Option<String> = None;
        assert!(scan_sheet_cells(
            "<worksheet><!-- open",
            &[],
            16,
            &mut out,
            &mut first_cell
        ));
        assert!(scan_sheet_cells(
            "<worksheet><sheetData><c t=\"inlineStr\"><is><t>abc<",
            &[],
            16,
            &mut out,
            &mut first_cell
        ));
        assert!(scan_sheet_cells(
            "<worksheet><sheetData><c t=\"inlineStr\"><is><t>abc",
            &[],
            16,
            &mut out,
            &mut first_cell
        ));
    }

    /// A shared string truncated at the per-cell cap keeps its usable prefix:
    /// the cell is indexed up to the sheet budget and truncation is reported.
    #[test]
    fn shared_cell_referencing_a_capped_string_indexes_its_prefix() {
        let long = "y".repeat(MAX_CELL_CHARS + 1);
        let shared = format!("<sst><si><t>{long}</t></si></sst>");
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"s\"><v>0</v></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, sheet)],
            Some(&shared),
        );
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert!(truncated);
        assert_eq!(sections[0].text, "y".repeat(64));
    }

    /// A shared-string index whose own `<v>` body is cut at the cell cap is
    /// not a trustworthy index: the cell contributes no text.
    #[test]
    fn shared_cell_with_a_capped_index_body_is_skipped() {
        let shared = "<sst><si><t>abc</t></si></sst>";
        let body = "9".repeat(MAX_CELL_CHARS + 1);
        let sheet = format!(
            "<worksheet><sheetData><row><c t=\"s\"><v>{body}</v></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, &sheet)],
            Some(shared),
        );
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 65536).unwrap();
        assert!(truncated);
        assert!(sections[0].text.is_empty());
    }

    #[test]
    fn append_normalized_bounds_separator_and_collapses_whitespace() {
        let mut out = String::from("a");
        let mut remaining = 0usize;
        let mut capped = false;
        append_normalized(&mut out, &mut remaining, &mut capped, "b");
        assert!(capped);
        assert_eq!(out, "a");

        let mut out = String::new();
        let mut remaining = 1usize;
        let mut capped = false;
        append_normalized(&mut out, &mut remaining, &mut capped, "  ab ");
        assert!(capped);
        assert_eq!(out, "a");

        let mut out = String::new();
        let mut remaining = 8usize;
        let mut capped = false;
        append_normalized(&mut out, &mut remaining, &mut capped, "  a  b ");
        assert!(!capped);
        assert_eq!(out, "a b ");
    }

    #[test]
    fn xlsx_workbook_without_sheets_yields_no_sections() {
        let container = xlsx_container(&[], None);
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert!(sections.is_empty());
        assert!(!truncated);
    }

    /// A sheet naming a relationship the rels part does not define cannot be
    /// placed: fall back to the flat lane instead of inventing a slot.
    #[test]
    fn xlsx_unmapped_relationship_id_falls_back_to_flat_lane() {
        let workbook = "<workbook><sheets><sheet name=\"s\" sheetId=\"1\" \
                        r:id=\"rId9\"/></sheets></workbook>";
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"worksheets/sheet1.xml\"/></Relationships>"
        );
        let container = ZipWriter::new()
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated("xl/sharedStrings.xml", b"<sst><si><t>flat</t></si></sst>")
            .finish();
        let (text, _) = extract_office(&container, "xlsx", 64).unwrap();
        assert_eq!(text, "flat ");
    }

    #[test]
    fn workbook_sheet_ids_reject_empty_ids_and_flag_over_cap() {
        assert_eq!(
            workbook_sheet_ids("<workbook><sheets><sheet r:id=\"\"/></sheets></workbook>"),
            None
        );
        let mut xml = String::from("<workbook><sheets>");
        for id in 0..=MAX_SHEETS {
            xml.push_str(&format!("<sheet r:id=\"rId{id}\"/>"));
        }
        xml.push_str("</sheets></workbook>");
        let (ids, over_cap) = workbook_sheet_ids(&xml).expect("manifest parses");
        assert_eq!(ids.len(), MAX_SHEETS);
        assert!(over_cap);
    }

    #[test]
    fn worksheet_relationship_targets_bound_and_skip_incomplete_rows() {
        let mut xml = String::from("<Relationships>");
        for id in 0..=MAX_RELATIONSHIPS {
            xml.push_str(&format!(
                "<Relationship Id=\"rId{id}\" Type=\"{XLSX_WORKSHEET_REL}\" \
                 Target=\"worksheets/s{id}.xml\"/>"
            ));
        }
        xml.push_str("</Relationships>");
        let targets = worksheet_relationship_targets(&xml);
        assert_eq!(targets.len(), MAX_RELATIONSHIPS);
        assert!(!targets.contains_key(&format!("rId{MAX_RELATIONSHIPS}")));

        let incomplete = "<Relationships>\
            <Relationship Type=\".../worksheet\"/>\
            <Relationship Id=\"rId2\" Target=\"worksheets/a.xml\" Foo=\"bar\"/>\
            </Relationship>\
            </Relationships>";
        assert!(worksheet_relationship_targets(incomplete).is_empty());
    }

    #[test]
    fn shared_strings_nested_si_entries_track_depth() {
        let xml = "<sst><si><t>outer</t><si><t>inner</t></si></si>\
                   <si><t>next</t></si></sst>";
        let (table, capped) = shared_strings(xml).expect("table parses");
        assert!(!capped);
        assert_eq!(table, vec!["outerinner".to_owned(), "next".to_owned()]);
    }

    #[test]
    fn shared_string_text_handles_comments_declarations_and_empty_tags() {
        let (text, capped) =
            shared_string_text("<!-- plain --><t>a</t><?pi?><t>b</t><!DOCTYPE x><t>c</t></>");
        assert_eq!(text, "abc");
        assert!(!capped);

        let (_, capped) = shared_string_text("<!-- open <t>d</t>");
        assert!(capped);

        let (_, capped) = shared_string_text("<t>tail</");
        assert!(capped);
    }

    /// An unterminated `<si>` cannot be addressed by index: rejecting the
    /// table makes the lane fall back to the flat pass instead of shifting
    /// every later shared-string index.
    #[test]
    fn shared_strings_unterminated_entry_is_rejected() {
        assert!(shared_strings("<sst><si><t>abc</sst>").is_none());
        assert!(shared_strings("<sst><si><t>abc").is_none());
    }

    /// A self-closing `<rPh/>` phonetic block must not open a depth level,
    /// otherwise later visible text would be suppressed.
    #[test]
    fn shared_string_text_self_closing_phonetic_block_is_ignored() {
        let (text, capped) = shared_string_text("<rPh/><t>x</t><rPh><t>r</t></rPh>");
        assert_eq!(text, "x");
        assert!(!capped);
    }

    #[test]
    fn sheet_cells_stop_at_the_cell_cap() {
        let mut sheet = String::from("<worksheet><sheetData><row>");
        sheet.push_str(&"<c/>".repeat(MAX_SHEET_CELLS + 1));
        sheet.push_str("</row></sheetData></worksheet>");
        let container =
            xlsx_container(&[("rId1", "xl/worksheets/sheet1.xml", false, &sheet)], None);
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert!(truncated);
        assert!(sections[0].text.is_empty());
    }

    /// A stray `</c>` with no open cell is malformed but harmless: it must
    /// not emit text and must not corrupt the following cell.
    #[test]
    fn sheet_cells_ignore_stray_closing_cell_tags() {
        let mut out = String::new();
        let mut first_cell: Option<String> = None;
        let capped = scan_sheet_cells(
            "</c><c t=\"inlineStr\"><is><t>a</t></is></c>",
            &[],
            64,
            &mut out,
            &mut first_cell,
        );
        assert!(!capped);
        assert_eq!(out, "a");
    }

    /// The character budget can be spent exactly by a sheet that is not cut;
    /// later sheets keep no slot and the workbook reports truncation.
    #[test]
    fn xlsx_budget_exhausted_between_sheets_reports_truncation() {
        let first = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>abcdef</t></is></c></row></sheetData></worksheet>"
        );
        let second = concat!(
            "<worksheet><sheetData><row><c t=\"inlineStr\">",
            "<is><t>later</t></is></c></row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[
                ("rId1", "xl/worksheets/sheet1.xml", false, first),
                ("rId2", "xl/worksheets/sheet2.xml", false, second),
            ],
            None,
        );
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 6).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].text, "abcdef");
    }

    /// An oversized manifest part is unverifiable; the flat shared-string lane
    /// still yields honest text recall.
    #[test]
    fn xlsx_oversized_workbook_manifest_falls_back_to_flat_lane() {
        let mut workbook = String::from("<workbook><sheets>");
        workbook.push_str(&" ".repeat(WORKBOOK_PART_CAP as usize + 1));
        workbook.push_str("</sheets></workbook>");
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"worksheets/sheet1.xml\"/></Relationships>"
        );
        let container = ZipWriter::new()
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated("xl/sharedStrings.xml", b"<sst><si><t>flat</t></si></sst>")
            .finish();
        let (text, _) = extract_office(&container, "xlsx", 64).unwrap();
        assert_eq!(text, "flat ");
    }

    #[test]
    fn xlsx_unclosed_sheet_manifest_falls_back_to_flat_lane() {
        let workbook = "<workbook><sheets><sheet name=\"s\" sheetId=\"1\" r:id=\"rId1\"/>";
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"worksheets/sheet1.xml\"/></Relationships>"
        );
        let container = ZipWriter::new()
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated("xl/sharedStrings.xml", b"<sst><si><t>flat</t></si></sst>")
            .finish();
        let (text, _) = extract_office(&container, "xlsx", 64).unwrap();
        assert_eq!(text, "flat ");
    }

    #[test]
    fn xlsx_corrupt_workbook_member_is_corrupt_not_flat_fallback() {
        let workbook = "<workbook><sheets/></workbook>";
        let rels = "<Relationships/>";
        let mut container = ZipWriter::new()
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .finish();
        corrupt_crc_byte(&mut container);
        assert!(matches!(
            extract_office_sections(&container, "xlsx", 64),
            Err(OfficeError::Corrupt(_))
        ));
    }

    #[test]
    fn xlsx_corrupt_rels_member_is_corrupt_not_flat_fallback() {
        let workbook = "<workbook><sheets/></workbook>";
        let rels = "<Relationships/>";
        let mut container = ZipWriter::new()
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .finish();
        corrupt_crc_byte(&mut container);
        assert!(matches!(
            extract_office_sections(&container, "xlsx", 64),
            Err(OfficeError::Corrupt(_))
        ));
    }

    #[test]
    fn xlsx_corrupt_shared_strings_member_is_corrupt_not_flat_fallback() {
        let workbook = "<workbook><sheets><sheet name=\"a\" sheetId=\"1\" r:id=\"rId1\"/>\
                        </sheets></workbook>";
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"worksheets/sheet1.xml\"/></Relationships>"
        );
        let mut container = ZipWriter::new()
            .add_deflated("xl/sharedStrings.xml", b"<sst><si><t>x</t></si></sst>")
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .add_deflated("xl/worksheets/sheet1.xml", b"<worksheet/>")
            .finish();
        corrupt_crc_byte(&mut container);
        assert!(matches!(
            extract_office_sections(&container, "xlsx", 64),
            Err(OfficeError::Corrupt(_))
        ));
    }

    #[test]
    fn shared_strings_nested_si_tracks_depth() {
        let xml = "<sst><si><si><t>x</t></si></si></sst>";
        let (table, capped) = shared_strings(xml).expect("nested si parses");
        assert!(!capped);
        assert_eq!(table, vec!["x".to_owned()]);
    }
    /// A shared table past the total character budget cannot be trusted: a
    /// partial table shifts every later index, so the lane falls back.
    #[test]
    fn xlsx_shared_table_past_the_char_budget_falls_back_to_flat_lane() {
        let entry = format!("<si><t>{}</t></si>", "z".repeat(MAX_CELL_CHARS));
        let needed = MAX_SHARED_CHARS / MAX_CELL_CHARS + 1;
        let mut shared = String::from("<sst>");
        for _ in 0..needed {
            shared.push_str(&entry);
        }
        shared.push_str("</sst>");
        let sheet = concat!(
            "<worksheet><sheetData><row><c t=\"s\"><v>0</v></c>",
            "</row></sheetData></worksheet>"
        );
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, sheet)],
            Some(&shared),
        );
        let (text, truncated) = extract_office(&container, "xlsx", 32).unwrap();
        assert!(truncated);
        assert!(!text.is_empty());
    }

    #[test]
    fn xlsx_shared_table_over_the_part_cap_falls_back_to_flat_lane() {
        let huge = "x".repeat(SHARED_STRINGS_CAP as usize + 1);
        let shared = format!("<sst><si><t>{huge}</t></si></sst>");
        let container = xlsx_container(
            &[(
                "rId1",
                "xl/worksheets/sheet1.xml",
                false,
                "<worksheet><sheetData/></worksheet>",
            )],
            Some(&shared),
        );
        let (sections, _) = extract_office_sections(&container, "xlsx", 64).unwrap();
        assert_eq!(sections.len(), 1);
        assert!(sections[0].section.is_empty());
        assert!(sections[0].text.starts_with('x'));
    }

    #[test]
    fn xlsx_worksheet_part_budget_stops_before_the_next_sheet() {
        // First sheet uses exactly the whole workbook part budget without
        // being cut: the next sheet then starts with zero budget left.
        let head = "<worksheet><sheetData><row><c t=\"inlineStr\"><is><t>a</t></is></c>\
                    </row></sheetData>";
        let tail = "</worksheet>";
        let pad_len = WORKSHEET_BYTES_BUDGET as usize - head.len() - tail.len();
        let first = format!("{head}{}{tail}", " ".repeat(pad_len));
        let second = "<worksheet><sheetData><row><c t=\"inlineStr\"><is><t>b</t></is></c>\
                      </row></sheetData></worksheet>";
        let container = xlsx_container(
            &[
                ("rId1", "xl/worksheets/sheet1.xml", false, &first),
                ("rId2", "xl/worksheets/sheet2.xml", false, second),
            ],
            None,
        );
        let (sections, truncated) = extract_office_sections(&container, "xlsx", 1 << 20).unwrap();
        assert!(truncated);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].text, "a");
    }

    #[test]
    fn xlsx_truncated_container_is_corrupt() {
        let container = xlsx_container(
            &[("rId1", "xl/worksheets/sheet1.xml", false, "<worksheet/>")],
            None,
        );
        let cut = &container[..container.len() - 10];
        assert!(matches!(
            extract_office_sections(cut, "xlsx", 64),
            Err(OfficeError::Corrupt(_))
        ));
    }

    /// A corrupt worksheet member is a hard error, never a silent fall back to
    /// the flat lane (which would hide the damage).
    #[test]
    fn xlsx_corrupt_worksheet_member_is_corrupt_not_flat_fallback() {
        let workbook = "<workbook><sheets><sheet name=\"s\" sheetId=\"1\" \
                        r:id=\"rId1\"/></sheets></workbook>";
        let rels = format!(
            "<Relationships><Relationship Id=\"rId1\" Type=\"{XLSX_WORKSHEET_REL}\" \
             Target=\"worksheets/sheet1.xml\"/></Relationships>"
        );
        let mut container = ZipWriter::new()
            .add_deflated(
                "xl/worksheets/sheet1.xml",
                b"<worksheet><sheetData/></worksheet>",
            )
            .add_deflated("xl/workbook.xml", workbook.as_bytes())
            .add_deflated("xl/_rels/workbook.xml.rels", rels.as_bytes())
            .finish();
        corrupt_crc_byte(&mut container);
        assert!(matches!(
            extract_office_sections(&container, "xlsx", 64),
            Err(OfficeError::Corrupt(_))
        ));
    }
}
