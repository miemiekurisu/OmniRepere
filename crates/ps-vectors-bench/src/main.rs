//! Batch 3C vector-backend bake-off (authority doc §70 Batch 3C).
//!
//! Compares our FlatExact ground-truth plane against candidate ANN and
//! SQL backends on an identical deterministic corpus/query set. These
//! are engineering smoke numbers (NOT the Fixed-Hardware formal perf
//! record — that happens on the designated machine, AGENTS §13.1).
//!
//! Backends are feature-gated so a broken native build (usearch cmake,
//! sqlite-vec cc) cannot break the whole crate:
//!   cargo run --release -p ps-vectors-bench --features hnsw
//!   cargo run ... --features sqlite-vec
//!   cargo run ... --features usearch

use std::time::Instant;

use ps_vectors::FlatStore;

const DIM: usize = 512;
const CORPUS: usize = 50_000;
const QUERIES: usize = 20;
const TOP_K: usize = 10;
const SEED: u64 = 0x5356_4543_4233_4335; // "SVECB3C5"

/// Deterministic LCG corpus (reproducible across backends/runs).
struct Lcg(u64);
impl Lcg {
    fn next_f32(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let bits = (self.0 >> 33) & 0x00FF_FFFF;
        (bits as f32 / 16_777_216.0) * 2.0 - 1.0
    }
    fn row(&mut self) -> Vec<f32> {
        (0..DIM).map(|_| self.next_f32()).collect()
    }
}

fn gen_corpus() -> Vec<Vec<f32>> {
    let mut rng = Lcg(SEED);
    (0..CORPUS).map(|_| rng.row()).collect()
}

fn gen_queries() -> Vec<Vec<f32>> {
    let mut rng = Lcg(SEED ^ 0x9E37_79B9_7F4A_7C15);
    (0..QUERIES).map(|_| rng.row()).collect()
}

fn pct(values: &mut [f64], q: f64) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((values.len() as f64) * q).min(values.len() as f64 - 1.0) as usize;
    values[idx]
}

fn recall_at_k(gt: &[Vec<u64>], got: &[Vec<u64>]) -> f64 {
    let mut hits = 0usize;
    let mut total = 0usize;
    for (g, r) in gt.iter().zip(got.iter()) {
        total += g.len();
        hits += g.iter().filter(|id| r.contains(id)).count();
    }
    if total == 0 {
        return 0.0;
    }
    hits as f64 / total as f64
}

fn fmt_line(name: &str, build_s: f64, queries_ms: &[f64], rec: Option<f64>, disk: usize) -> String {
    let mut lat = queries_ms.to_vec();
    format!(
        "| {} | {:.2} | {:.1} | {:.1} | {:.1} | {} | {} |",
        name,
        build_s,
        pct(&mut lat, 0.50),
        pct(&mut lat, 0.95),
        lat.iter().sum::<f64>() / lat.len() as f64,
        rec.map_or_else(|| "GT".to_owned(), |r| format!("{r:.2}")),
        format_bytes(disk),
    )
}

fn format_bytes(b: usize) -> String {
    if b >= 1024 * 1024 {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KB", b as f64 / 1024.0)
    }
}

fn norm_dir() -> std::path::PathBuf {
    std::path::PathBuf::from("_tmp/bench/vector-bakeoff")
}

/// FlatExact baseline: returns (gt top-k ids per query, latencies, build_s, disk).
fn flat_run(corpus: &[Vec<f32>], queries: &[Vec<f32>]) -> (Vec<Vec<u64>>, Vec<f64>, f64, usize) {
    let dir = norm_dir().join("flat");
    std::fs::create_dir_all(&dir).expect("tmp dir");
    let path = dir.join("vectors.bin");
    let _ = std::fs::remove_file(&path);
    let started = Instant::now();
    let store = FlatStore::open(&path, DIM).expect("flat open");
    // object_id 0 is the tombstone sentinel in the store format; offset ids by 1.
    for (i, row) in corpus.iter().enumerate() {
        store.upsert(i as u64 + 1, row).expect("upsert");
    }
    let build_s = started.elapsed().as_secs_f64();
    let disk = std::fs::metadata(&path).map_or(0, |m| m.len() as usize);
    let mut lat = Vec::with_capacity(queries.len());
    let mut ids = Vec::with_capacity(queries.len());
    for q in queries {
        let t = Instant::now();
        let hits = store.search(q, TOP_K).expect("flat search");
        lat.push(t.elapsed().as_secs_f64() * 1000.0);
        ids.push(
            hits.into_iter()
                .map(|h| h.object_id - 1) // un-offset sentinel shift
                .collect(),
        );
    }
    drop(store);
    (ids, lat, build_s, disk)
}

#[cfg(feature = "hnsw")]
fn hnsw_run(
    corpus: &[Vec<f32>],
    queries: &[Vec<f32>],
    gt: &[Vec<u64>],
) -> Result<(f64, Vec<f64>, f64), String> {
    use hnsw_rs::prelude::*;
    let started = Instant::now();
    // (max_nb_connection, max_elements, max_layer, ef_construction, metric)
    let hnsw: Hnsw<f32, DistCosine> = Hnsw::new(32, CORPUS, 16, 200, DistCosine {});
    for (i, row) in corpus.iter().enumerate() {
        hnsw.insert((row.as_slice(), i));
    }
    let build_s = started.elapsed().as_secs_f64();
    // sanity: first query top-3 GT vs hnsw top-3 (distance semantics)
    let probe = hnsw.search(&queries[0], TOP_K, 512);
    println!("probe gt_id0={:?} gt_dist={:.4}", gt[0][0], {
        let q = &queries[0];
        let r = &corpus[gt[0][0] as usize];
        let dot: f32 = q.iter().zip(r.iter()).map(|(a, b)| a * b).sum();
        let na: f32 = q.iter().map(|a| a * a).sum::<f32>().sqrt();
        let nb: f32 = r.iter().map(|a| a * a).sum::<f32>().sqrt();
        1f32 - dot / (na * nb)
    });
    println!(
        "probe hnsw_top3={:?} dists={:?}",
        probe.iter().take(3).map(|n| n.d_id).collect::<Vec<_>>(),
        probe.iter().take(3).map(|n| n.distance).collect::<Vec<_>>(),
    );
    let mut lat = Vec::with_capacity(queries.len());
    let mut ids = Vec::with_capacity(queries.len());
    for q in queries {
        let t = Instant::now();
        let hits = hnsw.search(q, TOP_K, 512);
        lat.push(t.elapsed().as_secs_f64() * 1000.0);
        // hnsw_rs cosine DistCosine distance in [0, 2]: convert none needed
        ids.push(hits.into_iter().map(|n| n.d_id as u64).collect());
    }
    let rec = recall_at_k(gt, &ids);
    Ok((build_s, lat, rec))
}

#[cfg(feature = "usearch")]
fn usearch_run(
    corpus: &[Vec<f32>],
    queries: &[Vec<f32>],
    gt: &[Vec<u64>],
) -> Result<(f64, Vec<f64>, f64), String> {
    use usearch::{Index as UIndex, IndexOptions, MetricKind, ScalarKind};

    let started = Instant::now();
    // 2.26.2 binding: options-based construction; f32 cosine matches the
    // lexical-plane setup used by the other candidates.
    // match the hnsw_rs candidate's construction budget (M=32,
    // ef_construction=200 → expansion_add 320 keeps build minutes-shaped)
    let options = IndexOptions {
        dimensions: DIM,
        metric: MetricKind::Cos,
        quantization: ScalarKind::F32,
        connectivity: 32,
        ..Default::default()
    };
    let index = UIndex::new(&options).map_err(|e| e.to_string())?;
    index.reserve(CORPUS).map_err(|e| e.to_string())?;
    index.change_expansion_add(320);
    for (i, row) in corpus.iter().enumerate() {
        index.add(i as u64, row).map_err(|e| e.to_string())?;
    }
    let build_s = started.elapsed().as_secs_f64();
    // same search budget as the hnsw candidate (ef_search=512) so the
    // bake-off compares latency at comparable accuracy targets
    index.change_expansion_search(512);
    let mut lat = Vec::with_capacity(queries.len());
    let mut ids = Vec::with_capacity(queries.len());
    for q in queries {
        let t = Instant::now();
        let matches = index.search(q, TOP_K).map_err(|e| e.to_string())?;
        lat.push(t.elapsed().as_secs_f64() * 1000.0);
        ids.push(matches.keys.clone());
    }
    let rec = recall_at_k(gt, &ids);
    Ok((build_s, lat, rec))
}

#[cfg(feature = "sqlite-vec")]
mod sqlvec {
    /// Registers the extension initializer process-wide. Doc pattern from
    /// the sqlite-vec crate README (its init performs the rest internally):
    ///
    /// SAFETY: `sqlite3_auto_extension` stores a C-ABI fn pointer invoked
    /// by every later `Connection` open inside sqlite3 core; the pointer
    /// is a compiled-in, leaked-lifetime function, and `sqlite_vei_init`
    /// is the crate's exported entry point designed for this call.
    pub fn install() -> Result<(), String> {
        let init = sqlite_vec::sqlite3_vec_init;
        let raw: rusqlite::auto_extension::RawAutoExtension =
            // SAFETY: crate-recommended wiring (sqlite-vec's own lib.rs
            // tests do exactly this): the compiled sqlite3_vec_init has
            // the RawAutoExtension shape and is a leaked process-lifetime
            // C entry designed for sqlite3_auto_extension.
            unsafe { std::mem::transmute(init as *const ()) };
        unsafe { rusqlite::ffi::sqlite3_auto_extension(Some(raw)) };
        Ok(())
    }
}

#[cfg(feature = "sqlite-vec")]
fn sqlite_vec_run(
    corpus: &[Vec<f32>],
    queries: &[Vec<f32>],
    gt: &[Vec<u64>],
) -> Result<(f64, Vec<f64>, f64, usize), String> {
    sqlvec::install().map_err(|e| format!("ext load: {e}"))?;
    use rusqlite::Connection;

    let started = Instant::now();
    let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
    conn.execute_batch("CREATE VIRTUAL TABLE v USING vec0(embedding float[512]);")
        .map_err(|e| format!("table: {e}"))?;
    {
        let mut stmt = conn
            .prepare("INSERT INTO v(rowid, embedding) VALUES (?, ?)")
            .map_err(|e| format!("insert prep: {e}"))?;
        for (i, row) in corpus.iter().enumerate() {
            let mut blob = Vec::with_capacity(DIM * 4);
            for v in row {
                blob.extend_from_slice(&v.to_le_bytes());
            }
            stmt.execute(rusqlite::params![i as i64, blob])
                .map_err(|e| format!("insert {i}: {e}"))?;
        }
    }
    let build_s = started.elapsed().as_secs_f64();
    let mut lat = Vec::with_capacity(queries.len());
    let mut ids: Vec<Vec<u64>> = Vec::with_capacity(queries.len());
    let mut probe_ids: Vec<Vec<u64>> = Vec::new();
    let mut probe_dists: Vec<Vec<f64>> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT rowid, distance FROM v WHERE embedding MATCH ? ORDER BY distance LIMIT 10",
            )
            .map_err(|e| format!("knn prep: {e}"))?;
        for q in queries {
            let mut blob = Vec::with_capacity(DIM * 4);
            for v in q {
                blob.extend_from_slice(&v.to_le_bytes());
            }
            let t = Instant::now();
            let rows = stmt
                .query_map([blob], |r| {
                    Ok((
                        u64::try_from(r.get::<_, i64>(0)?).unwrap_or(u64::MAX),
                        r.get::<_, f64>(1)?,
                    ))
                })
                .map_err(|e| format!("knn run: {e}"))?;
            let row_ids: Vec<(u64, f64)> = rows.filter_map(|r| r.ok()).collect();
            lat.push(t.elapsed().as_secs_f64() * 1000.0);
            probe_ids.push(row_ids.iter().map(|(id, _)| *id).collect::<Vec<_>>());
            probe_dists.push(row_ids.iter().map(|(_, d)| *d).collect::<Vec<_>>());
            ids.push(row_ids.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        }
    }
    let rec = recall_at_k(gt, &ids);
    // correctness probe: GT-best distance vs sqlite's returned best
    {
        let q = &queries[0][..];
        let best = &corpus[gt[0][0] as usize];
        let dot: f32 = q.iter().zip(best.iter()).map(|(a, b)| a * b).sum();
        let na: f32 = q.iter().map(|a| a * a).sum::<f32>().sqrt();
        let nb: f32 = best.iter().map(|a| a * a).sum::<f32>().sqrt();
        println!(
            "probe gt_id0={:?} gt_dist={:.4}; sqlite_top3_ids={:?} dists={:?}",
            gt[0][0],
            1f32 - dot / (na * nb),
            probe_ids[0].iter().take(3).collect::<Vec<_>>(),
            probe_dists[0].iter().take(3).collect::<Vec<_>>(),
        );
    }
    Ok((build_s, lat, rec, 0))
}

fn main() {
    println!("gen corpus {CORPUS}x{DIM}, {QUERIES} queries, K={TOP_K}...");
    let corpus = gen_corpus();
    let queries = gen_queries();
    println!("FlatExact...");
    let (gt_ids, flat_lat, flat_build, flat_disk) = flat_run(&corpus, &queries);

    let mut out = Vec::new();
    out.push(format!(
        "corpus={CORPUS}x{DIM}f32 queries=20 K={TOP_K} seed=0x{SEED:x}"
    ));
    out.push("| backend | build_s | p50_ms | p95_ms | mean_ms | recall@10 | disk |".to_owned());
    out.push(fmt_line(
        "FlatExact(streaming,std)",
        flat_build,
        &flat_lat,
        None,
        flat_disk,
    ));

    #[cfg(feature = "hnsw")]
    {
        println!("hnsw_rs...");
        match hnsw_run(&corpus, &queries, &gt_ids) {
            Ok((build, lat, rec)) => {
                out.push(fmt_line("hnsw_rs(ef=512)", build, &lat, Some(rec), 0))
            }
            Err(e) => out.push(format!("| hnsw_rs | FAIL: {e} |")),
        }
    }
    #[cfg(feature = "usearch")]
    {
        println!("usearch...");
        match usearch_run(&corpus, &queries, &gt_ids) {
            Ok((build, lat, rec)) => out.push(fmt_line("usearch(cos)", build, &lat, Some(rec), 0)),
            Err(e) => out.push(format!("| usearch | FAIL: {e} |")),
        }
    }
    #[cfg(feature = "sqlite-vec")]
    {
        println!("sqlite-vec...");
        match sqlite_vec_run(&corpus, &queries, &gt_ids) {
            Ok((build, lat, rec, disk)) => out.push(fmt_line(
                "sqlite-vec(vec0,KNN)",
                build,
                &lat,
                Some(rec),
                disk,
            )),
            Err(e) => out.push(format!("| sqlite-vec | FAIL: {e} |")),
        }
    }

    if let Ok(path) = std::env::var("PS_BENCH_OUT") {
        let _ = std::fs::write(&path, out.join("\n").as_bytes());
        println!("wrote {} to {}", out.len(), path);
    }
    for line in &out {
        println!("{line}");
    }
}
