//! redb-backed EngineStateStore (Candidate A, authority doc §19.2).

use redb::{
    Database, Error as RedbError, ReadableDatabase, ReadableTableMetadata, TableDefinition,
};

use super::{EngineStateStore, Result, StateError};

const TABLE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_state");

pub struct RedbState {
    db: Database,
}

impl RedbState {
    pub fn open(file: impl AsRef<std::path::Path>) -> Result<Self> {
        let db = Database::create(file.as_ref()).map_err(map_redb)?;
        // ensure table exists to avoid first-read errors
        let txn = db.begin_write().map_err(map_redb)?;
        let _ = txn.open_table(TABLE).map_err(map_redb)?;
        txn.commit().map_err(map_redb)?;
        Ok(Self { db })
    }
}

impl EngineStateStore for RedbState {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let txn = self.db.begin_read().map_err(map_redb)?;
        let table = txn.open_table(TABLE).map_err(map_redb)?;
        let value = table
            .get(key)
            .map_err(map_redb)?
            .map(|guard| guard.value().to_vec());
        Ok(value)
    }

    fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        let txn = self.db.begin_write().map_err(map_redb)?;
        {
            let mut table = txn.open_table(TABLE).map_err(map_redb)?;
            for (key, value) in batch {
                table
                    .insert(key.as_slice(), value.as_slice())
                    .map_err(map_redb)?;
            }
        }
        txn.commit().map_err(map_redb)?;
        Ok(())
    }

    fn remove_batch(&self, keys: &[Vec<u8>]) -> Result<()> {
        let txn = self.db.begin_write().map_err(map_redb)?;
        {
            let mut table = txn.open_table(TABLE).map_err(map_redb)?;
            for key in keys {
                table.remove(key.as_slice()).map_err(map_redb)?;
            }
        }
        txn.commit().map_err(map_redb)?;
        Ok(())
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
        let txn = self.db.begin_read().map_err(map_redb)?;
        let table = txn.open_table(TABLE).map_err(map_redb)?;
        let mut out = Vec::with_capacity(max_items.min(1024));
        for row in table.range(start..end).map_err(map_redb)? {
            let (k, v) = row.map_err(map_redb)?;
            out.push((k.value().to_vec(), v.value().to_vec()));
            if out.len() == max_items {
                break;
            }
        }
        Ok(out)
    }

    fn entry_count(&self) -> Result<u64> {
        let txn = self.db.begin_read().map_err(map_redb)?;
        let table = txn.open_table(TABLE).map_err(map_redb)?;
        table.len().map_err(map_redb)
    }
}

fn map_redb<E: Into<RedbError>>(err: E) -> StateError {
    let err: RedbError = err.into();
    match err {
        RedbError::Corrupted(message) => StateError::Corrupt(format!("redb: {message}")),
        RedbError::UpgradeRequired(version) => {
            StateError::Corrupt(format!("redb file format {version} requires upgrade"))
        }
        RedbError::TableTypeMismatch { table, key, value } => StateError::Corrupt(format!(
            "redb table {table} has key type {key:?} and value type {value:?}"
        )),
        RedbError::TypeDefinitionChanged {
            name,
            alignment,
            width,
        } => StateError::Corrupt(format!(
            "redb type {name:?} changed (alignment={alignment}, width={width:?})"
        )),
        RedbError::TableIsMultimap(table) | RedbError::TableIsNotMultimap(table) => {
            StateError::Corrupt(format!("redb table {table} has an incompatible shape"))
        }
        RedbError::Io(err) => {
            if err.kind() == std::io::ErrorKind::InvalidData {
                StateError::Corrupt(format!("redb: {err}"))
            } else {
                StateError::Io(err)
            }
        }
        RedbError::PreviousIo => StateError::Corrupt(
            "redb database is unusable because a previous transaction failed".into(),
        ),
        RedbError::DatabaseClosed => StateError::Other("redb database closed".into()),
        RedbError::LockPoisoned(location) => {
            StateError::Other(format!("redb lock poisoned at {location}"))
        }
        RedbError::TransactionPoisoned => StateError::Other("redb transaction poisoned".into()),
        other => StateError::Other(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redb::TypeName;
    use std::io;

    fn type_name(name: &str) -> TypeName {
        TypeName::new(name)
    }

    #[test]
    fn structural_redb_errors_map_to_corrupt() {
        let cases = [
            RedbError::Corrupted("page zero".into()),
            RedbError::UpgradeRequired(2),
            RedbError::TableTypeMismatch {
                table: "engine_state".into(),
                key: type_name("wrong::Key"),
                value: type_name("wrong::Value"),
            },
            RedbError::TypeDefinitionChanged {
                name: type_name("ps_engine_state::Record"),
                alignment: 8,
                width: Some(16),
            },
            RedbError::TableIsMultimap("engine_state".into()),
            RedbError::TableIsNotMultimap("engine_state".into()),
            RedbError::Io(io::Error::new(io::ErrorKind::InvalidData, "bad data")),
            RedbError::PreviousIo,
        ];

        for case in cases {
            match map_redb(case) {
                StateError::Corrupt(message) => assert!(!message.is_empty()),
                other => panic!("expected corruption, got {other:?}"),
            }
        }
    }

    #[test]
    fn non_invalid_io_errors_remain_io_errors() {
        let err = map_redb(RedbError::Io(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "denied",
        )));
        assert!(
            matches!(&err, StateError::Io(err) if err.kind() == io::ErrorKind::PermissionDenied),
            "expected typed IO error, got {err:?}"
        );
    }

    #[test]
    fn operational_redb_errors_map_to_structured_other() {
        let cases = [
            RedbError::DatabaseClosed,
            RedbError::LockPoisoned(std::panic::Location::caller()),
            RedbError::TransactionPoisoned,
        ];

        for case in cases {
            match map_redb(case) {
                StateError::Other(message) => assert!(!message.is_empty()),
                other => panic!("expected structured state error, got {other:?}"),
            }
        }
    }

    #[test]
    fn unlisted_redb_errors_map_to_other() {
        match map_redb(RedbError::DatabaseAlreadyOpen) {
            StateError::Other(message) => assert!(message.contains("already open")),
            other => panic!("expected Other fallback, got {other:?}"),
        }
    }
}
