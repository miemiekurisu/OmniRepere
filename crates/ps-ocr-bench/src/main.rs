//! Batch 3D photo-OCR speed report (ADR-MODEL-002, route 3/3).
//!
//! Deterministic sample of a real photo library, phased timings
//! (decode / det / cls / rec / end-to-end recognize) over real OCR
//! sessions, p50/p95 distributions, plus a warm-stability repeat of the
//! calibration sample. Engineering smoke record for the model-choice
//! tradeoff (NOT the Fixed-Hardware formal perf record, AGENTS §13.1).
//!
//!   cargo run --release -p ps-ocr-bench -- [photo-dir] [sample-count]
//!   PS_OCR_DIR=... PS_BENCH_OUT=... (defaults: _tmp paths)

use std::path::{Path, PathBuf};
use std::time::Instant;

use ps_fs::{ScanLimits, ScanVisitor, ScannedFile, scan_tree};
use ps_model::ocr::PaddleOcr;
use ps_model::ocr::{PaddleOcrCls, PaddleOcrDet, PaddleOcrRec};

const DEFAULT_DIR: &str = "/mnt/library/OneDrive/图片";
const DEFAULT_COUNT: usize = 50;
const WARMUP: usize = 3;
const REPEAT_SAMPLE: usize = 10;
const PHOTO_EXTS: [&str; 3] = ["jpg", "jpeg", "png"];

/// Deterministic extension-gated collector (sorted later, stride sampled).
struct Collector {
    files: Vec<ScannedFile>,
}

impl ScanVisitor for Collector {
    fn visit(&mut self, file: &ScannedFile) -> bool {
        if PHOTO_EXTS.contains(&file.extension.to_lowercase().as_str()) {
            self.files.push(ScannedFile {
                path: file.path.clone(),
                file_name: file.file_name.clone(),
                extension: file.extension.clone(),
                size: file.size,
                modified: file.modified,
            });
        }
        true
    }
}

#[derive(Default)]
struct Phase {
    ms: Vec<f64>,
}

impl Phase {
    fn record(&mut self, value: f64) {
        self.ms.push(value);
    }
    fn stats(&mut self) -> (f64, f64, f64) {
        self.ms
            .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mean = self.ms.iter().sum::<f64>() / self.ms.len().max(1) as f64;
        let p95 = self
            .ms
            .get((((self.ms.len() as f64) * 0.95).round() as usize).saturating_sub(1))
            .copied()
            .unwrap_or(0.0);
        let p50 = self
            .ms
            .get((((self.ms.len() as f64) * 0.50).round() as usize).saturating_sub(1))
            .copied()
            .unwrap_or(0.0);
        (p50, p95, mean)
    }
}

fn pct_of(mut values: Vec<f64>, q: f64) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((values.len() as f64) * q).min(values.len() as f64 - 1.0) as usize;
    values[idx]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| DEFAULT_DIR.to_owned());
    let count: usize = args
        .get(2)
        .and_then(|c| c.parse().ok())
        .unwrap_or(DEFAULT_COUNT);
    // ORT intra-op threads per session (1 = previous baseline); the third
    // CLI arg or PS_OCR_THREADS drives the 1/2/4/8 curve sweep.
    let threads: usize = args
        .get(3)
        .and_then(|v| v.parse().ok())
        .or_else(|| {
            std::env::var("PS_OCR_THREADS")
                .ok()
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(1)
        .clamp(1, 8);
    let ocr_dir = std::env::var_os("PS_OCR_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new("_tmp").join("downloads").join("ppocrv4"));

    // ------------------------------------------------------------------
    // Session open (fail loudly: a bench with open failures is bogus).
    // ------------------------------------------------------------------
    let det_path = ocr_dir.join("ch_PP-OCRv4_det_infer.onnx");
    let cls_path = ocr_dir.join("ch_ppocr_mobile_v2.0_cls.onnx");
    let rec_path = ocr_dir.join("ch_PP-OCRv4_rec_infer.onnx");
    let keys_path = ocr_dir.join("ppocr_keys_v1.txt");
    let mut det = PaddleOcrDet::open(&det_path, threads).expect("det session");
    let mut cls = PaddleOcrCls::open(&cls_path, threads).expect("cls session");
    let mut rec = PaddleOcrRec::open(&rec_path, &keys_path, threads).expect("rec session");
    let mut e2e = PaddleOcr::open(&det_path, Some(&cls_path), &rec_path, &keys_path, threads)
        .expect("pipeline session");

    // ------------------------------------------------------------------
    // Deterministic library sample: full extension-filtered walk (bounded
    // depth via ps-fs), sorted by path, even stride of `count` entries.
    // ------------------------------------------------------------------
    let mut collector = Collector { files: Vec::new() };
    let summary = scan_tree(
        Path::new(&dir),
        &ScanLimits {
            max_files: 200_000,
            max_depth: 12,
        },
        &mut collector,
    )
    .expect("library walk");
    collector.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let total = collector.files.len();
    let mut paths: Vec<PathBuf> = Vec::with_capacity(count);
    let stride = if total > 0 {
        f64::from(u32::try_from(total).unwrap_or(u32::MAX))
            / f64::from(u32::try_from(count).unwrap_or(u32::MAX))
    } else {
        f64::NAN
    };
    for i in 0..count.min(total) {
        let idx = ((i as f64) * stride).floor() as usize;
        paths.push(collector.files[idx.min(total - 1)].path.clone());
    }
    println!(
        "library walk: visited={} photo_files={total} sampled={} stride={stride:.3}",
        summary.files_visited,
        paths.len(),
    );

    // ------------------------------------------------------------------
    // Phased timings (warmup first files discarded).
    // ------------------------------------------------------------------
    let mut decode = Phase::default();
    let mut warp_phase = Phase::default();
    let mut det_phase = Phase::default();
    let mut cls_phase = Phase::default();
    let mut rec_phase = Phase::default();
    let mut e2e_phase = Phase::default();
    let mut lines_per_photo = Phase::default();
    let mut chars_per_photo = Phase::default();
    let mut measured = 0usize;
    let mut skipped = 0usize;

    for (run_no, path) in paths.iter().enumerate() {
        let warm = run_no < WARMUP;
        let frame = {
            let t = Instant::now();
            let frame = ps_media::photo::photo_rgb_frame(path);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            let Ok((w, h, rgb)) = frame else {
                skipped += 1;
                eprintln!("skip (decode): {}", path.display());
                continue;
            };
            if !warm {
                decode.record(ms);
            }
            (w, h, rgb)
        };
        let (w_32, h_32, rgb) = frame;
        let w = usize::try_from(w_32).unwrap_or(0);
        let h = usize::try_from(h_32).unwrap_or(0);
        if w == 0 || h == 0 {
            skipped += 1;
            continue;
        }

        let det_boxes = {
            let t = Instant::now();
            let boxes = det
                .detect(h, w, &rgb)
                .map_err(|e| format!("det {} : {e}", path.display()))
                .expect("det");
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if !warm {
                det_phase.record(ms);
            }
            boxes
        };

        // warp + cls + rec over every detected crop (phase sums, no rescue
        // chain; crop dims replicate PaddleOcr::recognize's corner-extent
        // math so phases sum like the production path).
        let mut warp_sum = 0.0f64;
        let mut cls_sum = 0.0f64;
        let mut rec_sum = 0.0f64;
        let mut chars = 0usize;
        let mut lines = 0usize;
        for &b in &det_boxes {
            let cw = ((b.corners[2].0 - b.corners[0].0).round() as usize)
                .min(w.max(h) * 2)
                .max(8);
            let chh = ((b.corners[2].1 - b.corners[0].1).round() as usize).max(8);
            let crop = {
                let t = Instant::now();
                let crop =
                    ps_model::warp_quad_bicubic(&rgb, w, h, b.corners, cw, chh).expect("warp");
                warp_sum += t.elapsed().as_secs_f64() * 1000.0;
                crop
            };
            let flipped = {
                let t = Instant::now();
                let flip = cls.flip_needed(chh, cw, &crop).unwrap_or(false);
                cls_sum += t.elapsed().as_secs_f64() * 1000.0;
                let mut crop = crop;
                if flip {
                    ps_model::rotate180_rgb(&mut crop, cw, chh);
                }
                crop
            };
            {
                let t = Instant::now();
                if let Ok(line) = rec.recognize(chh, cw, &flipped) {
                    chars += line.text.trim().chars().count();
                    lines += 1;
                }
                rec_sum += t.elapsed().as_secs_f64() * 1000.0;
            }
        }
        {
            let t = Instant::now();
            let lines = e2e
                .recognize(h, w, &rgb)
                .map_err(|e| format!("e2e {} : {e}", path.display()))
                .expect("recognize");
            let _ = lines;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if !warm {
                e2e_phase.record(ms);
            }
        }
        if !warm {
            warp_phase.record(warp_sum);
            cls_phase.record(cls_sum);
            rec_phase.record(rec_sum);
            lines_per_photo.record(f64::from(u32::try_from(lines).unwrap_or(u32::MAX)));
            chars_per_photo.record(f64::from(u32::try_from(chars).unwrap_or(u32::MAX)));
            measured += 1;
            print!("\rphoto {}/{} done", run_no + 1, paths.len());
        }
    }
    println!();

    // ------------------------------------------------------------------
    // Warm-stability: the calibrated sample, repeated back-to-back.
    // ------------------------------------------------------------------
    let calibration = PathBuf::from("_tmp/downloads/ppocrv4/sample1.jpg");
    let mut repeat_ms = Vec::new();
    if calibration.exists() {
        let (w_32, h_32, rgb) =
            ps_media::photo::photo_rgb_frame(&calibration).expect("calibration decode");
        let w = usize::try_from(w_32).unwrap_or(0);
        let h = usize::try_from(h_32).unwrap_or(0);
        for _ in 0..REPEAT_SAMPLE {
            let t = Instant::now();
            let _ = e2e
                .recognize(h, w, &rgb)
                .map_err(|e| format!("repeat: {e}"))
                .expect("repeat recognize");
            repeat_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
    }

    // ------------------------------------------------------------------
    // Markdown report.
    // ------------------------------------------------------------------
    let mut out = Vec::new();
    out.push("# OCR photo speed — ps-ocr-bench (smoke)".to_owned());
    out.push(format!(
        "dir={dir} sampled={measured} skipped={skipped} warmup={WARMUP} threads=1"
    ));
    out.push("### Phased per-photo timings (release)".to_owned());
    out.push("| phase | p50_ms | p95_ms | mean_ms |".to_owned());
    out.push("|---|---|---|---|".to_owned());
    for (name, phase) in [
        ("decode(rgb_frame)", &mut decode),
        ("det", &mut det_phase),
        ("warp(Σcrops)", &mut warp_phase),
        ("cls(Σcrops, no rescue)", &mut cls_phase),
        ("rec(Σcrops, no rescue)", &mut rec_phase),
        ("e2e recognize(incl. rescue)", &mut e2e_phase),
    ] {
        let (p50, p95, mean) = phase.stats();
        out.push(format!("| {name} | {p50:.1} | {p95:.1} | {mean:.1} |"));
    }
    out.push("### Photo content".to_owned());
    let lines_stats = lines_per_photo.stats();
    let chars_stats = chars_per_photo.stats();
    out.push(format!(
        "lines/photo p50={:.0} mean={:.0}; chars/photo p50={:.0} mean={:.0}",
        lines_stats.0, lines_stats.2, chars_stats.0, chars_stats.2,
    ));
    if !repeat_ms.is_empty() {
        out.push(format!(
            "### sample1.jpg ×{REPEAT_SAMPLE} (warm stability): e2e p50={:.1}ms p95={:.1}ms",
            pct_of(repeat_ms.clone(), 0.50),
            pct_of(repeat_ms, 0.95),
        ));
    }
    let (p50, p95, _) = e2e_phase.stats();
    if p50 > 0.0 {
        let per_lib = (total as f64) * (p50 / 1000.0);
        let per_lib_p95 = (total as f64) * (p95 / 1000.0);
        out.push(format!(
            "### Whole-library extrapolation at this machine ({total} photos): p50={:.1}h p95={:.1}h (single lane)",
            per_lib / 3600.0,
            per_lib_p95 / 3600.0,
        ));
    }
    let report = out.join("\n");
    println!("{report}");
    if let Ok(path) = std::env::var("PS_BENCH_OUT") {
        let with_newline = format!("{report}\n");
        std::fs::write(&path, with_newline).expect("report write");
        println!("wrote {path}");
    }
}
