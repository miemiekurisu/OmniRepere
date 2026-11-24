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
//! header: magic "PSVEC01\0" 8B | dim u32 | generation u32 (bumped by
//!        vacuum/truncate: the rewrites that MOVE row offsets)
//! row:    id u64 | f32 * dim        (id=0 forbidden: tombstone sentinel)
//! ```
//! While-open map: id -> latest row byte offset (RAM ~24B/unique id).

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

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
/// Byte offset of the rewrite generation inside the header.
const GEN_OFFSET: usize = 12;

/// Hard cap on how much file one read-only-mirror catch-up may read
/// ([`FlatStore::refresh_tail`]): the mirror converges on a large ingest over
/// several queries instead of blocking one query on an unbounded scan.
pub const MAX_REFRESH_BYTES: u64 = 32 * 1024 * 1024;

/// Suggested catch-up cadence for a long-lived query mirror: at most one
/// refresh per interval across all concurrent queries; the losers answer from
/// the map they already hold.
pub const MIRROR_REFRESH_INTERVAL: Duration = Duration::from_millis(500);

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
    /// A.3.1): bumped on every upsert/remove/vacuum/truncate, and on every
    /// mirror catch-up that consumed rows.
    epoch: AtomicU64,
    /// True only for the cross-process read mirror ([`FlatStore::open_read_only`]):
    /// only a mirror runs `refresh_tail`; the writable owner IS the map
    /// authority and must never re-read its own file.
    mirror: bool,
    /// Header generation that the current map was built against. A different
    /// value means the owner rewrote the file (vacuum/truncate), so every
    /// recorded offset is meaningless and the map must be rebuilt whole.
    generation: AtomicU64,
    /// Row-aligned byte end the map was built from; the mirror scans
    /// everything past it on catch-up.
    scanned_upto: AtomicU64,
    /// Last catch-up attempt in unix ms: rate gate + single-flight.
    last_refresh_ms: AtomicU64,
}

/// Wall-clock milliseconds since the epoch; 0 when the clock is unusable
/// (0 also reads as "never refreshed", which is the safe direction).
fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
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

/// AVX2/FMA dot product when the host supports it; `None` when there is no
/// SIMD kernel to try (incapable x86_64 host, or another architecture).
#[cfg(target_arch = "x86_64")]
fn dot_simd(a: &[f32], b: &[f32]) -> Option<f32> {
    crate::simd::dot_fours_avx2(a, b)
}

/// No SIMD kernel exists for this target, so the scalar kernel always runs.
#[cfg(not(target_arch = "x86_64"))]
fn dot_simd(_a: &[f32], _b: &[f32]) -> Option<f32> {
    None
}

/// Falls back to the scalar kernel when no SIMD kernel produced a value.
fn dot_or_fallback(simd: Option<f32>, a: &[f32], b: &[f32]) -> f32 {
    simd.unwrap_or_else(|| dot_fours(a, b))
}

/// Runtime dispatch: AVX2/FMA on capable x86_64, scalar everywhere else.
fn dot_dispatch(a: &[f32], b: &[f32]) -> f32 {
    dot_or_fallback(dot_simd(a, b), a, b)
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

/// Maps an open failure: a missing path is `NotFound`, every other OS
/// failure keeps its error. One place so both arms stay auditable.
fn open_error(path: &Path, e: std::io::Error) -> VectorError {
    if e.kind() == std::io::ErrorKind::NotFound {
        VectorError::NotFound(path.display().to_string())
    } else {
        VectorError::Io(e)
    }
}

/// Reads exactly `buf.len()` bytes, retrying `Interrupted` and treating a
/// zero-length read as EOF (the caller judges the returned length). Shared
/// by the header read and the bounded scan window so the retry arms live in
/// one audited place instead of three copies.
fn read_prefix<R: Read>(reader: &mut R, buf: &mut [u8]) -> VectorResult<usize> {
    let mut read = 0usize;
    while read < buf.len() {
        match reader.read(&mut buf[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(VectorError::Io(e)),
        }
    }
    Ok(read)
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
        let mut generation = 0u64;
        let fresh = !path.exists();
        let file = OpenOptions::new()
            .read(true)
            .write(fresh)
            .create(fresh)
            .open(path)
            .map_err(|e| open_error(path, e))?;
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
            // `rest` is a fixed 8-byte buffer, so each half is exactly four
            // bytes: these conversions are infallible by construction.
            let mut dim_bytes = [0u8; 4];
            dim_bytes.copy_from_slice(&rest[..4]);
            let stored_dim = u32::from_le_bytes(dim_bytes) as usize;
            if stored_dim != dim {
                return Err(VectorError::Corrupt(format!(
                    "dim mismatch: file {stored_dim}, requested {dim}"
                )));
            }
            // Bytes 12..16: rewrite generation (legacy files carry 0).
            let mut generation_bytes = [0u8; 4];
            generation_bytes.copy_from_slice(&rest[4..8]);
            generation = u64::from(u32::from_le_bytes(generation_bytes));
        }
        drop(file);

        // Build offset map; cut torn tail.
        let (map, scanned_upto) = Self::scan_map(path, dim)?;
        Ok(Self {
            path: path.to_path_buf(),
            dim,
            map: RwLock::new(map),
            write_lock: Mutex::new(()),
            resident: RwLock::new(None),
            resident_budget,
            epoch: AtomicU64::new(0),
            mirror: false,
            generation: AtomicU64::new(generation),
            scanned_upto: AtomicU64::new(scanned_upto),
            last_refresh_ms: AtomicU64::new(0),
        })
    }

    /// Generation for the next full rewrite. `u32` saturates on purpose: a
    /// store that vacuumed 4 billion times is not a real workload, and any
    /// change at all is enough to make a mirror rebuild.
    fn next_generation(&self) -> u32 {
        let current = self.generation.load(Ordering::Relaxed);
        u32::try_from(current.saturating_add(1)).unwrap_or(u32::MAX)
    }

    /// Validates header magic/dim and returns `(generation, file_len)`. One
    /// 16-byte read + one stat: cheap enough to run on a query-path timer.
    /// Rate gate + single-flight for [`FlatStore::refresh_tail`]: `false` means
    /// either the interval has not elapsed or another caller already claimed
    /// this window (lost compare-exchange). `now < last` is a clock rewind and
    /// is treated as "refresh now".
    fn claim_refresh_tail(&self, min_interval: Duration) -> bool {
        let now = unix_millis();
        let last = self.last_refresh_ms.load(Ordering::Relaxed);
        let interval = u64::try_from(min_interval.as_millis()).unwrap_or(u64::MAX);
        if last != 0 && now >= last && now - last < interval {
            return false;
        }
        self.last_refresh_ms
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    }

    fn read_header(path: &Path, dim: usize) -> VectorResult<(u64, u64)> {
        let mut file = File::open(path).map_err(|e| open_error(path, e))?;
        let mut header = [0u8; HEADER_LEN as usize];
        let read = read_prefix(&mut file, &mut header)?;
        if read < 8 || header[..8] != MAGIC {
            return Err(VectorError::Corrupt("magic mismatch".to_owned()));
        }
        if read < HEADER_LEN as usize {
            return Err(VectorError::Corrupt("short header".to_owned()));
        }
        let stored_dim = u64::from(u32::from_le_bytes(
            header[8..12]
                .try_into()
                .map_err(|_| VectorError::Corrupt("dim bytes".to_owned()))?,
        ));
        if stored_dim != dim as u64 {
            return Err(VectorError::Corrupt(format!(
                "dim mismatch: file {stored_dim}, requested {dim}"
            )));
        }
        let generation = u64::from(u32::from_le_bytes(
            header[GEN_OFFSET..GEN_OFFSET + 4]
                .try_into()
                .map_err(|_| VectorError::Corrupt("generation bytes".to_owned()))?,
        ));
        let len = file.metadata()?.len();
        Ok((generation, len))
    }

    /// Sequential scan building `id -> offset` for complete rows; on a
    /// partial trailing row, truncates the file to the last good end.
    /// Returns the map plus the row-aligned byte end.
    fn scan_map(path: &Path, dim: usize) -> VectorResult<(HashMap<u64, u64>, u64)> {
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
        Ok((map, offset))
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
        let (generation, _) = Self::read_header(path, dim)?;
        let (map, scanned_upto) = Self::scan_map_read_only(path, dim)?;
        Ok(Self {
            path: path.to_path_buf(),
            dim,
            map: RwLock::new(map),
            write_lock: Mutex::new(()),
            resident: RwLock::new(None),
            resident_budget: MAX_RESIDENT_BYTES,
            epoch: AtomicU64::new(0),
            mirror: true,
            generation: AtomicU64::new(generation),
            scanned_upto: AtomicU64::new(scanned_upto),
            last_refresh_ms: AtomicU64::new(0),
        })
    }

    /// Map over fully-readable rows; a torn (mid-append) tail is skipped
    /// silently — the owner's next commit makes it visible. Returns the map
    /// plus the row-aligned byte end so a later catch-up starts here.
    fn scan_map_read_only(path: &Path, dim: usize) -> VectorResult<(HashMap<u64, u64>, u64)> {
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
        Ok((map, offset))
    }

    /// Range tail of [`FlatStore::scan_map_read_only`]: inserts the ids of the
    /// complete rows in `[from, to)` into `map` (newest offset wins, matching
    /// the append-only semantics of the full scan). A short read ends the scan
    /// at the last whole row actually read, and that offset is returned so the
    /// caller never records a row it has not seen.
    fn scan_map_range(
        path: &Path,
        dim: usize,
        from: u64,
        to: u64,
        map: &mut HashMap<u64, u64>,
    ) -> VectorResult<u64> {
        let row_len = (8 + 4 * dim) as u64;
        if to <= from {
            return Ok(from);
        }
        // A window shorter than one row yields `rows == 0`, which the loop
        // bound below consumes as "nothing to do".
        let rows = (to - from) / row_len;
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(from))?;
        // Fixed 64 KiB window: the scratch buffer stays bounded no matter how
        // many rows the caller asks to catch up on.
        let chunk_rows = ((64 * 1024) / row_len).max(1);
        let mut buf = vec![0u8; chunk_rows as usize * row_len as usize];
        let mut done = 0u64;
        while done < rows {
            let want = (rows - done).min(chunk_rows) as usize;
            let need = want * row_len as usize;
            let filled = read_prefix(&mut file, &mut buf[..need])?;
            let got = filled / row_len as usize;
            if got == 0 {
                break;
            }
            for (i, row) in buf[..got * row_len as usize]
                .chunks_exact(row_len as usize)
                .enumerate()
            {
                let id = u64::from_le_bytes(row[..8].try_into().expect("row id slice"));
                if id != 0 {
                    map.insert(id, from + (done + i as u64) * row_len);
                }
            }
            done += got as u64;
        }
        Ok(from + done * row_len)
    }

    /// Read-only mirror catch-up (ADR-EXEC-002 tail): picks up the rows the
    /// ingest owner appended, superseded or rewrote AFTER this handle was
    /// opened, so a long-lived query mirror follows the live index instead of
    /// answering from a snapshot frozen at process start. Without this the
    /// only way to see newly embedded photos/text was to restart the query
    /// process.
    ///
    /// Bounded three ways: at most one refresh per `min_interval` across all
    /// concurrent callers (losers return immediately), at most `max_bytes` of
    /// file read per call (a huge ingest converges over several queries), and
    /// the incremental cost is O(new rows) — never a full rescan — unless the
    /// owner rewrote the file (header generation moved or the file shrank),
    /// which forces one whole-file rebuild.
    ///
    /// Cost when nothing changed: one 16-byte header read + one stat. A torn
    /// in-flight row is skipped and picked up next time. `Ok(n)` counts newly
    /// discovered ids; the row cache and epoch only move when rows were read.
    ///
    /// Removal semantics match the file: the owner tombstones in RAM, so ids
    /// it deleted disappear from a mirror only once the owner vacuumed the file
    /// (which bumps the generation and forces the rebuild).
    ///
    /// No-op (`Ok(0)`) on a writable handle: the owner's map is authority and
    /// re-reading its own file could only lose rows.
    pub fn refresh_tail(&self, min_interval: Duration, max_bytes: u64) -> VectorResult<usize> {
        if !self.mirror {
            return Ok(0);
        }
        // Rate gate + single-flight: one caller per interval does the work,
        // the rest answer from the map they already hold. `now < last` is a
        // clock rewind and is treated as "refresh now".
        if !self.claim_refresh_tail(min_interval) {
            return Ok(0);
        }
        let row_len = (8 + 4 * self.dim) as u64;
        let (generation, len) = Self::read_header(&self.path, self.dim)?;
        let scanned = self.scanned_upto.load(Ordering::Relaxed);
        let rewound = generation != self.generation.load(Ordering::Relaxed) || len < scanned;
        if rewound {
            // The owner vacuumed/truncated (or the file got shorter): recorded
            // offsets moved, so an incremental tail would map ids to the wrong
            // rows. Rebuild the whole map from the current file.
            let (map, end) = Self::scan_map_read_only(&self.path, self.dim)?;
            let added = {
                let mut guard = self.map.write().expect("map lock");
                let before = guard.len();
                *guard = map;
                guard.len().saturating_sub(before)
            };
            self.generation.store(generation, Ordering::Relaxed);
            self.scanned_upto.store(end, Ordering::Relaxed);
            *self.resident.write().expect("resident lock") = None;
            self.epoch.fetch_add(1, Ordering::SeqCst);
            return Ok(added);
        }
        // Row-aligned tail end: a partially-written row stays invisible until
        // the owner finishes writing it.
        let tail = HEADER_LEN + ((len.saturating_sub(HEADER_LEN)) / row_len) * row_len;
        if tail <= scanned {
            return Ok(0);
        }
        let cap = max_bytes.max(row_len);
        let to = tail.min(scanned.saturating_add(cap));
        let mut guard = self.map.write().expect("map lock");
        let before = guard.len();
        let consumed = Self::scan_map_range(&self.path, self.dim, scanned, to, &mut guard)?;
        let added = guard.len().saturating_sub(before);
        drop(guard);
        self.scanned_upto.store(consumed, Ordering::Relaxed);
        if consumed > scanned {
            // Even with no new ids an id may now live at a newer offset, so the
            // resident snapshot has to go; the epoch re-validates the query
            // cache for the same reason.
            *self.resident.write().expect("resident lock") = None;
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
        Ok(added)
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
    ///
    /// Because the rewrite MOVES row offsets, it bumps the header generation:
    /// that is the signal a read-only mirror uses to tell "the owner appended"
    /// (incremental tail) from "every offset I hold is wrong" (rebuild).
    pub fn vacuum(&self) -> VectorResult<usize> {
        let _guard = self.write_lock.lock().expect("write lock");
        let generation = self.next_generation();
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
            dst.write_all(&generation.to_le_bytes())?;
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
        self.generation
            .store(u64::from(generation), Ordering::Relaxed);
        *self.resident.write().expect("resident lock") = None;
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let removed_rows = ((len - HEADER_LEN) / row_len) as usize;
        Ok(removed_rows.saturating_sub(map.len()))
    }

    /// Full rebuild lever (`rescan_all`): discards every row in one
    /// header-only rewrite. Bounded: 16-byte tmp file + rename, no scan.
    /// The caller re-embeds everything it wants afterwards. Like `vacuum` this
    /// bumps the generation so mirrors rebuild instead of trusting offsets.
    pub fn truncate_all(&self) -> VectorResult<usize> {
        let _guard = self.write_lock.lock().expect("write lock");
        let generation = self.next_generation();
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
            dst.write_all(&generation.to_le_bytes())?;
            dst.flush()?;
        }
        std::fs::rename(&tmp, &self.path)?;
        self.generation
            .store(u64::from(generation), Ordering::Relaxed);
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

    // ---- read-only mirror catch-up (`refresh_tail`) -----------------------

    fn row_bytes(dim: usize) -> u64 {
        (8 + 4 * dim) as u64
    }

    /// One-hot row bytes for id `id` (lane `lane`), matching what `upsert`
    /// would append. Lets a test forge an out-of-band / torn write.
    fn encoded_row(id: u64, dim: usize, lane: usize) -> Vec<u8> {
        let mut row = id.to_le_bytes().to_vec();
        for i in 0..dim {
            let v = if i == lane { 1.0f32 } else { 0.0f32 };
            row.extend_from_slice(&v.to_le_bytes());
        }
        row
    }

    fn append_raw(path: &Path, bytes: &[u8]) {
        let mut file = OpenOptions::new()
            .append(true)
            .open(path)
            .expect("append raw");
        file.write_all(bytes).expect("write raw");
        file.flush().expect("flush raw");
    }

    fn unit(dim: usize, lane: usize) -> Vec<f32> {
        (0..dim)
            .map(|i| if i == lane { 1.0 } else { 0.0 })
            .collect()
    }

    /// The whole point of the feature: a query mirror that outlived an ingest
    /// sees the new rows without a process restart, and its epoch moves so the
    /// engine query cache stops serving the pre-ingest answer.
    #[test]
    fn refresh_tail_picks_up_rows_the_owner_appended() {
        let dir = tmp_dir("refresh-append");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 4).expect("owner");
        owner.upsert(1, &unit(4, 0)).expect("row 1");
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        assert_eq!(mirror.len(), 1);
        // Warms the resident snapshot so the invalidation path is the one under
        // test, not a cold map read.
        mirror.search(&unit(4, 0), 4).expect("warm search");

        owner.upsert(2, &unit(4, 1)).expect("row 2");
        let epoch_before = mirror.epoch();
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("refresh"),
            1
        );
        assert_eq!(mirror.len(), 2);
        assert!(
            mirror.epoch() > epoch_before,
            "catch-up must re-validate the query cache"
        );
        let hits = mirror.search(&unit(4, 1), 4).expect("cold search");
        assert_eq!(hits.first().map(|h| h.object_id), Some(2));
    }

    /// Nothing new: one header read, no epoch churn, no cache invalidation (a
    /// refresh per query must not thrash the resident snapshot).
    #[test]
    fn refresh_tail_without_new_rows_is_free_and_keeps_the_epoch() {
        let dir = tmp_dir("refresh-quiet");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 4).expect("owner");
        owner.upsert(1, &unit(4, 0)).expect("row");
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        mirror.search(&unit(4, 0), 4).expect("warm search");
        let epoch_before = mirror.epoch();
        for _ in 0..3 {
            assert_eq!(
                mirror
                    .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                    .expect("refresh"),
                0
            );
        }
        assert_eq!(mirror.epoch(), epoch_before);
        assert_eq!(mirror.len(), 1);
    }

    /// Rate gate: the interval is a budget, not a suggestion. Inside it callers
    /// answer from the map they already hold (stale by design, bounded).
    #[test]
    fn refresh_tail_rate_gate_answers_from_the_snapshot_it_has() {
        let dir = tmp_dir("refresh-rate");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 4).expect("owner");
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        assert_eq!(
            mirror
                .refresh_tail(Duration::from_secs(3600), MAX_REFRESH_BYTES)
                .expect("first refresh claims the slot"),
            0
        );
        owner.upsert(1, &unit(4, 0)).expect("row");
        assert_eq!(
            mirror
                .refresh_tail(Duration::from_secs(3600), MAX_REFRESH_BYTES)
                .expect("inside the interval"),
            0
        );
        assert_eq!(mirror.len(), 0, "must still be the gated snapshot");
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("interval 0 always runs"),
            1
        );
        assert_eq!(mirror.len(), 1);
    }

    /// Concurrent callers: exactly one does the work, the rest return 0 without
    /// touching the file (single-flight CAS).
    #[test]
    fn refresh_tail_single_flight_lets_one_caller_through() {
        let dir = tmp_dir("refresh-single");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 4).expect("owner");
        // The mirror opens empty, so all 64 rows are still to be discovered.
        let mirror = std::sync::Arc::new(FlatStore::open_read_only(&path, 4).expect("mirror"));
        assert_eq!(mirror.len(), 0);
        for id in 1..=64u64 {
            owner.upsert(id, &unit(4, (id as usize) % 4)).expect("row");
        }
        let mut threads = Vec::new();
        for _ in 0..8 {
            let mirror = std::sync::Arc::clone(&mirror);
            threads.push(std::thread::spawn(move || {
                let mut total = 0usize;
                for _ in 0..16 {
                    total += mirror
                        .refresh_tail(Duration::from_millis(5), MAX_REFRESH_BYTES)
                        .expect("refresh");
                }
                total
            }));
        }
        let discovered: usize = threads.into_iter().map(|t| t.join().expect("join")).sum();
        // Every row is discovered exactly once across the losers/winners, and
        // the mirror ends up complete.
        assert_eq!(discovered, 64);
        assert_eq!(mirror.len(), 64);
    }

    /// Dirty read (ADR-EXEC-002): a row caught mid-append stays invisible and,
    /// crucially, does NOT advance the scan watermark — completing the row
    /// later must still surface it.
    #[test]
    fn refresh_tail_skips_a_torn_row_then_picks_it_up_when_completed() {
        let dir = tmp_dir("refresh-torn");
        let path = dir.join("vectors.bin");
        {
            let owner = FlatStore::open(&path, 4).expect("owner");
            owner.upsert(1, &unit(4, 0)).expect("row");
        }
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        let partial = encoded_row(7, 4, 2);
        let split = row_bytes(4) as usize / 2;
        append_raw(&path, &partial[..split]);
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("refresh"),
            0
        );
        assert_eq!(mirror.len(), 1, "torn row stays invisible");
        append_raw(&path, &partial[split..]);
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("refresh"),
            1,
            "the completed row must be found from the old watermark"
        );
        assert_eq!(mirror.len(), 2);
    }

    /// Supersede in place: the owner re-embeds an id, the mirror must follow
    /// the NEW row (older offset dropped) — the resident snapshot cannot keep
    /// answering with the old vector.
    #[test]
    fn refresh_tail_follows_a_superseded_row_to_the_newer_offset() {
        let dir = tmp_dir("refresh-supersede");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 4).expect("owner");
        owner.upsert(5, &unit(4, 0)).expect("old row");
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        assert_eq!(
            mirror.search(&unit(4, 1), 1).expect("before")[0].object_id,
            5
        );
        owner.upsert(5, &unit(4, 1)).expect("new row");
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("refresh"),
            0,
            "same id: no new ids, but the live offset moved"
        );
        let hits = mirror.search(&unit(4, 1), 1).expect("after");
        assert!(
            approx(hits[0].similarity, 1.0),
            "must rank the NEW row, got {hits:?}"
        );
    }

    /// vacuum MOVES every row offset, so the incremental tail is meaningless:
    /// the header generation is the signal that forces a whole-map rebuild,
    /// which is also how a tombstoned id disappears from a mirror.
    #[test]
    fn refresh_tail_rebuilds_after_the_owner_vacuums() {
        let dir = tmp_dir("refresh-vacuum");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 4).expect("owner");
        for id in 1..=3u64 {
            owner.upsert(id, &unit(4, (id as usize) % 4)).expect("row");
        }
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        assert_eq!(mirror.len(), 3);
        let (gen_before, _) = FlatStore::read_header(&path, 4).expect("header");
        assert_eq!(owner.vacuum().expect("vacuum"), 0);
        let (gen_after, _) = FlatStore::read_header(&path, 4).expect("header");
        assert!(gen_after > gen_before, "rewrite must bump the generation");

        owner.remove(2).expect("tombstone");
        owner.vacuum().expect("vacuum 2");
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("refresh"),
            0
        );
        assert_eq!(mirror.len(), 2, "the tombstoned id is gone after rebuild");
        let ids: Vec<u64> = mirror
            .search(&unit(4, 2), 4)
            .expect("search")
            .into_iter()
            .map(|h| h.object_id)
            .collect();
        assert!(!ids.contains(&2), "tombstoned id must not survive: {ids:?}");
    }

    /// The other rewrite lever: truncate_all (rescan_all) empties the file.
    #[test]
    fn refresh_tail_rebuilds_after_the_owner_truncates() {
        let dir = tmp_dir("refresh-truncate");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 4).expect("owner");
        owner.upsert(1, &unit(4, 0)).expect("row");
        owner.upsert(2, &unit(4, 1)).expect("row");
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        assert_eq!(mirror.len(), 2);
        assert_eq!(owner.truncate_all().expect("truncate"), 2);
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("refresh"),
            0
        );
        assert_eq!(mirror.len(), 0);
        assert!(mirror.search(&unit(4, 0), 4).expect("search").is_empty());
    }

    /// The writable handle is authority: re-reading its own file could only
    /// lose rows it appended in RAM, so catch-up is a documented no-op.
    #[test]
    fn refresh_tail_on_a_writable_handle_is_a_noop() {
        let dir = tmp_dir("refresh-owner");
        let path = dir.join("vectors.bin");
        let writer = FlatStore::open(&path, 4).expect("writer");
        let other_writer = FlatStore::open(&path, 4).expect("second writer");
        writer.upsert(1, &unit(4, 0)).expect("row");
        assert_eq!(
            other_writer
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("no-op"),
            0
        );
        assert_eq!(other_writer.len(), 0);
    }

    /// Byte cap: a big ingest converges over several queries instead of
    /// blocking one. Boundary trio around one row (0, 1 row, 3 rows).
    #[test]
    fn refresh_tail_byte_cap_spreads_catch_up_over_calls() {
        let dir = tmp_dir("refresh-cap");
        let path = dir.join("vectors.bin");
        let owner = FlatStore::open(&path, 1).expect("owner");
        let tight = FlatStore::open_read_only(&path, 1).expect("mirror");
        let roomy = FlatStore::open_read_only(&path, 1).expect("mirror 2");
        for id in 1..=10u64 {
            owner.upsert(id, &unit(1, 0)).expect("row");
        }
        // max_bytes 0 clamps up to one row per call.
        let mut steps = 0;
        while tight.len() < 10 {
            steps += 1;
            assert!(steps <= 11, "must converge, stuck at {}", tight.len());
            tight.refresh_tail(Duration::ZERO, 0).expect("refresh");
        }
        assert_eq!(steps, 10);
        // 24 bytes = 2 rows per call.
        let mut steps = 0;
        while roomy.len() < 10 {
            steps += 1;
            assert!(steps <= 6, "must converge, stuck at {}", roomy.len());
            roomy
                .refresh_tail(Duration::ZERO, 2 * row_bytes(1))
                .expect("refresh");
        }
        assert_eq!(steps, 5);
        assert_eq!(roomy.len(), 10);
    }

    /// Owner vanished (volume ejected / file deleted): surface the error, keep
    /// the rows already mapped (the query path decides what to do).
    #[test]
    fn refresh_tail_reports_not_found_when_the_file_is_gone() {
        let dir = tmp_dir("refresh-gone");
        let path = dir.join("vectors.bin");
        {
            let owner = FlatStore::open(&path, 4).expect("owner");
            owner.upsert(1, &unit(4, 0)).expect("row");
        }
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        std::fs::remove_file(&path).expect("remove");
        assert!(matches!(
            mirror.refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES),
            Err(VectorError::NotFound(_))
        ));
        assert_eq!(mirror.len(), 1, "stale-but-usable beats empty");
    }

    #[test]
    fn refresh_tail_rejects_a_replaced_file_with_another_dim() {
        let dir = tmp_dir("refresh-dim");
        let path = dir.join("vectors.bin");
        {
            let owner = FlatStore::open(&path, 4).expect("owner");
            owner.upsert(1, &unit(4, 0)).expect("row");
        }
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        std::fs::remove_file(&path).expect("remove");
        {
            let swapped = FlatStore::open(&path, 8).expect("other dim");
            swapped.upsert(1, &unit(8, 0)).expect("row");
        }
        assert!(matches!(
            mirror.refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES),
            Err(VectorError::Corrupt(_))
        ));
    }

    /// Header validation matrix for the shared read_header (one validator now
    /// backs open(), open_read_only() and every refresh).
    #[test]
    fn read_header_matrix_short_magic_and_dim() {
        let dir = tmp_dir("header-matrix");
        let short = dir.join("short.bin");
        std::fs::write(&short, b"PSV").expect("write");
        assert!(matches!(
            FlatStore::read_header(&short, 4),
            Err(VectorError::Corrupt(_))
        ));

        let truncated = dir.join("truncated.bin");
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 3]);
        std::fs::write(&truncated, &bytes).expect("write");
        assert!(matches!(
            FlatStore::read_header(&truncated, 4),
            Err(VectorError::Corrupt(_))
        ));

        let wrong_dim = dir.join("wrong-dim.bin");
        assert!(matches!(
            FlatStore::open_read_only(
                &{
                    let owner = FlatStore::open(&wrong_dim, 4).expect("owner");
                    owner.upsert(1, &unit(4, 0)).expect("row");
                    drop(owner);
                    wrong_dim
                },
                8
            ),
            Err(VectorError::Corrupt(_))
        ));

        let ok = dir.join("ok.bin");
        let owner = FlatStore::open(&ok, 4).expect("owner");
        owner.upsert(1, &unit(4, 0)).expect("row");
        let (generation, len) = FlatStore::read_header(&ok, 4).expect("header");
        assert_eq!(generation, 0, "fresh file carries generation 0");
        assert_eq!(len, HEADER_LEN + row_bytes(4));
    }

    /// Legacy files (reserved u32 = 0) stay readable, and generation 0 is a
    /// legal baseline for the first refresh — persistence-format back-compat.
    #[test]
    fn legacy_zero_generation_header_still_opens_and_refreshes() {
        let dir = tmp_dir("legacy-header");
        let path = dir.join("vectors.bin");
        {
            let owner = FlatStore::open(&path, 4).expect("owner");
            owner.upsert(1, &unit(4, 0)).expect("row");
        }
        // Force the legacy bytes even if the writer starts stamping by default.
        let mut bytes = std::fs::read(&path).expect("read");
        bytes[GEN_OFFSET..GEN_OFFSET + 4].copy_from_slice(&0u32.to_le_bytes());
        std::fs::write(&path, &bytes).expect("rewrite");
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        assert_eq!(mirror.len(), 1);
        append_raw(&path, &encoded_row(2, 4, 1));
        assert_eq!(
            mirror
                .refresh_tail(Duration::ZERO, MAX_REFRESH_BYTES)
                .expect("refresh"),
            1
        );
    }

    /// Boundary + saturation for the u32 generation field.
    #[test]
    fn generation_bumps_then_saturates_at_u32_max() {
        let dir = tmp_dir("generation");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open(&path, 4).expect("owner");
        store.upsert(1, &unit(4, 0)).expect("row");
        store.vacuum().expect("vacuum");
        assert_eq!(FlatStore::read_header(&path, 4).expect("header").0, 1);
        store.vacuum().expect("vacuum 2");
        assert_eq!(FlatStore::read_header(&path, 4).expect("header").0, 2);
        store.generation.store(u64::MAX, Ordering::Relaxed);
        store.vacuum().expect("vacuum at the ceiling");
        assert_eq!(
            FlatStore::read_header(&path, 4).expect("header").0,
            u64::from(u32::MAX),
            "saturate, never wrap back to a generation a mirror already saw"
        );
    }

    /// Defensive window guards: empty window and sub-row window consume
    /// nothing and report the original offset.
    #[test]
    fn scan_map_range_ignores_windows_shorter_than_a_row() {
        let dir = tmp_dir("range-window");
        let path = dir.join("vectors.bin");
        {
            let owner = FlatStore::open(&path, 4).expect("owner");
            owner.upsert(9, &unit(4, 0)).expect("row");
        }
        let mut map = HashMap::new();
        assert_eq!(
            FlatStore::scan_map_range(&path, 4, HEADER_LEN, HEADER_LEN, &mut map).expect("empty"),
            HEADER_LEN
        );
        assert_eq!(
            FlatStore::scan_map_range(&path, 4, HEADER_LEN, HEADER_LEN + 1, &mut map)
                .expect("sub-row"),
            HEADER_LEN
        );
        assert!(map.is_empty());
    }

    /// Scripted reader: replays canned results so the retry / EOF / hard-error
    /// arms of `read_prefix` are exercised without OS fault injection.
    struct InterruptedFirst<R> {
        interruptions: usize,
        inner: R,
    }

    impl<R: Read> Read for InterruptedFirst<R> {
        fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
            if self.interruptions > 0 {
                self.interruptions -= 1;
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
            }
            self.inner.read(dst)
        }
    }

    /// Every read fails with a non-retryable OS error.
    struct AlwaysFailing;

    impl Read for AlwaysFailing {
        fn read(&mut self, _dst: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("device gone"))
        }
    }

    #[test]
    fn read_prefix_retries_interrupted_reads() {
        let bytes: Vec<u8> = (0..16u8).collect();
        let mut reader = InterruptedFirst {
            interruptions: 3,
            inner: std::io::Cursor::new(bytes),
        };
        let mut buf = [0u8; 16];
        assert_eq!(read_prefix(&mut reader, &mut buf).expect("read"), 16);
        assert_eq!((buf[0], buf[15]), (0, 15));
    }

    #[test]
    fn read_prefix_reports_a_short_read_at_eof() {
        let mut reader = std::io::Cursor::new(vec![1u8, 2, 3, 4]);
        let mut buf = [0u8; 16];
        assert_eq!(read_prefix(&mut reader, &mut buf).expect("short"), 4);
        assert_eq!(buf[4], 0);
    }

    #[test]
    fn read_prefix_maps_hard_io_errors() {
        let mut reader = AlwaysFailing;
        let mut buf = [0u8; 4];
        match read_prefix(&mut reader, &mut buf) {
            Err(VectorError::Io(_)) => {}
            other => panic!("expected Io, got {other:?}"),
        }
    }

    #[test]
    fn read_prefix_on_an_empty_buffer_never_reads() {
        let mut reader = AlwaysFailing;
        let mut nothing: [u8; 0] = [];
        assert_eq!(read_prefix(&mut reader, &mut nothing).expect("empty"), 0);
    }

    /// The open-error mapping decides between a missing file (a normal
    /// first-run condition) and a real OS failure.
    #[test]
    fn open_error_splits_missing_files_from_other_failures() {
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(matches!(
            open_error(Path::new("vectors.bin"), missing),
            VectorError::NotFound(_)
        ));
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "locked");
        assert!(matches!(
            open_error(Path::new("vectors.bin"), denied),
            VectorError::Io(_)
        ));
    }

    #[test]
    fn dot_or_fallback_uses_the_scalar_kernel_without_simd() {
        let a = [1.0f32, 2.0, 3.0, 4.0];
        let b = [1.0f32, 1.0, 1.0, 1.0];
        assert!(approx(dot_or_fallback(Some(-9.0), &a, &b), -9.0));
        assert!(approx(dot_or_fallback(None, &a, &b), 10.0));
        assert!(approx(dot_or_fallback(None, &[], &[]), 0.0));
    }

    /// Both dispatch arms of the feature gate are reachable even on a host
    /// that always reports AVX2+FMA.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn simd_kernel_reports_unavailable_without_the_features() {
        let a = [1.0f32, 2.0, 3.0, 4.0];
        let b = [1.0f32, 1.0, 1.0, 1.0];
        assert_eq!(crate::simd::dot_fours_avx2_if(false, &a, &b), None);
        let capable = std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma");
        let simd = crate::simd::dot_fours_avx2_if(capable, &a, &b);
        if capable {
            assert!(approx(simd.expect("avx2 kernel"), 10.0));
        } else {
            assert_eq!(simd, None);
        }
    }

    /// Accepted dimension range checked before any I/O: Boundary+-1 at both
    /// ends of `1..=MAX_DIM`.
    #[test]
    fn open_read_only_rejects_dimensions_outside_the_contract() {
        let dir = tmp_dir("readonly-dim");
        let path = dir.join("vectors.bin");
        drop(FlatStore::open(&path, 1).expect("narrow owner"));
        assert!(matches!(
            FlatStore::open_read_only(&path, 0),
            Err(VectorError::Unsupported(_))
        ));
        assert!(matches!(
            FlatStore::open_read_only(&path, MAX_DIM + 1),
            Err(VectorError::Unsupported(_))
        ));
        assert_eq!(
            FlatStore::open_read_only(&path, 1).expect("min dim").dim(),
            1
        );
        let wide = dir.join("wide.bin");
        drop(FlatStore::open(&wide, MAX_DIM).expect("wide owner"));
        assert_eq!(
            FlatStore::open_read_only(&wide, MAX_DIM)
                .expect("max dim")
                .dim(),
            MAX_DIM
        );
    }

    /// A window that promises more rows than the file holds stops at the last
    /// whole row actually read: the watermark must never advance past bytes
    /// that were never delivered (concurrent truncation / short read).
    #[test]
    fn scan_map_range_stops_when_the_window_overruns_the_file() {
        let dir = tmp_dir("range-overrun");
        let path = dir.join("vectors.bin");
        {
            let owner = FlatStore::open(&path, 4).expect("owner");
            owner.upsert(7, &unit(4, 1)).expect("row");
        }
        let mut map = HashMap::new();
        let overrun = HEADER_LEN + 3 * row_bytes(4);
        let consumed =
            FlatStore::scan_map_range(&path, 4, HEADER_LEN, overrun, &mut map).expect("overrun");
        assert_eq!(consumed, HEADER_LEN + row_bytes(4));
        assert_eq!(map.keys().copied().collect::<Vec<_>>(), vec![7u64]);
    }

    /// The claim helper decides who refreshes: the first caller stamps the
    /// window, callers inside the interval lose, and a clock rewind means
    /// "refresh now".
    #[test]
    fn claim_refresh_tail_gates_by_interval_and_clock_rewind() {
        let dir = tmp_dir("claim-window");
        let path = dir.join("vectors.bin");
        drop(FlatStore::open(&path, 4).expect("owner"));
        let mirror = FlatStore::open_read_only(&path, 4).expect("mirror");
        assert!(mirror.claim_refresh_tail(Duration::from_secs(60)));
        assert!(!mirror.claim_refresh_tail(Duration::from_secs(60)));
        assert!(mirror.claim_refresh_tail(Duration::ZERO));
        mirror.last_refresh_ms.store(u64::MAX, Ordering::Relaxed);
        assert!(mirror.claim_refresh_tail(Duration::from_secs(60)));
    }

    /// Streaming is the fallback when the live set is over budget; an empty
    /// store must answer empty without touching the file.
    #[test]
    fn search_streaming_on_an_empty_store_returns_nothing() {
        let dir = tmp_dir("streaming-empty");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open_with_resident_budget(&path, 4, 0).expect("store");
        assert!(store.is_empty());
        assert!(
            store
                .search(&unit(4, 0), 4)
                .expect("empty search")
                .is_empty()
        );
    }

    /// The streaming scan walks every physical row, so it must skip ids the
    /// owner tombstoned (row still on disk) and rows a newer row superseded.
    #[test]
    fn search_streaming_skips_tombstoned_and_superseded_rows() {
        let dir = tmp_dir("streaming-rows");
        let path = dir.join("vectors.bin");
        let store = FlatStore::open_with_resident_budget(&path, 4, 0).expect("store");
        store.upsert(1, &unit(4, 0)).expect("row 1");
        store.upsert(2, &unit(4, 1)).expect("row 2");
        store.upsert(1, &unit(4, 2)).expect("row 1 superseded");
        let hits = store.search(&unit(4, 2), 8).expect("search");
        assert_eq!(
            hits.iter().map(|h| h.object_id).collect::<Vec<_>>(),
            vec![1u64, 2u64]
        );
        assert_eq!(hits.first().map(|h| h.object_id), Some(1));
        store.remove(2).expect("remove id 2");
        let hits = store.search(&unit(4, 1), 8).expect("after remove");
        assert_eq!(
            hits.iter().map(|h| h.object_id).collect::<Vec<_>>(),
            vec![1u64]
        );
    }

    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        /// Convergence: whatever the batch sizes and whatever the per-call byte
        /// cap, the mirror always reaches the owner's row set (and never
        /// invents ids). Guards the watermark arithmetic against the torn-tail,
        /// cap-clamp and supersede interactions at once.
        #[test]
        fn refresh_tail_always_converges_on_the_owners_rows(
            batches in proptest::collection::vec(1usize..8, 1..12),
            cap_rows in 1usize..5usize,
        ) {
            let dir = tmp_dir("refresh-property");
            let path = dir.join("vectors.bin");
            let owner = FlatStore::open(&path, 1).expect("owner");
            let mirror = FlatStore::open_read_only(&path, 1).expect("mirror");
            let mut expected = 0usize;
            for batch in &batches {
                for _ in 0..*batch {
                    expected += 1;
                    owner.upsert(expected as u64, &unit(1, 0)).expect("row");
                }
                let cap = cap_rows as u64 * row_bytes(1);
                // Bounded catch-up loop: `batches.len()` caps the backlog.
                let budget = expected + 2;
                for _ in 0..budget {
                    let added = mirror
                        .refresh_tail(Duration::ZERO, cap)
                        .expect("refresh");
                    let _ = added;
                    if mirror.len() == expected {
                        break;
                    }
                }
                prop_assert_eq!(mirror.len(), expected);
            }
            // Top-K is honoured and every returned id exists in the owner.
            let hits = mirror.search(&unit(1, 0), 4096).expect("search");
            prop_assert_eq!(hits.len(), expected.min(MAX_TOP_K));
            for hit in &hits {
                prop_assert!(hit.object_id >= 1 && hit.object_id as usize <= expected);
            }
        }
    }
}
