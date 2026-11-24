//! EngineStateStore — point-lookup / small-range / batch-write state plane
//! (authority doc §19). Candidates: redb vs append-only journal + snapshot;
//! the Phase 0 bake-off (ADR-STATE-001) freezes the production choice.

pub mod journal;
pub mod redb_backend;

use std::fmt;
use std::path::Path;

pub use journal::{JournalConfig, JournalState};
pub use redb_backend::RedbState;

pub type Result<T> = std::result::Result<T, StateError>;

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("state store corrupt: {0}")]
    Corrupt(String),
    /// A persisted artifact declares more bytes than the replay ceiling
    /// allows. Distinct from Corrupt because the bytes themselves may be
    /// intact: the store refuses to materialise them rather than aborting.
    #[error("state store resource limit: {0}")]
    ResourceLimit(String),
    #[error("state error: {0}")]
    Other(String),
}

pub trait EngineStateStore: Send + Sync {
    /// Begins a range scan the caller must fully consume or drop; iterator is
    /// bounded by `max_items`.
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>>;

    /// Durably applies a batch. Batch caps are the caller's responsibility.
    fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> Result<()>;

    fn remove_batch(&self, keys: &[Vec<u8>]) -> Result<()>;

    /// Ordered scan of `[start, end)` with a hard item cap. Empty when start
    /// >= end.
    fn scan_range(
        &self,
        start: &[u8],
        end: &[u8],
        max_items: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>>;

    fn entry_count(&self) -> Result<u64>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateBackend {
    Redb,
    Journal,
}

impl fmt::Display for StateBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            StateBackend::Redb => "redb",
            StateBackend::Journal => "journal",
        })
    }
}

/// Opens the selected backend on a *directory* that the backend may own.
pub fn open_state_store(backend: StateBackend, dir: &Path) -> Result<Box<dyn EngineStateStore>> {
    std::fs::create_dir_all(dir)?;
    Ok(match backend {
        StateBackend::Redb => Box::new(RedbState::open(dir.join("engine.redb"))?),
        StateBackend::Journal => Box::new(JournalState::open(
            dir,
            JournalConfig {
                dir: dir.to_path_buf(),
                ..JournalConfig::default()
            },
        )?),
    })
}

/// Encodes a u64 key big-endian so numeric order == byte order for scans.
#[must_use]
pub fn u64_key(value: u64) -> [u8; 8] {
    value.to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn u64_key_orders_numerically() {
        assert!(u64_key(0).as_slice() < u64_key(1).as_slice());
        assert!(u64_key(9).as_slice() < u64_key(10).as_slice());
        assert!(u64_key(u64::MAX / 2).as_slice() < u64_key(u64::MAX).as_slice());
        assert_eq!(&u64_key(0x0102), &[0, 0, 0, 0, 0, 0, 1, 2]);
    }

    #[test]
    fn state_backend_display_names_are_stable() {
        assert_eq!(StateBackend::Redb.to_string(), "redb");
        assert_eq!(StateBackend::Journal.to_string(), "journal");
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

    #[test]
    fn open_state_store_round_trips_every_backend_across_reopen() {
        for backend in [StateBackend::Redb, StateBackend::Journal] {
            let dir = tmp_case(&format!("open-{}", backend));
            let store = open_state_store(backend, &dir).unwrap();
            store
                .put_batch(&[
                    (b"a".to_vec(), b"1".to_vec()),
                    (b"b".to_vec(), b"2".to_vec()),
                ])
                .unwrap();
            assert_eq!(store.get(b"a").unwrap().as_deref(), Some(&b"1"[..]));
            assert_eq!(store.entry_count().unwrap(), 2);
            drop(store);

            let again = open_state_store(backend, &dir).unwrap();
            assert_eq!(again.get(b"b").unwrap().as_deref(), Some(&b"2"[..]));
            assert_eq!(again.get(b"missing").unwrap(), None);
        }
    }

    #[test]
    fn open_state_store_journal_propagates_a_corrupt_snapshot() {
        let dir = tmp_case("open-journal-corrupt");
        // A truncated snapshot header must fail the open rather than be
        // silently treated as an empty store.
        std::fs::write(dir.join("state.snapshot"), b"PSE").unwrap();
        match open_state_store(StateBackend::Journal, &dir) {
            Err(StateError::Corrupt(message)) => assert!(!message.is_empty()),
            Err(other) => panic!("expected corruption, got {other}"),
            Ok(_) => panic!("expected corruption, got a usable store"),
        }
    }

    #[test]
    fn open_state_store_redb_propagates_an_unopenable_database() {
        let dir = tmp_case("open-redb-blocked");
        // A directory where the database file must live can never be opened.
        std::fs::create_dir_all(dir.join("engine.redb")).unwrap();
        match open_state_store(StateBackend::Redb, &dir) {
            Err(StateError::Io(_) | StateError::Corrupt(_)) => {}
            Err(other) => panic!("expected an open failure, got {other}"),
            Ok(_) => panic!("expected an open failure, got a usable store"),
        }
    }
}
