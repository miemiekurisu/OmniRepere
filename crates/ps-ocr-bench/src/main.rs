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

/// No personal cloud library is ever a default (AGENTS 15: regenerable inputs
/// live under `_tmp`); pass the photo directory explicitly.
const DEFAULT_DIR: &str = "_tmp/corpus/photo-ocr-bench";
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

    // Engine-lane neighbors (ADR-MODEL-005): identity photo metrics runs on
    // the SAME file (second full decode) and the L1 concept detector rides
    // the shared frame. Timed here so per-stage bottlenecks are measured on
    // one machine under one sample policy (user directive 2026-09-12).
    let metrics_phase_cost_skip = std::env::var_os("PS_BENCH_SKIP_METRICS").is_some();
    let l1_path = std::env::var_os("PS_L1_MODEL_DIR")
        .map(|d| PathBuf::from(d).join("picodet_s_416.onnx"))
        .unwrap_or_else(|| PathBuf::from("_tmp/downloads/det-bench/picodet_s_416.onnx"));
    let mut l1 = ps_model::det::PicoDet::open(&l1_path, 1)
        .map_err(|e| format!("l1 {e}"))
        .ok();
    let text_embed_dir = std::env::var_os("PS_TEXT_EMBED_DIR")
        .or_else(|| std::env::var_os("PS_BGE_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("_tmp/downloads/e5small"));
    let mut text_embed = text_embed_model_path(&text_embed_dir).and_then(|model| {
        ps_model::BertMeanPoolEmbedder::open_e5_small(
            &model,
            &text_embed_dir.join("tokenizer.json"),
            1,
        )
        .ok()
    });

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
            ..ScanLimits::default()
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
    let mut metrics_phase = Phase::default();
    let mut l1_phase = Phase::default();
    let mut text_embed_phase = Phase::default();
    let mut warp_phase = Phase::default();
    let mut det_phase = Phase::default();
    let mut cls_phase = Phase::default();
    let mut rec_phase = Phase::default();
    let mut e2e_phase = Phase::default();
    let mut lines_per_photo = Phase::default();
    let mut chars_per_photo = Phase::default();
    let mut measured = 0usize;
    let mut skipped = 0usize;
    // OCR'd photo bodies + kept-order sampling bookkeeping (similarity
    // calibration phase consumes these; ADR-MODEL-002 § VECTOR_MIN_SIMILARITY).
    let mut bodies: Vec<String> = Vec::new();
    let mut has_text: Vec<bool> = Vec::new();
    let mut names: Vec<String> = Vec::new();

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
                // metrics lane as the engine runs it today: a SECOND full
                // decode of the same file + full-res pHash/sharpness image
                if !metrics_phase_cost_skip {
                    let t = Instant::now();
                    let _ = ps_media::photo::photo_metrics(path);
                    metrics_phase.record(t.elapsed().as_secs_f64() * 1000.0);
                }
                if let Some(det_session) = l1.as_mut() {
                    let t = Instant::now();
                    let detected =
                        det_session.detect(h, w, &rgb, ps_model::det::PICO_DET_MIN_SCORE);
                    match detected {
                        Ok(_dets) => l1_phase.record(t.elapsed().as_secs_f64() * 1000.0),
                        Err(_) => l1_phase.record(-1.0),
                    }
                }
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
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if !warm {
                e2e_phase.record(ms);
                bodies.push(ps_model_ocr_body(&lines));
                names.push(
                    path.file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                );
                // mirror the engine admission gate (ocr_min_body_chars=15):
                // sub-threshold photos are metadata-only in the real engine
                has_text.push(
                    bodies
                        .last()
                        .map(|b| b.chars().count() >= 15)
                        .unwrap_or(false),
                );
                // e5 passage embed of the OCR body mirrors the engine's vector feed
                if let (Some(embedder), true) = (
                    text_embed.as_mut(),
                    has_text.last().copied().unwrap_or(false),
                ) {
                    let t = Instant::now();
                    let body = bodies[bodies.len() - 1].clone();
                    let _ = embedder.embed_passage(&body);
                    text_embed_phase.record(t.elapsed().as_secs_f64() * 1000.0);
                }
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

    /// Joins an e2e OCR run's lines to the exact TextStore body the indexer
    /// would persist (conf-floor filtering belongs to the engine; for the
    /// similarity calibration the raw join matches the vector-row content).
    fn query_of_body(body: &str) -> String {
        let first = body.lines().next().unwrap_or(body);
        let short: String = first.chars().take(12).collect();
        format!("帮我找里面有「{short}」的照片")
    }
    fn ps_model_ocr_body(lines: &[(ps_model::ocr::TextBox, ps_model::ocr::OcrLine)]) -> String {
        lines
            .iter()
            .filter(|(_, line)| line.conf >= 0.5)
            .map(|(_, line)| line.text.trim().to_owned())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Resolves the text-encoder ONNX file inside `dir`. Xenova publishes
    /// `model_quantized.onnx`; the `onnx_model*` names cover a retired BGE
    /// cache or a hand-placed fp32 copy (mirrors `MODEL_FILE_CANDIDATES`).
    fn text_embed_model_path(dir: &std::path::Path) -> Option<PathBuf> {
        [
            "model_quantized.onnx",
            "onnx_model_quantized.onnx",
            "onnx_model.onnx",
        ]
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
    }

    /// UTF-8-safe byte clamp at `max_bytes` (mirrors engine truncate_utf8).
    fn clamp_utf8(text: &str, max_bytes: usize) -> &str {
        if text.len() <= max_bytes {
            return text;
        }
        let mut end = max_bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    }

    /// Cosine similarity helper (same convention as FlatStore).
    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
        let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
        let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
        if na <= 0.0 || nb <= 0.0 {
            0.0
        } else {
            dot / (na * nb)
        }
    }

    /// Similarity calibration over the sampled photo set (gated at ≥8
    /// text-bearing photos): positives = a natural-language phrase lifted from
    /// the photo’s own body vs that body; negatives = the same phrases vs
    /// every OTHER photo body. Queries go through the same `query: ` prefix
    /// ps-engine's `embed_query` applies, so this is the band
    /// VECTOR_MIN_SIMILARITY gates at search time.
    fn similarity_calibration(
        bodies: &[String],
        has_text: &[bool],
        names: &[String],
    ) -> Option<String> {
        let text_embed_dir = std::path::Path::new("_tmp/downloads/e5small");
        let mut text_embed = ps_model::BertMeanPoolEmbedder::open_e5_small(
            &text_embed_model_path(text_embed_dir)?,
            &text_embed_dir.join("tokenizer.json"),
            1,
        )
        .ok()?;
        let idxs: Vec<usize> = has_text
            .iter()
            .enumerate()
            .filter_map(|(i, &t)| t.then_some(i))
            .collect();
        if idxs.len() < 8 {
            return None;
        }
        // bounded: at most the first 16 text-bearing photos
        let idxs = &idxs[..idxs.len().min(16)];
        let half = ps_model::MAX_EMBED_TEXT_BYTES / 2;
        let texts: Vec<String> = idxs
            .iter()
            .map(|&i| clamp_utf8(&bodies[i], half).to_owned())
            .collect();
        let embeddings: Vec<Vec<f32>> = texts
            .iter()
            .filter_map(|text| text_embed.embed_passage(text).ok())
            .collect();
        if embeddings.len() < 2 {
            return None;
        }
        let queries: Vec<String> = texts.iter().map(|t| query_of_body(t)).collect();
        let query_embs: Vec<Vec<f32>> = queries
            .iter()
            .filter_map(|q| text_embed.embed_query(q).ok())
            .collect();
        let mut pos = Vec::new();
        let mut neg = Vec::new();
        for (i, q) in query_embs.iter().enumerate() {
            for (j, d) in embeddings.iter().enumerate() {
                let sim = cosine(q, d);
                if i == j {
                    pos.push(sim);
                } else {
                    neg.push(sim);
                }
            }
        }
        pos.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        neg.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let pos_min = pos.first().copied().unwrap_or(0.0);
        let pos_p50 = pos[pos.len().saturating_sub(1) / 2];
        let neg_max = neg.last().copied().unwrap_or(0.0);
        let neg_p95 =
            neg[(((neg.len() as f64) * 0.95).round() as usize).min(neg.len().saturating_sub(1))];
        let sep_ok = pos_min > neg_max;
        let suggested = if sep_ok {
            let mid = (pos_min + neg_max) / 2.0;
            format!("{:.2}", (mid * 100.0).round() / 100.0)
        } else {
            "NOT separable — raise floor above neg_max or gate differently".to_owned()
        };
        // per-photo table + top confusing cross pairs (evidence for the
        // user request "文件名,我看看"): which photos actually group.
        let mut photo_table = String::new();
        for (slot, &full_idx) in idxs.iter().enumerate() {
            if slot >= embeddings.len() {
                break;
            }
            let body = &bodies[full_idx];
            let first: String = body.lines().next().unwrap_or("").chars().take(24).collect();
            photo_table.push_str(&format!(
                "\n| {} | {} | {} |",
                names.get(full_idx).map(String::as_str).unwrap_or("?"),
                first,
                body.chars().count()
            ));
        }
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (i, q) in query_embs.iter().enumerate() {
            for (j, d) in embeddings.iter().enumerate() {
                if i != j {
                    let sim = cosine(q, d);
                    if sim >= 0.45 {
                        pairs.push((sim, i, j));
                    }
                }
            }
        }
        pairs.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        pairs.truncate(12);
        let mut pair_table = String::new();
        for (sim, i, j) in &pairs {
            pair_table.push_str(&format!(
                "\n| {:.3} | {}… | {} |",
                sim,
                clamp_utf8(&texts[*i], 18),
                names.get(idxs[*j]).map(String::as_str).unwrap_or("?")
            ));
        }
        Some(format!(
            "### Vector-threshold calibration ({} text photos, query-doc band)\npos min={pos_min:.3} p50={pos_p50:.3}; neg max={neg_max:.3} p95={neg_p95:.3}; separable={sep_ok}\nsuggested VECTOR_MIN_SIMILARITY = {suggested_placeholder}\n\nPhotos used (name | first line | chars):\n| photo | first line | chars |\n|---|---|---|{photo_table}\n\nCross-photo hits at ≥0.45 (query of X → someone else's body):\n| sim | query(first-line-of) | hit photo |\n|---|---|---|{pair_table}",
            embeddings.len(),
            suggested_placeholder = suggested
        ))
    }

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
        ("decode(rgb_frame #1)", &mut decode),
        (
            "photo_metrics(decode #2 + pHash/sharp FULL-res)",
            &mut metrics_phase,
        ),
        ("l1_picodet(shared frame, full-res rgb)", &mut l1_phase),
        ("text_embed(ocr body)", &mut text_embed_phase),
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
    if let Some(calib) = similarity_calibration(&bodies, &has_text, &names) {
        out.push(calib);
    }
    let report = out.join("\n");
    println!("{report}");
    if let Ok(path) = std::env::var("PS_BENCH_OUT") {
        let with_newline = format!("{report}\n");
        std::fs::write(&path, with_newline).expect("report write");
        println!("wrote {path}");
    }
}
