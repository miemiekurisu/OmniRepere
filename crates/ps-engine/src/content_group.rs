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

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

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
    /// Group-plane write batches issued by this process. Bounded counter that
    /// never resets; the duplicate plane republishes only when it moves. It
    /// restarts at 0 with the process, so a snapshot published by an earlier
    /// run stays current until this run actually changes a group row.
    revision: AtomicU64,
}

impl ContentGroupCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies flush-sized deltas under one lock scope. The whole delta
    /// batch is aggregated in memory (per content group, read-modify-write
    /// applied once per row) and flushed as a single `put_batch` plus a
    /// single `remove_batch`, instead of one store transaction per delta.
    ///
    /// A flush of N joins therefore costs a constant number of store
    /// transactions instead of N, removing the per-file COW write
    /// amplification of the redb backend (a one-key transaction rewrites
    /// the whole B-tree path). The aggregate is bounded by the ingest
    /// chunk (deltas are already held in memory at this point), so the
    /// transient working set here is the same order as the deltas.
    ///
    /// Failure semantics are preserved per group: a group whose row cannot
    /// be read is skipped for joins and fail-closed for leaves, exactly as
    /// the previous per-delta path behaved.
    pub fn apply(&self, store: &dyn EngineStateStore, deltas: &[GroupDelta]) {
        if deltas.is_empty() {
            return;
        }
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut groups: HashMap<Hash, WorkingGroup> = HashMap::new();
        // Per-object_id final pointer intent: Some(hash) installs the
        // reverse pointer, None removes it. Later deltas for the same
        // object overwrite earlier ones (leave-then-join re-hash lands on
        // the new hash), mirroring the last-write-wins store order.
        let mut pointer_final: HashMap<u64, Option<Hash>> = HashMap::new();

        for delta in deltas {
            match delta {
                GroupDelta::Join(confirmed) => {
                    let group = groups
                        .entry(confirmed.hash)
                        .or_insert_with(|| WorkingGroup::load(store, &confirmed.hash));
                    if group.failed {
                        // Unreadable row: the join is skipped and the
                        // pointer is not installed (matches the per-delta
                        // path, which propagated the read error).
                        continue;
                    }
                    group.apply_join(confirmed);
                    pointer_final.insert(confirmed.member.1, Some(confirmed.hash));
                }
                GroupDelta::Leave { hash, member } => {
                    pointer_final.insert(member.1, None);
                    let group = groups
                        .entry(*hash)
                        .or_insert_with(|| WorkingGroup::load(store, hash));
                    if group.failed {
                        // Fail-closed: keep the aggregate untouched, clear
                        // the stale pointer (matches the per-delta path).
                        continue;
                    }
                    group.apply_leave(*member);
                }
            }
        }

        let mut puts: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let mut removes: Vec<Vec<u8>> = Vec::new();
        for (hash, group) in &groups {
            if group.failed {
                continue;
            }
            if !group.mutated {
                // Row untouched (re-join of a known member, or a leave of
                // a member the group never recorded): nothing to write.
                continue;
            }
            let group_key = content_group_key(hash);
            if group.row.members.is_empty() {
                removes.push(group_key);
            } else {
                puts.push((group_key, group.row.encode()));
            }
        }
        for (object_id, final_hash) in &pointer_final {
            match final_hash {
                Some(hash) => puts.push((member_pointer_key(*object_id), hash.to_vec())),
                None => removes.push(member_pointer_key(*object_id)),
            }
        }
        if !puts.is_empty()
            && let Err(e) = store.put_batch(&puts)
        {
            tracing::debug!(error = %e, "content group update skipped");
        }
        if !removes.is_empty()
            && let Err(e) = store.remove_batch(&removes)
        {
            tracing::debug!(error = %e, "content group update skipped");
        }
        if !puts.is_empty() || !removes.is_empty() {
            // Arms the duplicate-plane publisher. A failed batch still counts:
            // republishing unchanged content is harmless, while missing a real
            // change would leave the query mirror stale forever.
            self.revision.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Number of group-plane write batches applied so far. `0` means this
    /// process has never touched a group row.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }
}

/// In-memory working copy of one content group row for one delta batch.
/// Rows are read from the store once on first touch; every delta touching
/// the row applies to this copy, and the final state is written back once.
struct WorkingGroup {
    row: ContentGroupRow,
    /// Row could not be read (store error or corrupt bytes).
    failed: bool,
    /// Row content actually changed; false means the store row is
    /// byte-identical to what is already there and needs no write.
    mutated: bool,
}

impl WorkingGroup {
    fn load(store: &dyn EngineStateStore, hash: &Hash) -> Self {
        match read_row(store, &content_group_key(hash)) {
            Ok(row) => Self {
                row,
                failed: false,
                mutated: false,
            },
            Err(_) => Self {
                row: ContentGroupRow::default(),
                failed: true,
                mutated: false,
            },
        }
    }

    fn apply_join(&mut self, confirmed: &ConfirmedMember) {
        if self.row.members.contains(&confirmed.member) {
            // Re-scan of an already-grouped member: nothing to change in
            // the row (pointer repair is recorded by the caller).
            return;
        }
        self.mutated = true;
        if self.row.members.len() >= CONTENT_GROUP_MAX_MEMBERS {
            // Saturated: keep the pointer (fold still collapses this hit)
            // and make the oversize claim honest instead of fabricating a
            // number.
            self.row.overflow = true;
            return;
        }
        self.row.members.push(confirmed.member);
    }

    fn apply_leave(&mut self, member: MemberId) {
        if !self.row.members.contains(&member) {
            // Group may never have recorded this member (saturated join,
            // or a previous crash) — the pointer removal is recorded by
            // the caller.
            return;
        }
        self.mutated = true;
        self.row.members.retain(|candidate| *candidate != member);
        self.row.overflow =
            self.row.overflow && self.row.members.len() >= CONTENT_GROUP_MAX_MEMBERS;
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
