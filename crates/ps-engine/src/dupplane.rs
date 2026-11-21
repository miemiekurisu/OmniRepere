//! Read-only duplicate-plane mirror (GUI doc v1.2 SS13 / ADR-EXEC-002 mirrors).
//!
//! The ingest process owns EngineState, including the ContentIdentity group
//! rows. Folding one content identity into one first-screen search row needs
//! exactly three point lookups: object -> group token, token -> group row,
//! `(root, object)` -> mtime/path. Publishing precisely that plane as an
//! immutable snapshot keeps EngineState (and its write lock) out of the query
//! hot path while still letting `personal-queryd` answer `duplicates`,
//! `group_token` and `duplicate_sample` locally.
//!
//! Only multi-member groups are published: a single-member group folds to the
//! same public answer as an unknown group (`duplicates = 0`, no token), so
//! publishing it would cost bytes and change nothing.
//!
//! Every bound here is a hard reject, never a silent truncation of the decoded
//! view: a snapshot that exceeds a bound is treated as absent and the query
//! plane degrades to "no known duplicates" (fail closed).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ps_engine_state::EngineStateStore;

use crate::content_group::{self, CONTENT_GROUP_MAX_MEMBERS, ContentGroupRow, MemberId};
use crate::identity::{self, Hash};
use crate::state as state_plane;

/// Directory under the engine data dir holding published snapshots.
pub const DUP_MIRROR_DIR: &str = "dup-plane";
/// Pointer file naming the newest complete snapshot.
pub const DUP_MIRROR_CURRENT: &str = "current.json";
/// Snapshot file magic (`PSDUP1`).
const MAGIC: &[u8; 6] = b"PSDUP1";
const VERSION: u8 = 1;
/// Largest snapshot the query mirror will read into memory.
pub const MAX_MIRROR_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest group count the decoder accepts.
pub const MAX_MIRROR_GROUPS: usize = 500_000;
/// Largest member-meta count the decoder accepts.
pub const MAX_MIRROR_METAS: usize = 2_000_000;
/// Fixed bytes of one encoded group entry (hash + flags + member count).
const GROUP_ENTRY_OVERHEAD: usize = 32 + 1 + 1;
/// Fixed bytes of one encoded member meta (root + object + mtime + len).
const META_ENTRY_OVERHEAD: usize = 8 + 8 + 8 + 2;
/// Group rows one publication scan may walk before it stops.
pub const PUBLISH_SCAN_ROW_CAP: usize = 1_000_000;
/// Group rows fetched per state scan page.
pub const PUBLISH_SCAN_CHUNK_ROWS: usize = 8_192;
/// Throttle for the query mirror refresh probe.
pub const MIRROR_REFRESH_MS: u64 = 2_000;
/// Monotonic token that keeps every temp file name unique inside this process.
///
/// The 10s maintenance tick and an explicit publish can write the same target
/// concurrently. A shared `*.tmp` name let one thread rename the file out from
/// under the other, which surfaced as `rename failed: os error 2` and dropped
/// that pointer flip entirely.
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
/// A temp file older than this has no live writer: every atomic write
/// renames its temp within milliseconds, and temp names are process-unique,
/// so nothing else can own it. Generous enough that a suspended publisher or
/// a slow network share is never cut off.
pub const TEMP_FILE_MAX_AGE_SECS: u64 = 600;
/// Snapshots kept on disk (current + previous) so a reader that opened the
/// older file while the writer prunes never loses its mapping.
pub const MIRROR_KEEP_GENERATIONS: usize = 2;

/// One group as published: members plus the honest overflow flag.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PublishedGroup {
    pub members: Vec<MemberId>,
    pub overflow: bool,
}

impl PublishedGroup {
    /// Projects the group back into the engine fold row shape.
    #[must_use]
    pub fn to_row(&self) -> ContentGroupRow {
        ContentGroupRow {
            members: self.members.clone(),
            overflow: self.overflow,
        }
    }
}

/// Display metadata one member needs for hover samples and tie-breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberMeta {
    pub mtime_ms: u64,
    /// Stored verbatim from `OsStr::as_encoded_bytes`; absent only when the
    /// identity row vanished before publication read it.
    pub path: Option<Vec<u8>>,
}

/// One immutable published snapshot, decoded and indexed for point lookups.
#[derive(Debug, Default)]
pub struct DupPlaneSnapshot {
    pub revision: u64,
    pointers: HashMap<u64, Hash>,
    groups: HashMap<Hash, PublishedGroup>,
    metas: HashMap<MemberId, MemberMeta>,
}

impl DupPlaneSnapshot {
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    #[must_use]
    pub fn meta_count(&self) -> usize {
        self.metas.len()
    }

    #[must_use]
    pub fn pointer(&self, object_id: u64) -> Option<Hash> {
        self.pointers.get(&object_id).copied()
    }

    #[must_use]
    pub fn group(&self, token: &Hash) -> Option<PublishedGroup> {
        self.groups.get(token).cloned()
    }

    #[must_use]
    pub fn member_meta(&self, root_id: u64, object_id: u64) -> Option<&MemberMeta> {
        self.metas.get(&(root_id, object_id))
    }

    /// Encodes the snapshot into the on-disk wire form. Count fields are u32
    /// on the wire, so an over-wide snapshot is a typed error rather than a
    /// silent narrowing.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let group_count = u32::try_from(self.groups.len())
            .map_err(|_| "dup plane group count over u32".to_owned())?;
        let meta_count = u32::try_from(self.metas.len())
            .map_err(|_| "dup plane meta count over u32".to_owned())?;
        if self.groups.len() > MAX_MIRROR_GROUPS {
            return Err(format!(
                "dup plane group count {} over cap",
                self.groups.len()
            ));
        }
        if self.metas.len() > MAX_MIRROR_METAS {
            return Err(format!(
                "dup plane meta count {} over cap",
                self.metas.len()
            ));
        }
        // Structural caps are enforced here, not left to the decoder: the wire
        // form carries a u8 member count and a u16 path length, so an
        // over-wide entry would silently desynchronise the whole snapshot
        // instead of being rejected. Sizing happens before allocation so a
        // caller cannot steer this into a huge `Vec` the reader would refuse.
        let mut group_bytes = 0usize;
        for group in self.groups.values() {
            if group.members.len() > CONTENT_GROUP_MAX_MEMBERS {
                return Err(format!(
                    "dup plane group member count {} over cap",
                    group.members.len()
                ));
            }
            group_bytes = group_bytes
                .checked_add(GROUP_ENTRY_OVERHEAD)
                .and_then(|total| total.checked_add(group.members.len().checked_mul(16)?))
                .ok_or("dup plane group byte size overflow")?;
        }
        let mut meta_bytes = 0usize;
        for meta in self.metas.values() {
            let path_len = meta.path.as_ref().map_or(0, Vec::len);
            if path_len > ps_ipc::messages::MAX_PATH_LEN {
                return Err(format!("dup plane path length {path_len} over cap"));
            }
            meta_bytes = meta_bytes
                .checked_add(META_ENTRY_OVERHEAD)
                .and_then(|total| total.checked_add(path_len))
                .ok_or("dup plane meta byte size overflow")?;
        }
        let total = MAGIC
            .len()
            .checked_add(1 + 8 + 8)
            .and_then(|base| base.checked_add(group_bytes))
            .and_then(|base| base.checked_add(meta_bytes))
            .ok_or("dup plane snapshot size overflow")?;
        if total > MAX_MIRROR_FILE_BYTES as usize {
            return Err(format!(
                "dup plane snapshot {total} bytes over cap {MAX_MIRROR_FILE_BYTES}"
            ));
        }
        let mut out: Vec<u8> = Vec::with_capacity(total);
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&self.revision.to_le_bytes());
        // Counts are u32 on the wire and the decoder caps sit far below u32::MAX,
        // so this narrowing cannot wrap for any snapshot this module produced.
        out.extend_from_slice(&group_count.to_le_bytes());
        out.extend_from_slice(&meta_count.to_le_bytes());
        for (token, group) in &self.groups {
            out.extend_from_slice(token);
            out.push(u8::from(group.overflow));
            out.push(group.members.len() as u8);
            for (root, object) in &group.members {
                out.extend_from_slice(&root.to_le_bytes());
                out.extend_from_slice(&object.to_le_bytes());
            }
        }
        for ((root, object), meta) in &self.metas {
            out.extend_from_slice(&root.to_le_bytes());
            out.extend_from_slice(&object.to_le_bytes());
            out.extend_from_slice(&meta.mtime_ms.to_le_bytes());
            let path_len = meta.path.as_ref().map_or(0, Vec::len);
            out.extend_from_slice(&(path_len as u16).to_le_bytes());
            if let Some(path) = meta.path.as_ref() {
                out.extend_from_slice(path);
            }
        }
        Ok(out)
    }
}

impl DupPlaneSnapshot {
    /// Decodes the wire form under hard caps. Any structural inconsistency,
    /// over-cap count, or over-cap allocation is a typed error, never a panic.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let head_len = MAGIC.len() + 1 + 8 + 8;
        let head = bytes
            .get(..head_len)
            .ok_or_else(|| "dup plane snapshot truncated".to_owned())?;
        if &head[..MAGIC.len()] != MAGIC {
            return Err("dup plane snapshot magic mismatch".to_owned());
        }
        if head[MAGIC.len()] != VERSION {
            return Err(format!(
                "dup plane snapshot version {} unsupported",
                head[MAGIC.len()]
            ));
        }
        let revision = le_u64(head, MAGIC.len() + 1, "revision")?;
        let group_count = usize::try_from(le_u32(head, MAGIC.len() + 9, "group count")?)
            .map_err(|_| "dup plane group count over usize".to_owned())?;
        let meta_count = usize::try_from(le_u32(head, MAGIC.len() + 13, "meta count")?)
            .map_err(|_| "dup plane meta count over usize".to_owned())?;
        if group_count > MAX_MIRROR_GROUPS {
            return Err(format!("dup plane group count {group_count} over cap"));
        }
        if meta_count > MAX_MIRROR_METAS {
            return Err(format!("dup plane meta count {meta_count} over cap"));
        }
        // Allocation guard: a declared count can never exceed what the
        // remaining bytes could hold at the minimum entry size.
        let rest = bytes.get(head_len..).unwrap_or_default();
        if group_count > rest.len() / GROUP_ENTRY_OVERHEAD {
            return Err("dup plane group count exceeds file size".to_owned());
        }
        let mut cursor = Cursor::new(rest);
        let mut groups: HashMap<Hash, PublishedGroup> = HashMap::with_capacity(group_count);
        let mut pointers: HashMap<u64, Hash> = HashMap::with_capacity(group_count);
        let mut member_total: usize = 0;
        for _ in 0..group_count {
            let token = cursor.take(32).ok_or("dup plane token truncated")?;
            let mut hash: Hash = [0u8; 32];
            hash.copy_from_slice(token);
            let overflow = cursor.take(1).ok_or("dup plane flags truncated")?[0];
            let member_count = usize::from(cursor.take(1).ok_or("dup plane count truncated")?[0]);
            if member_count > CONTENT_GROUP_MAX_MEMBERS {
                return Err("dup plane group member count over cap".to_owned());
            }
            member_total = member_total.saturating_add(member_count);
            if member_total > MAX_MIRROR_METAS {
                return Err("dup plane member total over cap".to_owned());
            }
            let mut members: Vec<MemberId> = Vec::with_capacity(member_count);
            for _ in 0..member_count {
                let chunk = cursor.take(16).ok_or("dup plane member truncated")?;
                members.push((
                    le_u64(chunk, 0, "member root")?,
                    le_u64(chunk, 8, "member object")?,
                ));
            }
            for (_, object) in &members {
                pointers.insert(*object, hash);
            }
            groups.insert(
                hash,
                PublishedGroup {
                    members,
                    overflow: overflow & 1 == 1,
                },
            );
        }
        let remaining = cursor.remaining();
        if meta_count > remaining / META_ENTRY_OVERHEAD {
            return Err("dup plane meta count exceeds remaining bytes".to_owned());
        }
        let mut metas: HashMap<MemberId, MemberMeta> = HashMap::with_capacity(meta_count);
        for _ in 0..meta_count {
            let chunk = cursor.take(24).ok_or("dup plane meta truncated")?;
            let root = le_u64(chunk, 0, "meta root")?;
            let object = le_u64(chunk, 8, "meta object")?;
            let mtime_ms = le_u64(chunk, 16, "meta mtime")?;
            let len_bytes = cursor.take(2).ok_or("dup plane meta length truncated")?;
            let path_len = usize::from(u16::from_le_bytes([len_bytes[0], len_bytes[1]]));
            if path_len > ps_ipc::messages::MAX_PATH_LEN {
                return Err(format!("dup plane path length {path_len} over cap"));
            }
            let path = if path_len == 0 {
                None
            } else {
                Some(
                    cursor
                        .take(path_len)
                        .ok_or("dup plane path truncated")?
                        .to_vec(),
                )
            };
            metas.insert((root, object), MemberMeta { mtime_ms, path });
        }
        if cursor.remaining() != 0 {
            return Err("dup plane snapshot has trailing bytes".to_owned());
        }
        Ok(Self {
            revision,
            pointers,
            groups,
            metas,
        })
    }
}

/// Reads a little-endian u32 out of a byte slice with a typed error.
fn le_u32(bytes: &[u8], offset: usize, field: &str) -> Result<u32, String> {
    let chunk = bytes
        .get(offset..offset.checked_add(4).ok_or("dup plane offset overflow")?)
        .ok_or_else(|| format!("dup plane {field} truncated"))?;
    let fixed: [u8; 4] = chunk
        .try_into()
        .map_err(|_| format!("dup plane {field} malformed"))?;
    Ok(u32::from_le_bytes(fixed))
}

/// Reads a little-endian u64 out of a byte slice with a typed error.
fn le_u64(bytes: &[u8], offset: usize, field: &str) -> Result<u64, String> {
    let chunk = bytes
        .get(offset..offset.checked_add(8).ok_or("dup plane offset overflow")?)
        .ok_or_else(|| format!("dup plane {field} truncated"))?;
    let fixed: [u8; 8] = chunk
        .try_into()
        .map_err(|_| format!("dup plane {field} malformed"))?;
    Ok(u64::from_le_bytes(fixed))
}

/// Bounds-checked byte cursor (no panics on malformed input).
struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(len)?;
        let slice = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(slice)
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.offset)
    }
}

/// What one publication pass produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishReport {
    pub revision: u64,
    pub file: PathBuf,
    pub groups: usize,
    pub metas: usize,
    pub bytes: u64,
    /// Scan stopped at the row cap: the snapshot covers a prefix of the plane.
    pub scan_truncated: bool,
    /// Group rows that failed to decode and were skipped.
    pub skipped_rows: u64,
}

/// Publishes the duplicate plane of `store` under `data_dir`.
///
/// Cost is O(groups) state reads, so callers throttle this: the index service
/// publishes only when the group-plane revision moved. Writes land in a
/// revision-named file first and `current.json` flips last, so a reader never
/// observes a half-written snapshot.
pub fn publish(
    data_dir: &Path,
    store: &dyn EngineStateStore,
    revision: u64,
) -> Result<PublishReport, String> {
    publish_bounded(
        data_dir,
        store,
        revision,
        PUBLISH_SCAN_CHUNK_ROWS,
        PUBLISH_SCAN_ROW_CAP,
    )
}

/// Explicit-bounds variant (tests exercise paging and the row cap directly).
pub fn publish_bounded(
    data_dir: &Path,
    store: &dyn EngineStateStore,
    revision: u64,
    chunk_rows: usize,
    row_cap: usize,
) -> Result<PublishReport, String> {
    let chunk_rows = chunk_rows.clamp(1, PUBLISH_SCAN_CHUNK_ROWS);
    let row_cap = row_cap.clamp(1, PUBLISH_SCAN_ROW_CAP);
    let start: Vec<u8> = vec![b'C', b'1'];
    let end: Vec<u8> = vec![b'C', b'2'];
    let mut groups: HashMap<Hash, PublishedGroup> = HashMap::new();
    let mut cursor_key: Vec<u8> = start;
    let mut scanned: usize = 0;
    let mut skipped_rows: u64 = 0;
    let mut scan_truncated = false;
    loop {
        let page = store
            .scan_range(&cursor_key, &end, chunk_rows)
            .map_err(|e| format!("dup plane scan failed: {e}"))?;
        if page.is_empty() {
            break;
        }
        let mut last: Vec<u8> = Vec::new();
        for (key, value) in &page {
            last.clone_from(key);
            let hash = Hash::try_from(key.get(2..).unwrap_or_default())
                .map_err(|_| "dup plane key malformed".to_owned())?;
            match ContentGroupRow::decode(value) {
                Some(row) if row.members.len() > 1 => {
                    groups.insert(
                        hash,
                        PublishedGroup {
                            members: row.members,
                            overflow: row.overflow,
                        },
                    );
                }
                Some(_) => {}
                None => skipped_rows = skipped_rows.saturating_add(1),
            }
        }
        scanned = scanned.saturating_add(page.len());
        if scanned >= row_cap {
            scan_truncated = true;
            break;
        }
        if page.len() < chunk_rows {
            break;
        }
        // Group keys are fixed length (b"C1" + 32), so appending one byte
        // yields the first key sorting strictly after the page's last key:
        // paging cannot revisit a row and cannot loop.
        let mut next = last;
        next.push(0);
        if next <= cursor_key {
            break;
        }
        cursor_key = next;
    }

    let mut members: HashSet<MemberId> = HashSet::new();
    for group in groups.values() {
        members.extend(group.members.iter().copied());
    }
    let mut metas: HashMap<MemberId, MemberMeta> = HashMap::with_capacity(members.len());
    for (root, object) in members {
        // An unknown mtime publishes as `u64::MAX`, the very sentinel the fold
        // uses, so both planes choose the same canonical member. A literal 0
        // would let a state-less row win every oldest-mtime tie-break.
        let mtime_ms = state_plane::state_get(store, root, object)
            .map_err(|e| format!("dup plane state read failed: {e}"))?
            .map_or(u64::MAX, |record| record.mtime_ms);
        let path = identity::identity_get(store, root, object)
            .map_err(|e| format!("dup plane identity read failed: {e}"))?
            .map(|record| record.path);
        // Honest absence: without the identity row there is nothing to render,
        // and a bogus mtime would silently win a tie-break.
        if let Some(path) = path {
            metas.insert(
                (root, object),
                MemberMeta {
                    mtime_ms,
                    path: Some(path),
                },
            );
        }
    }
    let mut pointers: HashMap<u64, Hash> = HashMap::new();
    for (token, group) in &groups {
        for (_, object) in &group.members {
            pointers.insert(*object, *token);
        }
    }
    let snapshot = DupPlaneSnapshot {
        revision,
        pointers,
        groups,
        metas,
    };
    // `encode` already refused anything over `MAX_MIRROR_FILE_BYTES` (and did
    // so before allocating), so publication either writes a readable snapshot
    // or fails here.
    let bytes = snapshot.encode()?;

    let dir = data_dir.join(DUP_MIRROR_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("dup plane dir failed: {e}"))?;
    let name = format!("psdup-{revision}.bin");
    let file = dir.join(&name);
    write_atomic(&file, &bytes)?;
    let current = format!(
        "{{\"revision\":{revision},\"file\":\"{name}\",\"bytes\":{},\"groups\":{},\"metas\":{}}}\n",
        bytes.len(),
        snapshot.group_count(),
        snapshot.meta_count()
    );
    write_atomic(&dir.join(DUP_MIRROR_CURRENT), current.as_bytes())?;
    prune(&dir, revision)?;

    Ok(PublishReport {
        revision,
        file,
        groups: snapshot.group_count(),
        metas: snapshot.meta_count(),
        bytes: bytes.len() as u64,
        scan_truncated,
        skipped_rows,
    })
}

/// Writes `bytes` durably to a temp file next to `target`, then renames it onto
/// `target`.
///
/// Concurrent publishers are allowed: each write gets its own temp name
/// (see [`temp_path_for`]), so the rename of the temp onto `target` is the only
/// shared step. Whichever complete snapshot renames last becomes the pointer;
/// a publisher that loses the race may leave a slightly older but still
/// complete snapshot visible until the next publish, which is bounded and
/// self-healing because revisions only move forward.
fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let temp = temp_path_for(target);
    let outcome = (|| -> Result<(), String> {
        let mut handle =
            std::fs::File::create(&temp).map_err(|e| format!("dup plane temp open failed: {e}"))?;
        handle
            .write_all(bytes)
            .map_err(|e| format!("dup plane temp write failed: {e}"))?;
        handle
            .sync_all()
            .map_err(|e| format!("dup plane temp sync failed: {e}"))
    })();
    if let Err(e) = outcome {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    std::fs::rename(&temp, target).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("dup plane rename failed: {e}")
    })
}

/// `<target>.<seq>.tmp`, in the same directory as `target` so the rename stays
/// on one volume and therefore atomic. The suffix is process-unique, so two
/// concurrent writers never share a temp path.
fn temp_path_for(target: &Path) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut name = target.as_os_str().to_os_string();
    name.push(".");
    name.push(seq.to_string());
    name.push(".tmp");
    PathBuf::from(name)
}

/// Keeps the newest [`MIRROR_KEEP_GENERATIONS`] snapshots (bounded disk).
fn prune(dir: &Path, current_revision: u64) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("dup plane prune failed: {e}"))?;
    sweep_stale_temps(dir);
    let mut revisions: Vec<u64> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(revision) = name
            .strip_prefix("psdup-")
            .and_then(|tail| tail.strip_suffix(".bin"))
            .and_then(|digits| digits.parse::<u64>().ok())
        {
            revisions.push(revision);
        }
    }
    revisions.sort_unstable();
    let keep = MIRROR_KEEP_GENERATIONS.max(1);
    if revisions.len() <= keep {
        return Ok(());
    }
    for revision in &revisions[..revisions.len() - keep] {
        if *revision == current_revision {
            continue;
        }
        let stale = dir.join(format!("psdup-{revision}.bin"));
        if let Err(e) = std::fs::remove_file(&stale)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::debug!(error = %e, "dup plane prune left a stale snapshot");
        }
    }
    Ok(())
}

/// Reclaims temp files that a killed publisher could not clean up itself.
///
/// Age-gated so a live writer is never disturbed, and bounded because it
/// runs on every publish: without it, unique temp names would let crash
/// leftovers accumulate forever in the mirror directory.
fn sweep_stale_temps(dir: &Path) {
    sweep_stale_temps_older_than(dir, Duration::from_secs(TEMP_FILE_MAX_AGE_SECS));
}

/// The age-gated core of [`sweep_stale_temps`]; the threshold is a
/// parameter so a test can force the stale branch without touching mtimes.
fn sweep_stale_temps_older_than(dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.ends_with(".tmp") {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= max_age);
        if !stale {
            continue;
        }
        if let Err(e) = std::fs::remove_file(entry.path())
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::debug!(error = %e, "dup plane prune left a stale temp file");
        }
    }
}

/// Reads the snapshot named by `current.json`, if a complete one exists.
#[must_use]
pub fn load_current(data_dir: &Path) -> Option<Arc<DupPlaneSnapshot>> {
    let dir = data_dir.join(DUP_MIRROR_DIR);
    let pointer = std::fs::read(dir.join(DUP_MIRROR_CURRENT)).ok()?;
    let text = std::str::from_utf8(&pointer).ok()?;
    let revision = json_number(text, "revision")?;
    let name = json_string(text, "file")?;
    // The pointer is our own file, but it lives on disk: never let a crafted
    // value steer the reader outside the mirror directory.
    let stem_is_revision = name
        .strip_prefix("psdup-")
        .and_then(|tail| tail.strip_suffix(".bin"))
        .is_some_and(|digits| !digits.is_empty() && digits.parse::<u64>().is_ok());
    if !stem_is_revision || name.contains(['/', '\\', ':']) {
        return None;
    }
    let path = dir.join(&name);
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > MAX_MIRROR_FILE_BYTES {
        tracing::warn!(
            bytes = meta.len(),
            cap = MAX_MIRROR_FILE_BYTES,
            "dup plane snapshot over cap; query plane reports no known duplicates"
        );
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    match DupPlaneSnapshot::decode(&bytes) {
        Ok(snapshot) if snapshot.revision() == revision => Some(Arc::new(snapshot)),
        Ok(_) => {
            tracing::warn!("dup plane snapshot revision disagrees with pointer");
            None
        }
        Err(e) => {
            tracing::warn!(error = %e, "dup plane snapshot undecodable; failing closed");
            None
        }
    }
}

/// Minimal integer field reader (the pointer file is a flat object we wrote).
fn json_number(text: &str, field: &str) -> Option<u64> {
    let (_, tail) = text.split_once(&format!("\"{field}\":"))?;
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<u64>().ok()
}

/// Minimal quoted-string field reader.
fn json_string(text: &str, field: &str) -> Option<String> {
    let (_, tail) = text.split_once(&format!("\"{field}\":\""))?;
    let end = tail.find('"')?;
    Some(tail[..end].to_owned())
}

/// Plane the fold reads: authoritative state in the ingest process, published
/// snapshot in the query mirror.
pub enum DupPlane {
    /// Ingest process: point lookups against EngineState.
    State(Arc<dyn EngineStateStore>),
    /// Query mirror: throttled refresh of the published snapshot.
    Mirror(MirrorSource),
}

impl DupPlane {
    #[must_use]
    pub fn state(store: Arc<dyn EngineStateStore>) -> Self {
        Self::State(store)
    }

    #[must_use]
    pub fn mirror(data_dir: &Path) -> Self {
        Self::Mirror(MirrorSource::new(data_dir))
    }

    /// Resolves the view one fold pass uses, refreshing the mirror at most
    /// once per [`MIRROR_REFRESH_MS`].
    #[must_use]
    pub fn view(&self) -> DupView<'_> {
        match self {
            Self::State(store) => DupView::State(store),
            Self::Mirror(source) => DupView::Mirror(source.snapshot()),
        }
    }
}

/// Query-mirror side of [`DupPlane`]: a shared snapshot plus a refresh clock.
pub struct MirrorSource {
    data_dir: PathBuf,
    current: RwLock<Arc<DupPlaneSnapshot>>,
    last_probe: std::sync::Mutex<Instant>,
}

impl MirrorSource {
    /// Loads whatever is published now. An absent snapshot yields an empty
    /// plane, which is exactly the pre-mirror behaviour (`duplicates = 0`).
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            current: RwLock::new(load_current(data_dir).unwrap_or_default()),
            last_probe: std::sync::Mutex::new(Instant::now()),
        }
    }

    /// Current snapshot, advancing it when the refresh clock says so. The
    /// probe cost is one small file read per interval, never per lookup.
    #[must_use]
    pub fn snapshot(&self) -> Arc<DupPlaneSnapshot> {
        {
            let guard = self.read_current();
            if !refresh_due(&self.last_probe) {
                return Arc::clone(&guard);
            }
        }
        let candidate = load_current(&self.data_dir);
        let mut writer = match self.current.write() {
            Ok(writer) => writer,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(candidate) = candidate
            && candidate.revision() != writer.revision()
        {
            // Read the counters into locals first: tracing captures field
            // expressions lazily inside its own expansion, which leaves the
            // argument lines unmeasurable for line coverage while the branch
            // itself is exercised.
            let revision = candidate.revision();
            let groups = candidate.group_count();
            tracing::debug!(revision, groups, "dup plane mirror advanced");
            *writer = candidate;
        }
        Arc::clone(&writer)
    }

    fn read_current(&self) -> std::sync::RwLockReadGuard<'_, Arc<DupPlaneSnapshot>> {
        match self.current.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// True once per [`MIRROR_REFRESH_MS`]. Advancing the clock inside the check
/// is the throttle: a slow or failing probe cannot fan out into a stat storm.
fn refresh_due(clock: &std::sync::Mutex<Instant>) -> bool {
    let mut guard = match clock.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if guard.elapsed() < Duration::from_millis(MIRROR_REFRESH_MS) {
        return false;
    }
    *guard = Instant::now();
    true
}

/// Borrowed fold view over either plane.
pub enum DupView<'a> {
    State(&'a Arc<dyn EngineStateStore>),
    Mirror(Arc<DupPlaneSnapshot>),
}

impl DupView<'_> {
    /// Reverse fold index: object -> ContentIdentity token.
    #[must_use]
    pub fn pointer(&self, object_id: u64) -> Option<Hash> {
        match self {
            Self::State(store) => store
                .get(&content_group::member_pointer_key(object_id))
                .ok()
                .flatten()
                .and_then(|bytes| Hash::try_from(bytes).ok()),
            Self::Mirror(snapshot) => snapshot.pointer(object_id),
        }
    }

    /// Group row for a token; `None` means unknown or stale.
    #[must_use]
    pub fn group_row(&self, token: &Hash) -> Option<ContentGroupRow> {
        match self {
            Self::State(store) => store
                .get(&content_group::content_group_key(token))
                .ok()
                .flatten()
                .and_then(|bytes| ContentGroupRow::decode(&bytes)),
            Self::Mirror(snapshot) => snapshot.group(token).map(|group| group.to_row()),
        }
    }

    /// Member mtime for the canonical enabled/mtime tie-break.
    #[must_use]
    pub fn member_mtime(&self, root_id: u64, object_id: u64) -> Option<u64> {
        match self {
            Self::State(store) => state_plane::state_get(store.as_ref(), root_id, object_id)
                .ok()
                .flatten()
                .map(|record| record.mtime_ms),
            Self::Mirror(snapshot) => snapshot
                .member_meta(root_id, object_id)
                .map(|meta| meta.mtime_ms),
        }
    }

    /// Member path projection for hover samples (`OsStr::as_encoded_bytes`).
    #[must_use]
    pub fn member_path(&self, root_id: u64, object_id: u64) -> Option<Vec<u8>> {
        match self {
            Self::State(store) => identity::identity_get(store.as_ref(), root_id, object_id)
                .ok()
                .flatten()
                .map(|record| record.path),
            Self::Mirror(snapshot) => snapshot
                .member_meta(root_id, object_id)
                .and_then(|meta| meta.path.clone()),
        }
    }
}

#[cfg(test)]
#[path = "dupplane/tests.rs"]
mod tests;
