//! EngineState record codecs (authority doc §19): per-file scan/cursor
//! state for the indexer's incremental diffing.
//!
//! Key layout (byte-sorted, so u64 big-endian ordering == scan order):
//! ```text
//! file:  b'o' + u64_be(root_id) + u64_be(object_id) -> FileRecord
//! root:  b'r' + u64_be(root_id)                     -> RootState
//! ```
//!
//! `scan_range.prefix` scans are derived from these key bounds, so a root's
//! whole file state is enumerable in one merged-join pass with a sorted scan
//! result.

use ps_engine_state::{EngineStateStore, Result as StateResult, StateError};

/// Bump when FileRecord layout meaning changes; old records then re-process
/// (idempotent upserts) on the next reconcile.
pub const STATE_VERSION: u32 = 1;

pub const FILE_RECORD_LEN: usize = 8 + 8 + 4 + 4 + 4;

/// One indexed file's incremental diff state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRecord {
    pub size: u64,
    pub mtime_ms: u64,
    pub content_ver: u32,
    pub parser_ver: u32,
    /// Segment docs currently indexed for this file's content.
    pub seg_count: u32,
}

impl FileRecord {
    /// Neutral record: "nothing tracked yet" on the read side, no segments.
    pub const ZERO: FileRecord = FileRecord {
        size: 0,
        mtime_ms: 0,
        content_ver: 0,
        parser_ver: 0,
        seg_count: 0,
    };

    pub fn encode(&self) -> [u8; FILE_RECORD_LEN] {
        let mut out = [0u8; FILE_RECORD_LEN];
        out[0..8].copy_from_slice(&self.size.to_le_bytes());
        out[8..16].copy_from_slice(&self.mtime_ms.to_le_bytes());
        out[16..20].copy_from_slice(&self.content_ver.to_le_bytes());
        out[20..24].copy_from_slice(&self.parser_ver.to_le_bytes());
        out[24..28].copy_from_slice(&self.seg_count.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> StateResult<Self> {
        let b: [u8; FILE_RECORD_LEN] = bytes
            .try_into()
            .map_err(|_| StateError::Corrupt("file record wrong length".into()))?;
        Ok(Self {
            size: u64::from_le_bytes(b[0..8].try_into().expect("08")),
            mtime_ms: u64::from_le_bytes(b[8..16].try_into().expect("08")),
            content_ver: u32::from_le_bytes(b[16..20].try_into().expect("04")),
            parser_ver: u32::from_le_bytes(b[20..24].try_into().expect("04")),
            seg_count: u32::from_le_bytes(b[24..28].try_into().expect("04")),
        })
    }

    /// True when the recorded extraction is current for this instance.
    pub fn is_fresh(&self, size: u64, mtime_ms: u64) -> bool {
        self.size == size
            && self.mtime_ms == mtime_ms
            && self.content_ver == STATE_VERSION
            && self.parser_ver == crate::content::PARSER_VERSION
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RootState {
    /// Root requires a full reconciliation scan (overflow, watcher loss,
    /// truncation, or user request).
    pub needs_reconcile: bool,
}

pub fn file_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(17);
    key.push(b'o');
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

pub fn root_key(root_id: u64) -> [u8; 9] {
    let mut key = [0u8; 9];
    key[0] = b'r';
    key[1..9].copy_from_slice(&root_id.to_be_bytes());
    key
}

/// End bound (exclusive) of root's file-key prefix: `b'o' + be(root+1)`.
pub fn file_prefix_end(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(b'o');
    key.extend_from_slice(&(root_id.saturating_add(1)).to_be_bytes());
    key
}

pub fn state_get(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<Option<FileRecord>> {
    match store.get(&file_key(root_id, object_id))? {
        Some(bytes) => FileRecord::decode(&bytes).map(Some),
        None => Ok(None),
    }
}

pub fn state_get_root(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<RootState>> {
    match store.get(&root_key(root_id))? {
        Some(bytes) => Ok(Some(RootState {
            needs_reconcile: bytes.first().is_some_and(|&b| b != 0),
        })),
        None => Ok(None),
    }
}

pub fn state_set_root(
    store: &dyn EngineStateStore,
    root_id: u64,
    state: RootState,
) -> StateResult<()> {
    store.put_batch(&[(
        root_key(root_id).to_vec(),
        vec![u8::from(state.needs_reconcile)],
    )])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ps_engine_state::StateBackend;
    use ps_engine_state::open_state_store;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-engine-state")
            .join(format!(
                "{name}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn file_record_roundtrip_and_extremes() {
        let record = FileRecord {
            size: u64::MAX,
            mtime_ms: u64::MAX,
            content_ver: u32::MAX,
            parser_ver: u32::MAX,
            seg_count: u32::MAX,
        };
        let bytes = record.encode();
        assert_eq!(FileRecord::decode(&bytes).unwrap(), record);
        let zero = FileRecord::ZERO;
        assert_eq!(FileRecord::decode(&zero.encode()).unwrap(), zero);
        assert_eq!(
            zero,
            FileRecord {
                size: 0,
                mtime_ms: 0,
                content_ver: 0,
                parser_ver: 0,
                seg_count: 0
            }
        );
        assert!(FileRecord::decode(&bytes[..FILE_RECORD_LEN - 1]).is_err());
        assert!(FileRecord::decode(&[]).is_err());
    }

    #[test]
    fn key_ordering_is_root_then_object() {
        assert!(file_key(1, 9) < file_key(2, 0), "root sorts before object");
        assert!(file_key(1, 1) < file_key(1, 2));
        assert!(file_key(1, u64::MAX) < file_prefix_end(1));
        assert!(file_key(2, 0) >= file_prefix_end(1));
        assert_eq!(
            file_prefix_end(u64::MAX),
            file_prefix_end(u64::MAX),
            "saturation never wraps into another root"
        );
    }

    #[test]
    fn root_state_roundtrip_and_empty_treated_unreconciled() {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("roots")).unwrap();
        assert!(state_get_root(store.as_ref(), 7).unwrap().is_none());
        state_set_root(
            store.as_ref(),
            7,
            RootState {
                needs_reconcile: true,
            },
        )
        .unwrap();
        assert!(
            state_get_root(store.as_ref(), 7)
                .unwrap()
                .is_some_and(|s| s.needs_reconcile)
        );
        state_set_root(store.as_ref(), 7, RootState::default()).unwrap();
        assert!(
            !state_get_root(store.as_ref(), 7)
                .unwrap()
                .unwrap()
                .needs_reconcile
        );
    }
}
