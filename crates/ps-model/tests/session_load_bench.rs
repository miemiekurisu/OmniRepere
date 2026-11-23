//! Model-session load cost (§49 heavy-worker lifecycle input, ADR-HEAVY-001):
//! how long each session takes to open and how much RSS it adds — the
//! numbers that decide standby-vs-batch for the ModelPlane.
//!
//! Gated per artifact on `_tmp/downloads` (AGENTS §40): a missing model skips
//! its section instead of failing the suite, so a deleted `_tmp` stays green.

use std::path::PathBuf;
use std::time::Instant;

fn downloads() -> Option<PathBuf> {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads"))
        .ok()
}

/// True when every artifact exists: a partially populated `_tmp/downloads` then
/// skips the affected section instead of failing the suite (AGENTS §15).
fn all_present(paths: &[PathBuf]) -> bool {
    paths.iter().all(|path| path.is_file())
}

fn rss_mib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        })
        .unwrap_or(0)
        / 1024
}

fn report(label: &str, started: Instant, rss_before: u64) {
    eprintln!(
        "{label}: open={:.2}s rss_after={}MiB (delta +{}MiB)",
        started.elapsed().as_secs_f64(),
        rss_mib(),
        rss_mib().saturating_sub(rss_before)
    );
}

#[test]
fn model_session_load_costs() {
    let Some(dl) = downloads() else {
        eprintln!("skip: _tmp/downloads absent");
        return;
    };
    eprintln!("baseline rss: {}MiB", rss_mib());

    // multilingual-e5-small (quantized int8) — file-body + query embedding
    let e5 = dl.join("e5small");
    let e5_model = e5.join("model_quantized.onnx");
    let e5_tokenizer = e5.join("tokenizer.json");
    if all_present(&[e5_model.clone(), e5_tokenizer.clone()]) {
        let t = Instant::now();
        let rss = rss_mib();
        let session = ps_model::BertMeanPoolEmbedder::open_e5_small(&e5_model, &e5_tokenizer, 1)
            .expect("e5 opens");
        report("multilingual-e5-small int8", t, rss);
        drop(session);
    } else {
        eprintln!("skip: multilingual-e5-small artifacts absent");
    }

    // PP-OCRv4 det/cls/rec (three sessions)
    let pp = dl.join("ppocrv4");
    let det_model = pp.join("ch_PP-OCRv4_det_infer.onnx");
    let cls_model = pp.join("ch_ppocr_mobile_v2.0_cls.onnx");
    let rec_model = pp.join("ch_PP-OCRv4_rec_infer.onnx");
    let rec_keys = pp.join("ppocr_keys_v1.txt");
    if all_present(&[
        det_model.clone(),
        cls_model.clone(),
        rec_model.clone(),
        rec_keys.clone(),
    ]) {
        let t = Instant::now();
        let rss = rss_mib();
        let det = ps_model::ocr::PaddleOcrDet::open(&det_model, 1).expect("det opens");
        report("OCR det", t, rss);
        let t = Instant::now();
        let rss = rss_mib();
        let cls = ps_model::ocr::PaddleOcrCls::open(&cls_model, 1).expect("cls opens");
        report("OCR cls", t, rss);
        let t = Instant::now();
        let rss = rss_mib();
        let rec = ps_model::ocr::PaddleOcrRec::open(&rec_model, &rec_keys, 1).expect("rec opens");
        report("OCR rec", t, rss);
        drop((det, cls, rec));
    } else {
        eprintln!("skip: ppocrv4 artifacts absent");
    }

    // CLIP text + vision towers — artifact-gated so benches on machines
    // without the 351MB vision ONNX still cover the rest.
    let clip = dl.join("chinese-clip-vit-base-patch16");
    let clip_text = clip.join("text_tower.onnx");
    let clip_tokenizer = clip.join("tokenizer.json");
    let clip_vision = clip.join("vision_tower.onnx");
    if all_present(&[clip_text.clone(), clip_tokenizer.clone()]) {
        let t = Instant::now();
        let rss = rss_mib();
        let text = ps_model::clip::ClipTextTower::open(&clip_text, &clip_tokenizer, 1)
            .expect("clip text opens");
        report("CLIP text tower", t, rss);
        if clip_vision.is_file() {
            let t = Instant::now();
            let rss = rss_mib();
            let vision =
                ps_model::clip::ClipImageTower::open(&clip_vision, 1).expect("clip vision opens");
            report("CLIP vision tower (351MB onnx)", t, rss);
            drop((text, vision));
        } else {
            eprintln!("skip: clip vision tower absent");
            drop(text);
        }
    } else {
        eprintln!("skip: chinese-clip artifacts absent");
    }

    // PicoDet L1
    let pico_model = dl.join("det-bench/picodet_s_416.onnx");
    if pico_model.is_file() {
        let t = Instant::now();
        let rss = rss_mib();
        let pico = ps_model::det::PicoDet::open(&pico_model, 1).expect("picodet opens");
        report("PicoDet s 416", t, rss);
        drop(pico);
    } else {
        eprintln!("skip: picodet artifact absent");
    }

    // Silero VAD
    let vad_model = dl.join("silero-vad/onnx_model.onnx");
    if vad_model.is_file() {
        let t = Instant::now();
        let rss = rss_mib();
        let vad = ps_model::vad::SileroVad::open(&vad_model, 1).expect("vad opens");
        report("Silero VAD", t, rss);
        drop(vad);
    } else {
        eprintln!("skip: silero-vad artifact absent");
    }

    eprintln!("final rss: {}MiB", rss_mib());
}
