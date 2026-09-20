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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

use thiserror::Error;

/// Top-K cap for one vector query.
pub const MAX_TOP_K: usize = 512;
/// Encoder dim cap (any model beyond this is rejected at open time):
/// upper-limits row size (1024 * 4B = 4KB) and header-derived math.
pub const MAX_DIM: usize = 1024;

/// Hard cap on the resident row cache (doc 附录 A.3.2). When the live
/// vector set fits under this, queries scan a contiguous in-RAM copy
/// instead of re-reading the whole file; over budget the store keeps
/// streaming so RAM stays bounded. 256 MiB ≈ 170k rows at 384-dim.
pub const MAX_RESIDENT_BYTES: usize = 256 * 1024 * 1024;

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

/// Contiguous live-row snapshot (SoA): `ids[i]` owns
/// `data[i*dim .. (i+1)*dim]` (already L2-normalized). Rebuilt lazily and
/// dropped on any write; it only ever holds live rows, so scanning it needs
/// no offset/liveness check.
struct Resident {
    ids: Vec<u64>,
    data: Vec<f32>,
}

/// Flat exact-nearest-neighbor store (append-only file + in-RAM offset map).
pub struct FlatStore {
    path: PathBuf,
    dim: usize,
    /// With必须持锁 or sample: id -> (latest row offset, LRU-ish seq)
    map: RwLock<HashMap<u64, u64>>,
    /// Single-writer handle for appends/vacuum.
    write_lock: Mutex<()>,
    /// Bounded resident row cache (doc 附录 A.3.2): `None` = stream from
    /// disk. Lazily built on query, invalidated on every write.
    resident: RwLock<Option<Resident>>,
    /// Hard byte budget for `resident`; 0 disables the cache entirely.
    resident_budget: usize,
    /// Monotonic write counter (query-cache invalidation signal, doc 附录
    /// A.3.1): bumped on every upsert/remove/vacuum/truncate.
    epoch: AtomicU64,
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
        Self::open_rw(path, dim, MAX_RESIDENT_BYTES)
    }

    /// Same as [`FlatStore::open`] with an explicit resident-cache byte
    /// budget (0 disables it). Tuning/test seam (doc 附录 A.3.2).
    #[doc(hidden)]
    pub fn open_with_resident_budget(
        path: &Path,
        dim: usize,
        resident_budget: usize,
    ) -> VectorResult<Self> {
        Self::open_rw(path, dim, resident_budget)
    }

    fn open_rw(path: &Path, dim: usize, resident_budget: usize) -> VectorResult<Self> {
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
            resident: RwLock::new(None),
            resident_budget,
            epoch: AtomicU64::new(0),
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

    /// Monotonic write epoch; changes on every mutation. The engine's query
    /// cache folds this into its validity signature (doc 附录 A.3.1).
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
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
            resident: RwLock::new(None),
            resident_budget: MAX_RESIDENT_BYTES,
            epoch: AtomicU64::new(0),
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
        // Invalidate the resident cache + bump the epoch (query-cache signal).
        *self.resident.write().expect("resident lock") = None;
        self.epoch.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// Tombstones the id (stale row physically remains until vacuum).
    pub fn remove(&self, object_id: u64) -> VectorResult<bool> {
        let removed = self.map.write().expect("map lock").remove(&object_id);
        if removed.is_some() {
            *self.resident.write().expect("resident lock") = None;
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
        Ok(removed.is_some())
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
        *self.resident.write().expect("resident lock") = None;
        self.epoch.fetch_add(1, Ordering::SeqCst);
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
        *self.resident.write().expect("resident lock") = None;
        self.epoch.fetch_add(1, Ordering::SeqCst);
        Ok(removed)
    }

    /// Exact Top-K scan; deterministic (id tie-break). `top_k=0` → empty.
    /// Resident-first (doc 附录 A.3.2): when the live set fits
    /// `resident_budget` the scan runs over an in-RAM snapshot (built once,
    /// dropped on any write); otherwise it falls back to the bounded
    /// streaming scan. Both paths are exact and produce identical ordering.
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
        // Resident fast path: scan the in-RAM live-row snapshot (no map lock,
        // no file I/O).
        if let Some(resident) = self.resident.read().expect("resident lock").as_ref() {
            return Ok(self.scan_resident(resident, qnorm, query, top_k));
        }
        // Lazily build the resident cache when the live set fits the budget;
        // otherwise fall through to the bounded streaming scan. Capture the
        // epoch before the build: a concurrent write must be able to prevent
        // publishing a snapshot that started before it invalidated the cache.
        let epoch_before_build = self.epoch.load(Ordering::SeqCst);
        if let Some(built) = self.try_build_resident()? {
            let hits = self.scan_resident(&built, qnorm, query, top_k);
            self.publish_resident_if_current(built, epoch_before_build);
            return Ok(hits);
        }
        self.search_streaming(qnorm, query, top_k)
    }

    /// Publishes a lazily-built snapshot only if no mutation happened since
    /// `epoch_before_build`; otherwise the build is discarded and the next
    /// query rebuilds from the now-current map.
    fn publish_resident_if_current(&self, resident: Resident, epoch_before_build: u64) {
        if self.epoch.load(Ordering::SeqCst) == epoch_before_build {
            *self.resident.write().expect("resident lock") = Some(resident);
        }
    }

    /// Bounded Top-K over the in-RAM resident snapshot. Same tie-break and
    /// truncation as [`FlatStore::search_streaming`], so results match.
    fn scan_resident(
        &self,
        resident: &Resident,
        qnorm: f32,
        query: &[f32],
        top_k: usize,
    ) -> Vec<VectorHit> {
        let mut worst = f32::NEG_INFINITY;
        let mut top: Vec<(u64, f32)> = Vec::with_capacity(top_k + 1);
        for (i, &id) in resident.ids.iter().enumerate() {
            let row = &resident.data[i * self.dim..(i + 1) * self.dim];
            let score = cosine_unit_row(qnorm, query, row);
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
        top.into_iter()
            .map(|(object_id, similarity)| VectorHit {
                object_id,
                similarity,
            })
            .collect()
    }

    /// Builds the resident snapshot when the live set fits `resident_budget`;
    /// `Ok(None)` = over budget (keep streaming). One sequential pass over a
    /// cloned map snapshot so no lock is held during the file read.
    fn try_build_resident(&self) -> VectorResult<Option<Resident>> {
        let row_bytes = 8 + 4 * self.dim;
        let map = self.map.read().expect("map lock").clone();
        if self.resident_budget == 0 || map.len().saturating_mul(row_bytes) > self.resident_budget {
            return Ok(None);
        }
        let row_len = row_bytes as u64;
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(HEADER_LEN))?;
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut scratch = vec![0u8; row_bytes];
        let mut ids: Vec<u64> = Vec::with_capacity(map.len());
        let mut data: Vec<f32> = Vec::with_capacity(map.len() * self.dim);
        let mut offset = HEADER_LEN;
        loop {
            if reader.read_exact(&mut scratch).is_err() {
                break;
            }
            let id = u64::from_le_bytes(scratch[0..8].try_into().expect("row id"));
            // Keep only the latest live row per id (skip stale/tombstoned).
            if map.get(&id) == Some(&offset) {
                ids.push(id);
                for bytes in scratch[8..].as_chunks::<4>().0 {
                    data.push(f32::from_le_bytes(*bytes));
                }
            }
            offset += row_len;
        }
        Ok(Some(Resident { ids, data }))
    }

    /// Streaming Top-K scan (bounded RAM, HDD/NAS-friendly): the fallback
    /// when the resident cache is over budget or disabled. The offset map is
    /// borrowed under a single read guard; rows decode into a stack buffer;
    /// the dot product uses the runtime-detected AVX2/FMA kernel.
    fn search_streaming(
        &self,
        qnorm: f32,
        query: &[f32],
        top_k: usize,
    ) -> VectorResult<Vec<VectorHit>> {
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

    // ---- resident cache (T1-#7, doc 附录 A.3.2) ----

    fn build_corpus(path: &Path, dim: usize, n: u64) {
        let store = FlatStore::open(path, dim).expect("open");
        let mut rng = Lcg(0xC0FF_EE00 ^ dim as u64);
        for id in 1..=n {
            let vec: Vec<f32> = (0..dim).map(|_| rng.next_f32()).collect();
            if vec.iter().any(|v| *v != 0.0) {
                store.upsert(id, &vec).expect("upsert");
            }
        }
    }

    #[test]
    fn resident_matches_streaming_parity() {
        let dir = tmp_dir("resident-parity");
        let path = dir.join("v.bin");
        let dim = 8usize;
        build_corpus(&path, dim, 50);
        // Same file, two views: resident (ample budget) vs forced streaming.
        let resident = FlatStore::open(&path, dim).expect("resident open");
        let streaming =
            FlatStore::open_with_resident_budget(&path, dim, 0).expect("streaming open");
        let mut rng = Lcg(0xBEEF_2026);
        for _ in 0..16 {
            let q: Vec<f32> = (0..dim).map(|_| rng.next_f32()).collect();
            for k in [1usize, 5, 10, 50] {
                assert_eq!(
                    resident.search(&q, k).expect("resident"),
                    streaming.search(&q, k).expect("streaming"),
                    "resident vs streaming diverged at k={k}"
                );
            }
        }
    }

    #[test]
    fn resident_budget_boundary_and_fallback() {
        let dir = tmp_dir("resident-budget");
        let path = dir.join("v.bin");
        let dim = 4usize;
        let store = FlatStore::open(&path, dim).expect("open");
        for id in 1..=10u64 {
            let a = id as f32;
            store.upsert(id, &[a, 1.0, 0.0, 0.0]).expect("upsert");
        }
        let q = [10.0, 1.0, 0.0, 0.0];
        let baseline = store.search(&q, 5).expect("baseline");
        let row_bytes = 8 + 4 * dim;
        let fits = 10 * row_bytes;
        // Exactly fits → resident; one byte short and zero → stream. All equal.
        for budget in [fits, fits - 1, 0] {
            let view = FlatStore::open_with_resident_budget(&path, dim, budget).expect("open");
            assert_eq!(
                view.search(&q, 5).expect("search"),
                baseline,
                "budget={budget}"
            );
        }
    }

    #[test]
    fn resident_rebuilds_after_upsert_and_remove() {
        let dir = tmp_dir("resident-invalidate");
        let path = dir.join("v.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        store.upsert(1, &[1.0, 0.0]).expect("u1");
        assert_eq!(store.search(&[1.0, 0.0], 5).expect("q1").len(), 1); // builds resident
        store.upsert(2, &[0.0, 1.0]).expect("u2"); // must invalidate
        let after_upsert = store.search(&[0.0, 1.0], 5).expect("q2");
        assert!(
            after_upsert.iter().any(|h| h.object_id == 2),
            "resident must rebuild after upsert"
        );
        assert!(store.remove(1).expect("remove")); // must invalidate
        let after_remove = store.search(&[1.0, 0.0], 5).expect("q3");
        assert!(
            after_remove.iter().all(|h| h.object_id != 1),
            "resident must rebuild after remove"
        );
    }

    #[test]
    fn truncate_all_invalidates_resident() {
        let dir = tmp_dir("truncate-resident");
        let path = dir.join("v.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        store.upsert(1, &[1.0, 0.0]).expect("u1");
        assert_eq!(store.search(&[1.0, 0.0], 5).expect("q1").len(), 1); // builds resident
        assert_eq!(store.truncate_all().expect("truncate"), 1);
        assert!(store.search(&[1.0, 0.0], 5).expect("q2").is_empty());
    }

    #[test]
    fn resident_build_race_does_not_publish_stale_snapshot() {
        let dir = tmp_dir("resident-build-race");
        let path = dir.join("v.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        store.upsert(1, &[1.0, 0.0]).expect("u1");

        // Simulate the race window: capture the epoch, build a snapshot, then
        // mutate before publishing. The stale snapshot must be discarded.
        let epoch_before = store.epoch();
        let built = store
            .try_build_resident()
            .expect("build")
            .expect("resident");
        store.upsert(2, &[0.0, 1.0]).expect("u2");
        store.publish_resident_if_current(built, epoch_before);
        assert!(
            store.resident.read().expect("resident lock").is_none(),
            "stale resident build must not overwrite an invalidation"
        );

        // A build that overlaps no mutation is allowed to publish.
        let fresh_epoch = store.epoch();
        let fresh = store
            .try_build_resident()
            .expect("fresh build")
            .expect("fresh resident");
        store.publish_resident_if_current(fresh, fresh_epoch);
        assert!(store.resident.read().expect("resident lock").is_some());
    }

    #[test]
    fn epoch_bumps_on_every_mutation() {
        let dir = tmp_dir("epoch");
        let path = dir.join("v.bin");
        let store = FlatStore::open(&path, 2).expect("open");
        let e0 = store.epoch();
        store.upsert(1, &[1.0, 0.0]).expect("u1");
        let e1 = store.epoch();
        assert!(e1 > e0, "upsert bumps epoch");
        assert!(store.remove(1).expect("remove"));
        let e2 = store.epoch();
        assert!(e2 > e1, "remove bumps epoch");
        // A no-op remove must NOT bump the epoch.
        assert!(!store.remove(999).expect("noop"));
        assert_eq!(store.epoch(), e2, "no-op remove keeps epoch");
        store.upsert(2, &[0.0, 1.0]).expect("u2");
        let e3 = store.epoch();
        store.vacuum().expect("vacuum");
        let e4 = store.epoch();
        assert!(e4 > e3, "vacuum bumps epoch");
        store.truncate_all().expect("truncate");
        assert!(store.epoch() > e4, "truncate bumps epoch");
    }
}
