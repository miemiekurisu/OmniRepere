//! redb-backed EngineStateStore (Candidate A, authority doc §19.2).

use redb::{Database, ReadableDatabase, ReadableTableMetadata, TableDefinition};

use super::{EngineStateStore, Result, StateError};

const TABLE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_state");

pub struct RedbState {
    db: Database,
}

impl RedbState {
    pub fn open(file: impl AsRef<std::path::Path>) -> Result<Self> {
        let db = Database::create(file.as_ref()).map_err(other)?;
        // ensure table exists to avoid first-read errors
        let txn = db.begin_write().map_err(other)?;
        let _ = txn.open_table(TABLE).map_err(other)?;
        txn.commit().map_err(other)?;
        Ok(Self { db })
    }
}

impl EngineStateStore for RedbState {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let txn = self.db.begin_read().map_err(other)?;
        let table = txn.open_table(TABLE).map_err(other)?;
        let value = table
            .get(key)
            .map_err(other)?
            .map(|guard| guard.value().to_vec());
        Ok(value)
    }

    fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        let txn = self.db.begin_write().map_err(other)?;
        {
            let mut table = txn.open_table(TABLE).map_err(other)?;
            for (key, value) in batch {
                table
                    .insert(key.as_slice(), value.as_slice())
                    .map_err(other)?;
            }
        }
        txn.commit().map_err(other)?;
        Ok(())
    }

    fn remove_batch(&self, keys: &[Vec<u8>]) -> Result<()> {
        let txn = self.db.begin_write().map_err(other)?;
        {
            let mut table = txn.open_table(TABLE).map_err(other)?;
            for key in keys {
                table.remove(key.as_slice()).map_err(other)?;
            }
        }
        txn.commit().map_err(other)?;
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
        let txn = self.db.begin_read().map_err(other)?;
        let table = txn.open_table(TABLE).map_err(other)?;
        let mut out = Vec::with_capacity(max_items.min(1024));
        for row in table.range(start..end).map_err(other)? {
            let (k, v) = row.map_err(other)?;
            out.push((k.value().to_vec(), v.value().to_vec()));
            if out.len() == max_items {
                break;
            }
        }
        Ok(out)
    }

    fn entry_count(&self) -> Result<u64> {
        let txn = self.db.begin_read().map_err(other)?;
        let table = txn.open_table(TABLE).map_err(other)?;
        table.len().map_err(other)
    }
}

fn other(err: impl std::fmt::Display) -> StateError {
    StateError::Other(err.to_string())
}
