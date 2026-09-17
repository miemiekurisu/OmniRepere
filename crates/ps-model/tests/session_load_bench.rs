//! Model-session load cost (§49 heavy-worker lifecycle input, ADR-HEAVY-001):
//! how long each session takes to open and how much RSS it adds — the
//! numbers that decide standby-vs-batch for the ModelPlane.
//!
//! Gated on `_tmp/downloads` artifacts (AGENTS §40); skips when absent.

use std::path::PathBuf;
use std::time::Instant;

fn downloads() -> Option<PathBuf> {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads"))
        .ok()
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

    // BGE (quantized) — file-body + query embedding
    let t = Instant::now();
    let rss = rss_mib();
    let bge = ps_model::BgeSmallZh::open(
        &dl.join("bge-small-zh-v1.5/onnx_model_quantized.onnx"),
        &dl.join("bge-small-zh-v1.5/tokenizer.json"),
        1,
    )
    .expect("bge opens");
    report("BGE-small-zh quant", t, rss);
    drop(bge);

    // PP-OCRv4 det/cls/rec (three sessions)
    let pp = dl.join("ppocrv4");
    let t = Instant::now();
    let rss = rss_mib();
    let det = ps_model::ocr::PaddleOcrDet::open(&pp.join("ch_PP-OCRv4_det_infer.onnx"), 1)
        .expect("det opens");
    report("OCR det", t, rss);
    let t = Instant::now();
    let rss = rss_mib();
    let cls = ps_model::ocr::PaddleOcrCls::open(&pp.join("ch_ppocr_mobile_v2.0_cls.onnx"), 1)
        .expect("cls opens");
    report("OCR cls", t, rss);
    let t = Instant::now();
    let rss = rss_mib();
    let rec = ps_model::ocr::PaddleOcrRec::open(
        &pp.join("ch_PP-OCRv4_rec_infer.onnx"),
        &pp.join("ppocr_keys_v1.txt"),
        1,
    )
    .expect("rec opens");
    report("OCR rec", t, rss);
    drop((det, cls, rec));

    // CLIP text + vision towers — artifact-gated so benches on machines
    // without the 351MB vision ONNX still cover the rest.
    let clip = dl.join("chinese-clip-vit-base-patch16");
    if clip.join("tokenizer.json").is_file() {
        let t = Instant::now();
        let rss = rss_mib();
        let text = ps_model::clip::ClipTextTower::open(
            &clip.join("text_tower.onnx"),
            &clip.join("tokenizer.json"),
            1,
        )
        .expect("clip text opens");
        report("CLIP text tower", t, rss);
        let t = Instant::now();
        let rss = rss_mib();
        let vision = ps_model::clip::ClipImageTower::open(&clip.join("vision_tower.onnx"), 1)
            .expect("clip vision opens");
        report("CLIP vision tower (351MB onnx)", t, rss);
        drop((text, vision));
    } else {
        eprintln!("skip: chinese-clip artifacts absent");
    }

    // PicoDet L1
    let t = Instant::now();
    let rss = rss_mib();
    let pico = ps_model::det::PicoDet::open(&dl.join("det-bench/picodet_s_416.onnx"), 1)
        .expect("picodet opens");
    report("PicoDet s 416", t, rss);
    drop(pico);

    // Silero VAD
    let t = Instant::now();
    let rss = rss_mib();
    let vad = ps_model::vad::SileroVad::open(&dl.join("silero-vad/onnx_model.onnx"), 1)
        .expect("vad opens");
    report("Silero VAD", t, rss);
    drop(vad);

    eprintln!("final rss: {}MiB", rss_mib());
}
