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
    assert!(!first.text.chars().any(|c| c == '\u{FFFD}'));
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
    eprintln!(
        "pipeline boxes: {} first {:?}",
        first.len(),
        &first[..first.len().min(3)]
    );
    let joined: String = first
        .iter()
        .map(|(_, l)| l.text.as_str())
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
    // Calibration floor vs the Python reference (whose per-line confs
    // are all ≥0.95): mean across lines, plus a hard min floor.
    let mean_conf: f32 = first.iter().map(|(_, l)| l.conf).sum::<f32>() / first.len().max(1) as f32;
    let min_conf: f32 = first.iter().map(|(_, l)| l.conf).fold(f32::MAX, f32::min);
    eprintln!(
        "pipeline mean_conf={mean_conf:.3} min_conf={min_conf:.3} lines={}",
        first.len()
    );
    assert!(
        mean_conf >= 0.90,
        "mean conf {mean_conf:.3} too low: {joined:?}"
    );
    assert!(
        min_conf >= 0.55,
        "min line conf {min_conf:.3} too low: {joined:?}"
    );
}

#[test]
fn rec_on_reference_boxes_reaches_reference_confs() {
    let Some(arts) = artifacts() else {
        eprintln!("skip: PP-OCR artifacts missing");
        return;
    };
    let img = decode_sample().expect("fixture decodes");
    let (w, h) = img.dimensions();
    let (_h_src, w_src, rgb) = crop_to_rgb(&img, 0, 0, w, h);
    debug_assert_eq!(w_src, w as usize);
    // Reference polys straight from the Python detector (source px,
    // tl/tr/br/bl order), plus the reference line confidences.
    let refs: Vec<([(f32, f32); 4], f32)> = vec![
        (
            [(246.0, 11.0), (554.0, 11.0), (554.0, 30.0), (246.0, 30.0)],
            0.999,
        ),
        (
            [(86.0, 107.0), (554.0, 106.0), (554.0, 127.0), (86.0, 128.0)],
            0.963,
        ),
        (
            [(30.0, 149.0), (554.0, 149.0), (554.0, 170.0), (30.0, 170.0)],
            0.958,
        ),
        (
            [(2.0, 188.0), (523.0, 189.0), (523.0, 213.0), (2.0, 211.0)],
            0.964,
        ),
        (
            [
                (297.0, 249.0),
                (554.0, 249.0),
                (554.0, 272.0),
                (297.0, 272.0),
            ],
            0.968,
        ),
        (
            [(12.0, 288.0), (556.0, 290.0), (556.0, 310.0), (12.0, 308.0)],
            0.992,
        ),
        (
            [(10.0, 332.0), (521.0, 332.0), (521.0, 354.0), (10.0, 354.0)],
            0.998,
        ),
        (
            [
                (343.0, 388.0),
                (556.0, 389.0),
                (556.0, 410.0),
                (343.0, 409.0),
            ],
            0.994,
        ),
        (
            [(16.0, 428.0), (555.0, 428.0), (555.0, 450.0), (16.0, 450.0)],
            0.964,
        ),
        (
            [(63.0, 468.0), (555.0, 469.0), (555.0, 493.0), (63.0, 492.0)],
            0.971,
        ),
        (
            [(44.0, 507.0), (557.0, 509.0), (557.0, 532.0), (44.0, 531.0)],
            0.957,
        ),
    ];
    let mut cls = ps_model::PaddleOcrCls::open(&arts.cls_model, 1).expect("cls");
    let mut rec = PaddleOcrRec::open(&arts.model, &arts.keys, 1).expect("rec");
    for (i, (poly, ref_conf)) in refs.iter().enumerate() {
        let cw = (poly[1].0 - poly[0].0)
            .hypot(poly[1].1 - poly[0].1)
            .max((poly[2].0 - poly[3].0).hypot(poly[2].1 - poly[3].1))
            .round() as usize;
        let chh = (poly[3].0 - poly[0].0)
            .hypot(poly[3].1 - poly[0].1)
            .max((poly[2].0 - poly[1].0).hypot(poly[2].1 - poly[1].1))
            .round() as usize;
        let crop = ps_model::warp_quad_bicubic(&rgb, w as usize, h as usize, *poly, cw, chh)
            .expect("warp");
        if i == 10 {
            let dump = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../_tmp/downloads/ppocrv4/inmem_line10.png");
            image::save_buffer(&dump, &crop, cw as u32, chh as u32, image::ColorType::Rgb8)
                .expect("dump inmem crop");
            eprintln!(
                "dumped inmem line10 {cw}x{chh} rgb.len={} img {w}x{h}",
                rgb.len()
            );
        }
        if cls.flip_needed(chh, cw, &crop).expect("cls") {
            let mut c = crop;
            ps_model::rotate180_rgb(&mut c, cw, chh);
            let line = rec.recognize(chh, cw, &c).expect("rec");
            eprintln!(
                "ref{i} python={ref_conf} ours={:.3} text={:?}",
                line.conf, line.text
            );
            assert!(line.conf >= 0.85, "line{i} conf {:.3} too low", line.conf);
        } else {
            eprintln!("ref{i} cls kept 0°");
            let line = rec.recognize(chh, cw, &crop).expect("rec");
            eprintln!("ref{i} noflip conf={:.3}", line.conf);
            assert!(line.conf >= 0.85, "line{i} (noflip) conf {:.3}", line.conf);
        }
    }
}
