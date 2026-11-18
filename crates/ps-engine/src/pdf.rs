//! Born-digital PDF text extraction.
//!
//! The authority doc §68 Batch 1D requires born-digital PDF text. This lane
//! intentionally treats an unreadable, encrypted, or image-only PDF as a
//! degraded extraction: callers keep object metadata and never fail ingest.

use std::collections::HashSet;
use std::fmt;

use lopdf::{DecompressError, Dictionary, Document, Error, LoadOptions, Object, ObjectId, Stream};
use thiserror::Error;

/// A PDF can legally have more pages than a local search index wants to pay
/// for per file. The per-page work is still bounded, but the page walk itself
/// must not be unbounded either.
pub const PDF_MAX_PAGES: usize = 512;

/// Max raw bytes pulled for one page's DCTDecode (JPEG) image stream. Real
/// scans run ~1-5 MiB; this refuses absurd embedded bitmaps WITHOUT failing
/// the document — that page simply degrades to `None` (doc §28 Tier 0).
pub const PDF_IMAGE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Form XObject look-through depth when hunting the page scan (scanner PDFs
/// commonly nest the scan under one Form). Bounded so pathological nesting
/// cannot recurse away.
const PDF_XOBJECT_FORM_DEPTH: usize = 3;

/// Font `/ToUnicode` CMaps are a few KiB even for large CJK fonts, so this
/// repair pass caps one decompressed stream and the total bytes it will
/// decompress for a whole document. A stream that exceeds either bound is left
/// untouched and degrades exactly like the unpatched code.
const PDF_TO_UNICODE_BUDGET: usize = 4 * 1024 * 1024;
const PDF_TO_UNICODE_TOTAL_BUDGET: usize = 32 * 1024 * 1024;

/// Hard cap on how many distinct `/ToUnicode` streams one document may pull
/// into the repair pass. A document with more fonts still extracts text; the
/// surplus keeps the stock lopdf behaviour.
const PDF_TO_UNICODE_MAX_STREAMS: usize = 4096;

const CMAP_NAME_TAG: &[u8] = b"/CMapName";
const CMAP_NAME_DEF: &[u8] = b"def";

#[derive(Debug, Error)]
pub enum PdfError {
    #[error("pdf parse: {0}")]
    Parse(String),
    #[error("pdf extraction limit reached")]
    Limit,
}

impl fmt::Display for ExtractionOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} bytes, pages={parsed}/{total}",
            self.text.len(),
            parsed = self.pages_parsed,
            total = self.pages_total
        )
    }
}

/// Text plus the page budget that actually produced it. `truncated` means the
/// caller's byte budget stopped extraction, not merely a page cap.
#[derive(Debug)]
pub struct ExtractionOutcome {
    pub text: String,
    pub pages_parsed: usize,
    pub pages_total: usize,
    pub truncated: bool,
    /// Byte offset (char-boundary safe, inside `text`) where each parsed
    /// page's text starts, in PDF page order (1-based page N starts at
    /// `page_starts[N-1]`). Pages whose text was dropped by the budget or
    /// that carried no text still occupy their slot so the caller can map
    /// a body offset back to a PDF page (doc 12.2/18.3 hit-page nav).
    pub page_starts: Vec<usize>,
}

/// Extracts at most `budget` UTF-8 bytes from an already input-capped PDF
/// image. Decompression is independently capped per page and by the hard page
/// count, so neither one page nor a long document can inflate without bound.
pub fn extract_pdf_text(bytes: &[u8], budget: usize) -> Result<ExtractionOutcome, PdfError> {
    if budget == 0 {
        return Err(PdfError::Limit);
    }
    if !looks_like_pdf(bytes) {
        return Err(PdfError::Parse("missing %PDF header".into()));
    }
    let mut document = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            max_decompressed_size: Some(PDF_PAGE_CONTENT_BUDGET),
            ..Default::default()
        },
    )
    .map_err(|e| PdfError::Parse(e.to_string()))?;
    if document.is_encrypted() {
        return Err(PdfError::Parse("encrypted".into()));
    }
    repair_to_unicode_cmaps(&mut document);
    let pages = document.get_pages();
    let pages_total = pages.len();
    let page_numbers: Vec<u32> = pages
        .keys()
        .take(PDF_MAX_PAGES)
        .copied()
        .collect::<Vec<_>>();
    drop(pages);

    let mut text = String::with_capacity(budget.min(8 * 1024));
    let mut remaining = budget;
    let mut truncated = page_numbers.len() < pages_total;
    let mut pages_parsed = 0usize;
    let mut page_starts: Vec<usize> = Vec::with_capacity(page_numbers.len());

    for page_number in page_numbers {
        let page_text =
            match document.extract_text_with_limit(&[page_number], PDF_PAGE_CONTENT_BUDGET) {
                Ok(page_text) => page_text,
                Err(Error::Decompress(DecompressError::MemoryLimitExceeded { .. })) => {
                    truncated = true;
                    break;
                }
                Err(error) => return Err(PdfError::Parse(error.to_string())),
            };
        let page_text = clean_pdf_text(&page_text);
        let take = bounded_char_prefix(&page_text, remaining);
        let produced_more_than_budget = take.len() < page_text.len();
        page_starts.push(text.len());
        text.push_str(take);
        pages_parsed += 1;
        remaining = remaining.saturating_sub(take.len());
        if produced_more_than_budget || remaining == 0 {
            truncated = true;
            break;
        }
        if !page_text.is_empty() {
            text.push('\n');
            remaining = remaining.saturating_sub(1);
        }
    }

    Ok(ExtractionOutcome {
        text: text.trim_end().to_owned(),
        pages_parsed,
        pages_total,
        truncated,
        page_starts,
    })
}

const PDF_PAGE_CONTENT_BUDGET: usize = 262_144;

fn looks_like_pdf(bytes: &[u8]) -> bool {
    bytes.len() >= 5 && bytes[..5] == *b"%PDF-"
}

fn clean_pdf_text(input: &str) -> String {
    input
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

fn bounded_char_prefix(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Some PDF writers emit `/CMapName Foo-cmap def` without the `/` that the PDF
/// name grammar requires, and lopdf's strict CMap parser rejects the whole
/// ToUnicode stream. Text extraction then falls back to `StandardEncoding`, so
/// two-byte Identity-H codes are decoded as single bytes and the page text
/// comes out as shifted garbage (KI-2026-11-18-05).
///
/// This pass rewrites only that one token in font `/ToUnicode` streams before
/// extraction. It never fails the document: anything it cannot safely patch is
/// left as-is, and both the stream count and the decompressed bytes it looks at
/// are bounded.
fn repair_to_unicode_cmaps(document: &mut Document) {
    let mut referenced: Vec<ObjectId> = Vec::new();
    let mut inline: Vec<ObjectId> = Vec::new();
    let mut seen: HashSet<ObjectId> = HashSet::new();

    for (id, object) in document.objects.iter() {
        let Some(dict) = font_dictionary(object) else {
            continue;
        };
        let Ok(to_unicode) = dict.get(b"ToUnicode") else {
            continue;
        };
        match to_unicode {
            Object::Reference(target) if referenced.len() < PDF_TO_UNICODE_MAX_STREAMS => {
                if seen.insert(*target) {
                    referenced.push(*target);
                }
            }
            Object::Stream(_) if inline.len() < PDF_TO_UNICODE_MAX_STREAMS => inline.push(*id),
            _ => {}
        }
    }

    let mut remaining = PDF_TO_UNICODE_TOTAL_BUDGET;
    for id in referenced {
        if remaining == 0 {
            break;
        }
        if let Ok(Object::Stream(stream)) = document.get_object_mut(id) {
            remaining = remaining.saturating_sub(repair_cmap_stream(stream, remaining));
        }
    }
    for id in inline {
        if remaining == 0 {
            break;
        }
        let Ok(object) = document.get_object_mut(id) else {
            continue;
        };
        let dict = match object {
            Object::Dictionary(dict) => dict,
            Object::Stream(container) => &mut container.dict,
            _ => continue,
        };
        if let Ok(Object::Stream(stream)) = dict.get_mut(b"ToUnicode") {
            remaining = remaining.saturating_sub(repair_cmap_stream(stream, remaining));
        }
    }
}

/// The font-dictionary view of `object`, limited to subtypes that legally carry
/// a `/ToUnicode` entry. Anything else (images, pages, embedded files) is left
/// alone so the repair pass cannot wander into unrelated streams.
fn font_dictionary(object: &Object) -> Option<&Dictionary> {
    let dict = match object {
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &stream.dict,
        _ => return None,
    };
    let Object::Name(subtype) = dict.get(b"Subtype").ok()? else {
        return None;
    };
    match subtype.as_slice() {
        b"Type0" | b"Type1" | b"TrueType" | b"MMType1" | b"Type3" => Some(dict),
        _ => None,
    }
}

/// Patches one CMap stream in place and returns the number of content bytes
/// charged against the document-wide budget.
fn repair_cmap_stream(stream: &mut Stream, budget: usize) -> usize {
    if budget == 0 {
        return 0;
    }
    if stream.dict.get(b"Filter").is_err() {
        let examined = stream.content.len();
        if examined > budget {
            return budget;
        }
        if let Some(patched) = patch_unprefixed_cmap_name(&stream.content) {
            stream.set_plain_content(patched);
        }
        return examined;
    }
    let limit = budget.min(PDF_TO_UNICODE_BUDGET);
    let Ok(content) = stream.get_plain_content_with_limit(limit) else {
        return limit;
    };
    let examined = content.len();
    if let Some(patched) = patch_unprefixed_cmap_name(&content) {
        stream.set_plain_content(patched);
    }
    examined
}

/// Inserts the missing `/` in `/CMapName <bare-name> def`. Returns `None` when
/// the content needs no change, so callers can skip a rewrite entirely.
fn patch_unprefixed_cmap_name(input: &[u8]) -> Option<Vec<u8>> {
    let mut insertions: Vec<usize> = Vec::new();
    let mut search_from = 0usize;
    while let Some(offset) = find_subslice(&input[search_from..], CMAP_NAME_TAG) {
        let after_tag = search_from + offset + CMAP_NAME_TAG.len();
        search_from = after_tag;

        let Some(&separator) = input.get(after_tag) else {
            break;
        };
        if !is_pdf_whitespace(separator) {
            continue;
        }
        let mut value_start = after_tag;
        while matches!(input.get(value_start), Some(&byte) if is_pdf_whitespace(byte)) {
            value_start += 1;
        }
        let Some(&first) = input.get(value_start) else {
            break;
        };
        if first == b'/' || !is_pdf_name_byte(first) {
            continue;
        }
        let mut name_end = value_start;
        while matches!(input.get(name_end), Some(&byte) if is_pdf_name_byte(byte)) {
            name_end += 1;
        }
        let mut def_cursor = name_end;
        while matches!(input.get(def_cursor), Some(&byte) if is_pdf_whitespace(byte)) {
            def_cursor += 1;
        }
        if !input[def_cursor..].starts_with(CMAP_NAME_DEF) {
            continue;
        }
        let after_def = def_cursor + CMAP_NAME_DEF.len();
        if matches!(input.get(after_def), Some(&byte) if is_pdf_name_byte(byte)) {
            continue;
        }
        insertions.push(value_start);
        search_from = name_end;
    }
    if insertions.is_empty() {
        return None;
    }
    let mut patched = Vec::with_capacity(input.len() + insertions.len());
    let mut previous = 0usize;
    for position in insertions {
        patched.extend_from_slice(&input[previous..position]);
        patched.push(b'/');
        previous = position;
    }
    patched.extend_from_slice(&input[previous..]);
    Some(patched)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn is_pdf_whitespace(byte: u8) -> bool {
    matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn is_pdf_name_byte(byte: u8) -> bool {
    matches!(byte, 0x21..=0x7E)
        && !matches!(
            byte,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

/// Per page (document order), the first DCTDecode (JPEG) image found in the
/// page's XObject resources, with one depth-bounded Form nesting level and a
/// visited set against cycles (doc §28 Tier 0 scanned-PDF OCR).
///
/// The returned bytes are the RAW stream content, which for `/DCTDecode` IS a
/// standalone JPEG — no decode is needed at extraction time; the caller
/// decodes it with the same `image` path the photo lane uses. Pages without a
/// JPEG-scan (born-digital pages) and pages whose single embedded bitmap
/// exceeds `max_image_bytes` yield `None`; whole-document problems (not a
/// PDF, encrypted, unparseable, zero bounds) are `Err`, matching
/// [`extract_pdf_text`]'s philosophy so callers keep metadata and never fail
/// ingest.
pub fn extract_page_jpegs(
    bytes: &[u8],
    max_pages: usize,
    max_image_bytes: usize,
) -> Result<Vec<Option<Vec<u8>>>, PdfError> {
    if max_pages == 0 || max_image_bytes == 0 {
        return Err(PdfError::Limit);
    }
    if !looks_like_pdf(bytes) {
        return Err(PdfError::Parse("missing %PDF header".into()));
    }
    let document = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            max_decompressed_size: Some(PDF_PAGE_CONTENT_BUDGET),
            ..Default::default()
        },
    )
    .map_err(|e| PdfError::Parse(e.to_string()))?;
    if document.is_encrypted() {
        return Err(PdfError::Parse("encrypted".into()));
    }
    let pages = document.get_pages();
    let page_ids: Vec<ObjectId> = pages.values().take(max_pages).copied().collect();
    drop(pages);

    Ok(page_ids
        .iter()
        .map(|page_id| page_first_jpeg(&document, *page_id, max_image_bytes))
        .collect())
}

/// First DCTDecode image reachable from a page's resources; `None` when the
/// page is born-digital, malformed, or its scan exceeds the byte budget.
fn page_first_jpeg(
    document: &Document,
    page_id: ObjectId,
    max_image_bytes: usize,
) -> Option<Vec<u8>> {
    let mut visited: HashSet<ObjectId> = HashSet::new();
    let page = document.get_dictionary(page_id).ok()?;
    let mut xobjects: Vec<&Object> = Vec::new();
    // page's own inline resources
    if let Ok(resources) = page.get(b"Resources") {
        match resources {
            Object::Dictionary(res) => collect_xobject_entries(res, &mut xobjects),
            Object::Reference(rid) => {
                if let Ok(res) = document.get_dictionary(*rid) {
                    collect_xobject_entries(res, &mut xobjects);
                }
            }
            _ => {}
        }
    }
    // inherited resources up the parent chain (lopdf resolves the refs)
    if let Ok((_, resource_ids)) = document.get_page_resources(page_id) {
        for rid in resource_ids {
            if let Ok(res) = document.get_dictionary(rid) {
                collect_xobject_entries(res, &mut xobjects);
            }
        }
    }
    for xo in xobjects {
        if let Some(jpeg) = scan_xobject_jpeg(
            document,
            xo,
            max_image_bytes,
            PDF_XOBJECT_FORM_DEPTH,
            &mut visited,
        ) {
            return Some(jpeg);
        }
    }
    None
}

/// Push a resources dictionary's `/XObject` entry values (reference, inline
/// dict, or inline stream) onto `out`.
fn collect_xobject_entries<'a>(resources: &'a Dictionary, out: &mut Vec<&'a Object>) {
    if let Ok(xobjects) = resources.get(b"XObject").and_then(Object::as_dict) {
        out.extend(xobjects.iter().map(|(_, value)| value));
    }
}

/// One XObject entry (possibly a reference) → the first DCTDecode image it
/// yields, descending through at most one Form nesting level per recursion.
fn scan_xobject_jpeg(
    document: &Document,
    xobject: &Object,
    max_image_bytes: usize,
    depth: usize,
    visited: &mut HashSet<ObjectId>,
) -> Option<Vec<u8>> {
    if depth == 0 {
        return None;
    }
    let obj = match xobject {
        Object::Reference(id) => {
            if !visited.insert(*id) {
                return None;
            }
            document.get_object(*id).ok()?
        }
        inline => inline,
    };
    match obj {
        Object::Stream(stream) => {
            if is_dct_decode_image(&stream.dict) {
                return (stream.content.len() <= max_image_bytes).then(|| stream.content.clone());
            }
            if is_form(&stream.dict) {
                return scan_form(document, &stream.dict, max_image_bytes, depth, visited);
            }
            None
        }
        Object::Dictionary(dict) => {
            if is_form(dict) {
                scan_form(document, dict, max_image_bytes, depth, visited)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Descend one Form XObject's own resources for a DCTDecode image.
fn scan_form(
    document: &Document,
    form: &Dictionary,
    max_image_bytes: usize,
    depth: usize,
    visited: &mut HashSet<ObjectId>,
) -> Option<Vec<u8>> {
    let mut xobjects: Vec<&Object> = Vec::new();
    if let Ok(resources) = form.get(b"Resources") {
        match resources {
            Object::Dictionary(res) => collect_xobject_entries(res, &mut xobjects),
            Object::Reference(rid) => {
                if let Ok(res) = document.get_dictionary(*rid) {
                    collect_xobject_entries(res, &mut xobjects);
                }
            }
            _ => {}
        }
    }
    for xo in xobjects {
        if let Some(jpeg) = scan_xobject_jpeg(document, xo, max_image_bytes, depth - 1, visited) {
            return Some(jpeg);
        }
    }
    None
}

/// `/Subtype /Image` AND a filter list containing `/DCTDecode`.
fn is_dct_decode_image(dict: &Dictionary) -> bool {
    subtype_is(dict, b"Image")
        && dict
            .get(b"Filter")
            .map(filter_has_dct_decode)
            .unwrap_or(false)
}

fn subtype_is(dict: &Dictionary, want: &[u8]) -> bool {
    dict.get(b"Subtype")
        .and_then(Object::as_name)
        .map(|name| name == want)
        .unwrap_or(false)
}

fn filter_has_dct_decode(filter: &Object) -> bool {
    match filter {
        Object::Name(name) => name == b"DCTDecode",
        Object::Array(filters) => filters
            .iter()
            .any(|f| matches!(f, Object::Name(n) if n == b"DCTDecode")),
        _ => false,
    }
}

fn is_form(dict: &Dictionary) -> bool {
    subtype_is(dict, b"Form")
}

/// Test-only born-digital PDF generator. It is `pub(crate)` rather than a
/// binary fixture so corrupt/long/pathological PDFs can be generated from the
/// same spec-correct skeleton.
#[cfg(test)]
pub(crate) fn test_minimal_pdf(body: &str) -> Vec<u8> {
    test_pdf_pages(&[body])
}

#[cfg(test)]
fn test_pdf_raw_content(content: &str) -> Vec<u8> {
    let objects = [
        b"1 0 obj\n<< /Type /Pages /Count 1 /Kids [2 0 R] >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /Font << /F1 3 0 R >> >> /MediaBox [0 0 612 792] /Contents 4 0 R >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
        format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n",
            content.len()
        )
        .into_bytes(),
        b"5 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n".to_vec(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0usize; objects.len() + 1];
    for (index, object) in objects.iter().enumerate() {
        offsets[index + 1] = out.len();
        out.extend_from_slice(object);
    }
    let xref_start = out.len();
    out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for offset in &offsets[1..] {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size 6 /Root 5 0 R >>\nstartxref\n{xref_start}\n%%EOF").as_bytes(),
    );
    out
}

#[cfg(test)]
pub(crate) fn test_pdf_pages(bodies: &[&str]) -> Vec<u8> {
    let page_count = bodies.len();
    let first_page_id = 3;
    let font_id = 2 + 2 * page_count + 1;
    let kids = (0..page_count)
        .map(|index| format!("{} 0 R", first_page_id + index))
        .collect::<Vec<_>>()
        .join(" ");
    let max_id = font_id;
    let mut objects = vec![String::new(); max_id + 1];
    objects[1] =
        format!("1 0 obj\n<< /Type /Pages /Count {page_count} /Kids [{kids}] >>\nendobj\n");
    objects[2] = "2 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n".to_owned();
    for (index, body) in bodies.iter().enumerate() {
        let page_id = first_page_id + index;
        let content_id = first_page_id + page_count + index;
        objects[page_id] = format!(
            "{page_id} 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /Font << /F1 {font_id} 0 R >> >> /MediaBox [0 0 612 792] /Contents {content_id} 0 R >>\nendobj\n"
        );
        let stream = format!(
            "BT /F1 12 Tf 72 720 Td ({}) Tj ET",
            body.replace('\\', r"\\")
                .replace('(', r"\(")
                .replace(')', r"\)")
        );
        objects[content_id] = format!(
            "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
            stream.len()
        );
    }
    objects[font_id] = format!(
        "{font_id} 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n"
    );

    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0usize; max_id + 1];
    for id in 1..=max_id {
        offsets[id] = out.len();
        out.extend_from_slice(objects[id].as_bytes());
    }
    let xref_start = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", max_id + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets[1..] {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 2 0 R >>\nstartxref\n{xref_start}\n%%EOF",
            max_id + 1
        )
        .as_bytes(),
    );
    out
}

/// Test-only scanned-PDF page spec: one JPEG directly under the page's
/// XObject resources, one nested under a Form XObject, or no image.
#[cfg(test)]
pub(crate) enum ScanPageSpec<'a> {
    Jpeg(&'a [u8]),
    JpegInForm(&'a [u8]),
    NoImage,
}

/// Test-only scanned-PDF generator (image pages only, no text layer), mirroring
/// `test_pdf_pages`' object/xref skeleton but writing RAW stream bytes so a
/// binary JPEG round-trips byte-exactly.
#[cfg(test)]
pub(crate) fn test_scanned_pdf(pages: &[ScanPageSpec<'_>]) -> Vec<u8> {
    let n = pages.len();
    let uses_form = pages
        .iter()
        .any(|s| matches!(s, ScanPageSpec::JpegInForm(_)));
    let image_base = 3 + n;
    let form_base = image_base + n;
    let max_id = if uses_form {
        form_base + n - 1
    } else {
        image_base + n - 1
    };
    let mut objects: Vec<Vec<u8>> = vec![Vec::new(); max_id + 1];
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i)).collect();
    objects[1] = format!(
        "1 0 obj\n<< /Type /Pages /Count {n} /Kids [{}] >>\nendobj\n",
        kids.join(" ")
    )
    .into_bytes();
    objects[2] = b"2 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n".to_vec();
    for (i, spec) in pages.iter().enumerate() {
        let page_id = 3 + i;
        let image_id = image_base + i;
        let form_id = form_base + i;
        let image_object = |jpeg: &[u8]| -> Vec<u8> {
            let mut o = format!(
                "{image_id} 0 obj\n<< /Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
                jpeg.len()
            ).into_bytes();
            o.extend_from_slice(jpeg);
            o.extend_from_slice(b"\nendstream\nendobj\n");
            o
        };
        // Every id in 1..=max_id must hold a real object or the xref
        // offsets go stale, so each page mints its full object set.
        let empty_form = || {
            format!(
                "{form_id} 0 obj\n<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 16 16] /Length 0 >>\nstream\n\nendstream\nendobj\n"
            )
            .into_bytes()
        };
        match spec {
            ScanPageSpec::Jpeg(jpeg) => {
                objects[page_id] = format!(
                    "{page_id} 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /XObject << /Im0 {image_id} 0 R >> >> /MediaBox [0 0 612 792] >>\nendobj\n"
                ).into_bytes();
                objects[image_id] = image_object(jpeg);
                if uses_form {
                    objects[form_id] = empty_form();
                }
            }
            ScanPageSpec::JpegInForm(jpeg) => {
                objects[page_id] = format!(
                    "{page_id} 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /XObject << /Fm0 {form_id} 0 R >> >> /MediaBox [0 0 612 792] >>\nendobj\n"
                ).into_bytes();
                objects[image_id] = image_object(jpeg);
                objects[form_id] = format!(
                    "{form_id} 0 obj\n<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 16 16] /Resources << /XObject << /Im0 {image_id} 0 R >> >> /Length 0 >>\nstream\n\nendstream\nendobj\n"
                ).into_bytes();
            }
            ScanPageSpec::NoImage => {
                objects[page_id] = format!(
                    "{page_id} 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << >> /MediaBox [0 0 612 792] >>\nendobj\n"
                ).into_bytes();
                objects[image_id] =
                    format!("{image_id} 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n")
                        .into_bytes();
                if uses_form {
                    objects[form_id] = empty_form();
                }
            }
        }
    }

    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0usize; max_id + 1];
    for id in 1..=max_id {
        offsets[id] = out.len();
        out.extend_from_slice(&objects[id]);
    }
    let xref_start = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", max_id + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets[1..] {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 2 0 R >>\nstartxref\n{xref_start}\n%%EOF",
            max_id + 1
        )
        .as_bytes(),
    );
    out
}

/// Test-only tiny real JPEG, encoded with the same `image` crate the OCR lane
/// decodes with (no fake bytes: extraction must round-trip a real JPEG).
#[cfg(test)]
pub(crate) fn test_jpeg_bytes(seed: u8) -> Vec<u8> {
    let mut img = image::RgbImage::new(16, 16);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = image::Rgb([seed, x as u8, y as u8]);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut out)
        .encode_image(&img)
        .expect("jpeg encode");
    out
}

/// Test-only solid JPEG whose side is the smallest one strictly above
/// `PHOTO_DECODE_MAX_PIXELS` (4899x4899 = 24,000,201 px at the 24MP cap),
/// with a tiny byte footprint: a solid q30 frame compresses to a few KB, so
/// the over-pixel degradation branch stays reachable without a big fixture.
/// The side is derived from the constant so a cap change cannot silently
/// make this fixture decodable and the assertion vacuous.
#[cfg(test)]
pub(crate) fn test_big_jpeg() -> Vec<u8> {
    let cap = ps_media::photo::PHOTO_DECODE_MAX_PIXELS;
    let mut side = 1u32;
    while u64::from(side) * u64::from(side) <= cap {
        side += 1;
    }
    assert!(u64::from(side) * u64::from(side) > cap);
    assert!(
        side <= ps_media::photo::PHOTO_DECODE_MAX_AXIS,
        "fixture must trip the pixel cap, not the axis cap"
    );
    let mut img = image::RgbImage::new(side, side);
    for pixel in img.pixels_mut() {
        *pixel = image::Rgb([255, 255, 255]);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 30)
        .encode_image(&img)
        .expect("jpeg encode");
    out
}

/// Test-only object/xref assembler: given objects indexed by id (index 0
/// unused), emit a valid linearized single-section PDF with a correct xref
/// table. Lets tests hand-build pathological XObject graphs without a binary
/// fixture.
#[cfg(test)]
fn assemble_pdf(objects: Vec<Vec<u8>>) -> Vec<u8> {
    let n = objects.len();
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0usize; n];
    for id in 1..n {
        offsets[id] = out.len();
        out.extend_from_slice(&objects[id]);
    }
    let xref_start = out.len();
    out.extend_from_slice(format!("xref\n0 {n}\n").as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets[1..] {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {n} /Root 2 0 R >>\nstartxref\n{xref_start}\n%%EOF").as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_pdf_before_lopdf() {
        let err = extract_pdf_text(b"not a pdf", 1024).expect_err("not pdf");
        assert!(matches!(err, PdfError::Parse(_)));
    }

    #[test]
    fn zero_budget_is_a_limit_error() {
        let err = extract_pdf_text(b"%PDF-1.7", 0).expect_err("zero budget");
        assert!(matches!(err, PdfError::Limit));
    }

    #[test]
    fn encrypted_or_unparseable_pdf_degrades_to_error() {
        // lopdf parses an incomplete document as zero pages rather than
        // treating a short valid header as corruption; an encrypted test
        // fixture belongs in the fuzz corpus, so this assertion pins the
        // public failure mode without carrying a binary fixture.
        let err = extract_pdf_text(b"%PDF-1.4\r\n%%EOF", 1024).expect_err("missing xref");
        assert!(matches!(err, PdfError::Parse(_)));
    }

    #[test]
    fn outcome_display_reports_page_budget() {
        let out = ExtractionOutcome {
            text: "abc".to_owned(),
            pages_parsed: 2,
            pages_total: 3,
            truncated: true,
            page_starts: vec![0],
        };
        assert_eq!(out.to_string(), "3 bytes, pages=2/3");
    }

    #[test]
    fn encrypted_pdf_degrades_to_parse_error() {
        let objects = [
            b"1 0 obj\n<< /Type /Pages /Count 1 /Kids [2 0 R] >>\nendobj\n".to_vec(),
            b"2 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /Font << /F1 3 0 R >> >> /MediaBox [0 0 612 792] /Contents 4 0 R >>\nendobj\n".to_vec(),
            b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
            b"4 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n".to_vec(),
            b"5 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n".to_vec(),
            b"6 0 obj\n<< /Filter /Standard /V 1 /R 2 /O (\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000) /U (\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000) /P -1 >>\nendobj\n".to_vec(),
        ];
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![0usize; objects.len() + 1];
        for (index, object) in objects.iter().enumerate() {
            offsets[index + 1] = bytes.len();
            bytes.extend_from_slice(object);
        }
        let xref_start = bytes.len();
        bytes.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for offset in &offsets[1..] {
            bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend_from_slice(
            format!(
                "trailer\n<< /Size 7 /Root 5 0 R /Encrypt 6 0 R >>\nstartxref\n{xref_start}\n%%EOF"
            )
            .as_bytes(),
        );
        assert!(matches!(
            extract_pdf_text(&bytes, 4096),
            Err(PdfError::Parse(message)) if message == "encrypted"
        ));
    }

    #[test]
    fn born_digital_pdf_text_lands() {
        let out =
            extract_pdf_text(&test_minimal_pdf("Hello PDF extraction"), 4096).expect("pdf parse");
        assert!(
            out.text.contains("Hello PDF extraction"),
            "unexpected text: {:?}",
            out.text
        );
        assert_eq!(out.pages_parsed, 1);
        assert_eq!(out.pages_total, 1);
        assert!(!out.truncated);
    }

    #[test]
    fn pdf_output_budget_is_bounded() {
        let out =
            extract_pdf_text(&test_minimal_pdf("Hello PDF extraction"), 12).expect("bounded parse");
        assert!(out.truncated);
        assert!(out.text.len() <= 12, "unexpected output: {:?}", out.text);
    }

    #[test]
    fn pdf_pages_are_read_in_document_order() {
        let bytes = test_pdf_pages(&["alpha", "beta"]);
        let out = extract_pdf_text(&bytes, 1024).expect("multi-page pdf");
        assert_eq!(out.pages_total, 2);
        assert_eq!(out.pages_parsed, 2);
        assert!(!out.truncated);
        assert!(
            out.text.find("alpha") < out.text.find("beta"),
            "{:?}",
            out.text
        );
        assert_eq!(out.page_starts.len(), 2, "{:?}", out.page_starts);
        assert!(
            out.page_starts[0] < out.page_starts[1],
            "{:?}",
            out.page_starts
        );
        assert_eq!(
            &out.text[out.page_starts[1]..],
            "beta",
            "page 2 offset slices page 2 text"
        );
        assert!(
            out.text[out.page_starts[0]..out.page_starts[1]].starts_with("alpha"),
            "page 1 offset slices page 1 text (trailing separator allowed)"
        );
    }

    #[test]
    fn pdf_page_cap_stops_before_unbounded_work() {
        let bodies = vec!["page"; PDF_MAX_PAGES + 1].to_vec();
        let out = extract_pdf_text(&test_pdf_pages(&bodies), 1_000_000).expect("large pdf");
        assert_eq!(out.pages_total, PDF_MAX_PAGES + 1);
        assert_eq!(out.pages_parsed, PDF_MAX_PAGES);
        assert!(out.truncated);
    }

    #[test]
    fn malformed_content_operation_returns_parse_error() {
        let bytes = test_pdf_raw_content("BT Tf ET");
        assert!(matches!(
            extract_pdf_text(&bytes, 4096),
            Err(PdfError::Parse(_))
        ));
    }

    #[test]
    fn oversized_page_content_is_truncated_not_error() {
        let body = "x".repeat(PDF_PAGE_CONTENT_BUDGET + 1);
        let out = extract_pdf_text(&test_minimal_pdf(&body), 1_048_576).expect("bounded page");
        assert!(out.text.is_empty(), "over-limit page must not return text");
        assert!(out.truncated);
    }

    #[test]
    fn clean_pdf_text_drops_line_padding() {
        assert_eq!(clean_pdf_text("  a  \n b\t\n"), "  a\n b");
    }

    #[test]
    fn char_prefix_never_splits_a_boundary() {
        assert_eq!(bounded_char_prefix("中文abc", 4), "中");
        assert_eq!(bounded_char_prefix("abc", 10), "abc");
        assert_eq!(bounded_char_prefix("abc", 0), "");
    }

    #[test]
    fn page_jpegs_extract_embedded_dct_decode_bytes_exactly() {
        let jpeg = test_jpeg_bytes(7);
        let bytes = test_scanned_pdf(&[ScanPageSpec::Jpeg(&jpeg)]);
        let pages = extract_page_jpegs(&bytes, 8, 1 << 20).expect("parse");
        assert_eq!(pages.len(), 1);
        assert_eq!(
            pages[0].as_deref(),
            Some(jpeg.as_slice()),
            "raw stream must be the JPEG"
        );
    }

    #[test]
    fn page_jpegs_preserve_page_order_and_bytes() {
        let a = test_jpeg_bytes(1);
        let b = test_jpeg_bytes(2);
        let bytes = test_scanned_pdf(&[ScanPageSpec::Jpeg(&a), ScanPageSpec::Jpeg(&b)]);
        let pages = extract_page_jpegs(&bytes, 8, 1 << 20).expect("parse");
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].as_deref(), Some(a.as_slice()));
        assert_eq!(pages[1].as_deref(), Some(b.as_slice()));
    }

    #[test]
    fn page_jpegs_find_form_nested_scan() {
        let jpeg = test_jpeg_bytes(3);
        let bytes = test_scanned_pdf(&[ScanPageSpec::JpegInForm(&jpeg)]);
        let pages = extract_page_jpegs(&bytes, 8, 1 << 20).expect("parse");
        assert_eq!(pages[0].as_deref(), Some(jpeg.as_slice()));
    }

    #[test]
    fn mixed_form_jpeg_and_noimage_pages_stay_parseable() {
        let a = test_jpeg_bytes(21);
        let b = test_jpeg_bytes(22);
        // Jpeg + NoImage pages alongside a Form page must still mint their
        // form slots (empty forms), keeping the xref offsets honest.
        let bytes = test_scanned_pdf(&[
            ScanPageSpec::JpegInForm(&a),
            ScanPageSpec::Jpeg(&b),
            ScanPageSpec::NoImage,
        ]);
        let pages = extract_page_jpegs(&bytes, 8, 1 << 20).expect("parse");
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[0].as_deref(), Some(a.as_slice()));
        assert_eq!(pages[1].as_deref(), Some(b.as_slice()));
        assert!(pages[2].is_none());
    }

    #[test]
    fn page_without_image_yields_none() {
        let bytes = test_scanned_pdf(&[ScanPageSpec::NoImage]);
        let pages = extract_page_jpegs(&bytes, 8, 1 << 20).expect("parse");
        assert_eq!(pages.len(), 1);
        assert!(pages[0].is_none());
    }

    #[test]
    fn oversized_page_image_degrades_to_none() {
        let jpeg = test_jpeg_bytes(4);
        assert!(
            jpeg.len() > 8,
            "sanity: test jpeg is bigger than the tiny cap"
        );
        let bytes = test_scanned_pdf(&[ScanPageSpec::Jpeg(&jpeg)]);
        let pages = extract_page_jpegs(&bytes, 8, 8).expect("parse");
        assert_eq!(pages[0].as_deref(), None, "over-budget page degrades");
    }

    #[test]
    fn page_jpegs_respect_max_pages_cap() {
        let a = test_jpeg_bytes(1);
        let b = test_jpeg_bytes(2);
        let bytes = test_scanned_pdf(&[ScanPageSpec::Jpeg(&a), ScanPageSpec::Jpeg(&b)]);
        let pages = extract_page_jpegs(&bytes, 1, 1 << 20).expect("parse");
        assert_eq!(pages.len(), 1, "cap must stop the page walk");
        assert_eq!(pages[0].as_deref(), Some(a.as_slice()));
    }

    #[test]
    fn page_jpegs_zero_bounds_are_limit_errors() {
        let bytes = test_scanned_pdf(&[]);
        assert!(matches!(
            extract_page_jpegs(&bytes, 0, 1 << 20),
            Err(PdfError::Limit)
        ));
        assert!(matches!(
            extract_page_jpegs(&bytes, 8, 0),
            Err(PdfError::Limit)
        ));
    }

    #[test]
    fn page_jpegs_reject_non_pdf_and_encrypted() {
        assert!(matches!(
            extract_page_jpegs(b"not a pdf", 8, 1 << 20),
            Err(PdfError::Parse(_))
        ));
        // minimal encrypted doc (same skeleton as the text-lane fixture)
        let objects = [
            b"1 0 obj\n<< /Type /Pages /Count 1 /Kids [2 0 R] >>\nendobj\n".to_vec(),
            b"2 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << >> /MediaBox [0 0 612 792] >>\nendobj\n".to_vec(),
            b"3 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n".to_vec(),
            b"4 0 obj\n<< /Filter /Standard /V 1 /R 2 /O (x) /U (x) /P -1 >>\nendobj\n".to_vec(),
        ];
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![0usize; objects.len() + 1];
        for (index, object) in objects.iter().enumerate() {
            offsets[index + 1] = bytes.len();
            bytes.extend_from_slice(object);
        }
        let xref_start = bytes.len();
        bytes.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in &offsets[1..] {
            bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend_from_slice(
            format!(
                "trailer\n<< /Size 5 /Root 3 0 R /Encrypt 4 0 R >>\nstartxref\n{xref_start}\n%%EOF"
            )
            .as_bytes(),
        );
        assert!(matches!(
            extract_page_jpegs(&bytes, 8, 1 << 20),
            Err(PdfError::Parse(message)) if message == "encrypted"
        ));
    }

    /// Hand-built hostile XObject graph: reference/inherited resources, a
    /// dictionary (non-stream) Form, array/name/number filters, a dangling
    /// reference, a missing-Subtype stream, an alien object kind, a
    /// self-referencing Form cycle and a form chain long enough to exhaust
    /// the depth budget. Every page's expected outcome pins one branch of
    /// the extraction state machine.
    #[test]
    fn page_jpegs_harden_odd_xobject_graphs() {
        let j_a = test_jpeg_bytes(11);
        let j_b = test_jpeg_bytes(12);
        let j_c = test_jpeg_bytes(13);
        let j_deep = test_jpeg_bytes(14);
        let image = |id: u32, filter: &str, bytes: &[u8]| {
            let mut o = format!(
                "{id} 0 obj\n<< /Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter {filter} /Length {} >>\nstream\n",
                bytes.len()
            )
            .into_bytes();
            o.extend_from_slice(bytes);
            o.extend_from_slice(b"\nendstream\nendobj\n");
            o
        };
        let form_stream = |id: u32, resources: &str| {
            format!(
                "{id} 0 obj\n<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 16 16] {resources} /Length 0 >>\nstream\n\nendstream\nendobj\n"
            )
            .into_bytes()
        };
        let mut objects: Vec<Vec<u8>> = vec![Vec::new(); 28];
        objects[1] = b"1 0 obj\n<< /Type /Pages /Count 8 /Kids [3 0 R 4 0 R 5 0 R 6 0 R 7 0 R 25 0 R 26 0 R 27 0 R] >>\nendobj\n".to_vec();
        objects[2] = b"2 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n".to_vec();
        // Page A: /Resources as an indirect ref; XObject = dict-Form (ref) +
        // image (ref). The dict-Form's own /Resources is the same ref, so it
        // must find the image and the revisit of the Form id must stop.
        objects[3] = b"3 0 obj\n<< /Type /Page /Parent 1 0 R /Resources 8 0 R /MediaBox [0 0 612 792] >>\nendobj\n".to_vec();
        // Page B: array filter list containing DCTDecode.
        objects[4] = b"4 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /XObject << /ImArr 11 0 R >> >> /MediaBox [0 0 612 792] >>\nendobj\n".to_vec();
        // Page C: every image form degrades (alien array, array without
        // DCTDecode, Name non-DCT, no Subtype, Number filter).
        objects[5] = b"5 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /XObject << /Alien [1 2 3] /ImFlate 12 0 R /FlateName 13 0 R /NoSub 14 0 R /Weird 15 0 R >> >> /MediaBox [0 0 612 792] >>\nendobj\n".to_vec();
        // Page D: dangling reference first, then a real image.
        objects[6] = b"6 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /XObject << /Dangling 999 0 R /ImInline 16 0 R >> >> /MediaBox [0 0 612 792] >>\nendobj\n".to_vec();
        // Page E: bad-resources Form, a depth-exhausting chain, and a
        // self-referencing Form cycle -> all degrade to None.
        objects[7] = b"7 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /XObject << /FmBad 17 0 R /FmA 18 0 R /FmCycle 19 0 R >> >> /MediaBox [0 0 612 792] >>\nendobj\n".to_vec();
        // Page F (id 25): /Resources that is neither a dict nor a reference.
        objects[25] = b"25 0 obj\n<< /Type /Page /Parent 1 0 R /Resources /Whatever /MediaBox [0 0 612 792] >>\nendobj\n".to_vec();
        // Page G (id 26): no /Resources key and a self-referencing /Parent
        // (the inherited-resource walk must abort on the cycle, not hang).
        objects[26] =
            b"26 0 obj\n<< /Type /Page /Parent 26 0 R /MediaBox [0 0 612 792] >>\nendobj\n"
                .to_vec();
        // Page H (id 27): an inline non-form Dictionary XObject, plus a Form
        // with no /Resources key.
        objects[27] = b"27 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /XObject << /NotForm <</Type /XObject /Subtype /Image /Width 1 /Height 1 /Length 0>> /FormNoRes 24 0 R >> >> /MediaBox [0 0 612 792] >>\nendobj\n".to_vec();
        // ResourcesA (referenced by page A and by the dict-Form).
        objects[8] = b"8 0 obj\n<< /XObject << /FmD 9 0 R /ImRef 10 0 R >> >>\nendobj\n".to_vec();
        // 9: dictionary Form (no stream), resources = ref 8.
        objects[9] = b"9 0 obj\n<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 16 16] /Resources 8 0 R >>\nendobj\n".to_vec();
        objects[10] = image(10, "/DCTDecode", &j_a);
        objects[11] = image(11, "[ /DCTDecode ]", &j_b);
        objects[12] = image(12, "[ /FlateDecode ]", &[]);
        objects[13] = image(13, "/FlateDecode", &[]);
        objects[14] = b"14 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n".to_vec();
        objects[15] = image(15, "3", &[]);
        objects[16] = image(16, "/DCTDecode", &j_c);
        // 17: Form with /Resources as a Name (neither dict nor ref).
        objects[17] = form_stream(17, "/Resources /Whatever");
        objects[18] = form_stream(18, "/Resources << /XObject << /FmB 20 0 R >> >>");
        // 19: self-referencing Form.
        objects[19] = form_stream(19, "/Resources << /XObject << /FmCycle 19 0 R >> >>");
        objects[20] = form_stream(20, "/Resources << /XObject << /FmC 21 0 R >> >>");
        objects[21] = form_stream(21, "/Resources << /XObject << /FmD 22 0 R >> >>");
        // 22: one more level — depth budget (3) is spent before 23.
        objects[22] = form_stream(22, "/Resources << /XObject << /ImDeep 23 0 R >> >>");
        objects[23] = image(23, "/DCTDecode", &j_deep);
        // 24: Form with no /Resources key at all.
        objects[24] = b"24 0 obj\n<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 16 16] /Length 0 >>\nstream\n\nendstream\nendobj\n".to_vec();

        let bytes = assemble_pdf(objects);
        let pages = extract_page_jpegs(&bytes, 8, 1 << 20).expect("parse");
        assert_eq!(pages.len(), 8);
        assert_eq!(
            pages[0].as_deref(),
            Some(j_a.as_slice()),
            "dict-Form via reference resources finds the JPEG"
        );
        assert_eq!(
            pages[1].as_deref(),
            Some(j_b.as_slice()),
            "array filter list with DCTDecode is accepted"
        );
        assert_eq!(
            pages[2].as_deref(),
            None,
            "all degraded image forms stay None"
        );
        assert_eq!(
            pages[3].as_deref(),
            Some(j_c.as_slice()),
            "dangling ref degrades, next XObject still yields"
        );
        assert_eq!(
            pages[4].as_deref(),
            None,
            "depth cap and cycle both stop the walk"
        );
        assert_eq!(pages[5].as_deref(), None, "Name resources collect nothing");
        assert_eq!(
            pages[6].as_deref(),
            None,
            "missing resources / dangling parent degrade"
        );
        assert_eq!(
            pages[7].as_deref(),
            None,
            "inline non-form and resourceless form degrade"
        );
    }

    /// Minimal Type0 / Identity-H page whose text decodes only through
    /// `/ToUnicode`. `cmap_name` is written verbatim after `/CMapName`, so a
    /// caller can pass a legal `/Name` or the bare name some real writers emit.
    fn test_type0_pdf(cmap_name: &str) -> Vec<u8> {
        let cmap = format!(
            "/CIDInit /ProcSet findresource begin\n\
             12 dict begin\n\
             begincmap\n\
             /CMapName {cmap_name} def\n\
             /CMapType 2 def\n\
             1 begincodespacerange\n\
             <0000> <FFFF>\n\
             endcodespacerange\n\
             2 beginbfchar\n\
             <0001> <0041>\n\
             <0002> <0070>\n\
             endbfchar\n\
             endcmap\n\
             CMapName currentdict /CMap defineresource pop\n\
             end\n\
             end\n"
        );
        let content = "BT /F1 12 Tf 72 720 Td <00010002> Tj ET";
        let objects = [
            b"1 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] >>\nendobj\n".to_vec(),
            b"2 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n".to_vec(),
            b"3 0 obj\n<< /Type /Page /Parent 1 0 R /Resources << /Font << /F1 4 0 R >> >> /MediaBox [0 0 612 792] /Contents 5 0 R >>\nendobj\n".to_vec(),
            b"4 0 obj\n<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-H /ToUnicode 6 0 R >>\nendobj\n".to_vec(),
            format!(
                "5 0 obj\n<< /Length {len} >>\nstream\n{content}\nendstream\nendobj\n",
                len = content.len()
            )
            .into_bytes(),
            format!(
                "6 0 obj\n<< /Length {len} >>\nstream\n{cmap}\nendstream\nendobj\n",
                len = cmap.len()
            )
            .into_bytes(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![0usize; objects.len() + 1];
        for (index, object) in objects.iter().enumerate() {
            offsets[index + 1] = out.len();
            out.extend_from_slice(object);
        }
        let xref_start = out.len();
        out.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for offset in &offsets[1..] {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 7 /Root 2 0 R >>\nstartxref\n{xref_start}\n%%EOF")
                .as_bytes(),
        );
        out
    }

    fn alphabetic(text: &str) -> String {
        text.chars().filter(|c| c.is_ascii_alphabetic()).collect()
    }

    #[test]
    fn bare_cmap_name_still_decodes_identity_h_text() {
        // Real-world CMap written by some producers: no `/` before the name.
        // Without the repair pass lopdf falls back to StandardEncoding and the
        // two-byte CIDs decode to control bytes, i.e. no letters at all.
        let out = extract_pdf_text(&test_type0_pdf("Test-cmap"), 4096).expect("pdf parse");
        assert_eq!(alphabetic(&out.text), "Ap", "raw text: {:?}", out.text);
    }

    #[test]
    fn slashed_cmap_name_is_untouched_and_still_decodes() {
        let out = extract_pdf_text(&test_type0_pdf("/Test-cmap"), 4096).expect("pdf parse");
        assert_eq!(alphabetic(&out.text), "Ap", "raw text: {:?}", out.text);
    }

    #[test]
    fn patch_inserts_missing_slash_only_before_cmap_name_values() {
        let clean = b"/CMapName /Foo def\n/WMode 0 def\n".to_vec();
        assert!(patch_unprefixed_cmap_name(&clean).is_none());

        let bare = b"/CMapName Foo def\nendcmap".to_vec();
        assert_eq!(
            patch_unprefixed_cmap_name(&bare).as_deref(),
            Some(&b"/CMapName /Foo def\nendcmap"[..])
        );

        let not_a_def = b"/CMapName Foo define".to_vec();
        assert!(patch_unprefixed_cmap_name(&not_a_def).is_none());

        let longer_tag = b"/CMapNameX Foo def".to_vec();
        assert!(patch_unprefixed_cmap_name(&longer_tag).is_none());

        let empty = Vec::new();
        assert!(patch_unprefixed_cmap_name(&empty).is_none());
    }

    #[test]
    fn patched_cmap_name_is_idempotent() {
        let bare = b"/CMapName Foo-cmap def\n".to_vec();
        let once = patch_unprefixed_cmap_name(&bare).expect("first patch");
        assert!(patch_unprefixed_cmap_name(&once).is_none());
    }

    #[test]
    fn cmap_repair_respects_stream_budget() {
        let mut stream = Stream::new(Dictionary::new(), b"/CMapName Foo def".to_vec());
        assert_eq!(repair_cmap_stream(&mut stream, 0), 0);
        assert_eq!(stream.content, b"/CMapName Foo def");
        assert_eq!(repair_cmap_stream(&mut stream, 1), 1);
        assert_eq!(stream.content, b"/CMapName Foo def");
        assert_eq!(
            repair_cmap_stream(&mut stream, 1024),
            b"/CMapName Foo def".len()
        );
        assert_eq!(stream.content, b"/CMapName /Foo def");
    }
}
