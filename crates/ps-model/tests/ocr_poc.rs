//! Batch 3D-1 PoC: PP-OCRv4 mobile rec through ort, greedy CTC.
//!
//! Skips entirely when `_tmp/downloads/ppocrv4/` artifacts are absent
//! (CI without model cache); the session path is exercised here, decode
//! and preprocessing logic are unit-tested in the lib.

use std::path::PathBuf;

use image::{DynamicImage, GenericImageView};
use ps_model::{OcrError, PaddleOcr, PaddleOcrDet, PaddleOcrRec};

struct RecArtifacts {
    model: PathBuf,
    det_model: PathBuf,
    cls_model: PathBuf,
    keys: PathBuf,
    sample: PathBuf,
}

fn artifacts() -> Option<RecArtifacts> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/ppocrv4");
    let model = root.join("ch_PP-OCRv4_rec_infer.onnx");
    let det_model = root.join("ch_PP-OCRv4_det_infer.onnx");
    let cls_model = root.join("ch_ppocr_mobile_v2.0_cls.onnx");
    let keys = root.join("ppocr_keys_v1.txt");
    let sample = root.join("sample1.jpg");
    if model.exists() && det_model.exists() && keys.exists() && sample.exists() {
        Some(RecArtifacts {
            model,
            det_model,
            cls_model,
            keys,
            sample,
        })
    } else {
        None
    }
}

fn crop_to_rgb(img: &DynamicImage, x: u32, y: u32, w: u32, h: u32) -> (usize, usize, Vec<u8>) {
    let crop = img.crop_imm(x, y, w, h).to_rgb8();
    let (cw, ch) = (crop.width() as usize, crop.height() as usize);
    (ch, cw, crop.into_raw())
}

fn decode_sample() -> Option<image::DynamicImage> {
    image::ImageReader::open(artifacts().unwrap().sample)
        .ok()?
        .decode()
        .ok()
}

#[test]
fn rec_session_opens_with_real_charset() {
    let Some(arts) = artifacts() else {
        eprintln!("skip: PP-OCR artifacts missing");
        return;
    };
    let rec = PaddleOcrRec::open(&arts.model, &arts.keys, 1).expect("session open");
    assert_eq!(rec.charset_len(), 6623, "ppocr_keys_v1 line count");
}

#[test]
fn rec_recognizes_sample_deterministically() {
    let Some(arts) = artifacts() else {
        eprintln!("skip: PP-OCR artifacts missing");
        return;
    };
    let img = decode_sample().expect("fixture decodes");
    let (w, h) = img.dimensions();
    // Whole image squished through the 48xW rec glass (top-band crops
    // come later once the detector hands over boxes).
    let (ch, cw, rgb) = crop_to_rgb(&img, 0, 0, w, h);
    let mut rec = PaddleOcrRec::open(&arts.model, &arts.keys, 1).expect("session open");

    let first = rec.recognize(ch, cw, &rgb).expect("recognize");
    let second = rec.recognize(ch, cw, &rgb).expect("recognize again");
    assert_eq!(first, second, "same crop is deterministic");
    assert!(!first.chars().any(|c| c == '\u{FFFD}'));
    eprintln!("rec output: {first:?}");

    // Strip sweep: a rec model expects line-shaped crops; slice the
    // sample into ~96px-tall windows and log whatever decodes. Semantics
    // are hand-reviewed here — the graded assertions live in the det
    // slice (3D-2) where boxes come from the model, not guesswork.
    if h > 104 {
        for y in (0..h - 104 + 1).step_by(48) {
            let (ch2, cw2, rgb2) = crop_to_rgb(&img, 0, y, w, 104);
            let text = rec.recognize(ch2, cw2, &rgb2).expect("strip");
            eprintln!("strip y={y}: {text:?}");
        }
    }

    // A zero-size crop must be rejected up front, never reach the model.
    assert!(matches!(rec.recognize(0, 10, &[]), Err(OcrError::Input(_))));
    // Buffer/shape mismatch rejected before touching the model.
    assert!(matches!(
        rec.recognize(4, 4, &[0u8; 13]),
        Err(OcrError::Input(_))
    ));
}

#[test]
fn det_boxes_match_reference_layout() {
    let Some(arts) = artifacts() else {
        eprintln!("skip: PP-OCR artifacts missing");
        return;
    };
    let img = decode_sample().expect("fixture decodes");
    let (w, h) = img.dimensions();
    let (ch, cw, rgb) = crop_to_rgb(&img, 0, 0, w, h);
    let mut det = PaddleOcrDet::open(&arts.det_model, 1).expect("det open");
    let boxes = det.detect(ch, cw, &rgb).expect("detect");
    eprintln!(
        "det boxes: {} at {:?}",
        boxes.len(),
        &boxes[..boxes.len().min(3)]
    );
    // Python rapidocr reference on the same image produced 11 boxes.
    assert!(
        (8..=20).contains(&boxes.len()),
        "det box count {} out of reference band 8..=20",
        boxes.len()
    );
    // Boxes live inside the image; unclip may bleed at edges.
    for b in &boxes {
        assert!(b.x0 >= 0.0 && b.y0 >= 0.0 && b.x1 <= w as f32 && b.y1 <= h as f32);
        assert!(b.width() > 4.0 && b.height() > 4.0, "tiny box {b:?}");
    }
}

#[test]
fn det_rec_pipeline_recovers_reference_lines() {
    let Some(arts) = artifacts() else {
        eprintln!("skip: PP-OCR artifacts missing");
        return;
    };
    let img = decode_sample().expect("fixture decodes");
    let (w, h) = img.dimensions();
    let (ch, cw, rgb) = crop_to_rgb(&img, 0, 0, w, h);
    let mut ocr = PaddleOcr::open(
        &arts.det_model,
        Some(&arts.cls_model),
        &arts.model,
        &arts.keys,
        1,
    )
    .expect("pipeline open");
    let started = std::time::Instant::now();
    let first = ocr.recognize(ch, cw, &rgb).expect("pipeline");
    eprintln!("pipeline run: {:?} for {}x{} px", started.elapsed(), w, h);
    let second = ocr.recognize(ch, cw, &rgb).expect("pipeline again");
    assert_eq!(first, second, "pipeline is deterministic");
    let joined: String = first
        .iter()
        .map(|(_, t)| t.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    eprintln!("pipeline lines:\n{joined}");
    let chars: usize = joined.chars().filter(|c| !c.is_whitespace()).count();
    assert!(chars >= 30, "pipeline text too short: {joined:?}");
    // Reference semantics from the Python detector on the same fixture
    // (Chinese lines at y≈11 and y≈283): key characters survive the
    // relaxed ABB crop; failure would mean preprocessing drift.
    assert!(
        joined.contains('生'),
        "expected『生』from line 1: {joined:?}"
    );
    assert!(
        joined.contains('行'),
        "expected『行』from line 6: {joined:?}"
    );
    assert!(
        joined.contains('m'),
        "expected latin 'm' from english lines: {joined:?}"
    );
}
