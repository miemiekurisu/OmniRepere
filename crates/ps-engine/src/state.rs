//! EngineState record codecs (authority doc §19): per-file scan/cursor
//! state for the indexer's incremental diffing.
//!
//! Key layout (byte-sorted, so u64 big-endian ordering == scan order):
//! ```text
//! heavy: b'h' + u64_be(root_id) + u64_be(object_id) -> path bytes
//! file:  b'o' + u64_be(root_id) + u64_be(object_id) -> FileRecord
//! root:  b'r' + u64_be(root_id)                     -> RootState
//! ```
//!
//! `scan_range.prefix` scans are derived from these key bounds, so a root's
//! whole file state is enumerable in one merged-join pass with a sorted scan
//! result.

use std::path::{Path, PathBuf};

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

pub fn heavy_pending_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(17);
    key.push(b'h');
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

pub fn heavy_pending_scan_start() -> &'static [u8] {
    b"h"
}

pub fn heavy_pending_scan_end() -> &'static [u8] {
    b"i"
}

pub fn heavy_pending_encode_path(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut out = Vec::new();
        for unit in path.as_os_str().encode_wide() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Vec::new()
    }
}

pub fn heavy_pending_decode_path(bytes: &[u8]) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let mut wide = Vec::with_capacity(bytes.len() / 2);
        for chunk in bytes.chunks_exact(2) {
            let pair: [u8; 2] = chunk.try_into().ok()?;
            wide.push(u16::from_le_bytes(pair));
        }
        Some(PathBuf::from(OsString::from_wide(&wide)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = bytes;
        None
    }
}

pub fn heavy_pending_put(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    path: &Path,
) -> StateResult<()> {
    store.put_batch(&[(
        heavy_pending_key(root_id, object_id),
        heavy_pending_encode_path(path),
    )])
}

pub fn heavy_pending_remove(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<()> {
    store.remove_batch(&[heavy_pending_key(root_id, object_id)])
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

pub fn state_mark_needs_reconcile(store: &dyn EngineStateStore, root_id: u64) -> StateResult<()> {
    let mut state = state_get_root(store, root_id)?.unwrap_or_default();
    state.needs_reconcile = true;
    state_set_root(store, root_id, state)
}

pub fn heavy_pending_parse_key(key: &[u8]) -> Option<(u64, u64)> {
    let root_bytes: [u8; 8] = key.get(1..9)?.try_into().ok()?;
    let object_bytes: [u8; 8] = key.get(9..17)?.try_into().ok()?;
    if key.first() != Some(&b'h') || key.len() != 17 {
        return None;
    }
    Some((
        u64::from_be_bytes(root_bytes),
        u64::from_be_bytes(object_bytes),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timed_test;
    use ps_engine_state::StateBackend;
    use ps_engine_state::open_state_store;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        // shared runner: registers the dir so `timed_test!`'s RunDrainer
        // wipes it on success (AGENTS §15.2; no test residue allowed).
        crate::test_support::tmp_dir("ps-engine-state", name)
    }

    timed_test!(file_record_roundtrip_and_extremes, 30, {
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
    });

    timed_test!(key_ordering_is_root_then_object, 30, {
        assert!(file_key(1, 9) < file_key(2, 0), "root sorts before object");
        assert!(file_key(1, 1) < file_key(1, 2));
        assert!(file_key(1, u64::MAX) < file_prefix_end(1));
        assert!(file_key(2, 0) >= file_prefix_end(1));
        assert_eq!(
            file_prefix_end(u64::MAX),
            file_prefix_end(u64::MAX),
            "saturation never wraps into another root"
        );
    });

    timed_test!(heavy_pending_key_and_path_codec_roundtrip, 30, {
        assert_eq!(
            heavy_pending_parse_key(&heavy_pending_key(3, 44)),
            Some((3, 44))
        );
        assert_eq!(heavy_pending_parse_key(&file_key(3, 44)), None);
        assert_eq!(heavy_pending_parse_key(b"h12345678901234567"), None);
        assert_eq!(
            heavy_pending_parse_key(&[b'x'; 17]),
            None,
            "wrong prefix must not parse"
        );
        assert!(heavy_pending_key(0, 0) < heavy_pending_key(0, 1));
        assert!(heavy_pending_key(0, u64::MAX).as_slice() < heavy_pending_scan_end());
        assert!(heavy_pending_scan_start() < heavy_pending_key(0, 0).as_slice());

        let path = Path::new("中文/照片 😀.jpg");
        let encoded = heavy_pending_encode_path(path);
        assert_eq!(heavy_pending_decode_path(&encoded).as_deref(), Some(path));
        assert_eq!(
            heavy_pending_decode_path(&[]).as_deref(),
            Some(Path::new(""))
        );
        #[cfg(windows)]
        assert_eq!(heavy_pending_decode_path(&[0]), None);
    });

    timed_test!(heavy_pending_put_remove_and_reconcile_arm, 30, {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("heavy-pending")).unwrap();
        let path = Path::new("root/photo.jpg");
        heavy_pending_put(store.as_ref(), 4, 17, path).unwrap();
        let key = heavy_pending_key(4, 17);
        assert_eq!(
            heavy_pending_decode_path(&store.get(&key).unwrap().unwrap()).as_deref(),
            Some(path)
        );
        assert!(
            !state_get_root(store.as_ref(), 4)
                .unwrap()
                .is_some_and(|s| s.needs_reconcile)
        );
        state_mark_needs_reconcile(store.as_ref(), 4).unwrap();
        assert!(
            state_get_root(store.as_ref(), 4)
                .unwrap()
                .unwrap()
                .needs_reconcile
        );
        heavy_pending_remove(store.as_ref(), 4, 17).unwrap();
        assert!(store.get(&key).unwrap().is_none());
        heavy_pending_remove(store.as_ref(), 4, 17).unwrap();
    });

    timed_test!(root_state_roundtrip_and_empty_treated_unreconciled, 30, {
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
    });
}
