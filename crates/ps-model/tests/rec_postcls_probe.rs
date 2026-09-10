//! Isolation probe: rec fed the crops the **Python reference pipeline**
//! dumped around its own orientation pass (`postcls*.png`). The dumps
//! preserve each crop as the reference left it, which is upright only
//! when its classifier crossed the 0.9 threshold — so the contract is
//! "our rec reaches reference-grade confidence after at most one 180°
//! correction", mirroring the engine crop path rather than pinning a
//! single orientation.

use std::path::PathBuf;

use image::GenericImageView;

use ps_model::{PaddleOcrRec, rotate180_rgb};

#[test]
fn rec_on_postcls_dump_reaches_reference_conf() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/ppocrv4");
    let model = root.join("ch_PP-OCRv4_rec_infer.onnx");
    let keys = root.join("ppocr_keys_v1.txt");
    if !model.exists() || !keys.exists() {
        eprintln!("skip: artifacts missing");
        return;
    }
    let mut rec = PaddleOcrRec::open(&model, &keys, 1).expect("rec");
    for i in 0..4 {
        let path = root.join(format!("postcls{i}.png"));
        if !path.exists() {
            eprintln!("skip: {path:?} missing");
            continue;
        }
        let img = image::ImageReader::open(&path)
            .expect("open")
            .decode()
            .expect("decode");
        let (w, h) = img.dimensions();
        let rgb = img.to_rgb8().into_raw();
        let as_is = rec.recognize(h as usize, w as usize, &rgb).expect("rec");
        let mut rotated = rgb.clone();
        rotate180_rgb(&mut rotated, w as usize, h as usize);
        let flipped = rec
            .recognize(h as usize, w as usize, &rotated)
            .expect("rec");
        eprintln!(
            "postcls{i} {w}x{h} as-is conf={:.3} rot180 conf={:.3} best={:?}={:.3}",
            as_is.conf,
            flipped.conf,
            if flipped.conf > as_is.conf {
                "rot180"
            } else {
                "as-is"
            },
            as_is.conf.max(flipped.conf)
        );
        let best = as_is.conf.max(flipped.conf);
        assert!(best >= 0.9, "postcls{i} best conf {best:.3} low");
    }
}

#[test]
fn rec_on_line11_postcls_dump_matches_reference_conf() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/ppocrv4");
    let model = root.join("ch_PP-OCRv4_rec_infer.onnx");
    let keys = root.join("ppocr_keys_v1.txt");
    let path = root.join("postcls11.png");
    if !model.exists() || !keys.exists() || !path.exists() {
        eprintln!("skip: artifacts missing");
        return;
    }
    let img = image::ImageReader::open(&path)
        .expect("open")
        .decode()
        .expect("decode");
    let (w, h) = img.dimensions();
    let rgb = img.to_rgb8().into_raw();
    let mut rec = PaddleOcrRec::open(&model, &keys, 1).expect("rec");
    let line = rec.recognize(h as usize, w as usize, &rgb).expect("rec");
    eprintln!(
        "line11 postcls {w}x{h} conf={:.3} text={:?}",
        line.conf, line.text
    );
    assert!(line.conf >= 0.9, "line11 conf {:.3} low", line.conf);
}
