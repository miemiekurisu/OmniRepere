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
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::{EngineStateStore, Result, StateError};

const SNAPSHOT_MAGIC: [u8; 4] = *b"PSES";
const SNAPSHOT_FORMAT_VERSION: u16 = 1;
const DELETE_SENTINEL: u32 = u32::MAX;
const RECORD_HEADER_LEN: usize = 12;
const WAL_INDEX_MAGIC: [u8; 4] = *b"PWI1";
const WAL_INDEX_RECORD_LEN: usize = 16;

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
fn read_wal_index(path: &Path, actual_wal_len: u64) -> Result<(u64, usize)> {
    let mut data = Vec::new();
    File::open(path)?.read_to_end(&mut data)?;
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
        let (mut committed_len, mut valid_index_len) = if index_exists {
            let (len, valid_len) = read_wal_index(&index_path, actual_wal_len)?;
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
        if actual_wal_len > committed_len {
            wal.set_len(committed_len)?;
            wal.sync_all()?;
        }
        if actual_wal_len < committed_len {
            // Defensive: `read_wal_index` clamps this case, but keep the
            // files physically consistent if the platform metadata races.
            let (len, valid_len) = read_wal_index(&index_path, actual_wal_len)?;
            committed_len = len;
            valid_index_len = valid_len;
            wal_index.set_len(valid_index_len as u64)?;
            wal_index.sync_all()?;
            wal.set_len(committed_len)?;
            wal.sync_all()?;
        }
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
        let Ok(mut file) = File::open(path) else {
            return Ok(()); // no snapshot yet
        };
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        if data.len() < 6 {
            return Err(StateError::Corrupt("snapshot truncated header".into()));
        }
        if data[0..4] != SNAPSHOT_MAGIC {
            return Err(StateError::Corrupt("snapshot bad magic".into()));
        }
        let version = u16::from_le_bytes([data[4], data[5]]);
        if version != SNAPSHOT_FORMAT_VERSION {
            return Err(StateError::Corrupt(format!(
                "snapshot version {version} unsupported"
            )));
        }
        let mut cursor = &data[6..];
        while !cursor.is_empty() {
            match decode_record(cursor) {
                DecodeOutcome::Record(key, value) => {
                    let len = record_len(&key, value.as_deref()) as usize;
                    map.insert(key, value);
                    cursor = &cursor[len..];
                }
                DecodeOutcome::CutTail | DecodeOutcome::Corrupt(_) => {
                    // A snapshot is a whole-file artifact produced by a
                    // fsync'd rename; it is never a cut stream.
                    return Err(StateError::Corrupt("snapshot cut or corrupt".into()));
                }
            }
        }
        Ok(())
    }

    /// Migration-only compatibility replay: old journals have no committed
    /// length, so a length overflow at the physical end remains ambiguous and
    /// is treated as a torn tail exactly as the original format did.
    fn replay_legacy_wal(path: &Path, map: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>) -> Result<u64> {
        let mut data = Vec::new();
        File::open(path)?.read_to_end(&mut data)?;
        let mut cursor: &[u8] = &data;
        let mut good = 0u64;
        loop {
            match decode_record(cursor) {
                DecodeOutcome::Record(key, value) => {
                    let len = record_len(&key, value.as_deref()) as usize;
                    map.insert(key, value);
                    cursor = &cursor[len..];
                    good += len as u64;
                }
                DecodeOutcome::CutTail => return Ok(good),
                DecodeOutcome::Corrupt(reason) => return Err(StateError::Corrupt(reason.into())),
            }
        }
    }

    /// Indexed replay. Every byte up to `committed_len` is a committed record,
    /// so an early cut is corruption—not permission to discard later records.
    fn replay_committed_wal(
        path: &Path,
        committed_len: u64,
        map: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    ) -> Result<()> {
        let mut data = Vec::new();
        File::open(path)?
            .take(committed_len)
            .read_to_end(&mut data)?;
        if u64::try_from(data.len())
            .map_err(|_| StateError::Corrupt("WAL length overflow".into()))?
            != committed_len
        {
            return Err(StateError::Corrupt(
                "journal WAL is shorter than its committed length".into(),
            ));
        }
        let mut cursor: &[u8] = &data;
        while !cursor.is_empty() {
            match decode_record(cursor) {
                DecodeOutcome::Record(key, value) => {
                    let len = record_len(&key, value.as_deref()) as usize;
                    map.insert(key, value);
                    cursor = &cursor[len..];
                }
                DecodeOutcome::CutTail => {
                    return Err(StateError::Corrupt(
                        "journal committed WAL has a cut record".into(),
                    ));
                }
                DecodeOutcome::Corrupt(reason) => {
                    return Err(StateError::Corrupt(reason.into()));
                }
            }
        }
        Ok(())
    }

    fn commit(&self, batch: &[(Vec<u8>, Option<Vec<u8>>)]) -> Result<()> {
        let mut inner = self.inner.lock().map_err(poison)?;
        let previous_wal_len = inner.wal_len;
        let previous_index_len = inner.wal_index_len;
        let appended: u64 = batch.iter().map(|(k, v)| record_len(k, v.as_deref())).sum();
        let new_wal_len = previous_wal_len
            .checked_add(appended)
            .ok_or_else(|| StateError::Other("journal WAL byte offset overflow".into()))?;
        let new_index_len = previous_index_len
            .checked_add(WAL_INDEX_RECORD_LEN)
            .ok_or_else(|| StateError::Other("journal WAL index length overflow".into()))?;
        let mut wal_result = (|| -> Result<()> {
            for (key, value) in batch {
                write_record(&mut inner.wal, key, value.as_deref())?;
            }
            inner.wal.sync_all()?;
            inner
                .wal_index
                .write_all(&wal_index_record_bytes(new_wal_len))?;
            inner.wal_index.sync_all()?;
            Ok(())
        })();
        if wal_result.is_err() {
            // Roll both physical files back to the last mutually acknowledged
            // prefix. Bytes appended after that point were never acknowledged.
            let rollback = (|| -> Result<()> {
                inner.wal.set_len(previous_wal_len)?;
                inner.wal.sync_all()?;
                inner.wal.seek(SeekFrom::End(0))?;
                inner.wal_index.set_len(previous_index_len as u64)?;
                inner.wal_index.sync_all()?;
                inner.wal_index.seek(SeekFrom::End(0))?;
                Ok(())
            })();
            if let Err(rollback_err) = rollback {
                wal_result = Err(rollback_err);
            }
        }
        wal_result?;
        // Both syncs are now the commit point. Update memory while the lock is
        // still held, then the in-memory and acknowledged disk views agree.
        for (key, value) in batch {
            inner.map.insert(key.clone(), value.clone());
        }
        inner.wal_len = new_wal_len;
        inner.wal_index_len = new_index_len;
        if inner.wal_len >= self.config.compact_after_bytes {
            Self::compact_locked(&mut inner, &self.config.dir)?;
        }
        Ok(())
    }

    fn write_record_locked(w: &mut File, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        let klen = u32::try_from(key.len())
            .map_err(|_| StateError::Other("key too large for journal record".into()))?;
        let vlen = match value {
            Some(v) => u32::try_from(v.len())
                .map_err(|_| StateError::Other("value too large for journal record".into()))?,
            None => DELETE_SENTINEL,
        };
        let mut record = Vec::with_capacity(record_len(key, value) as usize);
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

        assert_eq!(read_wal_index(&path, 88).unwrap(), (88, 32));
    }

    #[test]
    fn read_wal_index_heals_full_torn_final_record() {
        let dir = tmp_case("index-torn-final");
        let path = dir.join("state.wal.index");
        let mut bytes = wal_index_bytes(&[44, 88]);
        bytes.extend_from_slice(&[0u8; WAL_INDEX_RECORD_LEN]);
        std::fs::write(&path, bytes).unwrap();

        assert_eq!(read_wal_index(&path, 88).unwrap(), (88, 32));
    }

    #[test]
    fn read_wal_index_rejects_length_moving_backwards() {
        let dir = tmp_case("index-backwards");
        let path = dir.join("state.wal.index");
        std::fs::write(&path, wal_index_bytes(&[88, 44])).unwrap();

        match read_wal_index(&path, 88) {
            Err(StateError::Corrupt(message)) => assert!(message.contains("backwards")),
            other => panic!("expected backwards index error, got {other:?}"),
        }
    }

    #[test]
    fn read_wal_index_ignores_committed_length_ahead_of_physical_wal() {
        let dir = tmp_case("index-ahead");
        let path = dir.join("state.wal.index");
        std::fs::write(&path, wal_index_bytes(&[44, 88, 132])).unwrap();

        assert_eq!(read_wal_index(&path, 88).unwrap(), (88, 32));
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
}
