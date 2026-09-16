//! Born-digital PDF text extraction.
//!
//! The authority doc §68 Batch 1D requires born-digital PDF text. This lane
//! intentionally treats an unreadable, encrypted, or image-only PDF as a
//! degraded extraction: callers keep object metadata and never fail ingest.

use std::fmt;

use lopdf::{DecompressError, Document, Error, LoadOptions};
use thiserror::Error;

/// A PDF can legally have more pages than a local search index wants to pay
/// for per file. The per-page work is still bounded, but the page walk itself
/// must not be unbounded either.
pub const PDF_MAX_PAGES: usize = 512;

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
}
