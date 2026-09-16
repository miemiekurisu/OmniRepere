//! EPUB text extraction (authority doc §68 Batch 1D).
//!
//! The archive parser is manifest-driven: `META-INF/container.xml` locates the
//! OPF, the OPF defines readable spine items, and XHTML payloads are handed to
//! the same bounded HTML text renderer used for standalone `.html` files.

use std::collections::{HashMap, HashSet};
use std::fmt;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::office::{OfficeError, all_zip_entries, entry_bytes, find_zip_entry};

pub const EPUB_MAX_MANIFEST_ITEMS: usize = 8_192;
pub const EPUB_MAX_SPINE_ITEMS: usize = 8_192;
pub const EPUB_MAX_XML_EVENTS: usize = 1_000_000;
pub const EPUB_MEMBER_HARD_CAP: u64 = 2 * 1024 * 1024;
pub const EPUB_CONTAINER_PATH: &str = "META-INF/container.xml";
const XML_SLACK: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum EbookError {
    #[error("ebook container: {0}")]
    Container(#[from] OfficeError),
    #[error("ebook xml: {0}")]
    Xml(String),
    #[error("invalid ebook path: {0}")]
    Path(String),
    #[error("corrupt ebook: {0}")]
    Corrupt(String),
    #[error("ebook limit reached: {0}")]
    Limit(String),
}

impl fmt::Display for ExtractionOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} chars, chapters={parsed}/{total}",
            self.text.chars().count(),
            parsed = self.chapters_parsed,
            total = self.chapters_total
        )
    }
}

#[derive(Debug)]
pub struct ExtractionOutcome {
    pub text: String,
    pub chapters_parsed: usize,
    pub chapters_total: usize,
    pub truncated: bool,
}

pub fn extract_epub(bytes: &[u8], budget: usize) -> Result<ExtractionOutcome, EbookError> {
    if budget == 0 {
        return Err(EbookError::Limit("zero output budget".into()));
    }
    if bytes.len() < 4 || bytes[..4] != *b"PK\x03\x04" {
        return Err(EbookError::Corrupt("missing zip local header".into()));
    }
    let entries = all_zip_entries(bytes)?;
    if let Some(mimetype) = find_zip_entry(&entries, "mimetype") {
        let (raw, _) = entry_bytes(bytes, mimetype, 128)?;
        let decoded = decode_text(&raw);
        if decoded.trim() != "application/epub+zip" {
            return Err(EbookError::Corrupt(
                "mimetype is not application/epub+zip".into(),
            ));
        }
    }
    let rootfile = {
        let (raw, _) = entry_bytes(
            bytes,
            find_zip_entry(&entries, EPUB_CONTAINER_PATH)
                .ok_or_else(|| EbookError::Corrupt("missing META-INF/container.xml".into()))?,
            EPUB_MEMBER_HARD_CAP,
        )?;
        parse_rootfile(&decode_text(&raw))?
            .ok_or_else(|| EbookError::Corrupt("container.xml has no rootfile full-path".into()))?
    };
    let (opf_bytes, _) = entry_bytes(
        bytes,
        find_zip_entry(&entries, &rootfile)
            .ok_or_else(|| EbookError::Corrupt("container rootfile missing".into()))?,
        EPUB_MEMBER_HARD_CAP,
    )?;
    let plan = parse_opf(&decode_text(&opf_bytes))?;
    let spine = resolve_spine(&rootfile, &plan)?;
    let mut text = String::with_capacity(budget.min(8 * 1024));
    let mut remaining = budget;
    let mut truncated = false;
    let mut chapters_parsed = 0usize;

    for path in &spine {
        let Some(member) = find_zip_entry(&entries, path) else {
            return Err(EbookError::Corrupt("spine member missing".into()));
        };
        let label = format!("# Chapter {}\n", chapters_parsed + 1);
        let (used, capped) = append_bounded(&mut text, &label, remaining);
        remaining = remaining.saturating_sub(used);
        if capped {
            truncated = true;
            break;
        }
        let member_cap = EPUB_MEMBER_HARD_CAP.min(
            u64::try_from(remaining)
                .unwrap_or(u64::MAX)
                .saturating_add(XML_SLACK),
        );
        let (raw, member_cut) = entry_bytes(bytes, member, member_cap)?;
        let html = crate::content::html_to_text(&decode_text(&raw));
        let (used, capped) = append_bounded(&mut text, &html, remaining);
        remaining = remaining.saturating_sub(used);
        chapters_parsed += 1;
        if capped || member_cut {
            truncated = true;
            break;
        }
        if remaining > 0 {
            text.push('\n');
            remaining -= 1;
        }
    }

    Ok(ExtractionOutcome {
        text: text.trim_end().to_owned(),
        chapters_parsed,
        chapters_total: spine.len(),
        truncated: truncated || chapters_parsed < spine.len(),
    })
}

fn parse_rootfile(xml: &str) -> Result<Option<String>, EbookError> {
    parse_rootfile_with_limit(xml, EPUB_MAX_XML_EVENTS)
}

fn parse_rootfile_with_limit(xml: &str, max_events: usize) -> Result<Option<String>, EbookError> {
    let mut reader = Reader::from_reader(xml.as_bytes());
    reader.config_mut().check_end_names = false;
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(EbookError::Limit("container xml too large".into()));
        }
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(None),
            Event::Empty(event) | Event::Start(event)
                if event.local_name().as_ref() == b"rootfile" =>
            {
                if let Some(path) = attribute(&event, "full-path") {
                    let normalized = normalize_archive_path("", &path, true)?;
                    return Ok(Some(normalized));
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Default)]
struct OpfPlan {
    items: HashMap<String, ManifestItem>,
    spine: Vec<String>,
}

#[derive(Debug, Clone)]
struct ManifestItem {
    href: String,
    media_type: Option<String>,
}

fn parse_opf(xml: &str) -> Result<OpfPlan, EbookError> {
    parse_opf_with_limits(
        xml,
        EPUB_MAX_XML_EVENTS,
        EPUB_MAX_MANIFEST_ITEMS,
        EPUB_MAX_SPINE_ITEMS,
    )
}

fn parse_opf_with_limits(
    xml: &str,
    max_events: usize,
    max_manifest_items: usize,
    max_spine_items: usize,
) -> Result<OpfPlan, EbookError> {
    let mut reader = Reader::from_reader(xml.as_bytes());
    reader.config_mut().check_end_names = false;
    let mut plan = OpfPlan::default();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(EbookError::Limit("package.opf too large".into()));
        }
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::Empty(event) | Event::Start(event) => {
                let local = event.local_name();
                match local.as_ref() {
                    b"item" => {
                        if let (Some(id), Some(href)) =
                            (attribute(&event, "id"), attribute(&event, "href"))
                        {
                            if plan.items.contains_key(&id) {
                                continue;
                            }
                            if plan.items.len() >= max_manifest_items {
                                return Err(EbookError::Limit("manifest too large".into()));
                            }
                            plan.items.insert(
                                id,
                                ManifestItem {
                                    href,
                                    media_type: attribute(&event, "media-type"),
                                },
                            );
                        }
                    }
                    b"itemref" => {
                        if let Some(idref) = attribute(&event, "idref") {
                            if plan.spine.len() >= max_spine_items {
                                return Err(EbookError::Limit("spine too large".into()));
                            }
                            plan.spine.push(idref);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(plan)
}

fn resolve_spine(rootfile: &str, plan: &OpfPlan) -> Result<Vec<String>, EbookError> {
    resolve_spine_with_limit(rootfile, plan, EPUB_MAX_SPINE_ITEMS)
}

fn resolve_spine_with_limit(
    rootfile: &str,
    plan: &OpfPlan,
    max_items: usize,
) -> Result<Vec<String>, EbookError> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for idref in &plan.spine {
        let Some(item) = plan.items.get(idref) else {
            continue;
        };
        if !is_text_item(item) {
            continue;
        }
        let path = normalize_archive_path(parent_dir(rootfile), &item.href, false)?;
        if seen.insert(path.clone()) {
            out.push(path);
            if out.len() >= max_items {
                break;
            }
        }
    }
    Ok(out)
}

fn is_text_item(item: &ManifestItem) -> bool {
    if let Some(media_type) = &item.media_type {
        let lowered = media_type.to_ascii_lowercase();
        return lowered.contains("html");
    }
    let lowered = item.href.to_ascii_lowercase();
    lowered.ends_with(".xhtml") || lowered.ends_with(".html") || lowered.ends_with(".htm")
}

fn attribute(event: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    event
        .attributes()
        .flatten()
        .find(|attr| attr.key.local_name().as_ref() == name.as_bytes())
        .and_then(|attr| {
            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
        })
        .map(|value| value.into_owned())
}

fn xml_error(error: quick_xml::Error) -> EbookError {
    EbookError::Xml(error.to_string())
}

fn parent_dir(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[..index + 1],
        None => "",
    }
}

fn normalize_archive_path(base: &str, href: &str, rootfile: bool) -> Result<String, EbookError> {
    let stripped = href
        .split_once('#')
        .or_else(|| href.split_once('?'))
        .map_or(href, |(head, _)| head);
    let decoded = percent_decode(stripped).ok_or_else(|| EbookError::Path("bad href".into()))?;
    if decoded.contains('\\') || decoded.len() > 4_096 {
        return Err(EbookError::Path("unsafe href".into()));
    }
    let root_relative = rootfile || decoded.starts_with('/');
    let logical = if root_relative {
        decoded.trim_start_matches('/').to_owned()
    } else {
        format!("{}{}", base, decoded)
    };
    let mut stack: Vec<&str> = Vec::new();
    for segment in logical.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return Err(EbookError::Path("path escapes archive".into()));
                }
            }
            "\0" => return Err(EbookError::Path("nul path segment".into())),
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        return Err(EbookError::Path("empty archive path".into()));
    }
    Ok(stack.join("/"))
}

fn percent_decode(input: &str) -> Option<String> {
    if input.len() > 4_096 {
        return None;
    }
    let mut out = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex: [u8; 2] = bytes.get(i + 1..i + 3).and_then(|v| v.try_into().ok())?;
            let value = (hex_digit(hex[0])? * 16) + hex_digit(hex[1])?;
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn decode_text(bytes: &[u8]) -> String {
    if let Some(body) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(body).into_owned();
    }
    if let Some(body) = bytes.strip_prefix(b"\xFF\xFE") {
        return decode_utf16(body, true);
    }
    if let Some(body) = bytes.strip_prefix(b"\xFE\xFF") {
        return decode_utf16(body, false);
    }
    let nul_count = bytes.iter().filter(|&&b| b == 0).count();
    if nul_count > 1 && nul_count * 2 >= bytes.len() {
        let little_endian = bytes.first().is_some_and(|&b| b != 0);
        return decode_utf16(bytes, little_endian);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let unit_count = bytes.len() / 2;
    let mut units = Vec::with_capacity(unit_count);
    for index in 0..unit_count {
        let pair = &bytes[index * 2..index * 2 + 2];
        units.push(if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        });
    }
    String::from_utf16_lossy(&units)
}

fn append_bounded(dst: &mut String, src: &str, remaining: usize) -> (usize, bool) {
    let mut used = 0usize;
    for c in src.chars() {
        if used >= remaining {
            return (used, true);
        }
        dst.push(c);
        used += 1;
    }
    (used, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestZipBuilder;

    fn test_epub(chapters: &[&str]) -> Vec<u8> {
        let mut manifest = String::new();
        let mut spine = String::new();
        for index in 0..chapters.len() {
            let id = format!("chapter{index}");
            manifest.push_str(&format!(
                r#"<item id="{id}" href="text/chapter{index}.xhtml" media-type="application/xhtml+xml"/>"#
            ));
            spine.push_str(&format!(r#"<itemref idref="{id}"/>"#));
        }
        let opf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
        );
        let mut builder = TestZipBuilder::new()
            .add_stored("mimetype", b"application/epub+zip")
            .add_deflated(
                EPUB_CONTAINER_PATH,
                br#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#,
            )
            .add_deflated("OEBPS/content.opf", opf.as_bytes());
        for (index, body) in chapters.iter().copied().enumerate() {
            let xhtml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body>{body}</body></html>"#
            );
            builder = builder.add_deflated(
                &format!("OEBPS/text/chapter{index}.xhtml"),
                xhtml.as_bytes(),
            );
        }
        builder.finish()
    }

    #[test]
    fn valid_epub_reads_spine_in_order() {
        let bytes = test_epub(&["<h1>第一章</h1><p>猫在窗台</p>", "<p>搜索测试</p>"]);
        let out = extract_epub(&bytes, 4096).expect("epub");
        assert_eq!(out.chapters_total, 2);
        assert_eq!(out.chapters_parsed, 2);
        assert!(!out.truncated);
        assert!(out.text.contains("猫在窗台"), "{:?}", out.text);
        assert!(out.text.contains("搜索测试"), "{:?}", out.text);
        assert!(
            out.text.find("猫在窗台") < out.text.find("搜索测试"),
            "{:?}",
            out.text
        );
    }

    #[test]
    fn epub_resolves_relative_href_and_percent_escape() {
        let opf = r#"<?xml version="1.0"?><package><manifest><item id="c" href="chapters/%E7%AC%AC%201%20%E7%AB%A0.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
        let bytes = TestZipBuilder::new()
            .add_stored("mimetype", b"application/epub+zip")
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="Book/content.opf"/></container>"#,
            )
            .add_stored("Book/content.opf", opf.as_bytes())
            .add_stored(
                "Book/chapters/第 1 章.xhtml",
                b"<html><body><p>unicode href</p></body></html>",
            )
            .finish();
        let out = extract_epub(&bytes, 1024).expect("epub");
        assert!(out.text.contains("unicode href"), "{:?}", out.text);
    }

    #[test]
    fn path_traversal_is_rejected() {
        let opf = r#"<package><manifest><item id="c" href="../../secret.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
        let bytes = TestZipBuilder::new()
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="content.opf"/></container>"#,
            )
            .add_stored("content.opf", opf.as_bytes())
            .finish();
        assert!(matches!(
            extract_epub(&bytes, 1024),
            Err(EbookError::Path(_))
        ));
    }

    #[test]
    fn zero_budget_and_missing_container_are_errors() {
        let bytes = test_epub(&["<p>x</p>"]);
        assert!(matches!(extract_epub(&bytes, 0), Err(EbookError::Limit(_))));
        let missing = TestZipBuilder::new()
            .add_stored("mimetype", b"application/epub+zip")
            .finish();
        assert!(matches!(
            extract_epub(&missing, 1024),
            Err(EbookError::Corrupt(_))
        ));
    }

    #[test]
    fn epub_budget_is_truncated() {
        let bytes = test_epub(&[
            "<p>abcdefghijklmnopqrstuvwxyz</p>",
            "<p>second chapter content</p>",
        ]);
        let out = extract_epub(&bytes, 24).expect("bounded epub");
        assert!(out.text.chars().count() <= 24);
        assert!(out.truncated);
    }

    #[test]
    fn outcome_display_reports_budget_usage() {
        let out = ExtractionOutcome {
            text: "中文".to_owned(),
            chapters_parsed: 1,
            chapters_total: 2,
            truncated: true,
        };
        assert_eq!(out.to_string(), "2 chars, chapters=1/2");
    }

    #[test]
    fn epub_reads_utf16_without_bom() {
        let mut container = vec![
            b'c', 0, b'o', 0, b'n', 0, b't', 0, b'e', 0, b'n', 0, b't', 0,
        ];
        let raw = r#"<container><rootfile full-path="content.opf"/></container>"#;
        container.clear();
        container.extend(
            raw.encode_utf16()
                .flat_map(|unit| unit.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        let opf = r#"<package><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
        let opf_utf16 = opf
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect::<Vec<_>>();
        let html = "<html><body><p>utf16 body</p></body></html>";
        let html_utf16 = html
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect::<Vec<_>>();
        let bytes = TestZipBuilder::new()
            .add_stored(EPUB_CONTAINER_PATH, &container)
            .add_stored("content.opf", &opf_utf16)
            .add_stored("c.xhtml", &html_utf16)
            .finish();
        let out = extract_epub(&bytes, 1024).expect("utf16 epub");
        assert!(out.text.contains("utf16 body"), "{:?}", out.text);
    }

    #[test]
    fn non_text_items_are_skipped_and_duplicate_spine_refs_are_deduped() {
        let opf = r#"<package><manifest><item id="img" href="cover.png" media-type="image/png"/><item id="c" href="c.xhtml" media-type="image/svg+xml"/><item id="body" href="body.xhtml"/><item id="body" href="ignored"/></manifest><spine><itemref idref="img"/><itemref idref="c"/><itemref idref="body"/><itemref idref="body"/></spine></package>"#;
        let bytes = TestZipBuilder::new()
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="content.opf"/></container>"#,
            )
            .add_stored("content.opf", opf.as_bytes())
            .add_stored("body.xhtml", b"<html><body><p>only body</p></body></html>")
            .finish();
        let out = extract_epub(&bytes, 1024).expect("filtered epub");
        assert_eq!(out.chapters_total, 1);
        assert!(out.text.contains("only body"), "{:?}", out.text);
    }

    #[test]
    fn manifest_after_spine_is_resolved() {
        let opf = r#"<package><spine><itemref idref="c"/></spine><manifest><item id="c" href="late.xhtml" media-type="application/xhtml+xml"/></manifest></package>"#;
        let bytes = TestZipBuilder::new()
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="/root/content.opf"/></container>"#,
            )
            .add_stored("root/content.opf", opf.as_bytes())
            .add_stored(
                "root/late.xhtml",
                b"<html><body><p>late manifest</p></body></html>",
            )
            .finish();
        let out = extract_epub(&bytes, 1024).expect("late manifest");
        assert!(out.text.contains("late manifest"), "{:?}", out.text);
    }

    #[test]
    fn malformed_and_hostile_manifests_return_errors() {
        let malformed = TestZipBuilder::new()
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="content.opf"/></container>"#,
            )
            .add_stored("content.opf", b"<package><item id=\"a\" href=\"b\"")
            .finish();
        assert!(matches!(
            extract_epub(&malformed, 1024),
            Err(EbookError::Xml(_))
        ));

        let backslash = r#"<package><manifest><item id="c" href="a\b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
        let hostile = TestZipBuilder::new()
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="content.opf"/></container>"#,
            )
            .add_stored("content.opf", backslash.as_bytes())
            .finish();
        assert!(matches!(
            extract_epub(&hostile, 1024),
            Err(EbookError::Path(_))
        ));

        let missing = r#"<package><manifest><item id="c" href="gone.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
        let gone = TestZipBuilder::new()
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="content.opf"/></container>"#,
            )
            .add_stored("content.opf", missing.as_bytes())
            .finish();
        assert!(matches!(
            extract_epub(&gone, 1024),
            Err(EbookError::Corrupt(_))
        ));
    }

    #[test]
    fn wrong_mimetype_and_non_zip_are_corrupt() {
        let wrong = TestZipBuilder::new()
            .add_stored("mimetype", b"text/html")
            .finish();
        assert!(matches!(
            extract_epub(&wrong, 1024),
            Err(EbookError::Corrupt(_))
        ));
        assert!(matches!(
            extract_epub(b"not zip", 1024),
            Err(EbookError::Corrupt(_))
        ));
    }

    #[test]
    fn text_helpers_reject_malformed_bounds() {
        assert_eq!(append_bounded(&mut String::new(), "中文abc", 2), (2, true));
        assert_eq!(append_bounded(&mut String::new(), "", 1), (0, false));
        assert_eq!(percent_decode("%ZZ"), None);
        assert_eq!(
            percent_decode("a%20b"),
            Some("a b".to_owned()),
            "percent escape"
        );
        assert_eq!(
            normalize_archive_path("base/", "child.xhtml", false).expect("path"),
            "base/child.xhtml"
        );
        assert_eq!(
            normalize_archive_path("", "/root.xhtml", true).expect("root"),
            "root.xhtml"
        );
        assert_eq!(
            normalize_archive_path("base/", "x%2E%2E/y.xhtml", false).expect("encoded dot"),
            "base/x../y.xhtml"
        );
        let utf16: Vec<u8> = [0x0061u16, 0xd800, 0x0062]
            .into_iter()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        assert!(decode_text(&utf16).contains('a'));
        assert!(percent_decode(&"a".repeat(4_097)).is_none());
        assert_eq!(decode_text("\u{feff}x".as_bytes()), "x", "UTF-8 BOM");
        assert_eq!(percent_decode("%41%20%42"), Some("A B".to_owned()));
        assert_eq!(percent_decode("%2f"), Some("/".to_owned()));
        let mut utf16_le_bom = b"\xFF\xFE".to_vec();
        utf16_le_bom.extend("x".encode_utf16().flat_map(|unit| unit.to_le_bytes()));
        assert_eq!(decode_text(&utf16_le_bom), "x");
        let mut utf16_be_bom = b"\xFE\xFF".to_vec();
        utf16_be_bom.extend("x".encode_utf16().flat_map(|unit| unit.to_be_bytes()));
        assert_eq!(decode_text(&utf16_be_bom), "x");
    }

    #[test]
    fn parser_limits_are_enforced() {
        assert!(matches!(
            parse_rootfile_with_limit("<rootfile full-path=\"x\"/>", 0),
            Err(EbookError::Limit(_))
        ));
        assert_eq!(
            parse_rootfile_with_limit("<container/>", 8).expect("eof"),
            None
        );
        assert_eq!(
            parse_rootfile_with_limit("<rootfile/>", 8).expect("missing attr"),
            None
        );
        assert!(matches!(
            parse_rootfile_with_limit("<rootfile full-path=\"\"/>", 8),
            Err(EbookError::Path(_))
        ));
        assert!(matches!(
            parse_opf_with_limits(
                r#"<package><spine><itemref idref="a"/></spine><manifest><item id="a" href="a"/><item id="b" href="b"/></manifest></package>"#,
                100,
                1,
                10,
            ),
            Err(EbookError::Limit(_))
        ));
        assert!(matches!(
            parse_opf_with_limits(
                r#"<package><spine><itemref idref="a"/><itemref idref="b"/></spine><manifest><item id="a" href="a"/><item id="b" href="b"/></manifest></package>"#,
                100,
                10,
                1,
            ),
            Err(EbookError::Limit(_))
        ));
        assert!(matches!(
            parse_opf_with_limits("<package><spine>", 2, 10, 10),
            Err(EbookError::Limit(_))
        ));
    }

    #[test]
    fn tiny_budget_truncates_chapter_label() {
        let bytes = test_epub(&["<p>not reached</p>"]);
        let out = extract_epub(&bytes, 1).expect("budget label");
        assert!(out.truncated);
        assert_eq!(out.text, "#");
        assert_eq!(out.chapters_parsed, 0);
    }

    #[test]
    fn spine_resolver_caps_unique_paths() {
        let mut items = HashMap::new();
        let mut spine = Vec::new();
        for index in 0..2 {
            let id = format!("id{index}");
            items.insert(
                id.clone(),
                ManifestItem {
                    href: format!("c{index}.xhtml"),
                    media_type: None,
                },
            );
            spine.push(id);
        }
        let plan = OpfPlan { items, spine };
        let resolved = resolve_spine_with_limit("content.opf", &plan, 1).expect("cap");
        assert_eq!(resolved, vec!["c0.xhtml".to_owned()]);
    }

    #[test]
    fn corrupt_container_entry_is_reported() {
        let mut bytes = TestZipBuilder::new()
            .add_stored(EPUB_CONTAINER_PATH, b"<container><rootfile/>")
            .finish();
        crate::test_support::corrupt_test_zip_member(&mut bytes, EPUB_CONTAINER_PATH.as_bytes());
        assert!(matches!(
            extract_epub(&bytes, 4096),
            Err(EbookError::Container(_))
        ));
    }

    #[test]
    fn corrupt_opf_entry_is_reported() {
        let mut bytes = TestZipBuilder::new()
            .add_stored(
                EPUB_CONTAINER_PATH,
                br#"<container><rootfile full-path="content.opf"/></container>"#,
            )
            .add_stored("content.opf", b"<package/>")
            .finish();
        crate::test_support::corrupt_test_zip_member(&mut bytes, b"content.opf");
        assert!(matches!(
            extract_epub(&bytes, 4096),
            Err(EbookError::Container(_))
        ));
    }

    #[test]
    fn path_escape_is_reported_directly() {
        assert!(matches!(
            normalize_archive_path("", "a/../../x.xhtml", false),
            Err(EbookError::Path(_))
        ));
    }

    #[test]
    fn incomplete_manifest_entries_are_ignored() {
        let plan = parse_opf_with_limits(
            r#"<package><manifest><item/><item id="x"/><item href="y"/><itemref/></manifest><spine><itemref idref="x"/></spine></package>"#,
            100,
            10,
            10,
        )
        .expect("partial manifest");
        assert!(plan.items.is_empty());
        assert_eq!(plan.spine, vec!["x".to_owned()]);
    }

    #[test]
    fn unknown_spine_refs_are_skipped() {
        let plan = OpfPlan {
            items: HashMap::new(),
            spine: vec!["missing".to_owned()],
        };
        assert!(
            resolve_spine("content.opf", &plan)
                .expect("resolve")
                .is_empty()
        );
    }
}
