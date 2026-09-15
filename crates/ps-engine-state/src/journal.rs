//! Append-only WAL + atomic snapshot EngineStateStore (Candidate B,
//! authority doc §19.3). Contract:
//!
//! - every commit: append CRC-guarded record(s) and `sync_all` the WAL —
//!   committed state survives kill -9 without any close-time flush;
//! - open: load snapshot, replay WAL, auto-truncate a cleanly cut tail;
//! - compact: temp snapshot → fsync → atomic rename → truncate WAL.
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
    wal_bytes_since_compact: u64,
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
        let replayed = Self::replay_wal(&wal_path, &mut map)?;
        wal.set_len(replayed)?;
        wal.sync_all()?;
        wal.seek(SeekFrom::End(0))?;
        Ok(Self {
            inner: std::sync::Mutex::new(Inner {
                map,
                wal,
                wal_bytes_since_compact: replayed,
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

    fn replay_wal(path: &Path, map: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>) -> Result<u64> {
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

    fn commit(&self, batch: &[(Vec<u8>, Option<Vec<u8>>)]) -> Result<()> {
        let mut inner = self.inner.lock().map_err(poison)?;
        for (key, value) in batch {
            write_record(&mut inner.wal, key, value.as_deref())?;
        }
        // Commit point = complete CRC-valid records appended to the WAL:
        // a replay after any crash applies them. The memory map must match
        // that replay view, so it is updated before the durability sync;
        // a sync failure propagates but never forks mem vs. disk-replay.
        for (key, value) in batch {
            inner.map.insert(key.clone(), value.clone());
        }
        inner.wal.sync_all()?;
        let appended: u64 = batch.iter().map(|(k, v)| record_len(k, v.as_deref())).sum();
        inner.wal_bytes_since_compact += appended;
        if inner.wal_bytes_since_compact >= self.config.compact_after_bytes {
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
        inner.wal.set_len(0)?;
        inner.wal.sync_all()?;
        inner.wal.seek(SeekFrom::End(0))?;
        inner.wal_bytes_since_compact = 0;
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
        Ok(inner.wal_bytes_since_compact)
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
}
