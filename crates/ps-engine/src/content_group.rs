//! Batch 2F ContentIdentity plane: folder-like grouping of identical
//! content across roots.
//!
//! One aggregated state row per unique BLAKE3 content (`"C1"+hash`),
//! plus a lazy per-object pointer row (`"G1"+object_id -> hash`) so the
//! query path can fold without ever knowing an object's root. A single
//! row holds up to [`CONTENT_GROUP_MAX_MEMBERS`] `(root_id, object_id)`
//! members; the overflow flag makes "at least this many" honest instead
//! of lying by omission. Writes go through one engine-shared coordinator
//! so two root runtimes never lost-update the same group row (single-row
//! put atomicity means lock-free readers see either the old or the whole
//! new row).
//!
//! Canonical authority is deliberately NOT stored: it is decided at query
//! time from live truth (enabled roots, then mtime, then object id), so a
//! disabled root or a newer file never needs a write to re-anchor.
//!
//! No destructive machinery lives here — grouping is evidence; removal is
//! always a caller decision (doc §32).

use std::sync::Mutex;

use ps_engine_state::EngineStateStore;

use crate::identity::Hash;

/// Hard membership cap per content group row (encode budget: 64 × 16 B).
pub const CONTENT_GROUP_MAX_MEMBERS: usize = 64;

/// Aggregated row prefix: `b"C1" + blake3` (C = content group, 1 = ver).
const GROUP_KEY_PREFIX: &[u8; 2] = b"C1";
/// Reverse fold-index prefix: `b"G1" + u64 object_id` → `blake3`.
const MEMBER_KEY_PREFIX: &[u8; 2] = b"G1";

/// `(root_id, object_id)` of one identical-content member.
pub type MemberId = (u64, u64);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContentGroupRow {
    pub members: Vec<MemberId>,
    /// True when the cap was ever hit while new members kept arriving:
    /// the honest public claim is "at least `members.len()` copies".
    pub overflow: bool,
}

impl ContentGroupRow {
    pub fn encode(&self) -> Vec<u8> {
        let members = self.members.len().min(CONTENT_GROUP_MAX_MEMBERS);
        let mut out = Vec::with_capacity(3 + members * std::mem::size_of::<MemberId>());
        out.extend_from_slice(&(members as u16).to_le_bytes());
        out.push(u8::from(self.overflow));
        for (root, object) in self.members.iter().take(CONTENT_GROUP_MAX_MEMBERS) {
            out.extend_from_slice(&root.to_le_bytes());
            out.extend_from_slice(&object.to_le_bytes());
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<ContentGroupRow> {
        let count_bytes = bytes.first_chunk::<2>()?;
        let members = u16::from_le_bytes(*count_bytes) as usize;
        if members > CONTENT_GROUP_MAX_MEMBERS {
            return None;
        }
        let overflow_byte = bytes.get(2).copied()?;
        let tail = bytes.get(3..)?;
        if tail.len() != members * std::mem::size_of::<MemberId>() {
            return None;
        }
        let parsed: Vec<MemberId> = tail
            .as_chunks::<16>()
            .0
            .iter()
            .map(|chunk| {
                let root = u64::from_le_bytes(chunk[..8].try_into().expect("fixed slice"));
                let object = u64::from_le_bytes(chunk[8..].try_into().expect("fixed slice"));
                (root, object)
            })
            .collect();
        Some(ContentGroupRow {
            members: parsed,
            overflow: overflow_byte & 1 == 1,
        })
    }
}

/// Row lookup key: `b"C1" + blake3`.
pub fn content_group_key(hash: &Hash) -> Vec<u8> {
    let mut key = Vec::with_capacity(2 + hash.len());
    key.extend_from_slice(GROUP_KEY_PREFIX);
    key.extend_from_slice(hash);
    key
}

/// Reverse fold-index key: `b"G1" + u64 object_id`.
pub fn member_pointer_key(object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(10);
    key.extend_from_slice(MEMBER_KEY_PREFIX);
    key.extend_from_slice(&object_id.to_le_bytes());
    key
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedMember {
    pub hash: Hash,
    pub member: MemberId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupDelta {
    /// Confirmed hash + member joins its content group.
    Join(ConfirmedMember),
    /// Identity moved away from a hash (deleted, re-hashed, gone).
    Leave { hash: Hash, member: MemberId },
}

/// Serialized group mutation entry point shared by every root runtime.
#[derive(Debug, Default)]
pub struct ContentGroupCoordinator {
    write_lock: Mutex<()>,
}

impl ContentGroupCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies flush-sized deltas under one lock scope. The RMW is
    /// row-local and deltas are bounded by the ingest chunk, so root
    /// runtimes contend negligibly.
    pub fn apply(&self, store: &dyn EngineStateStore, deltas: &[GroupDelta]) {
        if deltas.is_empty() {
            return;
        }
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for delta in deltas {
            if let Err(e) = match delta {
                GroupDelta::Join(confirmed) => apply_join(store, confirmed),
                GroupDelta::Leave { hash, member } => apply_leave(store, hash, *member),
            } {
                tracing::debug!(error = %e, "content group update skipped");
            }
        }
    }
}

fn apply_join(store: &dyn EngineStateStore, confirmed: &ConfirmedMember) -> Result<(), String> {
    let group_key = content_group_key(&confirmed.hash);
    let mut row = read_row(store, &group_key)?;
    let pointer = (
        member_pointer_key(confirmed.member.1),
        confirmed.hash.to_vec(),
    );
    let batch = if row.members.contains(&confirmed.member) {
        // Re-scan of an already-grouped member: nothing to change in the
        // row, but repair the pointer row if a past crash dropped it.
        vec![(pointer.0, pointer.1)]
    } else if row.members.len() >= CONTENT_GROUP_MAX_MEMBERS {
        // Saturated: keep the pointer (fold still collapses this hit) and
        // make the oversize claim honest instead of fabricating a number.
        row.overflow = true;
        vec![(group_key, row.encode()), pointer]
    } else {
        row.members.push(confirmed.member);
        vec![(group_key, row.encode()), pointer]
    };
    store.put_batch(&batch).map_err(|e| e.to_string())
}

fn apply_leave(store: &dyn EngineStateStore, hash: &Hash, member: MemberId) -> Result<(), String> {
    let group_key = content_group_key(hash);
    let pointer_key = member_pointer_key(member.1);
    match read_row(store, &group_key) {
        Ok(row) => {
            if !row.members.contains(&member) {
                // Group may never have recorded this member (saturated
                // join, or a previous crash) — the pointer still must go.
                store
                    .remove_batch(&[pointer_key])
                    .map_err(|e| e.to_string())?;
                return Ok(());
            }
            let mut next = row.clone();
            next.members.retain(|candidate| *candidate != member);
            next.overflow = next.overflow && next.members.len() >= CONTENT_GROUP_MAX_MEMBERS;
            if next.members.is_empty() {
                store
                    .remove_batch(&[group_key, pointer_key])
                    .map_err(|e| e.to_string())
            } else {
                store
                    .put_batch(&[(group_key, next.encode())])
                    .and(store.remove_batch(&[pointer_key]))
                    .map_err(|e| e.to_string())
            }
        }
        Err(_) => {
            // Unreadable row: leave the aggregate alone (fail-closed for
            // reads elsewhere), clear the stale pointer.
            store
                .remove_batch(&[pointer_key])
                .map_err(|e| e.to_string())
        }
    }
}

/// Removes every Batch 2F row from a full rescan (whole-plane rebuild).
/// Scans the two fixed prefixes in bounded chunks and never holds more than
/// `chunk` rows (plus their keys) in memory at once.
pub fn remove_all_state_rows(
    store: &dyn EngineStateStore,
    chunk: usize,
    cap: usize,
) -> Result<usize, String> {
    let chunk = chunk.max(1);
    let mut removed = 0usize;
    for (start, end) in [
        (GROUP_KEY_PREFIX.to_vec(), vec![b'C', b'2']),
        (MEMBER_KEY_PREFIX.to_vec(), vec![b'G', b'2']),
    ] {
        let mut cursor = start;
        loop {
            let rows = store
                .scan_range(&cursor, &end, chunk)
                .map_err(|e| format!("content group rescan: {e}"))?;
            if rows.is_empty() {
                break;
            }
            removed = removed.saturating_add(rows.len());
            if removed > cap {
                return Err(format!(
                    "content group rescan exceeded {cap} rows; aborting bounded rebuild"
                ));
            }
            let keys: Vec<Vec<u8>> = rows.into_iter().map(|(key, _)| key).collect();
            let next = keys
                .last()
                .cloned()
                .map(|mut last| {
                    last.push(0);
                    last
                })
                .expect("scan returned rows");
            store
                .remove_batch(&keys)
                .map_err(|e| format!("content group rescan remove: {e}"))?;
            cursor = next;
        }
    }
    Ok(removed)
}

fn read_row(store: &dyn EngineStateStore, group_key: &[u8]) -> Result<ContentGroupRow, String> {
    match store.get(group_key) {
        Ok(Some(bytes)) => {
            ContentGroupRow::decode(&bytes).ok_or_else(|| "corrupt content group row".to_owned())
        }
        Ok(None) => Ok(ContentGroupRow::default()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
#[path = "content_group/tests.rs"]
mod tests;
