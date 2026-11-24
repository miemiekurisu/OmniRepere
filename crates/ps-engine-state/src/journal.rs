//! Append-only WAL + atomic snapshot EngineStateStore (Candidate B,
//! authority doc §19.3). Contract:
//!
//! - every commit: append CRC-guarded record(s), `sync_all` the WAL, then
//!   `sync_all` a committed-length index entry; committed state survives
//!   kill -9 without any close-time flush;
//! - open: load snapshot, clamp the WAL to the valid committed-length prefix,
//!   replay only that prefix, and ignore torn/uncommitted bytes after it;
//! - compact: temp snapshot → fsync → atomic rename → truncate index → WAL.
//!
//! Tombstones exist only in the WAL and never reach a snapshot. Empty values
//! are legal and distinct from deletion.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::{EngineStateStore, Result, StateError};

const SNAPSHOT_MAGIC: [u8; 4] = *b"PSES";
const SNAPSHOT_FORMAT_VERSION: u16 = 1;
const DELETE_SENTINEL: u32 = u32::MAX;
const RECORD_HEADER_LEN: usize = 12;
const WAL_INDEX_MAGIC: [u8; 4] = *b"PWI1";
const WAL_INDEX_RECORD_LEN: usize = 16;

/// Fixed streaming-replay buffer: replay I/O never scales with file size.
const WAL_STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// Per-record payload ceiling for replay. Engine-state records are metadata
/// (identity rows, content-group member lists, small structured values); no
/// legitimate record approaches this, so a larger declared length is refused
/// instead of materialised.
const MAX_RECORD_BYTES: u64 = 16 * 1024 * 1024;

/// Floor for the committed-length index read ceiling. The index holds
/// `WAL_INDEX_RECORD_LEN` bytes per commit, so a legitimate file is far
/// smaller than twice `compact_after_bytes`.
const WAL_INDEX_MIN_READ_CEILING: u64 = 1024 * 1024;

/// Largest buffer this process can address. On every supported target this is
/// the exact boundary at which an on-wire byte count stops being a buffer
/// length, so the check is stated explicitly instead of relying on
/// `usize::try_from`, which never fails on a 64-bit host.
const ADDRESSABLE_BYTES: u64 = usize::MAX as u64;

#[derive(Debug, Clone)]
pub struct JournalConfig {
    pub dir: PathBuf,
    /// Compact (snapshot + WAL truncate) once the WAL exceeds this many
    /// bytes since the last compaction.
    pub compact_after_bytes: u64,
}

impl Default for JournalConfig {
    fn default() -> Self {
        Self {
            dir: PathBuf::from("engine-state"),
            compact_after_bytes: 64 * 1024 * 1024,
        }
    }
}

struct Inner {
    map: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    wal: File,
    wal_index: File,
    /// Physical WAL prefix acknowledged by the committed-length index.
    wal_len: u64,
    /// Valid bytes in the committed-length index (stale/torn tails removed).
    wal_index_len: usize,
}

pub struct JournalState {
    inner: std::sync::Mutex<Inner>,
    config: JournalConfig,
}

fn record_crc(klen: u32, vlen: u32, key: &[u8], value: Option<&[u8]>) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&klen.to_le_bytes());
    hasher.update(&vlen.to_le_bytes());
    hasher.update(key);
    if let Some(v) = value {
        hasher.update(v);
    }
    hasher.finalize()
}

/// Outcome of decoding one journal record from a byte cursor.
///
/// Public parse boundary (audited + fuzzed, AGENTS §8): a WAL file is an
/// untrusted stream of records; every byte prefix must decode into exactly
/// one of these outcomes without panicking.
#[derive(Clone, PartialEq, Eq)]
pub enum DecodeOutcome {
    // consumed byte count includes everything read for this record
    Record(Vec<u8>, Option<Vec<u8>>),
    /// cleanly cut tail after a complete record boundary
    CutTail,
    /// header or payload failed validation (CRC / length)
    Corrupt(&'static str),
}

impl std::fmt::Debug for DecodeOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Record(k, v) => f
                .debug_struct("Record")
                .field("key_len", &k.len())
                .field("value_len", &v.as_ref().map_or(0, |v| v.len()))
                .finish(),
            Self::CutTail => f.write_str("CutTail"),
            Self::Corrupt(r) => f.write_fmt(format_args!("Corrupt({r})")),
        }
    }
}

/// Decodes one record from `cursor`. `consumed` tracks how many bytes of the
/// buffer have been processed; the payload is validated via CRC.
///
/// Public parse boundary (see [`DecodeOutcome`]): pure function, no I/O, no
/// panic on any input, allocation bounded by the validated record length.
pub fn decode_record(cursor: &[u8]) -> DecodeOutcome {
    if cursor.is_empty() {
        return DecodeOutcome::CutTail;
    }
    if cursor.len() < RECORD_HEADER_LEN {
        return DecodeOutcome::CutTail;
    }
    let klen = u32::from_le_bytes(cursor[0..4].try_into().expect("4 bytes"));
    let vlen = u32::from_le_bytes(cursor[4..8].try_into().expect("4 bytes"));
    let crc = u32::from_le_bytes(cursor[8..12].try_into().expect("4 bytes"));
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&cursor[0..8]);
    let mut consumed = RECORD_HEADER_LEN;
    if (klen as usize) > cursor.len().saturating_sub(consumed) {
        return DecodeOutcome::CutTail;
    }
    let key = &cursor[consumed..consumed + klen as usize];
    hasher.update(key);
    consumed += klen as usize;
    let value = if vlen == DELETE_SENTINEL {
        None
    } else {
        if (vlen as usize) > cursor.len().saturating_sub(consumed) {
            return DecodeOutcome::CutTail;
        }
        let value = &cursor[consumed..consumed + vlen as usize];
        hasher.update(value);
        consumed += vlen as usize;
        Some(value.to_vec())
    };
    if hasher.finalize() != crc {
        return DecodeOutcome::Corrupt("journal record crc mismatch");
    }
    let _ = consumed;
    DecodeOutcome::Record(key.to_vec(), value)
}

fn record_len(key: &[u8], value: Option<&[u8]>) -> u64 {
    (RECORD_HEADER_LEN + key.len() + value.map_or(0, <[u8]>::len)) as u64
}

/// Fallible byte reservation. Buffer lengths are derived from on-wire data, so
/// a reservation must surface as a typed error rather than abort the process.
fn try_reserved_bytes(len: usize, purpose: &str) -> Result<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(len).map_err(|_| {
        StateError::ResourceLimit(format!("cannot reserve {len} bytes to {purpose}"))
    })?;
    Ok(buf)
}

/// Fallibly reserved zeroed buffer. `try_reserved_bytes` already proved the
/// capacity, so `resize` cannot allocate and cannot abort.
fn try_zeroed_bytes(len: usize, purpose: &str) -> Result<Vec<u8>> {
    let mut buf = try_reserved_bytes(len, purpose)?;
    buf.resize(len, 0u8);
    Ok(buf)
}

/// Rejects a record the replay path would refuse: the writer must never emit
/// bytes its own reader cannot replay.
fn ensure_record_fits(len: u64) -> Result<()> {
    if len > MAX_RECORD_BYTES {
        return Err(StateError::ResourceLimit(format!(
            "journal record of {len} bytes exceeds the {MAX_RECORD_BYTES}-byte format ceiling"
        )));
    }
    Ok(())
}

/// Turns an on-wire byte count into a buffer length, refusing anything the
/// address space cannot hold. Pure so the boundary is testable on every target
/// width, including the 64-bit hosts where the native conversion is total.
fn buffer_len(total: u64, addressable: u64) -> Result<usize> {
    if total > addressable {
        return Err(StateError::ResourceLimit(format!(
            "{total} bytes exceeds the {addressable}-byte addressable buffer size"
        )));
    }
    // Invariant: the guard proved `total <= addressable == usize::MAX as u64`,
    // which makes the narrowing infallible on 32-bit and 64-bit targets alike.
    Ok(usize::try_from(total).expect("bounded by the addressable guard"))
}

/// Decodes one record buffer that was read to exactly its declared length.
///
/// Invariant: the caller filled every byte the header declares, so both length
/// checks inside [`decode_record`] compare against byte counts that are already
/// present and can never report a cut tail. Classifying one as corruption keeps
/// replay total and fail-safe if the record format ever changes underneath this
/// loop, instead of relying on an unreachable panic.
fn decode_filled_record(record: &[u8]) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    match decode_record(record) {
        DecodeOutcome::Record(key, value) => Ok((key, value)),
        DecodeOutcome::Corrupt(reason) => Err(StateError::Corrupt(reason.into())),
        DecodeOutcome::CutTail => Err(StateError::Corrupt(
            "journal record declares more bytes than the replay buffer holds".into(),
        )),
    }
}

/// Advances the replay offset past one complete record.
///
/// Split out from [`replay_stream`] because the offset arithmetic is the part
/// that needs a boundary proof; the reader loop around it only moves bytes.
fn advance_replay_offset(good: u64, total: u64) -> Result<u64> {
    good.checked_add(total)
        .ok_or_else(|| StateError::Other("journal replay byte offset overflow".into()))
}

/// Replays a record stream without ever buffering the whole artifact.
///
/// Peak allocation is one record buffer (bounded by [`MAX_RECORD_BYTES`]) plus
/// the decoded key and value, independent of file size. The buffer length is
/// the validated on-wire header length and is reserved fallibly, so neither a
/// corrupt length nor a large-but-valid artifact can turn replay into an
/// infallible allocator abort.
///
/// `limit` caps how many physical bytes may be consumed; `Some(committed_len)`
/// replays exactly the committed prefix. Returns
/// `(complete_record_bytes, saw_cut_tail)`.
fn replay_stream(
    reader: &mut impl Read,
    limit: Option<u64>,
    map: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>,
) -> Result<(u64, bool)> {
    let mut good = 0u64;
    loop {
        let mut header = [0u8; RECORD_HEADER_LEN];
        let mut filled = 0usize;
        while filled < RECORD_HEADER_LEN {
            let room = match limit {
                Some(limit) => limit.saturating_sub(good.saturating_add(filled as u64)),
                None => u64::MAX,
            };
            if room == 0 {
                break;
            }
            let take =
                (RECORD_HEADER_LEN - filled).min(usize::try_from(room).unwrap_or(usize::MAX));
            let read = reader.read(&mut header[filled..filled + take])?;
            if read == 0 {
                break;
            }
            filled += read;
        }
        if filled == 0 {
            return Ok((good, false));
        }
        if filled < RECORD_HEADER_LEN {
            return Ok((good, true));
        }
        let key_len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let raw_value_len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let value_len = if raw_value_len == DELETE_SENTINEL {
            0u64
        } else {
            u64::from(raw_value_len)
        };
        let total = (RECORD_HEADER_LEN as u64)
            .checked_add(u64::from(key_len))
            .and_then(|sum| sum.checked_add(value_len))
            .ok_or_else(|| StateError::Corrupt("journal record length overflow".into()))?;
        if total > MAX_RECORD_BYTES {
            // `write_record_locked` refuses to emit a record above this
            // ceiling, so a stream that declares one is not a journal this
            // store wrote: corruption, not a resource limit.
            return Err(StateError::Corrupt(format!(
                "journal record declares {total} bytes, above the {MAX_RECORD_BYTES}-byte format ceiling"
            )));
        }
        let total_len = buffer_len(total, ADDRESSABLE_BYTES)?;
        let mut record = try_zeroed_bytes(total_len, "replay a journal record")?;
        record[..RECORD_HEADER_LEN].copy_from_slice(&header);
        let mut body = RECORD_HEADER_LEN;
        while body < record.len() {
            let room = match limit {
                Some(limit) => limit.saturating_sub(good.saturating_add(body as u64)),
                None => u64::MAX,
            };
            if room == 0 {
                return Ok((good, true));
            }
            let take = (record.len() - body).min(usize::try_from(room).unwrap_or(usize::MAX));
            let read = reader.read(&mut record[body..body + take])?;
            if read == 0 {
                return Ok((good, true));
            }
            body += read;
        }
        let (key, value) = decode_filled_record(&record)?;
        good = advance_replay_offset(good, total)?;
        map.insert(key, value);
    }
}

fn wal_index_crc(wal_len: u64) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&WAL_INDEX_MAGIC);
    hasher.update(&wal_len.to_le_bytes());
    hasher.finalize()
}

fn wal_index_record_bytes(wal_len: u64) -> [u8; WAL_INDEX_RECORD_LEN] {
    let crc = wal_index_crc(wal_len);
    let mut record = [0u8; WAL_INDEX_RECORD_LEN];
    record[0..4].copy_from_slice(&WAL_INDEX_MAGIC);
    record[4..12].copy_from_slice(&wal_len.to_le_bytes());
    record[12..16].copy_from_slice(&crc.to_le_bytes());
    record
}

fn parse_wal_index_record(record: &[u8]) -> Option<u64> {
    if record.len() != WAL_INDEX_RECORD_LEN || record[0..4] != WAL_INDEX_MAGIC {
        return None;
    }
    let wal_len = u64::from_le_bytes(record[4..12].try_into().ok()?);
    let crc = u32::from_le_bytes(record[12..16].try_into().ok()?);
    (crc == wal_index_crc(wal_len)).then_some(wal_len)
}

/// Reads the committed WAL-length index and selects the longest CRC-valid,
/// monotonic length that still exists physically. A torn or stale tail is
/// removed; a corrupted record between valid records is fatal.
fn read_wal_index(path: &Path, actual_wal_len: u64, read_ceiling: u64) -> Result<(u64, usize)> {
    let mut file = File::open(path)?;
    let physical = file.metadata()?.len();
    if physical > read_ceiling {
        return Err(StateError::ResourceLimit(format!(
            "journal WAL index is {physical} bytes, above the {read_ceiling}-byte ceiling"
        )));
    }
    let reserve = buffer_len(physical, ADDRESSABLE_BYTES)?;
    let mut data = try_reserved_bytes(reserve, "read the journal WAL index")?;
    // `take` makes the ceiling structural: at most `read_ceiling` bytes can
    // reach the buffer, so a re-check after the read can never fire.
    (&mut file).take(read_ceiling).read_to_end(&mut data)?;
    let mut committed = 0u64;
    let mut valid_len = 0usize;
    let mut offset = 0usize;
    while offset < data.len() {
        let remaining = data.len() - offset;
        if remaining < WAL_INDEX_RECORD_LEN {
            break; // unflushed final append
        }
        let record = &data[offset..offset + WAL_INDEX_RECORD_LEN];
        let Some(wal_len) = parse_wal_index_record(record) else {
            if offset + WAL_INDEX_RECORD_LEN == data.len() {
                break; // fixed-size append may have left a full torn block
            }
            return Err(StateError::Corrupt(
                "journal WAL index contains a corrupt non-final record".into(),
            ));
        };
        if wal_len < committed {
            return Err(StateError::Corrupt(
                "journal WAL index length moved backwards".into(),
            ));
        }
        if wal_len > actual_wal_len {
            // The WAL lost physical bytes after this length was written.
            // Recover the last committed prefix rather than replaying garbage.
            break;
        }
        committed = wal_len;
        valid_len = offset + WAL_INDEX_RECORD_LEN;
        offset = valid_len;
    }
    Ok((committed, valid_len))
}

/// Makes both physical files agree with the acknowledged committed prefix.
///
/// `read_wal_index` already clamps an index length ahead of the physical WAL,
/// so the re-read below is defensive against the WAL metadata changing between
/// the two observations. It is a function rather than an inline branch so the
/// raced state is reachable by test instead of only by a filesystem race.
fn heal_wal_files(
    index_path: &Path,
    wal: &mut File,
    wal_index: &mut File,
    actual_wal_len: u64,
    committed_len: u64,
    valid_index_len: usize,
    read_ceiling: u64,
) -> Result<(u64, usize)> {
    if actual_wal_len > committed_len {
        // Physical bytes that no index record acknowledges are uncommitted.
        wal.set_len(committed_len)?;
        wal.sync_all()?;
        return Ok((committed_len, valid_index_len));
    }
    if actual_wal_len < committed_len {
        let (len, valid_len) = read_wal_index(index_path, actual_wal_len, read_ceiling)?;
        wal_index.set_len(valid_len as u64)?;
        wal_index.sync_all()?;
        wal.set_len(len)?;
        wal.sync_all()?;
        return Ok((len, valid_len));
    }
    Ok((committed_len, valid_index_len))
}

/// Maps a snapshot replay outcome onto the snapshot corruption class.
///
/// A snapshot is a whole-file fsync'd artifact and never a cut stream, so every
/// decode failure is reported as one class instead of leaking stream detail.
/// Non-corruption errors (resource limits, I/O) keep their own class.
fn snapshot_replay(outcome: Result<(u64, bool)>) -> Result<(u64, bool)> {
    match outcome {
        Ok(outcome) => Ok(outcome),
        Err(StateError::Corrupt(_)) => Err(StateError::Corrupt("snapshot cut or corrupt".into())),
        Err(other) => Err(other),
    }
}

/// Every byte below `committed_len` was acknowledged, so a replay that stops
/// short means the WAL lost committed bytes. Split out because the physical
/// length guard in the caller makes the condition unobservable through `open`.
fn check_committed_prefix(good: u64, committed_len: u64) -> Result<()> {
    if good == committed_len {
        return Ok(());
    }
    Err(StateError::Corrupt(
        "journal WAL is shorter than its committed length".into(),
    ))
}

impl JournalState {
    pub fn open(dir: &Path, config: JournalConfig) -> Result<Self> {
        // The `dir` argument is authoritative; config.dir is overridden so
        // callers cannot compact into a different directory by accident.
        let config = JournalConfig {
            dir: dir.to_path_buf(),
            ..config
        };
        std::fs::create_dir_all(dir)?;
        // Drop a stale snapshot.tmp from a compact that died mid-write; its
        // content is never a valid durability source and the next compact
        // recreates the file anyway.
        let _ = std::fs::remove_file(dir.join("state.snapshot.tmp"));
        let mut map = BTreeMap::new();
        Self::load_snapshot(&dir.join("state.snapshot"), &mut map)?;
        let wal_path = dir.join("state.wal");
        let mut wal = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&wal_path)?;
        let actual_wal_len = wal.metadata()?.len();
        let index_path = dir.join("state.wal.index");
        let index_exists = index_path.try_exists()?;
        // The committed-length index holds one fixed-size record per commit and
        // the WAL compacts at `compact_after_bytes`, so a legitimate index is
        // far below twice that threshold. Anything larger is refused instead of
        // read into memory.
        let index_read_ceiling = config
            .compact_after_bytes
            .saturating_mul(2)
            .max(WAL_INDEX_MIN_READ_CEILING);
        let (committed_len, valid_index_len) = if index_exists {
            let (len, valid_len) = read_wal_index(&index_path, actual_wal_len, index_read_ceiling)?;
            (len, valid_len)
        } else {
            // First open after the committed-length format was introduced:
            // preserve the legacy stream, then materialize its known-good
            // prefix so later opens can distinguish torn bytes from corrupt
            // length headers.
            let replayed = Self::replay_legacy_wal(&wal_path, &mut map)?;
            wal.set_len(replayed)?;
            wal.sync_all()?;
            (replayed, 0usize)
        };

        // The index is authoritative for the committed WAL prefix. Remove a
        // torn/stale index tail before future appends, then ignore physical
        // WAL bytes not acknowledged by that valid prefix.
        let mut wal_index = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&index_path)?;
        if wal_index.metadata()?.len() as usize != valid_index_len {
            wal_index.set_len(valid_index_len as u64)?;
            wal_index.sync_all()?;
        }
        // Every I/O failure inside the healer is proven on `heal_wal_files`
        // itself: from here it is only reachable through a real device error.
        let healed = heal_wal_files(
            &index_path,
            &mut wal,
            &mut wal_index,
            actual_wal_len,
            committed_len,
            valid_index_len,
            index_read_ceiling,
        );
        let (committed_len, mut valid_index_len) = healed?;
        if committed_len > 0 && valid_index_len == 0 {
            wal_index.seek(SeekFrom::End(0))?;
            wal_index.write_all(&wal_index_record_bytes(committed_len))?;
            wal_index.sync_all()?;
            valid_index_len = WAL_INDEX_RECORD_LEN;
        }
        if committed_len > 0 {
            Self::replay_committed_wal(&wal_path, committed_len, &mut map)?;
        }
        wal.seek(SeekFrom::End(0))?;
        wal_index.seek(SeekFrom::End(0))?;
        Ok(Self {
            inner: std::sync::Mutex::new(Inner {
                map,
                wal,
                wal_index,
                wal_len: committed_len,
                wal_index_len: valid_index_len,
            }),
            config,
        })
    }

    fn load_snapshot(path: &Path, map: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>) -> Result<()> {
        let Ok(file) = File::open(path) else {
            return Ok(()); // no snapshot yet
        };
        let mut reader = BufReader::with_capacity(WAL_STREAM_BUFFER_BYTES, file);
        let mut header = [0u8; 6];
        let mut filled = 0usize;
        while filled < header.len() {
            let read = reader.read(&mut header[filled..])?;
            if read == 0 {
                break;
            }
            filled += read;
        }
        if filled < header.len() {
            return Err(StateError::Corrupt("snapshot truncated header".into()));
        }
        if header[0..4] != SNAPSHOT_MAGIC {
            return Err(StateError::Corrupt("snapshot bad magic".into()));
        }
        let version = u16::from_le_bytes([header[4], header[5]]);
        if version != SNAPSHOT_FORMAT_VERSION {
            return Err(StateError::Corrupt(format!(
                "snapshot version {version} unsupported"
            )));
        }
        let (_, cut) = snapshot_replay(replay_stream(&mut reader, None, map))?;
        if cut {
            // A snapshot is a whole-file artifact produced by a fsync'd
            // rename; it is never a cut stream.
            return Err(StateError::Corrupt("snapshot cut or corrupt".into()));
        }
        Ok(())
    }

    /// Migration-only compatibility replay: old journals have no committed
    /// length, so a length overflow at the physical end remains ambiguous and
    /// is treated as a torn tail exactly as the original format did.
    fn replay_legacy_wal(path: &Path, map: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>) -> Result<u64> {
        let file = File::open(path)?;
        let mut reader = BufReader::with_capacity(WAL_STREAM_BUFFER_BYTES, file);
        let (good, _) = replay_stream(&mut reader, None, map)?;
        Ok(good)
    }

    /// Indexed replay. Every byte up to `committed_len` is a committed record,
    /// so an early cut is corruption—not permission to discard later records.
    fn replay_committed_wal(
        path: &Path,
        committed_len: u64,
        map: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    ) -> Result<()> {
        let file = File::open(path)?;
        if file.metadata()?.len() < committed_len {
            return Err(StateError::Corrupt(
                "journal WAL is shorter than its committed length".into(),
            ));
        }
        let mut reader = BufReader::with_capacity(WAL_STREAM_BUFFER_BYTES, file);
        let (good, cut) = replay_stream(&mut reader, Some(committed_len), map)?;
        if cut {
            return Err(StateError::Corrupt(
                "journal committed WAL has a cut record".into(),
            ));
        }
        check_committed_prefix(good, committed_len)
    }

    fn commit(&self, batch: &[(Vec<u8>, Option<Vec<u8>>)]) -> Result<()> {
        let mut guard = self.inner.lock().map_err(poison)?;
        // Reborrow once so the WAL and its index are disjoint fields of a
        // single `&mut Inner` instead of two `DerefMut` calls on the guard.
        let inner = &mut *guard;
        // Validate every record before touching either file so an oversized
        // batch fails without a partial append plus rollback.
        for (key, value) in batch {
            ensure_record_fits(record_len(key, value.as_deref()))?;
        }
        let previous_wal_len = inner.wal_len;
        let previous_index_len = inner.wal_index_len;
        let appended = batch
            .iter()
            .try_fold(0u64, |acc, (k, v)| {
                acc.checked_add(record_len(k, v.as_deref()))
            })
            .ok_or_else(|| StateError::Other("journal batch byte length overflow".into()))?;
        let new_wal_len = previous_wal_len
            .checked_add(appended)
            .ok_or_else(|| StateError::Other("journal WAL byte offset overflow".into()))?;
        let new_index_len = previous_index_len
            .checked_add(WAL_INDEX_RECORD_LEN)
            .ok_or_else(|| StateError::Other("journal WAL index length overflow".into()))?;
        if let Err(append_err) =
            append_committed_batch(&mut inner.wal, &mut inner.wal_index, batch, new_wal_len)
        {
            // Roll both physical files back to the last mutually acknowledged
            // prefix. Bytes appended after that point were never acknowledged.
            let rollback = rollback_files(
                &mut inner.wal,
                &mut inner.wal_index,
                previous_wal_len,
                previous_index_len as u64,
            );
            return Err(commit_failure(append_err, rollback));
        }
        // Both syncs are now the commit point. Update memory while the lock is
        // still held, then the in-memory and acknowledged disk views agree.
        for (key, value) in batch {
            inner.map.insert(key.clone(), value.clone());
        }
        inner.wal_len = new_wal_len;
        inner.wal_index_len = new_index_len;
        if inner.wal_len >= self.config.compact_after_bytes {
            Self::compact_locked(&mut *inner, &self.config.dir)?;
        }
        Ok(())
    }

    fn write_record_locked(w: &mut File, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        ensure_record_fits(record_len(key, value))?;
        let klen = u32::try_from(key.len())
            .map_err(|_| StateError::Other("key too large for journal record".into()))?;
        let vlen = match value {
            Some(v) => u32::try_from(v.len())
                .map_err(|_| StateError::Other("value too large for journal record".into()))?,
            None => DELETE_SENTINEL,
        };
        let declared = record_len(key, value);
        let reserve = buffer_len(declared, ADDRESSABLE_BYTES)?;
        let mut record = try_reserved_bytes(reserve, "write a journal record")?;
        record.extend_from_slice(&klen.to_le_bytes());
        record.extend_from_slice(&vlen.to_le_bytes());
        let crc = record_crc(klen, vlen, key, value);
        record.extend_from_slice(&crc.to_le_bytes());
        record.extend_from_slice(key);
        if let Some(v) = value {
            record.extend_from_slice(v);
        }
        w.write_all(&record)?;
        Ok(())
    }

    /// Caller must hold the inner lock.
    fn compact_locked(inner: &mut Inner, dir: &Path) -> Result<()> {
        let snapshot_path = dir.join("state.snapshot");
        let tmp_path = dir.join("state.snapshot.tmp");
        {
            let mut tmp = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp_path)?;
            tmp.write_all(&SNAPSHOT_MAGIC)?;
            tmp.write_all(&SNAPSHOT_FORMAT_VERSION.to_le_bytes())?;
            for (key, value) in inner.map.iter() {
                if let Some(v) = value {
                    Self::write_record_locked(&mut tmp, key, Some(v))?;
                }
            }
            tmp.sync_all()?;
        }
        std::fs::rename(&tmp_path, &snapshot_path)?;
        #[cfg(unix)]
        {
            let dfd = File::open(dir)?;
            dfd.sync_all()?;
        }
        // Index first: if the process dies before WAL truncation, the next
        // open sees an empty committed prefix and discards WAL bytes already
        // represented by the durable snapshot. The reverse order could leave
        // a zero-length WAL paired with stale index entries claiming data.
        inner.wal_index.set_len(0)?;
        inner.wal_index.sync_all()?;
        inner.wal.set_len(0)?;
        inner.wal.sync_all()?;
        inner.wal.seek(SeekFrom::End(0))?;
        inner.wal_index.seek(SeekFrom::End(0))?;
        inner.wal_len = 0;
        inner.wal_index_len = 0;
        Ok(())
    }

    pub fn compact_now(&self) -> Result<()> {
        let mut inner = self.inner.lock().map_err(poison)?;
        Self::compact_locked(&mut inner, &self.config.dir)?;
        Ok(())
    }

    /// For tests/bench: current WAL growth since last compaction.
    pub fn wal_bytes_since_compact(&self) -> Result<u64> {
        let inner = self.inner.lock().map_err(poison)?;
        Ok(inner.wal_len)
    }
}

fn poison<T>(err: std::sync::PoisonError<T>) -> StateError {
    StateError::Other(format!("journal lock poisoned: {err}"))
}

fn write_record(w: &mut File, key: &[u8], value: Option<&[u8]>) -> Result<()> {
    JournalState::write_record_locked(w, key, value)
}

/// Appends a batch and acknowledges it: record bytes, WAL sync, committed-length
/// record, index sync. The order is the commit protocol; the caller owns
/// rollback for any failure.
fn append_committed_batch(
    wal: &mut File,
    wal_index: &mut File,
    batch: &[(Vec<u8>, Option<Vec<u8>>)],
    new_wal_len: u64,
) -> Result<()> {
    for (key, value) in batch {
        write_record(wal, key, value.as_deref())?;
    }
    wal.sync_all()?;
    wal_index.write_all(&wal_index_record_bytes(new_wal_len))?;
    wal_index.sync_all()?;
    Ok(())
}

/// Drops every byte appended after the last mutually acknowledged prefix and
/// leaves both cursors at the end of the surviving data.
fn rollback_files(
    wal: &mut File,
    wal_index: &mut File,
    prev_wal_len: u64,
    prev_index_len: u64,
) -> Result<()> {
    wal.set_len(prev_wal_len)?;
    wal.sync_all()?;
    wal.seek(SeekFrom::End(0))?;
    wal_index.set_len(prev_index_len)?;
    wal_index.sync_all()?;
    wal_index.seek(SeekFrom::End(0))?;
    Ok(())
}

/// Reports a failed commit. A rollback that itself fails is the more urgent
/// fault: the files are then in an unknown state, so its error is what the
/// caller must see.
fn commit_failure(append_err: StateError, rollback: Result<()>) -> StateError {
    match rollback {
        Ok(()) => append_err,
        Err(rollback_err) => rollback_err,
    }
}

impl EngineStateStore for JournalState {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let inner = self.inner.lock().map_err(poison)?;
        match inner.map.get(key) {
            Some(Some(v)) => Ok(Some(v.clone())),
            Some(None) | None => Ok(None),
        }
    }

    fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        let owned: Vec<(Vec<u8>, Option<Vec<u8>>)> = batch
            .iter()
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect();
        self.commit(&owned)
    }

    fn remove_batch(&self, keys: &[Vec<u8>]) -> Result<()> {
        let tombstones: Vec<(Vec<u8>, Option<Vec<u8>>)> =
            keys.iter().map(|k| (k.clone(), None)).collect();
        self.commit(&tombstones)
    }

    fn scan_range(
        &self,
        start: &[u8],
        end: &[u8],
        max_items: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        if start >= end || max_items == 0 {
            return Ok(Vec::new());
        }
        let inner = self.inner.lock().map_err(poison)?;
        let mut out = Vec::with_capacity(max_items.min(1024));
        for (key, value) in inner.map.range(start.to_vec()..end.to_vec()) {
            if let Some(v) = value {
                out.push((key.clone(), v.clone()));
                if out.len() == max_items {
                    break;
                }
            }
        }
        Ok(out)
    }

    fn entry_count(&self) -> Result<u64> {
        let inner = self.inner.lock().map_err(poison)?;
        Ok(inner.map.values().filter(|v| v.is_some()).count() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_rejects_bad_crc() {
        let mut buf = Vec::new();
        // hand-build one record then flip a payload byte
        write_record_for_test(&mut buf, b"key", Some(b"value"));
        let last = buf.len() - 1;
        buf[last] ^= 0xFF;
        assert!(matches!(
            decode_record(&buf),
            DecodeOutcome::Corrupt("journal record crc mismatch")
        ));
    }

    fn write_record_for_test(buf: &mut Vec<u8>, key: &[u8], value: Option<&[u8]>) {
        let klen = key.len() as u32;
        let vlen = value.map_or(DELETE_SENTINEL, |v| v.len() as u32);
        let crc = record_crc(klen, vlen, key, value);
        buf.extend_from_slice(&klen.to_le_bytes());
        buf.extend_from_slice(&vlen.to_le_bytes());
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(key);
        if let Some(v) = value {
            buf.extend_from_slice(v);
        }
    }

    #[test]
    fn decode_cut_tail_variants() {
        let mut buf = Vec::new();
        write_record_for_test(&mut buf, b"key", Some(b"value"));
        // completely empty
        assert!(matches!(decode_record(&[]), DecodeOutcome::CutTail));
        // half header
        assert!(matches!(decode_record(&buf[..6]), DecodeOutcome::CutTail));
        // header complete, key cut
        assert!(matches!(decode_record(&buf[..13]), DecodeOutcome::CutTail));
        // clean full record decodes
        assert!(matches!(
            decode_record(&buf),
            DecodeOutcome::Record(_, Some(_))
        ));
        // deleted marker roundtrip
        let mut del = Vec::new();
        write_record_for_test(&mut del, b"k", None);
        assert!(matches!(
            decode_record(&del),
            DecodeOutcome::Record(_, None)
        ));
    }

    #[test]
    fn empty_value_is_not_a_delete() {
        let mut buf = Vec::new();
        write_record_for_test(&mut buf, b"k", Some(&[]));
        match decode_record(&buf) {
            DecodeOutcome::Record(_, Some(v)) => assert!(v.is_empty()),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn decode_outcome_debug_names_are_stable() {
        assert_eq!(
            format!(
                "{:?}",
                DecodeOutcome::Record(vec![1, 2, 3], Some(vec![4, 5, 6, 7]))
            ),
            "Record { key_len: 3, value_len: 4 }"
        );
        assert_eq!(format!("{:?}", DecodeOutcome::CutTail), "CutTail");
        assert_eq!(
            format!("{:?}", DecodeOutcome::Corrupt("bad crc")),
            "Corrupt(bad crc)"
        );
    }

    #[test]
    fn journal_config_default_is_bounded() {
        let config = JournalConfig::default();
        assert_eq!(config.dir, PathBuf::from("engine-state"));
        assert_eq!(config.compact_after_bytes, 64 * 1024 * 1024);
    }

    #[test]
    fn journal_lock_poison_is_reported_instead_of_panicking() {
        let dir = tmp_case("lock-poison");
        let store =
            std::sync::Arc::new(JournalState::open(&dir, JournalConfig::default()).unwrap());
        let old_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let poisoner = {
            let store = std::sync::Arc::clone(&store);
            std::thread::spawn(move || {
                let _inner = store.inner.lock().unwrap();
                panic!("journal poison");
            })
        };
        let joined = poisoner.join();
        std::panic::set_hook(old_hook);
        assert!(joined.is_err());

        match store.get(b"missing") {
            Err(StateError::Other(message)) => assert!(message.contains("poisoned")),
            other => panic!("expected poisoned lock error, got {other:?}"),
        }
    }

    #[test]
    fn read_wal_index_heals_partial_final_record() {
        let dir = tmp_case("index-partial");
        let path = dir.join("state.wal.index");
        let mut bytes = wal_index_bytes(&[44, 88]);
        bytes.extend_from_slice(&wal_index_record_bytes(132)[..8]);
        std::fs::write(&path, bytes).unwrap();

        assert_eq!(
            read_wal_index(&path, 88, WAL_INDEX_MIN_READ_CEILING).unwrap(),
            (88, 32)
        );
    }

    #[test]
    fn read_wal_index_heals_full_torn_final_record() {
        let dir = tmp_case("index-torn-final");
        let path = dir.join("state.wal.index");
        let mut bytes = wal_index_bytes(&[44, 88]);
        bytes.extend_from_slice(&[0u8; WAL_INDEX_RECORD_LEN]);
        std::fs::write(&path, bytes).unwrap();

        assert_eq!(
            read_wal_index(&path, 88, WAL_INDEX_MIN_READ_CEILING).unwrap(),
            (88, 32)
        );
    }

    #[test]
    fn read_wal_index_rejects_length_moving_backwards() {
        let dir = tmp_case("index-backwards");
        let path = dir.join("state.wal.index");
        std::fs::write(&path, wal_index_bytes(&[88, 44])).unwrap();

        match read_wal_index(&path, 88, WAL_INDEX_MIN_READ_CEILING) {
            Err(StateError::Corrupt(message)) => assert!(message.contains("backwards")),
            other => panic!("expected backwards index error, got {other:?}"),
        }
    }

    #[test]
    fn read_wal_index_ignores_committed_length_ahead_of_physical_wal() {
        let dir = tmp_case("index-ahead");
        let path = dir.join("state.wal.index");
        std::fs::write(&path, wal_index_bytes(&[44, 88, 132])).unwrap();

        assert_eq!(
            read_wal_index(&path, 88, WAL_INDEX_MIN_READ_CEILING).unwrap(),
            (88, 32)
        );
    }

    #[test]
    fn replay_legacy_wal_returns_valid_prefix_and_rejects_corruption() {
        let dir = tmp_case("legacy-replay");
        let path = dir.join("state.wal");
        let mut bytes = wal_bytes(&[("one", Some(b"1")), ("two", None)]);
        let good_len = bytes.len();
        bytes.extend_from_slice(b"partial");
        std::fs::write(&path, &bytes).unwrap();
        let mut map = BTreeMap::new();
        assert_eq!(
            JournalState::replay_legacy_wal(&path, &mut map).unwrap(),
            good_len as u64
        );
        assert_eq!(
            map.get(b"one".as_slice()).unwrap().as_deref(),
            Some(&b"1"[..])
        );
        assert!(map.get(b"two".as_slice()).unwrap().is_none());

        bytes.truncate(good_len);
        bytes[RECORD_HEADER_LEN] ^= 0xFF;
        std::fs::write(&path, &bytes).unwrap();
        let mut map = BTreeMap::new();
        match JournalState::replay_legacy_wal(&path, &mut map) {
            Err(StateError::Corrupt(reason)) => assert!(reason.contains("crc")),
            other => panic!("expected legacy corruption, got {other:?}"),
        }
    }

    #[test]
    fn replay_committed_wal_rejects_short_physical_wal() {
        let dir = tmp_case("committed-short");
        let path = dir.join("state.wal");
        let bytes = wal_bytes(&[("one", Some(b"1")), ("two", None)]);
        std::fs::write(&path, &bytes).unwrap();

        match JournalState::replay_committed_wal(
            &path,
            bytes.len() as u64 + 44,
            &mut BTreeMap::new(),
        ) {
            Err(StateError::Corrupt(reason)) => assert!(reason.contains("shorter")),
            other => panic!("expected short WAL error, got {other:?}"),
        }
    }

    #[test]
    fn replay_committed_wal_rejects_cut_inside_committed_length() {
        let dir = tmp_case("committed-cut");
        let path = dir.join("state.wal");
        let mut bytes = Vec::new();
        write_record_for_test(&mut bytes, b"one", Some(b"1"));
        write_record_for_test_with_claims(&mut bytes, 3, Some(100));
        bytes.extend_from_slice(&[0u8; 200]);
        bytes.truncate(88);
        std::fs::write(&path, &bytes).unwrap();

        match JournalState::replay_committed_wal(&path, 88, &mut BTreeMap::new()) {
            Err(StateError::Corrupt(reason)) => assert!(reason.contains("cut")),
            other => panic!("expected committed cut error, got {other:?}"),
        }
    }

    #[test]
    fn replay_committed_wal_rejects_corrupt_committed_record() {
        let dir = tmp_case("committed-corrupt");
        let path = dir.join("state.wal");
        let mut bytes = wal_bytes(&[("one", Some(b"1")), ("two", None)]);
        bytes[RECORD_HEADER_LEN + b"one".len()] ^= 0xFF;
        let committed_len = bytes.len() as u64;
        std::fs::write(&path, &bytes).unwrap();

        match JournalState::replay_committed_wal(&path, committed_len, &mut BTreeMap::new()) {
            Err(StateError::Corrupt(reason)) => assert!(reason.contains("crc")),
            other => panic!("expected committed corruption, got {other:?}"),
        }
    }

    #[test]
    fn load_snapshot_reads_live_and_deleted_rows() {
        let dir = tmp_case("snapshot-read");
        let path = dir.join("state.snapshot");
        std::fs::write(
            &path,
            snapshot_bytes(&[("live", Some(b"2")), ("gone", None)]),
        )
        .unwrap();
        let mut map = BTreeMap::new();
        JournalState::load_snapshot(&path, &mut map).unwrap();

        assert_eq!(
            map.get(b"live".as_slice()).unwrap().as_deref(),
            Some(&b"2"[..])
        );
        assert!(map.contains_key(b"gone".as_slice()));
        assert!(map.get(b"gone".as_slice()).unwrap().is_none());
    }

    #[test]
    fn load_snapshot_rejects_truncated_header() {
        let dir = tmp_case("snapshot-short");
        let path = dir.join("state.snapshot");
        std::fs::write(&path, b"PSE").unwrap();
        assert_snapshot_rejected(&path, "truncated");
    }

    #[test]
    fn load_snapshot_rejects_bad_magic() {
        let dir = tmp_case("snapshot-magic");
        let path = dir.join("state.snapshot");
        std::fs::write(&path, [b'X', b'X', b'X', b'X', 1, 0]).unwrap();
        assert_snapshot_rejected(&path, "bad magic");
    }

    #[test]
    fn load_snapshot_rejects_unsupported_version() {
        let dir = tmp_case("snapshot-version");
        let path = dir.join("state.snapshot");
        std::fs::write(&path, [b'P', b'S', b'E', b'S', 2, 0]).unwrap();
        assert_snapshot_rejected(&path, "version 2 unsupported");
    }

    #[test]
    fn load_snapshot_rejects_cut_or_corrupt_record() {
        let dir = tmp_case("snapshot-cut");
        let path = dir.join("state.snapshot");
        let mut cut = snapshot_bytes(&[("one", Some(b"1"))]);
        cut.extend_from_slice(b"junk");
        std::fs::write(&path, &cut).unwrap();
        assert_snapshot_rejected(&path, "cut or corrupt");

        let mut corrupt = snapshot_bytes(&[("one", Some(b"1"))]);
        corrupt[RECORD_HEADER_LEN + 2] ^= 0xFF;
        std::fs::write(&path, &corrupt).unwrap();
        assert_snapshot_rejected(&path, "cut or corrupt");
    }

    #[test]
    fn open_removes_stale_snapshot_tmp() {
        let dir = tmp_case("stale-snapshot-tmp");
        let stale = dir.join("state.snapshot.tmp");
        std::fs::write(&stale, b"stale").unwrap();

        JournalState::open(&dir, JournalConfig::default()).unwrap();

        assert!(!stale.exists());
    }

    #[test]
    fn open_rejects_corrupt_snapshot_artifacts() {
        for (case, bytes) in [
            ("short", b"PSE".to_vec()),
            ("magic", vec![b'X', b'X', b'X', b'X', 1, 0]),
            ("version", vec![b'P', b'S', b'E', b'S', 2, 0]),
            ("cut", {
                let mut bytes = snapshot_bytes(&[("one", Some(b"1"))]);
                bytes.extend_from_slice(b"junk");
                bytes
            }),
            ("crc", {
                let mut bytes = snapshot_bytes(&[("one", Some(b"1"))]);
                bytes[RECORD_HEADER_LEN + 2] ^= 0xFF;
                bytes
            }),
        ] {
            let dir = tmp_case(&format!("open-snapshot-{case}"));
            std::fs::write(dir.join("state.snapshot"), bytes).unwrap();

            match JournalState::open(&dir, JournalConfig::default()) {
                Ok(store) => panic!(
                    "corrupt snapshot {case} accepted: {}",
                    store.entry_count().unwrap()
                ),
                Err(StateError::Corrupt(message)) => assert!(!message.is_empty()),
                Err(err) => panic!("expected corrupt snapshot for {case}, got {err:?}"),
            }
        }
    }

    #[test]
    fn open_heals_torn_final_index_records() {
        let torn = tmp_case("open-index-partial");
        std::fs::write(
            torn.join("state.wal"),
            wal_bytes(&[("one", Some(b"1")), ("two", Some(b"2"))]),
        )
        .unwrap();
        let mut partial = wal_index_bytes(&[16, 32]);
        partial.extend_from_slice(&wal_index_record_bytes(48)[..8]);
        std::fs::write(torn.join("state.wal.index"), partial).unwrap();
        let healed = JournalState::open(&torn, JournalConfig::default()).unwrap();
        assert_eq!(healed.entry_count().unwrap(), 2);
        assert_eq!(std::fs::metadata(torn.join("state.wal")).unwrap().len(), 32);
        assert_eq!(
            std::fs::metadata(torn.join("state.wal.index"))
                .unwrap()
                .len(),
            32
        );

        let final_block = tmp_case("open-index-final");
        std::fs::write(
            final_block.join("state.wal"),
            wal_bytes(&[("one", Some(b"1")), ("two", Some(b"2"))]),
        )
        .unwrap();
        let mut torn_final = wal_index_bytes(&[16, 32]);
        torn_final.extend_from_slice(&[0u8; WAL_INDEX_RECORD_LEN]);
        std::fs::write(final_block.join("state.wal.index"), torn_final).unwrap();
        let healed = JournalState::open(&final_block, JournalConfig::default()).unwrap();
        assert_eq!(healed.entry_count().unwrap(), 2);
        assert_eq!(
            std::fs::metadata(final_block.join("state.wal.index"))
                .unwrap()
                .len(),
            32
        );
    }

    #[test]
    fn open_clamps_index_length_ahead_of_wal() {
        let dir = tmp_case("open-index-ahead");
        std::fs::write(
            dir.join("state.wal"),
            wal_bytes(&[("one", Some(b"1")), ("two", Some(b"2"))]),
        )
        .unwrap();
        std::fs::write(dir.join("state.wal.index"), wal_index_bytes(&[16, 32, 48])).unwrap();

        let store = JournalState::open(&dir, JournalConfig::default()).unwrap();
        assert_eq!(store.entry_count().unwrap(), 2);
        assert_eq!(std::fs::metadata(dir.join("state.wal")).unwrap().len(), 32);
        assert_eq!(
            std::fs::metadata(dir.join("state.wal.index"))
                .unwrap()
                .len(),
            32
        );

        store.put_batch(&[(b"three".to_vec(), vec![3u8])]).unwrap();
        drop(store);
        let reopened = JournalState::open(&dir, JournalConfig::default()).unwrap();
        assert_eq!(reopened.entry_count().unwrap(), 3);
        assert_eq!(std::fs::metadata(dir.join("state.wal")).unwrap().len(), 50);
    }

    #[test]
    fn open_rejects_committed_index_length_regression() {
        let dir = tmp_case("open-index-backwards");
        std::fs::write(
            dir.join("state.wal"),
            wal_bytes(&[("one", Some(b"1")), ("two", Some(b"2"))]),
        )
        .unwrap();
        std::fs::write(dir.join("state.wal.index"), wal_index_bytes(&[16, 32, 16])).unwrap();

        match JournalState::open(&dir, JournalConfig::default()) {
            Ok(store) => panic!(
                "regressed WAL index accepted: {}",
                store.entry_count().unwrap()
            ),
            Err(StateError::Corrupt(message)) => assert!(message.contains("backwards")),
            Err(err) => panic!("expected corrupt WAL index, got {err:?}"),
        }
    }

    fn tmp_case(name: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let id = format!(
            "{name}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-engine-state")
            .join("unit")
            .join(id);
        std::fs::create_dir_all(&dir).expect("create _tmp run dir");
        dir
    }

    fn wal_bytes(records: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (key, value) in records {
            write_record_for_test(&mut bytes, key.as_bytes(), *value);
        }
        bytes
    }

    fn write_record_for_test_with_claims(buf: &mut Vec<u8>, klen: u32, vlen: Option<u32>) {
        let vlen = vlen.unwrap_or(DELETE_SENTINEL);
        buf.extend_from_slice(&klen.to_le_bytes());
        buf.extend_from_slice(&vlen.to_le_bytes());
        buf.extend_from_slice(&[0u8; 4]);
    }

    fn snapshot_bytes(records: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
        let mut bytes = SNAPSHOT_MAGIC.to_vec();
        bytes.extend_from_slice(&SNAPSHOT_FORMAT_VERSION.to_le_bytes());
        bytes.extend_from_slice(&wal_bytes(records));
        bytes
    }

    fn wal_index_bytes(lengths: &[u64]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for len in lengths {
            bytes.extend_from_slice(&wal_index_record_bytes(*len));
        }
        bytes
    }

    fn assert_snapshot_rejected(path: &Path, expected: &str) {
        match JournalState::load_snapshot(path, &mut BTreeMap::new()) {
            Err(StateError::Corrupt(message)) => assert!(message.contains(expected)),
            other => panic!("expected snapshot corruption {expected}, got {other:?}"),
        }
    }

    #[test]
    fn try_reserved_and_zeroed_bytes_cover_empty_and_allocation_failure() {
        let empty = try_reserved_bytes(0, "test reservation").unwrap();
        assert!(empty.is_empty());
        let small = try_zeroed_bytes(7, "test reservation").unwrap();
        assert_eq!(small.len(), 7);
        assert!(small.iter().all(|b| *b == 0));

        // `usize::MAX` is refused by the capacity check before any mapping is
        // attempted, so this proves the real allocation-failure path without
        // asking the allocator for anything.
        match try_reserved_bytes(usize::MAX, "test reservation") {
            Err(StateError::ResourceLimit(message)) => {
                assert!(message.contains("cannot reserve"));
                assert!(message.contains("test reservation"));
            }
            other => panic!("expected a reservation failure, got {other:?}"),
        }
        match try_zeroed_bytes(usize::MAX, "test reservation") {
            Err(StateError::ResourceLimit(message)) => assert!(message.contains("cannot reserve")),
            other => panic!("expected a zeroed reservation failure, got {other:?}"),
        }
    }

    #[test]
    fn buffer_len_accepts_the_addressable_boundary_and_refuses_above() {
        assert_eq!(buffer_len(0, 0).unwrap(), 0);
        assert_eq!(buffer_len(4096, 4096).unwrap(), 4096);
        match buffer_len(4097, 4096) {
            Err(StateError::ResourceLimit(message)) => {
                assert!(message.contains("addressable"));
                assert!(message.contains("4097"));
                assert!(message.contains("4096"));
            }
            other => panic!("expected an addressable limit, got {other:?}"),
        }
        assert_eq!(
            buffer_len(MAX_RECORD_BYTES, ADDRESSABLE_BYTES).unwrap(),
            usize::try_from(MAX_RECORD_BYTES).unwrap()
        );
    }

    #[test]
    fn decode_rejects_a_value_cut_after_a_complete_key() {
        let mut buf = Vec::new();
        write_record_for_test_with_claims(&mut buf, 2, Some(9));
        buf.extend_from_slice(b"keyy");
        assert!(matches!(decode_record(&buf), DecodeOutcome::CutTail));
    }

    #[test]
    fn replay_stream_reports_cut_when_a_declared_body_hits_eof() {
        let mut bytes = Vec::new();
        write_record_for_test_with_claims(&mut bytes, 8, Some(8));
        let mut map = BTreeMap::new();
        let mut reader: &[u8] = bytes.as_slice();
        let (good, cut) = replay_stream(&mut reader, None, &mut map).unwrap();
        assert_eq!(good, 0);
        assert!(cut, "a header whose body cannot be read is a torn tail");
        assert!(map.is_empty());
    }

    #[test]
    fn decode_filled_record_accepts_a_complete_put_and_delete() {
        let mut put = Vec::new();
        write_record_for_test(&mut put, b"k", Some(b"v"));
        assert_eq!(
            decode_filled_record(&put).unwrap(),
            (b"k".to_vec(), Some(b"v".to_vec()))
        );

        let mut delete = Vec::new();
        write_record_for_test(&mut delete, b"d", None);
        assert_eq!(
            decode_filled_record(&delete).unwrap(),
            (b"d".to_vec(), None)
        );
    }

    #[test]
    fn decode_filled_record_classifies_a_buffer_shorter_than_its_header() {
        // Only the header is present, so the declared key cannot be satisfied.
        // The defensive classification is corruption, never a silent cut.
        let mut header = Vec::new();
        header.extend_from_slice(&4u32.to_le_bytes());
        header.extend_from_slice(&4u32.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        match decode_filled_record(&header) {
            Err(StateError::Corrupt(message)) => assert!(message.contains("replay buffer")),
            other => panic!("expected corruption, got {other:?}"),
        }
    }

    #[test]
    fn decode_filled_record_propagates_a_crc_mismatch() {
        let mut bytes = Vec::new();
        write_record_for_test(&mut bytes, b"k", Some(b"v"));
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        match decode_filled_record(&bytes) {
            Err(StateError::Corrupt(message)) => assert!(message.contains("crc")),
            other => panic!("expected a crc failure, got {other:?}"),
        }
    }

    #[test]
    fn advance_replay_offset_adds_and_detects_overflow() {
        assert_eq!(advance_replay_offset(0, 0).unwrap(), 0);
        assert_eq!(advance_replay_offset(5, 7).unwrap(), 12);
        assert_eq!(advance_replay_offset(u64::MAX - 1, 1).unwrap(), u64::MAX);
        match advance_replay_offset(u64::MAX, 1) {
            Err(StateError::Other(message)) => assert!(message.contains("offset overflow")),
            other => panic!("expected an offset overflow, got {other:?}"),
        }
    }

    #[test]
    fn check_committed_prefix_accepts_equal_and_rejects_short() {
        assert!(check_committed_prefix(48, 48).is_ok());
        match check_committed_prefix(32, 48) {
            Err(StateError::Corrupt(message)) => assert!(message.contains("shorter")),
            other => panic!("expected a short committed prefix, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_replay_classifies_corruption_and_preserves_other_errors() {
        assert_eq!(snapshot_replay(Ok((16, false))).unwrap(), (16, false));
        match snapshot_replay(Err(StateError::ResourceLimit("too big".into()))) {
            Err(StateError::ResourceLimit(message)) => assert_eq!(message, "too big"),
            other => panic!("expected the resource limit to survive, got {other:?}"),
        }
        match snapshot_replay(Err(StateError::Corrupt("stream detail".into()))) {
            Err(StateError::Corrupt(message)) => assert_eq!(message, "snapshot cut or corrupt"),
            other => panic!("expected snapshot corruption, got {other:?}"),
        }
    }

    fn rw_pair(dir: &Path) -> (File, File) {
        (
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(dir.join("state.wal"))
                .unwrap(),
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(dir.join("state.wal.index"))
                .unwrap(),
        )
    }

    #[test]
    fn heal_wal_files_leaves_matching_files_untouched() {
        let dir = tmp_case("heal-matching");
        std::fs::write(dir.join("state.wal"), wal_bytes(&[("one", Some(b"1"))])).unwrap();
        std::fs::write(dir.join("state.wal.index"), wal_index_bytes(&[16])).unwrap();
        let (mut wal, mut index) = rw_pair(&dir);

        let healed = heal_wal_files(
            &dir.join("state.wal.index"),
            &mut wal,
            &mut index,
            16,
            16,
            16,
            WAL_INDEX_MIN_READ_CEILING,
        )
        .unwrap();

        assert_eq!(healed, (16, 16));
        assert_eq!(wal.metadata().unwrap().len(), 16);
        assert_eq!(index.metadata().unwrap().len(), 16);
    }

    #[test]
    fn heal_wal_files_truncates_wal_bytes_nobody_acknowledged() {
        let dir = tmp_case("heal-ahead");
        std::fs::write(
            dir.join("state.wal"),
            wal_bytes(&[("one", Some(b"1")), ("two", Some(b"2"))]),
        )
        .unwrap();
        std::fs::write(dir.join("state.wal.index"), wal_index_bytes(&[16])).unwrap();
        let (mut wal, mut index) = rw_pair(&dir);

        let healed = heal_wal_files(
            &dir.join("state.wal.index"),
            &mut wal,
            &mut index,
            32,
            16,
            16,
            WAL_INDEX_MIN_READ_CEILING,
        )
        .unwrap();

        assert_eq!(healed, (16, 16));
        assert_eq!(wal.metadata().unwrap().len(), 16);
        assert_eq!(index.metadata().unwrap().len(), 16);
    }

    #[test]
    fn heal_wal_files_re_reads_when_the_wal_lost_bytes() {
        // The raced state `open` cannot produce deterministically: the index
        // still claims 32 acknowledged bytes while only 8 physically remain.
        // The committed prefix must collapse to what the WAL can still prove.
        let dir = tmp_case("heal-behind");
        std::fs::write(dir.join("state.wal"), [0u8; 8]).unwrap();
        std::fs::write(dir.join("state.wal.index"), wal_index_bytes(&[16, 32])).unwrap();
        let (mut wal, mut index) = rw_pair(&dir);

        let healed = heal_wal_files(
            &dir.join("state.wal.index"),
            &mut wal,
            &mut index,
            8,
            32,
            32,
            WAL_INDEX_MIN_READ_CEILING,
        )
        .unwrap();

        assert_eq!(healed, (0, 0));
        assert_eq!(wal.metadata().unwrap().len(), 0);
        assert_eq!(index.metadata().unwrap().len(), 0);
    }

    #[test]
    fn heal_wal_files_reports_a_wal_that_refuses_truncation() {
        let dir = tmp_case("heal-refuses-truncate");
        std::fs::write(dir.join("state.wal"), [0u8; 32]).unwrap();
        std::fs::write(dir.join("state.wal.index"), wal_index_bytes(&[16])).unwrap();
        let mut index = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("state.wal.index"))
            .unwrap();
        // A read-only handle proves the truncation I/O failure is surfaced
        // instead of swallowed. `open` reaches it only through a device error.
        let mut wal = File::open(dir.join("state.wal")).unwrap();

        match heal_wal_files(
            &dir.join("state.wal.index"),
            &mut wal,
            &mut index,
            32,
            16,
            16,
            WAL_INDEX_MIN_READ_CEILING,
        ) {
            Err(StateError::Io(_)) => {}
            other => panic!("expected the truncation to fail, got {other:?}"),
        }
    }

    #[test]
    fn rollback_files_restores_both_lengths_and_leaves_cursors_at_the_end() {
        let dir = tmp_case("rollback");
        let mut wal = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(dir.join("state.wal"))
            .unwrap();
        let mut index = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(dir.join("state.wal.index"))
            .unwrap();
        wal.write_all(&[7u8; 32]).unwrap();
        index.write_all(&wal_index_bytes(&[16, 32])).unwrap();

        rollback_files(&mut wal, &mut index, 16, 16).unwrap();

        assert_eq!(wal.metadata().unwrap().len(), 16);
        assert_eq!(index.metadata().unwrap().len(), 16);
        assert_eq!(wal.stream_position().unwrap(), 16);
        assert_eq!(index.stream_position().unwrap(), 16);
        assert_eq!(
            std::fs::read(dir.join("state.wal.index")).unwrap(),
            wal_index_bytes(&[16]),
            "only the acknowledged committed-length record may survive"
        );
    }

    #[test]
    fn commit_failure_prefers_the_rollback_error_over_the_append_error() {
        assert!(matches!(
            commit_failure(StateError::Other("append failed".into()), Ok(())),
            StateError::Other(message) if message == "append failed"
        ));
        let rollback_failed = Err(StateError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "rollback failed",
        )));
        match commit_failure(StateError::Other("append failed".into()), rollback_failed) {
            StateError::Io(err) => assert!(err.to_string().contains("rollback failed")),
            other => panic!("expected the rollback error, got {other:?}"),
        }
    }

    #[test]
    fn commit_rolls_the_wal_back_when_the_index_refuses_to_acknowledge() {
        let dir = tmp_case("commit-index-failure");
        let store = JournalState::open(&dir, JournalConfig::default()).unwrap();
        store
            .put_batch(&[(b"one".to_vec(), vec![1u8])])
            .expect("first commit");
        let wal_len = std::fs::metadata(dir.join("state.wal")).unwrap().len();
        let index_len = std::fs::metadata(dir.join("state.wal.index"))
            .unwrap()
            .len();

        // A committed-length index that refuses writes stands in for a device
        // that accepts the record bytes and then cannot acknowledge them.
        {
            let mut inner = store.inner.lock().unwrap();
            inner.wal_index = OpenOptions::new()
                .read(true)
                .open(dir.join("state.wal.index"))
                .expect("reopen index read-only");
        }

        assert!(
            store.put_batch(&[(b"two".to_vec(), vec![2u8])]).is_err(),
            "a commit that was never acknowledged must not report success"
        );
        assert_eq!(
            std::fs::metadata(dir.join("state.wal")).unwrap().len(),
            wal_len,
            "unacknowledged record bytes must not survive the failed commit"
        );
        assert_eq!(
            std::fs::metadata(dir.join("state.wal.index"))
                .unwrap()
                .len(),
            index_len
        );
        assert!(
            store.get(b"two").unwrap().is_none(),
            "memory must not diverge from the acknowledged disk state"
        );
    }

    #[test]
    fn compaction_snapshots_live_rows_and_drops_tombstones() {
        let dir = tmp_case("compact-tombstone");
        let store = JournalState::open(&dir, JournalConfig::default()).unwrap();
        store
            .put_batch(&[(b"live".to_vec(), vec![1u8]), (b"gone".to_vec(), vec![2u8])])
            .unwrap();
        store.remove_batch(&[b"gone".to_vec()]).unwrap();
        assert!(store.wal_bytes_since_compact().unwrap() > 0);

        store.compact_now().unwrap();

        assert_eq!(store.wal_bytes_since_compact().unwrap(), 0);
        assert_eq!(std::fs::metadata(dir.join("state.wal")).unwrap().len(), 0);
        assert_eq!(
            std::fs::metadata(dir.join("state.wal.index"))
                .unwrap()
                .len(),
            0
        );
        drop(store);

        let reopened = JournalState::open(&dir, JournalConfig::default()).unwrap();
        assert_eq!(reopened.entry_count().unwrap(), 1);
        assert_eq!(reopened.get(b"live").unwrap().as_deref(), Some(&[1u8][..]));
        assert!(reopened.get(b"gone").unwrap().is_none());
    }

    #[test]
    fn scan_range_skips_tombstones_and_honours_the_item_cap() {
        let dir = tmp_case("scan-tombstone");
        let store = JournalState::open(&dir, JournalConfig::default()).unwrap();
        store
            .put_batch(&[
                (b"a".to_vec(), vec![1u8]),
                (b"b".to_vec(), vec![2u8]),
                (b"c".to_vec(), vec![3u8]),
            ])
            .unwrap();
        store.remove_batch(&[b"b".to_vec()]).unwrap();

        let all = store.scan_range(b"a", b"d", 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, b"a".to_vec());
        assert_eq!(all[1].0, b"c".to_vec());

        let capped = store.scan_range(b"a", b"d", 1).unwrap();
        assert_eq!(capped.len(), 1);
        assert_eq!(capped[0].0, b"a".to_vec());
    }

    #[test]
    fn ensure_record_fits_accepts_ceiling_and_rejects_above() {
        assert!(ensure_record_fits(MAX_RECORD_BYTES).is_ok());
        match ensure_record_fits(MAX_RECORD_BYTES + 1) {
            Err(StateError::ResourceLimit(message)) => {
                assert!(message.contains("ceiling"));
            }
            other => panic!("expected resource limit, got {other:?}"),
        }
    }

    #[test]
    fn replay_stream_rejects_record_above_format_ceiling() {
        let mut bytes = Vec::new();
        // Header claims 16 MiB + 1 total bytes: the writer can never emit
        // this, so replay must classify it as corruption before allocating.
        let claimed_value = u32::try_from(MAX_RECORD_BYTES + 1 - RECORD_HEADER_LEN as u64).unwrap();
        write_record_for_test_with_claims(&mut bytes, 0, Some(claimed_value));
        let mut map = BTreeMap::new();
        let mut reader: &[u8] = bytes.as_slice();
        match replay_stream(&mut reader, None, &mut map) {
            Err(StateError::Corrupt(message)) => {
                assert!(message.contains("format ceiling"));
            }
            other => panic!("expected format-ceiling corruption, got {other:?}"),
        }
        assert!(map.is_empty());
    }

    #[test]
    fn commit_rejects_oversized_value_before_touching_wal() {
        let dir = tmp_case("commit-oversize");
        let store = JournalState::open(&dir, JournalConfig::default()).unwrap();
        let before = store.wal_bytes_since_compact().unwrap();
        let oversize = vec![0u8; MAX_RECORD_BYTES as usize + 1];
        let batch = vec![(b"k".to_vec(), Some(oversize))];
        match store.commit(&batch) {
            Err(StateError::ResourceLimit(message)) => assert!(message.contains("ceiling")),
            other => panic!("expected resource limit, got {other:?}"),
        }
        assert_eq!(store.wal_bytes_since_compact().unwrap(), before);
        assert!(store.get(b"k").unwrap().is_none());
    }

    #[test]
    fn read_wal_index_rejects_file_above_ceiling() {
        let dir = tmp_case("index-ceiling");
        let path = dir.join("state.wal.index");
        let mut bytes = wal_index_bytes(&[16]);
        bytes.push(0);
        std::fs::write(&path, &bytes).unwrap();
        let ceiling = bytes.len() as u64 - 1;
        match read_wal_index(&path, 16, ceiling) {
            Err(StateError::ResourceLimit(message)) => assert!(message.contains("ceiling")),
            other => panic!("expected resource limit over ceiling, got {other:?}"),
        }
    }

    #[test]
    fn replay_stream_reports_clean_eof_and_mid_header_cut() {
        let mut clean = Vec::new();
        write_record_for_test(&mut clean, b"k", Some(b"v"));
        let record_total = clean.len() as u64;
        let mut map = BTreeMap::new();
        let mut reader: &[u8] = clean.as_slice();
        let (good, cut) = replay_stream(&mut reader, None, &mut map).unwrap();
        assert_eq!(good, record_total);
        assert!(!cut);
        assert_eq!(map.get(b"k".as_slice()), Some(&Some(b"v".to_vec())));

        let partial = [0u8; 5];
        let mut cut_map = BTreeMap::new();
        let mut partial_reader: &[u8] = partial.as_slice();
        let (good_cut, saw_cut) = replay_stream(&mut partial_reader, None, &mut cut_map).unwrap();
        assert_eq!(good_cut, 0);
        assert!(saw_cut);
        assert!(cut_map.is_empty());
    }

    #[test]
    fn replay_stream_zero_budget_reads_nothing() {
        let mut bytes = Vec::new();
        write_record_for_test(&mut bytes, b"k", Some(b"v"));
        let whole = bytes.clone();
        let mut map = BTreeMap::new();
        let mut reader: &[u8] = bytes.as_slice();
        let (good, cut) = replay_stream(&mut reader, Some(0), &mut map).unwrap();
        assert_eq!(good, 0);
        assert!(!cut, "a zero committed budget is a clean stop, not a cut");
        assert!(map.is_empty());
        assert_eq!(reader, whole.as_slice(), "budget zero must consume nothing");
    }

    #[test]
    fn replay_stream_budget_ending_on_record_boundary_is_clean() {
        let mut bytes = Vec::new();
        write_record_for_test(&mut bytes, b"a", Some(b"1"));
        let first_len = bytes.len() as u64;
        write_record_for_test(&mut bytes, b"b", Some(b"2"));
        let mut map = BTreeMap::new();
        let mut reader: &[u8] = bytes.as_slice();
        let (good, cut) = replay_stream(&mut reader, Some(first_len), &mut map).unwrap();
        assert_eq!(good, first_len);
        assert!(!cut);
        assert_eq!(map.len(), 1);
        assert_eq!(map.get(b"a".as_slice()), Some(&Some(b"1".to_vec())));
    }

    #[test]
    fn replay_stream_budget_inside_record_reports_cut_and_drops_it() {
        let mut bytes = Vec::new();
        write_record_for_test(&mut bytes, b"a", Some(b"1"));
        let first_len = bytes.len() as u64;
        write_record_for_test(&mut bytes, b"b", Some(b"2"));
        let mut map = BTreeMap::new();
        let mut reader: &[u8] = bytes.as_slice();
        let (good, cut) = replay_stream(&mut reader, Some(first_len + 3), &mut map).unwrap();
        assert_eq!(good, first_len);
        assert!(cut, "a budget ending mid-record must report a cut tail");
        assert_eq!(map.len(), 1);
        assert!(!map.contains_key(b"b".as_slice()));
    }
}
