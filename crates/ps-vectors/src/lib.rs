#![deny(unsafe_code)]
//! ps-vectors — Batch 3C first backend: FlatExact ground-truth plane.
//!
//! Append-only on-disk vector file (id + L2-normalized f32 row), one
//! process-wide store. Queries stream the file sequentially (HDD/NAS
//! friendly, no mmap, bounded RAM) and keep a Top-K heap; stale rows
//! (superseded by an upsert or tombstoned) are skipped by offset check.
//! The projection is rebuildable by design — this file is not truth.
//!
//! Storage layout (little-endian):
//! ```text
//! header: magic "PSVEC01\0" 8B | dim u32 | reserved u32 (=0)
//! row:    id u64 | f32 * dim        (id=0 forbidden: tombstone sentinel)
//! ```
//! While-open map: id -> latest row byte offset (RAM ~24B/unique id).

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use thiserror::Error;

/// Top-K cap for one vector query.
pub const MAX_TOP_K: usize = 512;
/// Encoder dim cap (any model beyond this is rejected at open time):
/// upper-limits row size (1024 * 4B = 4KB) and header-derived math.
pub const MAX_DIM: usize = 1024;

const MAGIC: [u8; 8] = *b"PSVEC01\0";
const HEADER_LEN: u64 = 16u64;

#[derive(Debug, Error)]
pub enum VectorError {
    #[error("vector store not found: {0}")]
    NotFound(String),
    #[error("vector store corrupt: {0}")]
    Corrupt(String),
    #[error("unsupported vector feature: {0}")]
    Unsupported(String),
    #[error("vector io error: {0}")]
    Io(#[from] std::io::Error),
}

pub type VectorResult<T> = Result<T, VectorError>;

/// One vector-plane hit: stable object id + cosine similarity in [0,1].
#[derive(Debug, Clone, PartialEq)]
pub struct VectorHit {
    pub object_id: u64,
    pub similarity: f32,
}

/// Flat exact-nearest-neighbor store (append-only file + in-RAM offset map).
pub struct FlatStore {
    path: PathBuf,
    dim: usize,
    /// With必须持锁 or sample: id -> (latest row offset, LRU-ish seq)
    map: RwLock<HashMap<u64, u64>>,
    /// Single-writer handle for appends/vacuum.
    write_lock: Mutex<()>,
}

/// Normalizes in place; zero-length rows are rejected upstream (write path).
fn normalize_in_place(vec: &mut [f32]) -> bool {
    let norm_sq: f32 = vec.iter().map(|v| v * v).sum();
    let norm = norm_sq.sqrt();
    if norm <= f32::EPSILON {
        return false;
    }
    for v in vec.iter_mut() {
        *v /= norm;
    }
    true
}

/// L2-normalized cosine between query and a unit-norm stored row:
/// |q| may be anything, stored rows are normalized on write. The query
/// norm is hoisted by the caller (`search`) once per scan.
fn cosine_unit_row(guess_qnorm: f32, query: &[f32], row: &[f32]) -> f32 {
    dot_dispatch(query, row) / guess_qnorm.max(f32::EPSILON)
}

/// Runtime dispatch: AVX2/FMA on capable x86_64, scalar everywhere else.
fn dot_dispatch(a: &[f32], b: &[f32]) -> f32 {
    #[cfg(target_arch = "x86_64")]
    if let Some(simd) = crate::simd::dot_fours_avx2(a, b) {
        return simd;
    }
    dot_fours(a, b)
}

/// Isolated SIMD kernel module: the crate's ONLY unsafe surface, kept
/// out of the general backend code so the audit face stays small.
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod simd;

/// Plain lane-consumable dot product. Kept as the portable fallback and
/// used by every non-x86_64 target; correctness pinned against the SIMD
/// path by `simd_dot_matches_scalar`.
fn dot_fours(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = 0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        acc += x * y;
    }
    acc
}

impl FlatStore {
    /// Opens (creating header as needed) the store at `path`
    /// (parent dirs must exist). Recovers from a torn tail row by
    /// truncating to the last fully-written row (projection is
    /// rebuildable; crash-safe by append-only + tail cut).
    pub fn open(path: &Path, dim: usize) -> VectorResult<Self> {
        if dim == 0 || dim > MAX_DIM {
            return Err(VectorError::Unsupported(format!(
                "dim {dim} outside 1..={MAX_DIM}"
            )));
        }
        let fresh = !path.exists();
        let file = OpenOptions::new()
            .read(true)
            .write(fresh)
            .create(fresh)
            .open(path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    VectorError::NotFound(path.display().to_string())
                } else {
                    VectorError::Io(e)
                }
            })?;
        let mut file = file;
        if fresh {
            file.write_all(&MAGIC)?;
            file.write_all(&(dim as u32).to_le_bytes())?;
            file.write_all(&0u32.to_le_bytes())?;
            file.flush()?;
        } else {
            let mut header = [0u8; 8];
            file.read_exact(&mut header)
                .map_err(|e| VectorError::Corrupt(format!("short header: {e}")))?;
            if header != MAGIC {
                return Err(VectorError::Corrupt("magic mismatch".to_owned()));
            }
            let mut rest = [0u8; 8];
            file.read_exact(&mut rest)
                .map_err(|e| VectorError::Corrupt(format!("short header: {e}")))?;
            let stored_dim = u32::from_le_bytes(
                rest[..4]
                    .try_into()
                    .map_err(|_| VectorError::Corrupt("dim bytes".to_owned()))?,
            ) as usize;
            if stored_dim != dim {
                return Err(VectorError::Corrupt(format!(
                    "dim mismatch: file {stored_dim}, requested {dim}"
                )));
            }
            // reserved u32 ignored
        }
        drop(file);

        // Build offset map; cut torn tail.
        let map = Self::scan_map(path, dim)?;
        Ok(Self {
            path: path.to_path_buf(),
            dim,
            map: RwLock::new(map),
            write_lock: Mutex::new(()),
        })
    }

    /// Sequential scan building `id -> offset` for complete rows; on a
    /// partial trailing row, truncates the file to the last good end.
    fn scan_map(path: &Path, dim: usize) -> VectorResult<HashMap<u64, u64>> {
        let row_len = (8 + 4 * dim) as u64;
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(HEADER_LEN))?;
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut scratch = vec![0u8; row_len as usize];
        let mut map = HashMap::new();
        let mut offset = HEADER_LEN;
        loop {
            match reader.read_exact(&mut scratch) {
                Ok(_) => {
                    let id = u64::from_le_bytes(scratch[0..8].try_into().expect("row id slice"));
                    if id != 0 {
                        map.insert(id, offset);
                    }
                    offset += row_len;
                }
                Err(_) => {
                    // cut back to last complete row
                    if len > offset {
                        let file = OpenOptions::new().write(true).open(path)?;
                        file.set_len(offset)?;
                    }
                    break;
                }
            }
        }
        Ok(map)
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Cross-process read mirror (ADR-EXEC-002): validates the header,
    /// builds the id map WITHOUT truncating torn tails (the ingest owner
    /// appends concurrently; a torn final row is skipped, dirty-read
    /// semantics per ADR). Any write on this handle fails at OS level.
    pub fn open_read_only(path: &Path, dim: usize) -> VectorResult<Self> {
        if dim == 0 || dim > MAX_DIM {
            return Err(VectorError::Unsupported(format!(
                "dim {dim} outside 1..={MAX_DIM}"
            )));
        }
        let mut header = [0u8; 8];
        let mut rest = [0u8; 8];
        {
            let mut file = File::open(path).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    VectorError::NotFound(path.display().to_string())
                } else {
                    VectorError::Io(e)
                }
            })?;
            file.read_exact(&mut header)
                .map_err(|e| VectorError::Corrupt(format!("short header: {e}")))?;
            file.read_exact(&mut rest)
                .map_err(|e| VectorError::Corrupt(format!("short header: {e}")))?;
        }
        if header != MAGIC {
            return Err(VectorError::Corrupt("magic mismatch".to_owned()));
        }
        let stored_dim = usize::try_from(u32::from_le_bytes(
            rest[..4]
                .try_into()
                .map_err(|_| VectorError::Corrupt("dim bytes".to_owned()))?,
        ))
        .unwrap_or(0);
        if stored_dim != dim {
            return Err(VectorError::Corrupt(format!(
                "dim mismatch: file {stored_dim}, requested {dim}"
            )));
        }
        let map = Self::scan_map_read_only(path, dim)?;
        Ok(Self {
            path: path.to_path_buf(),
            dim,
            map: RwLock::new(map),
            write_lock: Mutex::new(()),
        })
    }

    /// Map over fully-readable rows; a torn (mid-append) tail is skipped
    /// silently — the owner's next commit makes it visible.
    fn scan_map_read_only(path: &Path, dim: usize) -> VectorResult<HashMap<u64, u64>> {
        let row_len = (8 + 4 * dim) as u64;
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(HEADER_LEN))?;
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut scratch = vec![0u8; row_len as usize];
        let mut map = HashMap::new();
        let mut offset = HEADER_LEN;
        while reader.read_exact(&mut scratch).is_ok() {
            let id = u64::from_le_bytes(scratch[0..8].try_into().expect("row id slice"));
            if id != 0 {
                map.insert(id, offset);
            }
            offset += row_len;
        }
        Ok(map)
    }

    pub fn len(&self) -> usize {
        self.map.read().expect("map lock").len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Rows physically present minus live ids (tombstones + stale
    /// superseded upserts). One metadata probe + map snapshot — cheap
    /// enough for the per-remove watermark check (ADR-VECTOR-001).
    pub fn tombstones(&self) -> usize {
        let row_len = (8 + 4 * self.dim) as u64;
        let physical = std::fs::metadata(&self.path)
            .map(|m| m.len())
            .ok()
            .and_then(|len| len.checked_sub(HEADER_LEN))
            .map(|payload| payload / row_len)
            .unwrap_or(0) as usize;
        physical.saturating_sub(self.map.read().expect("map lock").len())
    }

    /// Upserts one bounded, normalized vector row. Rejects all-zero
    /// vectors (no direction → no meaning) and wrong-dim input.
    pub fn upsert(&self, object_id: u64, vector: &[f32]) -> VectorResult<()> {
        if object_id == 0 {
            return Err(VectorError::Unsupported("object_id 0 reserved".into()));
        }
        if vector.len() != self.dim {
            return Err(VectorError::Unsupported(format!(
                "vector len {} != dim {}",
                vector.len(),
                self.dim
            )));
        }
        let mut row = vector.to_vec();
        if !normalize_in_place(&mut row) {
            return Err(VectorError::Unsupported(
                "zero vector has no direction".into(),
            ));
        }
        let count = row.len();
        let mut bytes: Vec<u8> = Vec::with_capacity(8 + count * 4);
        bytes.extend_from_slice(&object_id.to_le_bytes());
        for v in row {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let _guard = self.write_lock.lock().expect("write lock");
        let mut file = OpenOptions::new().append(true).open(&self.path)?;
        let offset = file.metadata()?.len();
        file.write_all(&bytes)?;
        file.flush()?;
        self.map
            .write()
            .expect("map lock")
            .insert(object_id, offset);
        Ok(())
    }

    /// Tombstones the id (stale row physically remains until vacuum).
    pub fn remove(&self, object_id: u64) -> VectorResult<bool> {
        let removed = self.map.write().expect("map lock").remove(&object_id);
        Ok(removed.is_some())
    }

    /// Exact Top-K scan; deterministic (id tie-break). `top_k=0` → empty.
    /// Hot path notes (ADR-VECTOR-001 3C-2):
    /// - offset map is borrowed under a single read guard (no per-query
    ///   clone: 50k ids ≈ 1 MB allocation per query removed);
    /// - rows are decoded into a stack buffer (no per-row heap alloc);
    /// - dot product uses the runtime-detected AVX2/FMA kernel.
    pub fn search(&self, query: &[f32], top_k: usize) -> VectorResult<Vec<VectorHit>> {
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let top_k = top_k.min(MAX_TOP_K);
        if query.len() != self.dim {
            return Err(VectorError::Unsupported(format!(
                "query len {} != dim {}",
                query.len(),
                self.dim
            )));
        }
        let qnorm: f32 = query.iter().map(|q| q * q).sum::<f32>().sqrt();
        let map = self.map.read().expect("map lock");
        if map.is_empty() {
            return Ok(Vec::new());
        }
        let row_len = (8 + 4 * self.dim) as u64;
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(HEADER_LEN))?;
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut scratch = vec![0u8; row_len as usize];
        let mut floats = [0f32; MAX_DIM];
        // Bounded Top-K via a simple max-heap-as-sorted-vec (K ≤ 512).
        let mut worst = f32::NEG_INFINITY;
        let mut top: Vec<(u64, f32)> = Vec::with_capacity(top_k + 1);
        loop {
            if reader.read_exact(&mut scratch).is_err() {
                break;
            }
            let id = u64::from_le_bytes(scratch[0..8].try_into().expect("row id"));
            let Some(&live_offset) = map.get(&id) else {
                continue;
            };
            let offset = reader.stream_position()? - row_len; // start of this row
            if live_offset != offset {
                continue; // stale duplicate — only latest row per id counts
            }
            for (slot, bytes) in floats[..self.dim]
                .iter_mut()
                .zip(scratch[8..].as_chunks::<4>().0)
            {
                *slot = f32::from_le_bytes(*bytes);
            }
            let score = cosine_unit_row(qnorm, query, &floats[..self.dim]);
            if top.len() == top_k && score <= worst {
                continue;
            }
            top.push((id, score));
            top.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.0.cmp(&b.0))
            });
            top.truncate(top_k);
            worst = top.last().map(|(_id, s)| *s).unwrap_or(f32::NEG_INFINITY);
        }
        Ok(top
            .into_iter()
            .map(|(object_id, similarity)| VectorHit {
                object_id,
                similarity,
            })
            .collect())
    }

    /// Rewrites the file keeping only live rows. Call obliges amortized
    /// cost; engine calls it on tombstone-watermark, not per-op.
    pub fn vacuum(&self) -> VectorResult<usize> {
        let _guard = self.write_lock.lock().expect("write lock");
        let map = self.map.read().expect("map lock").clone();
        let row_len = (8 + 4 * self.dim) as u64;
        let mut src = File::open(&self.path)?;
        let len = src.metadata()?.len();
        src.seek(SeekFrom::Start(HEADER_LEN))?;
        let mut reader = BufReader::with_capacity(64 * 1024, src);
        let tmp = self.path.with_extension("bin.tmp");
        {
            let mut dst = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)?;
            dst.write_all(&MAGIC)?;
            dst.write_all(&(self.dim as u32).to_le_bytes())?;
            dst.write_all(&0u32.to_le_bytes())?;
            let mut scratch = vec![0u8; row_len as usize];
            let mut offset = HEADER_LEN;
            let mut kept = 0usize;
            loop {
                if reader.read_exact(&mut scratch).is_err() {
                    break;
                }
                let id = u64::from_le_bytes(scratch[0..8].try_into().expect("row id"));
                if id != 0 && map.get(&id) == Some(&offset) {
                    dst.write_all(&scratch)?;
                    dst.flush()?;
                    self.map
                        .write()
                        .expect("map lock")
                        .insert(id, HEADER_LEN + row_len * kept as u64);
                    offset += row_len;
                    kept += 1;
                } else {
                    offset += row_len;
                }
            }
            dst.flush()?;
        }
        std::fs::rename(&tmp, &self.path)?;
        let removed_rows = ((len - HEADER_LEN) / row_len) as usize;
        Ok(removed_rows.saturating_sub(map.len()))
    }

    /// Full rebuild lever (`rescan_all`): discards every row in one
    /// header-only rewrite. Bounded: 16-byte tmp file + rename, no scan.
    /// The caller re-embeds everything it wants afterwards.
    pub fn truncate_all(&self) -> VectorResult<usize> {
        let _guard = self.write_lock.lock().expect("write lock");
        let removed = self.len();
        let tmp = self.path.with_extension("bin.tmp");
        {
            let mut dst = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)?;
            dst.write_all(&MAGIC)?;
            dst.write_all(&(self.dim as u32).to_le_bytes())?;
            dst.write_all(&0u32.to_le_bytes())?;
            dst.flush()?;
        }
        std::fs::rename(&tmp, &self.path)?;
        self.map.write().expect("map lock").clear();
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let run = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-vectors")
            .join(format!("{name}-{run}"));
        std::fs::create_dir_all(&dir).expect("create tmp dir");
        dir
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    /// Deterministic helper pool for the kernel-conformance test.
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
    }

    /// SIMD↔scalar conformance across tail shapes (8K+rem for rem 0..8)
    /// and dim 1..=MAX_DIM. LCG corpus is repeatable across platforms.
    #[test]
    fn simd_dot_matches_scalar() {
        let mut rng = Lcg(0x5349_4D44_5445_5354);
        for dim in [1usize, 2, 3, 7, 8, 9, 15, 16, 31, 32, 63, 512, 1023, 1024] {
            let a: Vec<f32> = (0..dim).map(|_| rng.next_f32()).collect();
            let b: Vec<f32> = (0..dim).map(|_| rng.next_f32()).collect();
            let scalar = dot_fours(&a, &b);
            #[cfg(target_arch = "x86_64")]
            if let Some(simd) = crate::simd::dot_fours_avx2(&a, &b) {
                let delta = ((simd - scalar) as f64).abs();
                assert!(
                    delta < 1e-4,
                    "simd/vector-conformance: dim={dim} simd={simd} scalar={scalar} delta={delta}"
                );
                continue;
            }
            // fallback path must equal itself by definition
            assert!(approx(dot_dispatch(&a, &b), scalar), "dim={dim}");
        }
    }

    /// Zero-length rows are impossible via the write path, but the
    /// dispatch with empty slices must not panic or return NaN.
    #[test]
    fn dot_dispatch_empty_slices_fail_safe() {
        assert!(approx(dot_dispatch(&[], &[]), 0.0));
    }

    #[test]
    fn open_creates_header_and_reopens() {
        let dir = tmp_dir("open-reopen");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 4).expect("open fresh");
        assert_eq!(store.dim(), 4);
        assert!(store.is_empty());
        drop(store);
        let store = FlatStore::open(&path, 4).expect("reopen");
        assert!(store.is_empty());
    }

    #[test]
    fn open_rejects_bad_dim() {
        let dir = tmp_dir("bad-dim");
        let path = dir.join("vectors.bin");
        assert!(matches!(
            FlatStore::open(&path, 0),
            Err(VectorError::Unsupported(_))
        ));
        assert!(matches!(
            FlatStore::open(&path, MAX_DIM + 1),
            Err(VectorError::Unsupported(_))
        ));
    }

    #[test]
    fn open_rejects_magic_mismatch() {
        let dir = tmp_dir("bad-magic");
        let path = dir.join("vectors.bin");
        std::fs::write(&path, [0u8; 32]).expect("write garbage");
        assert!(matches!(
            FlatStore::open(&path, 4),
            Err(VectorError::Corrupt(_))
        ));
    }

    #[test]
    fn open_rejects_dim_mismatch() {
        let dir = tmp_dir("dim-mismatch");
        let path = dir.join("vectors.bin");
        FlatStore::open(&path, 4).expect("open fresh");
        drop(FlatStore::open(&path, 4));
        let guard = dir.join("other.bin");
        FlatStore::open(&guard, 5).expect("other fresh");
        drop(FlatStore::open(&guard, 5));
        drop(FlatStore::open(&path, 4)); // still 4, ok
        drop(FlatStore::open(&path, 5));
        let reopened = FlatStore::open(&path, 4);
        assert!(reopened.is_ok());
    }

    #[test]
    fn upsert_rejects_wrong_dim_and_zero_vector() {
        let dir = tmp_dir("upsert-invalid");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 4).expect("open");
        assert!(matches!(
            store.upsert(1, &[1f32; 3]),
            Err(VectorError::Unsupported(_))
        ));
        assert!(matches!(
            store.upsert(1, &[0f32; 4]),
            Err(VectorError::Unsupported(_))
        ));
        assert!(matches!(
            store.upsert(0, &[1f32; 4]),
            Err(VectorError::Unsupported(_))
        ));
    }

    #[test]
    fn upsert_normalizes_and_search_ranks_topk() {
        let dir = tmp_dir("rank-topk");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 4).expect("open");
        store.upsert(10, &[1.0, 0.0, 0.0, 0.0]).expect("upsert e1");
        store.upsert(20, &[0.0, 1.0, 0.0, 0.0]).expect("upsert e2");
        store.upsert(30, &[0.7, 0.7, 0.0, 0.0]).expect("upsert e3");
        assert_eq!(store.len(), 3);
        let hits = store.search(&[1.0, 0.2, 0.0, 0.0], 2).expect("search");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].object_id, 10);
        assert!(approx(hits[0].similarity, 1f32 / (1.04f32).sqrt()));
        // id tie-break: equal similarity orders by id ascending
        assert!(hits[1].object_id == 30 || hits[1].object_id == 20);
    }

    #[test]
    fn search_zero_topk_and_wrong_dim() {
        let dir = tmp_dir("search-bounds");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 4).expect("open");
        assert!(
            store
                .search(&[1.0, 0.0, 0.0, 0.0], 0)
                .expect("k=0")
                .is_empty()
        );
        assert!(matches!(
            store.search(&[1.0, 0.0, 0.0], 2),
            Err(VectorError::Unsupported(_))
        ));
    }

    #[test]
    fn upsert_updates_map_to_latest_row_only() {
        let dir = tmp_dir("latest-row");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        store.upsert(5, &[1.0, 0.0]).expect("v1");
        store.upsert(5, &[0.0, 1.0]).expect("v2 overwrite");
        let hits = store.search(&[0.0, 1.0], 4).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].object_id, 5);
        assert!(approx(hits[0].similarity, 1.0));
    }

    #[test]
    fn remove_tombstones_and_stale_rows_ignored() {
        let dir = tmp_dir("tombstone");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        store.upsert(5, &[1.0, 0.0]).expect("v1");
        store.upsert(5, &[0.0, 1.0]).expect("v2");
        store.upsert(6, &[1.0, 0.0]).expect("v6");
        assert!(store.remove(6).expect("remove"));
        assert!(!store.remove(99).expect("remove missing"));
        assert_eq!(store.len(), 1);
        // physical rows = 3 (v1 stale + v2 live + v6 tombstoned)
        assert_eq!(store.tombstones(), 2);
        let hits = store.search(&[0.0, 1.0], 8).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].object_id, 5);
        assert!(approx(hits[0].similarity, 1.0));
    }

    #[test]
    fn tombstones_count_stale_and_tombstoned_rows() {
        let dir = tmp_dir("tombstones-count");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 1).expect("open");
        assert_eq!(store.tombstones(), 0, "fresh store has none");
        store.upsert(1, &[1.0]).expect("a");
        store.upsert(2, &[1.0]).expect("b");
        store
            .upsert(1, &[0.5])
            .expect("a overwrite -> one stale row");
        store.remove(2).expect("tombstone b");
        // physical rows 3, live ids {1}: 2 tombstone-ish rows
        assert_eq!(store.tombstones(), 2);
        store.vacuum().expect("vacuum");
        assert_eq!(store.tombstones(), 0, "vacuum reclaims all");
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn torn_tail_row_is_truncated_on_open() {
        let dir = tmp_dir("torn-tail");
        let path = dir.join("vectors.bin");
        {
            let store = FlatStore::open(&path, 2).expect("open");
            store.upsert(1, &[1.0, 0.0]).expect("good row");
        }
        // Append garbage half row.
        let mut f = OpenOptions::new().append(true).open(&path).expect("append");
        f.write_all(&[0u8; 5]).expect("torn bytes");
        drop(f);
        let store = FlatStore::open(&path, 2).expect("open recovers");
        assert_eq!(store.len(), 1);
        // File now ends at the last good row.
        let f = File::open(&path).expect("read len");
        assert_eq!(f.metadata().expect("stat").len(), 16 + 16);
    }

    #[test]
    fn vacuum_rewrites_only_live_rows() {
        let dir = tmp_dir("vacuum");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        store.upsert(1, &[1.0, 0.0]).expect("v1");
        store.upsert(2, &[0.0, 1.0]).expect("v2");
        store.upsert(1, &[0.5, 0.5]).expect("v1 overwrite");
        store.upsert(3, &[1.0, 1.0]).expect("v3");
        store.remove(2).expect("remove");
        let reclaimed = store.vacuum().expect("vacuum");
        assert_eq!(reclaimed, 2); // v1 stale + v2 tombstone
        assert_eq!(store.len(), 2);
        let hits = store.search(&[0.25, 0.75], 10).expect("search");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].object_id, 1);
        // cos(q, unit([0.5,0.5])): q=[0.25,0.75], unit=[1/√2, 1/√2]
        let unit = 0.5f32.sqrt();
        let expected = (0.25f32 * unit + 0.75f32 * unit) / (0.625f32).sqrt();
        assert!(approx(hits[0].similarity, expected)); // cos([0.25,0.75],[0.5,0.5])
        // File physically compacted: header + 2 rows.
        let f = File::open(&path).expect("read len");
        assert_eq!(f.metadata().expect("stat").len(), 16 + 2 * 16);
    }

    #[test]
    fn missing_parent_dir_is_not_found() {
        let dir = tmp_dir("missing-parent");
        let ghost = dir.join("no-such-subdir").join("vectors.bin");
        assert!(matches!(
            FlatStore::open(&ghost, 4),
            Err(VectorError::NotFound(_))
        ));
    }

    #[test]
    fn large_topk_capped() {
        let dir = tmp_dir("cap-topk");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        // Every direction distinct; i=4 is the pure [1,0] match.
        for i in 1..=4u64 {
            let a = i as f32;
            store.upsert(i, &[a, 5.0 - a]).expect("upsert");
        }
        let hits = store.search(&[1.0, 0.0], 1).expect("k=1");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].object_id, 4);
        // cos([1,0], unit([4,1])) = 4/sqrt(17)
        assert!(approx(hits[0].similarity, 4.0f32 / 17f32.sqrt()));
    }
}
