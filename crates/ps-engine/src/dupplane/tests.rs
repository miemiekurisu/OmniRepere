//! Unit tests for the read-only duplicate plane (codec bounds, publication,
//! pruning and the query mirror). Every rejection path is exercised with a
//! deliberately hostile buffer, per AGENTS.md SS6/SS23.

use super::*;
use crate::state::FileRecord;
use crate::test_support::tmp_dir;
use ps_engine_state::StateError;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

// ---------------------------------------------------------------- test scaffolding

#[derive(Default)]
struct FakeStore {
    rows: Mutex<HashMap<Vec<u8>, Vec<u8>>>,
    fail_get: AtomicBool,
    fail_scan: AtomicBool,
    scans: AtomicUsize,
}

impl FakeStore {
    fn insert(&self, key: Vec<u8>, value: Vec<u8>) {
        self.rows.lock().expect("rows").insert(key, value);
    }

    fn fail_get(self) -> Self {
        self.fail_get.store(true, Ordering::Relaxed);
        self
    }

    fn fail_scan(self) -> Self {
        self.fail_scan.store(true, Ordering::Relaxed);
        self
    }
}

impl EngineStateStore for FakeStore {
    fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
        if self.fail_get.load(Ordering::Relaxed) {
            return Err(StateError::Other("fake get".into()));
        }
        Ok(self.rows.lock().expect("rows").get(key).cloned())
    }

    fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
        let mut rows = self.rows.lock().expect("rows");
        for (key, value) in batch {
            rows.insert(key.clone(), value.clone());
        }
        Ok(())
    }

    fn remove_batch(&self, keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
        let mut rows = self.rows.lock().expect("rows");
        for key in keys {
            rows.remove(key);
        }
        Ok(())
    }

    fn scan_range(
        &self,
        start: &[u8],
        end: &[u8],
        max_items: usize,
    ) -> ps_engine_state::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.scans.fetch_add(1, Ordering::Relaxed);
        if self.fail_scan.load(Ordering::Relaxed) {
            return Err(StateError::Other("fake scan".into()));
        }
        let mut out = self
            .rows
            .lock()
            .expect("rows")
            .iter()
            .filter(|(key, _)| key.as_slice() >= start && key.as_slice() < end)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out.truncate(max_items);
        Ok(out)
    }

    fn entry_count(&self) -> ps_engine_state::Result<u64> {
        Ok(self.rows.lock().expect("rows").len() as u64)
    }
}

fn hash_of(seed: u8) -> Hash {
    let mut hash = [0u8; 32];
    hash[0] = seed;
    hash
}

/// Distinct content token per object, for tests that need N different files.
fn token_of(object: u64) -> Hash {
    let mut hash = [0u8; 32];
    hash[..8].copy_from_slice(&object.to_le_bytes());
    hash[8] = 0xA5;
    hash
}

fn group_bytes(members: &[(u64, u64)], overflow: bool) -> Vec<u8> {
    ContentGroupRow {
        members: members.to_vec(),
        overflow,
    }
    .encode()
}

fn state_bytes(mtime_ms: u64) -> Vec<u8> {
    FileRecord {
        size: 4096,
        mtime_ms,
        content_ver: 1,
        parser_ver: 1,
        seg_count: 0,
    }
    .encode()
    .to_vec()
}

fn identity_bytes(path: &[u8]) -> Vec<u8> {
    crate::identity::IdentityRecord {
        dev: 7,
        ino: 9,
        hash: None,
        path: path.to_vec(),
        sim_hash: None,
        photo: None,
        audio: None,
        video: None,
        sample: None,
    }
    .encode()
}

/// Identity row carrying a SimHash so the similar plane indexes it.
fn identity_bytes_with_sim(path: &[u8], sim_hash: u64) -> Vec<u8> {
    crate::identity::IdentityRecord {
        dev: 7,
        ino: 9,
        hash: None,
        path: path.to_vec(),
        sim_hash: Some(sim_hash),
        photo: None,
        audio: None,
        video: None,
        sample: None,
    }
    .encode()
}

/// Store holding one two-member group plus member state/identity rows.
fn store_with_group(token: Hash, members: &[(u64, u64)]) -> FakeStore {
    let store = FakeStore::default();
    for (index, &(root, object)) in members.iter().enumerate() {
        store.insert(
            content_group::content_group_key(&token),
            group_bytes(members, false),
        );
        store.insert(content_group::member_pointer_key(object), token.to_vec());
        store.insert(
            state_plane::file_key(root, object),
            state_bytes(1_000 + index as u64),
        );
        store.insert(
            identity::identity_key(root, object),
            identity_bytes(format!("C:/dup/{object}.txt").as_bytes()),
        );
    }
    store
}

fn data_dir(name: &str) -> PathBuf {
    tmp_dir("ps-engine-dupplane", name)
}

/// Runs `body` with a DEBUG-level sink installed so `tracing` field
/// expressions are evaluated (a no-op subscriber never touches them).
fn with_trace_sink<T>(body: impl FnOnce() -> T) -> T {
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(std::io::sink)
        .finish();
    tracing::subscriber::with_default(subscriber, body)
}

/// Store whose `scan_range` always replays the same page, whatever the cursor
/// asks for — the shape a buggy or non-monotonic plane would produce.
struct ReplayingStore {
    page: Vec<(Vec<u8>, Vec<u8>)>,
    rows: HashMap<Vec<u8>, Vec<u8>>,
    scans: AtomicUsize,
}

impl ReplayingStore {
    fn scans_replayed(&self) -> usize {
        self.scans.load(Ordering::Relaxed)
    }
}

impl EngineStateStore for ReplayingStore {
    fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
        Ok(self.rows.get(key).cloned())
    }

    fn put_batch(&self, _batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
        Ok(())
    }

    fn remove_batch(&self, _keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
        Ok(())
    }

    fn scan_range(
        &self,
        _start: &[u8],
        _end: &[u8],
        max_items: usize,
    ) -> ps_engine_state::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.scans.fetch_add(1, Ordering::Relaxed);
        Ok(self.page.iter().take(max_items).cloned().collect())
    }

    fn entry_count(&self) -> ps_engine_state::Result<u64> {
        Ok(self.rows.len() as u64)
    }
}

/// One published two-member group whose scan page never moves forward.
fn replaying_store_with_group(token: Hash) -> ReplayingStore {
    let members = [(1u64, 10u64), (1u64, 11u64)];
    let mut rows = HashMap::new();
    for (index, &(root, object)) in members.iter().enumerate() {
        rows.insert(
            state_plane::file_key(root, object),
            state_bytes(1_000 + index as u64),
        );
        rows.insert(
            identity::identity_key(root, object),
            identity_bytes(format!("C:/dup/{object}.txt").as_bytes()),
        );
    }
    ReplayingStore {
        page: vec![(
            content_group::content_group_key(&token),
            group_bytes(&members, false),
        )],
        rows,
        scans: AtomicUsize::new(0),
    }
}

fn snapshot_one_group() -> DupPlaneSnapshot {
    let token = hash_of(1);
    let mut groups = HashMap::new();
    groups.insert(
        token,
        PublishedGroup {
            members: vec![(1, 10), (1, 11)],
            overflow: true,
        },
    );
    let mut pointers = HashMap::new();
    pointers.insert(10, token);
    pointers.insert(11, token);
    let mut metas = HashMap::new();
    metas.insert(
        (1, 10),
        MemberMeta {
            mtime_ms: 111,
            path: Some(b"C:\\dup\\a.txt".to_vec()),
        },
    );
    metas.insert(
        (1, 11),
        MemberMeta {
            mtime_ms: 222,
            path: None,
        },
    );
    DupPlaneSnapshot {
        revision: 7,
        pointers,
        groups,
        metas,
        similar: HashMap::new(),
        clusters: HashMap::new(),
    }
}

fn head(revision: u64, groups: u32, metas: u32, similar: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    // v2 header: tests that build a snapshot by hand exercise the stable
    // similar-section layout; v3 only appends a trailing cluster section.
    out.push(VERSION_V2);
    out.extend_from_slice(&revision.to_le_bytes());
    out.extend_from_slice(&groups.to_le_bytes());
    out.extend_from_slice(&metas.to_le_bytes());
    out.extend_from_slice(&similar.to_le_bytes());
    out
}

/// v3 header plus an empty trailing cluster section.
fn head_v3(revision: u64, groups: u32, metas: u32, similar: u32, clusters: u32) -> Vec<u8> {
    let mut out = head(revision, groups, metas, similar);
    out[MAGIC.len()] = VERSION;
    out.extend_from_slice(&clusters.to_le_bytes());
    out
}

/// v1 header shape (no similar section) for backward-compatibility decoding.
fn head_v1(revision: u64, groups: u32, metas: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION_LEGACY);
    out.extend_from_slice(&revision.to_le_bytes());
    out.extend_from_slice(&groups.to_le_bytes());
    out.extend_from_slice(&metas.to_le_bytes());
    out
}

fn similar_entry(object: u64, count: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&object.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out
}

fn entry(token: Hash, overflow: u8, members: &[(u64, u64)]) -> Vec<u8> {
    let mut out = token.to_vec();
    out.push(overflow);
    out.push(members.len() as u8);
    for (root, object) in members {
        out.extend_from_slice(&root.to_le_bytes());
        out.extend_from_slice(&object.to_le_bytes());
    }
    out
}

fn meta_entry(root: u64, object: u64, mtime_ms: u64, path: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&root.to_le_bytes());
    out.extend_from_slice(&object.to_le_bytes());
    out.extend_from_slice(&mtime_ms.to_le_bytes());
    out.extend_from_slice(&(path.len() as u16).to_le_bytes());
    out.extend_from_slice(path);
    out
}

fn snapshot_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("mirror dir")
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| name.starts_with("psdup-") && name.ends_with(".bin"))
        .collect();
    names.sort();
    names
}
// ---------------------------------------------------------------- codec

fn hash_at(index: usize) -> Hash {
    let mut hash = [0u8; 32];
    hash[..8].copy_from_slice(&(index as u64).to_le_bytes());
    hash
}

#[test]
fn snapshot_round_trips_pointers_groups_and_metas() {
    let original = snapshot_one_group();
    let bytes = original.encode().expect("encode");
    let decoded = DupPlaneSnapshot::decode(&bytes).expect("decode");
    assert_eq!(decoded.revision(), 7);
    assert_eq!(decoded.group_count(), 1);
    assert_eq!(decoded.meta_count(), 2);
    assert_eq!(decoded.pointer(10), Some(hash_of(1)));
    assert_eq!(decoded.pointer(11), Some(hash_of(1)));
    assert_eq!(decoded.pointer(12), None);
    let group = decoded.group(&hash_of(1)).expect("group");
    assert_eq!(group.members, vec![(1, 10), (1, 11)]);
    assert!(group.overflow);
    assert_eq!(decoded.group(&hash_of(9)), None);
    assert_eq!(
        decoded.member_meta(1, 10).map(|meta| meta.mtime_ms),
        Some(111)
    );
    assert_eq!(
        decoded
            .member_meta(1, 10)
            .and_then(|meta| meta.path.clone()),
        Some(b"C:\\dup\\a.txt".to_vec())
    );
    assert_eq!(
        decoded.member_meta(1, 11).map(|meta| meta.path.clone()),
        Some(None)
    );
    assert!(decoded.member_meta(2, 10).is_none());
}

#[test]
fn empty_snapshot_encodes_and_decodes_to_empty_lookups() {
    let empty = DupPlaneSnapshot::default();
    assert_eq!(empty.revision(), 0);
    assert_eq!(empty.group_count(), 0);
    assert_eq!(empty.meta_count(), 0);
    assert!(empty.pointer(0).is_none());
    assert!(empty.group(&hash_of(1)).is_none());
    assert!(empty.member_meta(0, 0).is_none());
    let bytes = empty.encode().expect("encode empty");
    assert_eq!(bytes.len(), MAGIC.len() + 1 + 24);
    let decoded = DupPlaneSnapshot::decode(&bytes).expect("decode empty");
    assert_eq!(decoded.group_count(), 0);
    assert_eq!(decoded.meta_count(), 0);
    assert_eq!(decoded.similar_count(), 0);
}

#[test]
fn published_group_to_row_projects_members_and_overflow() {
    let group = PublishedGroup {
        members: vec![(3, 30)],
        overflow: true,
    };
    assert_eq!(
        group.to_row(),
        ContentGroupRow {
            members: vec![(3, 30)],
            overflow: true,
        }
    );
    assert_eq!(
        PublishedGroup::default().to_row(),
        ContentGroupRow::default()
    );
}

#[test]
fn decode_rejects_every_prefix_shorter_than_the_header() {
    let bytes = snapshot_one_group().encode().expect("encode");
    let head_len = MAGIC.len() + 1 + 8 + 12;
    for cut in 0..head_len {
        assert!(
            DupPlaneSnapshot::decode(&bytes[..cut]).is_err(),
            "prefix of {cut} bytes must not decode"
        );
    }
    assert!(DupPlaneSnapshot::decode(&[]).is_err());
}

#[test]
fn decode_rejects_bad_magic_and_unsupported_version() {
    let mut bytes = snapshot_one_group().encode().expect("encode");
    bytes[0] ^= 0xff;
    assert!(
        DupPlaneSnapshot::decode(&bytes)
            .expect_err("magic")
            .contains("magic")
    );
    let mut bytes = snapshot_one_group().encode().expect("encode");
    bytes[MAGIC.len()] = VERSION + 1;
    let error = DupPlaneSnapshot::decode(&bytes).expect_err("version");
    assert!(error.contains("version"), "got {error}");
}

#[test]
fn v3_snapshot_decodes_trailing_cluster_section() {
    let bytes = head_v3(9, 0, 0, 0, 0);
    let decoded = DupPlaneSnapshot::decode(&bytes).expect("decode");
    assert_eq!(decoded.revision(), 9);
    assert!(decoded.clusters.is_empty());

    // A declared cluster count without its 16-byte entries is truncated.
    let truncated = head_v3(9, 0, 0, 0, 1);
    assert!(
        DupPlaneSnapshot::decode(&truncated)
            .expect_err("truncated clusters")
            .contains("cluster count exceeds remaining")
    );
}

#[test]
fn decode_rejects_counts_over_the_hard_caps() {
    let groups_over = head(1, MAX_MIRROR_GROUPS as u32 + 1, 0, 0);
    assert!(
        DupPlaneSnapshot::decode(&groups_over)
            .expect_err("group cap")
            .contains("group count")
    );
    let metas_over = head(1, 0, MAX_MIRROR_METAS as u32 + 1, 0);
    assert!(
        DupPlaneSnapshot::decode(&metas_over)
            .expect_err("meta cap")
            .contains("meta count")
    );
}

#[test]
fn decode_rejects_counts_the_buffer_cannot_hold() {
    // Declared counts are checked against the bytes that actually exist, so a
    // 24-byte buffer cannot advertise a million groups.
    let fake_groups = head(1, 10, 0, 0);
    assert!(
        DupPlaneSnapshot::decode(&fake_groups)
            .expect_err("group size")
            .contains("file size")
    );
    let fake_metas = head(1, 0, 10, 0);
    assert!(
        DupPlaneSnapshot::decode(&fake_metas)
            .expect_err("meta size")
            .contains("remaining bytes")
    );
}

#[test]
fn decode_rejects_a_group_with_too_many_members() {
    let wide: Vec<(u64, u64)> = (0..=CONTENT_GROUP_MAX_MEMBERS as u64)
        .map(|index| (1, index))
        .collect();
    let mut bytes = head(1, 1, 0, 0);
    bytes.extend_from_slice(&entry(hash_of(2), 0, &wide));
    assert!(
        DupPlaneSnapshot::decode(&bytes)
            .expect_err("member cap")
            .contains("member count")
    );
}

#[test]
fn decode_rejects_a_member_total_over_the_meta_cap() {
    // Every group is legal on its own; the aggregate is what the cap protects.
    let groups = MAX_MIRROR_METAS / CONTENT_GROUP_MAX_MEMBERS + 1;
    let one = entry(
        hash_of(3),
        0,
        &((0..64).map(|i| (1, i)).collect::<Vec<_>>()),
    );
    let mut bytes = head(1, groups as u32, 0, 0);
    bytes.reserve(groups * one.len());
    for _ in 0..groups {
        bytes.extend_from_slice(&one);
    }
    assert!(
        DupPlaneSnapshot::decode(&bytes)
            .expect_err("member total")
            .contains("member total")
    );
}

#[test]
fn decode_rejects_every_truncation_of_a_valid_snapshot() {
    let bytes = snapshot_one_group().encode().expect("encode");
    for cut in (MAGIC.len() + 1 + 16)..bytes.len() {
        assert!(
            DupPlaneSnapshot::decode(&bytes[..cut]).is_err(),
            "truncation at {cut} must not decode"
        );
    }
}

#[test]
fn decode_rejects_an_over_long_member_path() {
    let mut bytes = head(1, 0, 1, 0);
    bytes.extend_from_slice(&1u64.to_le_bytes());
    bytes.extend_from_slice(&70u64.to_le_bytes());
    bytes.extend_from_slice(&5u64.to_le_bytes());
    bytes.extend_from_slice(&((ps_ipc::messages::MAX_PATH_LEN + 1) as u16).to_le_bytes());
    assert!(
        DupPlaneSnapshot::decode(&bytes)
            .expect_err("path cap")
            .contains("path length")
    );
}
#[test]
fn decode_maps_a_zero_length_path_to_the_absent_sentinel() {
    let mut bytes = head(7, 0, 2, 0);
    bytes.extend_from_slice(&meta_entry(1, 10, 111, b""));
    bytes.extend_from_slice(&meta_entry(1, 11, 222, b"C:\\dup\\b.txt"));
    let snapshot = DupPlaneSnapshot::decode(&bytes).expect("decode");
    assert_eq!(snapshot.meta_count(), 2);
    assert_eq!(
        snapshot.member_meta(1, 10).map(|meta| meta.mtime_ms),
        Some(111)
    );
    assert_eq!(
        snapshot
            .member_meta(1, 10)
            .and_then(|meta| meta.path.clone()),
        None,
        "a zero-length wire path means the identity row had no path"
    );
    assert_eq!(
        snapshot
            .member_meta(1, 11)
            .and_then(|meta| meta.path.clone()),
        Some(b"C:\\dup\\b.txt".to_vec())
    );
    assert!(snapshot.member_meta(9, 9).is_none());
}

#[test]
fn decode_rejects_trailing_bytes_after_the_declared_entries() {
    let mut bytes = snapshot_one_group().encode().expect("encode");
    bytes.push(0);
    assert!(
        DupPlaneSnapshot::decode(&bytes)
            .expect_err("trailing")
            .contains("trailing bytes")
    );
}

#[test]
fn decode_reads_only_the_low_bit_of_the_overflow_flag() {
    for (flag, expected) in [
        (0u8, false),
        (1, true),
        (2, false),
        (3, true),
        (0xfe, false),
        (0xff, true),
    ] {
        let mut bytes = head(4, 1, 0, 0);
        bytes.extend_from_slice(&entry(hash_of(5), flag, &[(1, 1), (1, 2)]));
        let snapshot = DupPlaneSnapshot::decode(&bytes).expect("decode");
        assert_eq!(
            snapshot.group(&hash_of(5)).expect("group").overflow,
            expected,
            "flag {flag:#x}"
        );
    }
}

#[test]
fn decode_lets_a_repeated_token_win_with_its_last_entry() {
    let mut bytes = head(9, 2, 0, 0);
    bytes.extend_from_slice(&entry(hash_of(6), 0, &[(1, 1), (1, 2)]));
    bytes.extend_from_slice(&entry(hash_of(6), 1, &[(1, 3), (1, 4)]));
    let snapshot = DupPlaneSnapshot::decode(&bytes).expect("decode");
    assert_eq!(snapshot.group_count(), 1);
    let group = snapshot.group(&hash_of(6)).expect("group");
    assert_eq!(group.members, vec![(1, 3), (1, 4)]);
    assert!(group.overflow);
    assert_eq!(snapshot.pointer(1), Some(hash_of(6)));
    assert_eq!(snapshot.pointer(4), Some(hash_of(6)));
}

#[test]
fn encode_rejects_structural_shapes_the_decoder_refuses() {
    let wide = (0..=CONTENT_GROUP_MAX_MEMBERS as u64)
        .map(|index| (1, index))
        .collect::<Vec<_>>();
    let mut groups = HashMap::new();
    groups.insert(
        hash_of(1),
        PublishedGroup {
            members: wide,
            overflow: false,
        },
    );
    let wide_snapshot = DupPlaneSnapshot {
        revision: 1,
        pointers: HashMap::new(),
        groups,
        metas: HashMap::new(),
        similar: HashMap::new(),
        clusters: HashMap::new(),
    };
    assert!(
        wide_snapshot
            .encode()
            .expect_err("member cap")
            .contains("member count")
    );

    let mut metas = HashMap::new();
    metas.insert(
        (1, 1),
        MemberMeta {
            mtime_ms: 1,
            path: Some(vec![b'p'; ps_ipc::messages::MAX_PATH_LEN + 1]),
        },
    );
    let long_path = DupPlaneSnapshot {
        revision: 1,
        pointers: HashMap::new(),
        groups: HashMap::new(),
        metas,
        similar: HashMap::new(),
        clusters: HashMap::new(),
    };
    assert!(
        long_path
            .encode()
            .expect_err("path cap")
            .contains("path length")
    );
}

#[test]
fn encode_refuses_to_size_a_snapshot_beyond_the_reader_cap() {
    // Paths are at the per-entry cap, so a few thousand metas already exceed
    // the whole-file cap. The point of the check is that the size is validated
    // *before* the buffer is allocated.
    let path = vec![b'p'; ps_ipc::messages::MAX_PATH_LEN];
    let mut metas = HashMap::new();
    let mut index = 0usize;
    while (index * (META_ENTRY_OVERHEAD + path.len())) <= MAX_MIRROR_FILE_BYTES as usize {
        metas.insert(
            (index as u64, 0),
            MemberMeta {
                mtime_ms: 0,
                path: Some(path.clone()),
            },
        );
        index += 1;
    }
    let oversized = DupPlaneSnapshot {
        revision: 1,
        pointers: HashMap::new(),
        groups: HashMap::new(),
        metas,
        similar: HashMap::new(),
        clusters: HashMap::new(),
    };
    assert!(
        oversized
            .encode()
            .expect_err("file cap")
            .contains("over cap")
    );
}

#[test]
fn encode_rejects_counts_over_the_decoder_caps() {
    let mut groups = HashMap::new();
    for index in 0..=MAX_MIRROR_GROUPS {
        groups.insert(hash_at(index), PublishedGroup::default());
    }
    let too_many_groups = DupPlaneSnapshot {
        revision: 1,
        pointers: HashMap::new(),
        groups,
        metas: HashMap::new(),
        similar: HashMap::new(),
        clusters: HashMap::new(),
    };
    assert!(
        too_many_groups
            .encode()
            .expect_err("group cap")
            .contains("group count")
    );

    let mut metas = HashMap::new();
    for index in 0..=MAX_MIRROR_METAS as u64 {
        metas.insert(
            (index, 0),
            MemberMeta {
                mtime_ms: 0,
                path: None,
            },
        );
    }
    let too_many_metas = DupPlaneSnapshot {
        revision: 1,
        pointers: HashMap::new(),
        groups: HashMap::new(),
        metas,
        similar: HashMap::new(),
        clusters: HashMap::new(),
    };
    assert!(
        too_many_metas
            .encode()
            .expect_err("meta cap")
            .contains("meta count")
    );
}

#[test]
fn little_endian_readers_reject_offsets_outside_the_buffer() {
    let bytes = [1u8, 2, 3, 4, 5, 6, 7, 8];
    assert_eq!(
        le_u32(&bytes, 0, "x").expect("u32"),
        u32::from_le_bytes([1, 2, 3, 4])
    );
    assert_eq!(
        le_u64(&bytes, 0, "x").expect("u64"),
        u64::from_le_bytes([1, 2, 3, 4, 5, 6, 7, 8])
    );
    assert!(
        le_u32(&bytes, 6, "x")
            .expect_err("short u32")
            .contains("truncated")
    );
    assert!(
        le_u64(&bytes, 2, "x")
            .expect_err("short u64")
            .contains("truncated")
    );
    assert!(
        le_u32(&bytes, usize::MAX, "x")
            .expect_err("offset wrap")
            .contains("offset overflow")
    );
    assert!(
        le_u64(&bytes, usize::MAX, "x")
            .expect_err("offset wrap")
            .contains("offset overflow")
    );
}

#[test]
fn cursor_take_is_bounds_checked_and_counts_remaining_bytes() {
    let mut cursor = Cursor::new(&[0u8; 8]);
    assert_eq!(cursor.remaining(), 8);
    assert_eq!(cursor.take(0).expect("zero take").len(), 0);
    assert_eq!(cursor.take(3).expect("three").len(), 3);
    assert_eq!(cursor.remaining(), 5);
    assert!(cursor.take(6).is_none());
    assert_eq!(cursor.remaining(), 5);
    let mut wrapped = Cursor {
        bytes: &[0u8; 8],
        offset: 4,
    };
    assert!(wrapped.take(usize::MAX).is_none());
    assert_eq!(wrapped.remaining(), 4);
    assert!(Cursor::new(&[]).take(1).is_none());
}
// ---------------------------------------------------------------- publication

#[test]
fn publish_skips_singletons_and_publishes_multi_member_groups() {
    let dir = data_dir("publish-basic");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    store.insert(
        content_group::content_group_key(&hash_of(2)),
        group_bytes(&[(1, 20)], false),
    );
    let report = publish_bounded(&dir, &store, 3, 64, 64).expect("publish");
    assert_eq!(report.revision, 3);
    assert_eq!(report.groups, 1);
    assert_eq!(report.metas, 2);
    assert!(!report.scan_truncated);
    assert_eq!(report.skipped_rows, 0);
    assert!(report.file.exists());
    assert_eq!(
        report.bytes,
        std::fs::metadata(&report.file).expect("metadata").len()
    );

    let loaded = load_current(&dir).expect("load");
    assert_eq!(loaded.revision(), 3);
    assert_eq!(loaded.group_count(), 1);
    assert_eq!(loaded.pointer(10), Some(hash_of(1)));
    assert_eq!(loaded.pointer(20), None);
    let group = loaded.group(&hash_of(1)).expect("group");
    assert_eq!(group.members, vec![(1, 10), (1, 11)]);
    assert!(!group.overflow);
    assert_eq!(
        loaded.member_meta(1, 10).map(|meta| meta.mtime_ms),
        Some(1000)
    );
    assert_eq!(
        loaded.member_meta(1, 11).and_then(|meta| meta.path.clone()),
        Some(b"C:/dup/11.txt".to_vec())
    );
}

#[test]
fn publish_counts_group_rows_it_cannot_decode_as_skipped() {
    let dir = data_dir("publish-skipped");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    store.insert(content_group::content_group_key(&hash_of(4)), vec![9, 9, 9]);
    let report = publish_bounded(&dir, &store, 1, 64, 64).expect("publish");
    assert_eq!(report.skipped_rows, 1);
    assert_eq!(report.groups, 1);
}

#[test]
fn publish_stops_at_the_row_cap_and_reports_the_truncation() {
    let dir = data_dir("publish-row-cap");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    store.insert(
        content_group::content_group_key(&hash_of(2)),
        group_bytes(&[(1, 20), (1, 21)], false),
    );
    let report = publish_bounded(&dir, &store, 1, 1, 1).expect("publish");
    assert_eq!(report.groups, 1);
    assert!(report.scan_truncated);
}

#[test]
fn publish_pages_through_every_group_exactly_once() {
    let dir = data_dir("publish-paging");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    for seed in 2..=3u8 {
        store.insert(
            content_group::content_group_key(&hash_of(seed)),
            group_bytes(&[(1, 20), (1, 21)], false),
        );
    }
    let report = publish_bounded(&dir, &store, 2, 1, 1_000).expect("publish");
    assert_eq!(report.groups, 3);
    assert!(!report.scan_truncated);
    // Group walk: three full pages plus the empty page that proves the walk is
    // finished. Identity walk (`build_similar_plane`): two identity rows at one
    // row per page plus the empty page. The fake store shares one counter.
    assert_eq!(store.scans.load(Ordering::Relaxed), 7);
}

#[test]
fn publish_stops_when_a_replayed_page_cannot_advance_the_cursor() {
    let dir = data_dir("publish-stuck-cursor");
    let store = replaying_store_with_group(hash_of(1));
    let report = publish_bounded(&dir, &store, 5, 1, 1_000).expect("publish");
    // First page advances the cursor; the replay yields a cursor that cannot
    // move forward, so the walk must break instead of spinning forever.
    assert_eq!(store.scans_replayed(), 3);
    assert_eq!(report.groups, 1);
    assert_eq!(report.metas, 2);
    assert!(!report.scan_truncated);
    assert_eq!(load_current(&dir).expect("load").revision(), 5);
}

#[test]
fn publish_reports_a_snapshot_target_it_cannot_replace() {
    let dir = data_dir("publish-snapshot-rename-fail");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    let mirror = dir.join(DUP_MIRROR_DIR);
    // Temp names are process-unique now, so the failure is forced at the shared
    // step instead: a directory squatting on the snapshot name makes the
    // rename onto it fail on every platform.
    std::fs::create_dir_all(mirror.join("psdup-4.bin")).expect("blocking dir");
    let error = publish_bounded(&dir, &store, 4, 64, 64).expect_err("snapshot rename fails");
    assert!(error.contains("dup plane rename failed"), "got {error}");
    assert!(
        temp_files(&mirror).is_empty(),
        "temp files left behind: {:?}",
        temp_files(&mirror)
    );
    assert!(!mirror.join(DUP_MIRROR_CURRENT).exists());
}

#[test]
fn publish_reports_a_pointer_target_it_cannot_replace_and_stays_fail_closed() {
    let dir = data_dir("publish-pointer-rename-fail");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    let mirror = dir.join(DUP_MIRROR_DIR);
    std::fs::create_dir_all(mirror.join(DUP_MIRROR_CURRENT)).expect("blocking dir");
    let error = publish_bounded(&dir, &store, 4, 64, 64).expect_err("pointer rename fails");
    assert!(error.contains("dup plane rename failed"), "got {error}");
    assert!(
        temp_files(&mirror).is_empty(),
        "temp files left behind: {:?}",
        temp_files(&mirror)
    );
    // The data file landed, but nothing points at it: readers keep the old plane.
    assert!(mirror.join("psdup-4.bin").is_file());
    assert!(load_current(&dir).is_none());
}

#[test]
fn publish_rejects_a_group_key_that_is_not_a_hash() {
    let dir = data_dir("publish-bad-key");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    store.insert(
        b"C1\x01\x02".to_vec(),
        group_bytes(&[(1, 5), (1, 6)], false),
    );
    let error = publish_bounded(&dir, &store, 1, 64, 64).expect_err("bad key");
    assert!(error.contains("key malformed"), "got {error}");
}

#[test]
fn publish_reports_a_scan_failure_rather_than_publishing_nothing_quietly() {
    let dir = data_dir("publish-scan-fail");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]).fail_scan();
    let error = publish_bounded(&dir, &store, 1, 64, 64).expect_err("scan fails");
    assert!(error.contains("scan failed"), "got {error}");
    assert!(load_current(&dir).is_none());
}

#[test]
fn publish_reports_a_member_row_read_failure() {
    let dir = data_dir("publish-get-fail");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]).fail_get();
    let error = publish_bounded(&dir, &store, 1, 64, 64).expect_err("state read fails");
    assert!(error.contains("state read failed"), "got {error}");
}

#[test]
fn publish_marks_a_member_without_a_state_row_with_the_fold_sentinel() {
    let dir = data_dir("publish-no-state");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    store
        .rows
        .lock()
        .expect("rows")
        .retain(|key, _| !key.starts_with(b"o"));
    let report = publish_bounded(&dir, &store, 1, 64, 64).expect("publish");
    assert_eq!(report.metas, 2);
    let loaded = load_current(&dir).expect("load");
    assert_eq!(
        loaded.member_meta(1, 10).map(|meta| meta.mtime_ms),
        Some(u64::MAX),
        "an unknown mtime must publish as the sentinel the fold uses"
    );
}

#[test]
fn publish_drops_members_that_have_no_identity_row() {
    let dir = data_dir("publish-no-identity");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    store
        .rows
        .lock()
        .expect("rows")
        .retain(|key, _| key.first() != Some(&b'x'));
    let report = publish_bounded(&dir, &store, 1, 64, 64).expect("publish");
    assert_eq!(report.groups, 1);
    assert_eq!(report.metas, 0);
    let loaded = load_current(&dir).expect("load");
    assert_eq!(loaded.pointer(10), Some(hash_of(1)));
    assert!(loaded.member_meta(1, 10).is_none());
}

#[test]
fn publish_clamps_nonsensical_chunk_and_cap_requests() {
    let dir = data_dir("publish-clamps");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    let roomy = publish_bounded(&dir, &store, 1, usize::MAX, usize::MAX).expect("max caps");
    assert_eq!(roomy.groups, 1);
    assert!(!roomy.scan_truncated);
    let dir2 = data_dir("publish-clamps-zero");
    let tight = publish_bounded(&dir2, &store, 2, 0, 0).expect("zero caps");
    assert_eq!(tight.groups, 1);
    assert!(tight.scan_truncated, "a one-row cap must report truncation");
}

// ---------------------------------------------------------------- similar plane (A3)

/// Store holding identity rows that carry a SimHash `(root, object, sim)`.
fn store_with_sim_rows(rows: &[(u64, u64, u64)]) -> FakeStore {
    let store = FakeStore::default();
    for &(root, object, sim) in rows {
        store.insert(
            identity::identity_key(root, object),
            identity_bytes_with_sim(format!("C:/sim/{object}.txt").as_bytes(), sim),
        );
    }
    store
}

#[test]
fn similar_plane_counts_pairs_at_the_hamming_gate() {
    // Six differing bits is the documented gate; both directions are counted.
    let store = store_with_sim_rows(&[(1, 10, 0), (1, 11, 0x3F)]);
    let (similar, truncated) = build_similar_plane(&store, 8, 1_000).expect("similar");
    assert!(!truncated);
    assert_eq!(similar.get(&10), Some(&1));
    assert_eq!(similar.get(&11), Some(&1));
}

#[test]
fn similar_plane_rejects_pairs_past_the_hamming_gate() {
    let store = store_with_sim_rows(&[(1, 10, 0), (1, 11, 0x7F)]);
    let (similar, truncated) = build_similar_plane(&store, 8, 1_000).expect("similar");
    assert!(!truncated);
    assert!(similar.is_empty(), "unexpected neighbours: {similar:?}");
}

#[test]
fn similar_plane_ignores_rows_without_a_sim_hash() {
    let store = FakeStore::default();
    store.insert(
        identity::identity_key(1, 10),
        identity_bytes_with_sim(b"C:/a", 0),
    );
    store.insert(identity::identity_key(1, 11), identity_bytes(b"C:/b"));
    let (similar, truncated) = build_similar_plane(&store, 8, 1_000).expect("similar");
    assert!(!truncated);
    assert!(similar.is_empty());
}

#[test]
fn similar_plane_skips_identity_rows_that_do_not_decode() {
    let store = store_with_sim_rows(&[(1, 10, 0)]);
    store.insert(identity::identity_key(1, 11), vec![9, 9, 9]);
    let (similar, truncated) = build_similar_plane(&store, 8, 1_000).expect("similar");
    assert!(!truncated);
    assert!(
        similar.is_empty(),
        "a corrupt row must not invent a neighbour"
    );
}

#[test]
fn similar_plane_counts_each_pair_once_across_bands() {
    // Identical hashes share every band; only the lowest shared band may own
    // the pair, otherwise one neighbour would be counted eight times.
    let store = store_with_sim_rows(&[(1, 10, 0), (1, 11, 0)]);
    let (similar, truncated) = build_similar_plane(&store, 8, 1_000).expect("similar");
    assert!(!truncated);
    assert_eq!(similar.get(&10), Some(&1));
    assert_eq!(similar.get(&11), Some(&1));
}

#[test]
fn similar_plane_reports_the_identity_row_cap() {
    let store = store_with_sim_rows(&[(1, 10, 0), (1, 11, 0)]);
    let (similar, truncated) = build_similar_plane(&store, 1, 2).expect("similar");
    assert!(truncated);
    assert_eq!(
        similar.get(&10),
        Some(&1),
        "the pair on the first page still counts"
    );
}

#[test]
fn similar_plane_reports_a_scan_failure() {
    let store = store_with_sim_rows(&[(1, 10, 0)]).fail_scan();
    let error = build_similar_plane(&store, 8, 1_000).expect_err("scan");
    assert!(error.contains("identity scan failed"), "got {error}");
}

#[test]
fn similar_plane_saturates_a_count_at_u16_max() {
    let mut similar = HashMap::new();
    similar.insert(7u64, u16::MAX);
    bump_similar_by(&mut similar, 7, 1);
    assert_eq!(similar.get(&7), Some(&u16::MAX));
    bump_similar_by(&mut similar, 8, 1);
    assert_eq!(similar.get(&8), Some(&1));
}

#[test]
fn similar_pairs_reports_bucket_saturation() {
    // Every row shares band 0, so the band-0 bucket overflows its cap.
    let mut rows: Vec<SimRow> = (0..(SIMILAR_BUCKET_MAX as u64 + 1))
        .map(|index| SimRow {
            hash: index << 8,
            root: 1,
            object: index,
            token: None,
        })
        .collect();
    rows.sort_unstable();
    let (_similar, truncated) = similar_pairs(&rows, u64::MAX);
    assert!(truncated);
}

#[test]
fn similar_pairs_reports_pair_budget_exhaustion() {
    // Two single-member clusters that collide in band 0. The pass charges one
    // visit per member of both clusters, i.e. two units for the pair.
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 1,
            token: None,
        },
        SimRow {
            hash: 1u64 << 8,
            root: 1,
            object: 2,
            token: None,
        },
    ];
    let (similar, truncated) = similar_pairs(&rows, 0);
    assert!(truncated);
    assert!(similar.is_empty());
    let (_similar, truncated) = similar_pairs(&rows, 1);
    assert!(
        truncated,
        "a pair costs both members, so one unit cannot pay"
    );
    let (similar, truncated) = similar_pairs(&rows, 2);
    assert!(
        !truncated,
        "an exactly paid budget must not report truncation"
    );
    assert_eq!(similar.get(&1), Some(&1));
    assert_eq!(similar.get(&2), Some(&1));
}

#[test]
fn similar_pairs_keeps_the_earlier_pairs_when_the_budget_runs_out() {
    // Three distinct hashes that all collide in band 0: the first pair
    // completes, the second attempt hits the exhausted budget and stops.
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 1,
            token: None,
        },
        SimRow {
            hash: 1u64 << 8,
            root: 1,
            object: 2,
            token: None,
        },
        SimRow {
            hash: 2u64 << 8,
            root: 1,
            object: 3,
            token: None,
        },
    ];
    let (similar, truncated) = similar_pairs(&rows, 2);
    assert!(truncated);
    assert_eq!(similar.get(&1), Some(&1));
    assert_eq!(similar.get(&2), Some(&1));
    assert_eq!(similar.get(&3), None);
}

#[test]
fn similar_pairs_never_counts_exact_copies_as_similar() {
    // Same SimHash, same content token: the rows are one exact-copy group and
    // therefore contribute nothing to the similar plane.
    let token = Some(hash_of(7));
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 1,
            token,
        },
        SimRow {
            hash: 0,
            root: 1,
            object: 2,
            token,
        },
    ];
    let (similar, truncated) = similar_pairs(&rows, 0);
    assert!(!truncated);
    assert!(similar.is_empty());
}

#[test]
fn similar_pairs_counts_distinct_content_at_the_same_hash() {
    // Same SimHash but different content tokens: genuinely different files
    // that happen to hash alike, so each is the other's neighbour.
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 1,
            token: Some(hash_of(1)),
        },
        SimRow {
            hash: 0,
            root: 1,
            object: 2,
            token: Some(hash_of(2)),
        },
    ];
    let (similar, truncated) = similar_pairs(&rows, 0);
    assert!(!truncated);
    assert_eq!(similar.get(&1), Some(&1));
    assert_eq!(similar.get(&2), Some(&1));
}

#[test]
fn similar_pairs_excludes_cross_hash_exact_copies() {
    // Two hashes one bit apart but one shared content token: exact copies
    // must not appear as similar even across different SimHash values.
    let token = Some(hash_of(9));
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 1,
            token,
        },
        SimRow {
            hash: 1u64 << 8,
            root: 1,
            object: 2,
            token,
        },
    ];
    let (similar, truncated) = similar_pairs(&rows, 2);
    assert!(!truncated);
    assert!(similar.is_empty());
}

#[test]
fn similar_pairs_keeps_a_huge_exact_cluster_out_of_the_band_buckets() {
    // 3000 distinct content tokens under one SimHash used to overflow the
    // 2048-entry band bucket and truncate the whole plane. Clusters cost one
    // bucket slot and linear time instead.
    let rows: Vec<SimRow> = (0..3_000u64)
        .map(|object| SimRow {
            hash: 0,
            root: 1,
            object,
            token: Some(token_of(object)),
        })
        .collect();
    let (similar, truncated) = similar_pairs(&rows, 0);
    assert!(!truncated);
    assert_eq!(similar.len(), 3_000);
    assert_eq!(similar.get(&0), Some(&2_999));
}

#[test]
fn similar_pairs_never_counts_cross_root_neighbours() {
    // Two different files in two roots share a SimHash. `similar_to` never
    // scans another root, so a cross-root neighbour must not enter the plane:
    // otherwise the badge advertises an expansion that can never resolve.
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 1,
            token: Some(hash_of(1)),
        },
        SimRow {
            hash: 0,
            root: 2,
            object: 2,
            token: Some(hash_of(2)),
        },
    ];
    let (similar, truncated) = similar_pairs(&rows, u64::MAX);
    assert!(!truncated);
    assert!(similar.is_empty());
}

#[test]
fn similar_pairs_never_counts_cross_root_exact_copies() {
    // The same content token in two roots is one file stored twice. It is the
    // duplicate plane's answer, never a similar neighbour on either side.
    let token = Some(hash_of(3));
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 1,
            token,
        },
        SimRow {
            hash: 0,
            root: 2,
            object: 2,
            token,
        },
    ];
    let (similar, truncated) = similar_pairs(&rows, 0);
    assert!(!truncated);
    assert!(similar.is_empty());
}

#[test]
fn similar_plane_keeps_clusters_root_local() {
    // One root holds two distinct files at the same hash; a second root holds
    // an exact copy of one of them. Only the same-root pair is a neighbour and
    // only it may be folded into a cluster.
    let rows = [
        SimRow {
            hash: 0,
            root: 1,
            object: 10,
            token: Some(hash_of(1)),
        },
        SimRow {
            hash: 0,
            root: 1,
            object: 11,
            token: Some(hash_of(2)),
        },
        SimRow {
            hash: 0,
            root: 2,
            object: 20,
            token: Some(hash_of(2)),
        },
    ];
    let plane = similar_plane(&rows, u64::MAX);
    assert!(!plane.truncated);
    assert_eq!(plane.similar.get(&10), Some(&1));
    assert_eq!(plane.similar.get(&11), Some(&1));
    assert_eq!(plane.similar.get(&20), None);
    let left = plane.clusters.get(&10).copied();
    assert!(left.is_some());
    assert_eq!(left, plane.clusters.get(&11).copied());
    assert_eq!(plane.clusters.get(&20), None);
}

#[test]
fn publish_carries_the_similar_plane_into_the_snapshot() {
    let dir = data_dir("publish-similar");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    store.insert(
        identity::identity_key(1, 10),
        identity_bytes_with_sim(b"C:/dup/10.txt", 0),
    );
    store.insert(
        identity::identity_key(1, 11),
        identity_bytes_with_sim(b"C:/dup/11.txt", 0xF),
    );
    let report = publish_bounded(&dir, &store, 1, 64, 1_000).expect("publish");
    assert_eq!(report.similar, 2);
    assert!(!report.similar_truncated);
    let loaded = load_current(&dir).expect("load");
    assert_eq!(loaded.similar(10), Some(1));
    assert_eq!(loaded.similar(11), Some(1));
}

#[test]
fn a_snapshot_roundtrips_its_similar_section() {
    let mut snapshot = DupPlaneSnapshot::default();
    snapshot.similar.insert(10, 2);
    snapshot.similar.insert(11, u16::MAX);
    let bytes = snapshot.encode().expect("encode");
    let decoded = DupPlaneSnapshot::decode(&bytes).expect("decode");
    assert_eq!(decoded.similar_count(), 2);
    assert_eq!(decoded.similar(10), Some(2));
    assert_eq!(decoded.similar(11), Some(u16::MAX));
}

#[test]
fn decode_reads_a_legacy_v1_snapshot_with_no_similar_section() {
    let mut bytes = head_v1(5, 1, 0);
    bytes.extend_from_slice(&entry(hash_of(1), 0, &[(1, 10), (1, 11)]));
    let snapshot = DupPlaneSnapshot::decode(&bytes).expect("decode v1");
    assert_eq!(snapshot.revision(), 5);
    assert_eq!(snapshot.group_count(), 1);
    assert_eq!(snapshot.similar_count(), 0);
    assert!(snapshot.similar(10).is_none());
}

#[test]
fn decode_rejects_a_similar_count_over_the_cap() {
    let bytes = head(1, 0, 0, MAX_MIRROR_SIMILAR as u32 + 1);
    let error = DupPlaneSnapshot::decode(&bytes).expect_err("similar cap");
    assert!(error.contains("similar count"), "got {error}");
}

#[test]
fn decode_rejects_a_similar_count_the_buffer_cannot_hold() {
    let bytes = head(1, 0, 0, 4);
    let error = DupPlaneSnapshot::decode(&bytes).expect_err("similar size");
    assert!(error.contains("remaining bytes"), "got {error}");
}

#[test]
fn decode_rejects_trailing_bytes_after_the_similar_section() {
    let mut bytes = head(1, 0, 0, 1);
    bytes.extend_from_slice(&similar_entry(10, 1));
    bytes.push(0);
    let error = DupPlaneSnapshot::decode(&bytes).expect_err("trailing");
    assert!(error.contains("trailing bytes"), "got {error}");
}

#[test]
fn publish_keeps_two_generations_and_leaves_no_temp_files() {
    let dir = data_dir("publish-generations");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    for revision in 1..=4u64 {
        publish_bounded(&dir, &store, revision, 64, 64).expect("publish");
    }
    assert_eq!(
        snapshot_files(&dir.join(DUP_MIRROR_DIR)),
        vec!["psdup-3.bin".to_owned(), "psdup-4.bin".to_owned()]
    );
    let leftovers = temp_files(&dir.join(DUP_MIRROR_DIR));
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
}

#[test]
fn concurrent_publishes_never_share_a_temp_file_name() {
    // Regression: `current.json.tmp` was a fixed name, so the maintenance tick
    // and an explicit publish raced on it; one `rename` failed with `os error 2`
    // and that pointer flip was dropped.
    let dir = data_dir("publish-concurrent");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    let next_revision = AtomicU64::new(1);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                for _ in 0..5 {
                    let revision = next_revision.fetch_add(1, Ordering::SeqCst);
                    publish_bounded(&dir, &store, revision, 64, 64).expect("concurrent publish");
                }
            });
        }
    });

    let loaded = load_current(&dir).expect("a complete snapshot must stay readable");
    assert!(
        loaded.pointer(10).is_some(),
        "the pointer must name an existing, decodable snapshot"
    );
    assert!(
        temp_files(&dir.join(DUP_MIRROR_DIR)).is_empty(),
        "temp files left behind: {:?}",
        temp_files(&dir.join(DUP_MIRROR_DIR))
    );
    let generations = snapshot_files(&dir.join(DUP_MIRROR_DIR)).len();
    assert!(
        generations <= MIRROR_KEEP_GENERATIONS + 2,
        "snapshot generations must stay bounded by the publisher count, found {generations}"
    );
}

fn temp_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("mirror dir")
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| name.ends_with(".tmp"))
        .collect()
}

// ---------------------------------------------------------------- atomic write / prune

#[test]
fn write_atomic_renames_the_temp_and_leaves_nothing_behind() {
    let dir = data_dir("write-atomic");
    let target = dir.join("a.bin");
    write_atomic(&target, b"hello").expect("write");
    assert_eq!(std::fs::read(&target).expect("read"), b"hello");
    assert!(temp_files(&dir).is_empty());
}

#[test]
fn temp_path_for_is_unique_per_call_and_keeps_the_target_directory() {
    let dir = data_dir("temp-path");
    let target = dir.join("current.json");
    let first = temp_path_for(&target);
    let second = temp_path_for(&target);
    assert_ne!(first, second, "two writers must never share a temp path");
    assert_eq!(first.parent(), Some(dir.as_path()));
    assert_eq!(second.parent(), Some(dir.as_path()));
    let name = first.file_name().and_then(|n| n.to_str()).expect("utf8");
    assert!(name.starts_with("current.json."), "got {name}");
    assert!(name.ends_with(".tmp"), "got {name}");
}

#[test]
fn write_atomic_reports_open_and_rename_failures_and_cleans_up() {
    let dir = data_dir("write-atomic-fail");
    let missing = dir.join("absent").join("x.bin");
    let error = write_atomic(&missing, b"y").expect_err("open must fail");
    assert!(error.contains("temp open failed"), "got {error}");

    let blocker = dir.join("blocker");
    std::fs::create_dir_all(&blocker).expect("blocker dir");
    let error = write_atomic(&blocker, b"y").expect_err("rename must fail");
    assert!(error.contains("rename failed"), "got {error}");
    assert!(
        temp_files(&dir).is_empty(),
        "a failed rename must remove its temp file"
    );
}

#[test]
fn prune_reclaims_a_stale_temp_left_by_a_killed_publisher() {
    let dir = data_dir("sweep-stale-temp");
    let mirror = dir.join(DUP_MIRROR_DIR);
    std::fs::create_dir_all(&mirror).expect("mirror dir");
    let stale = mirror.join("psdup-9.bin.11.tmp");
    std::fs::write(&stale, b"partial snapshot").expect("write");
    set_age(&stale, TEMP_FILE_MAX_AGE_SECS + 60);
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    publish_bounded(&dir, &store, 1, 64, 64).expect("publish");
    assert!(!stale.exists(), "a stale temp must be reclaimed");
}

#[test]
fn prune_keeps_a_fresh_temp_because_a_writer_may_still_own_it() {
    let dir = data_dir("sweep-fresh-temp");
    let mirror = dir.join(DUP_MIRROR_DIR);
    std::fs::create_dir_all(&mirror).expect("mirror dir");
    let fresh = mirror.join("psdup-9.bin.12.tmp");
    std::fs::write(&fresh, b"in flight").expect("write");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    publish_bounded(&dir, &store, 1, 64, 64).expect("publish");
    assert!(fresh.exists(), "a live writer's temp must not be touched");
}

#[test]
fn prune_keeps_a_temp_whose_timestamp_is_in_the_future() {
    // A clock step or a network share can hand out an mtime ahead of now;
    // `elapsed()` then errors and the sweep must leave the file alone
    // instead of guessing an age.
    let dir = data_dir("sweep-future-temp");
    let mirror = dir.join(DUP_MIRROR_DIR);
    std::fs::create_dir_all(&mirror).expect("mirror dir");
    let future = mirror.join("psdup-9.bin.13.tmp");
    std::fs::write(&future, b"future").expect("write");
    let when = std::time::SystemTime::now() + std::time::Duration::from_secs(86_400);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&future)
        .expect("open")
        .set_modified(when)
        .expect("set mtime");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    publish_bounded(&dir, &store, 1, 64, 64).expect("publish");
    assert!(
        future.exists(),
        "an unreadable age must not delete the temp"
    );
}

#[test]
fn sweep_stale_temps_ignores_a_missing_directory() {
    let dir = data_dir("sweep-absent-dir");
    std::fs::create_dir_all(&dir).expect("data dir");
    sweep_stale_temps(&dir.join(DUP_MIRROR_DIR));
    assert!(!dir.join(DUP_MIRROR_DIR).exists());
}

#[test]
fn prune_tolerates_a_stale_temp_it_cannot_delete() {
    // `remove_file` refuses a directory entry on every supported platform,
    // which is the one delete failure the sweep must absorb instead of
    // failing the whole publication.
    let dir = data_dir("sweep-locked-temp");
    let mirror = dir.join(DUP_MIRROR_DIR);
    std::fs::create_dir_all(&mirror).expect("mirror dir");
    let locked = mirror.join("psdup-9.bin.14.tmp");
    std::fs::create_dir_all(&locked).expect("undeletable temp");
    with_trace_sink(|| {
        sweep_stale_temps_older_than(&mirror, std::time::Duration::ZERO);
    });
    assert!(
        locked.exists(),
        "an undeletable temp stays until it can be removed"
    );
    std::fs::remove_dir_all(&locked).expect("cleanup");
}

fn set_age(path: &Path, age_secs: u64) {
    let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open")
        .set_modified(when)
        .expect("set mtime");
}

fn seed_snapshots(dir: &Path, revisions: &[u64]) {
    std::fs::create_dir_all(dir.join(DUP_MIRROR_DIR)).expect("mirror dir");
    for revision in revisions {
        std::fs::write(
            dir.join(DUP_MIRROR_DIR)
                .join(format!("psdup-{revision}.bin")),
            b"body",
        )
        .expect("seed");
    }
}

#[test]
fn prune_keeps_only_the_two_newest_snapshots() {
    let dir = data_dir("prune");
    seed_snapshots(&dir, &[1, 2, 3, 4]);
    std::fs::write(dir.join(DUP_MIRROR_DIR).join("psdup-x.bin"), b"x").expect("noise");
    std::fs::write(dir.join(DUP_MIRROR_DIR).join("psdup-9.bin.tmp"), b"x").expect("noise");
    prune(&dir.join(DUP_MIRROR_DIR), 4).expect("prune");
    assert_eq!(
        snapshot_files(&dir.join(DUP_MIRROR_DIR)),
        vec![
            "psdup-3.bin".to_owned(),
            "psdup-4.bin".to_owned(),
            "psdup-x.bin".to_owned()
        ]
    );
    assert!(dir.join(DUP_MIRROR_DIR).join("psdup-x.bin").exists());
    assert!(dir.join(DUP_MIRROR_DIR).join("psdup-9.bin.tmp").exists());
}

#[test]
fn prune_never_deletes_the_snapshot_named_current() {
    let dir = data_dir("prune-current");
    seed_snapshots(&dir, &[1, 2, 3]);
    prune(&dir.join(DUP_MIRROR_DIR), 1).expect("prune");
    assert_eq!(
        snapshot_files(&dir.join(DUP_MIRROR_DIR)),
        vec![
            "psdup-1.bin".to_owned(),
            "psdup-2.bin".to_owned(),
            "psdup-3.bin".to_owned()
        ],
        "the current snapshot is protected even when it sorts oldest"
    );
}

#[test]
fn prune_reports_a_directory_it_cannot_read() {
    let dir = data_dir("prune-missing");
    let error = prune(&dir.join("absent"), 1).expect_err("missing dir");
    assert!(error.contains("prune failed"), "got {error}");
}

#[test]
fn prune_survives_a_stale_name_it_cannot_remove() {
    let dir = data_dir("prune-stale-dir");
    seed_snapshots(&dir, &[2, 3, 4]);
    std::fs::create_dir_all(dir.join(DUP_MIRROR_DIR).join("psdup-1.bin")).expect("stale dir");
    prune(&dir.join(DUP_MIRROR_DIR), 4).expect("prune tolerates an unremovable stale name");
    assert!(dir.join(DUP_MIRROR_DIR).join("psdup-1.bin").exists());
    assert!(!dir.join(DUP_MIRROR_DIR).join("psdup-2.bin").exists());
}
// ---------------------------------------------------------------- pointer file

fn write_pointer(dir: &Path, revision: u64, file: &str) {
    std::fs::create_dir_all(dir.join(DUP_MIRROR_DIR)).expect("mirror dir");
    std::fs::write(
        dir.join(DUP_MIRROR_DIR).join(DUP_MIRROR_CURRENT),
        format!(
            "{{\"revision\":{revision},\"file\":\"{file}\",\"bytes\":4,\"groups\":1,\"metas\":1}}\n"
        ),
    )
    .expect("pointer");
}

#[test]
fn load_current_fails_closed_when_nothing_or_nothing_readable_is_published() {
    assert!(load_current(&data_dir("load-none")).is_none());
    let dir = data_dir("load-binary");
    std::fs::create_dir_all(dir.join(DUP_MIRROR_DIR)).expect("mirror dir");
    std::fs::write(
        dir.join(DUP_MIRROR_DIR).join(DUP_MIRROR_CURRENT),
        [0xff, 0xff, 0xff],
    )
    .expect("binary pointer");
    assert!(load_current(&dir).is_none());
}

#[test]
fn load_current_refuses_pointers_that_name_anything_but_our_own_snapshots() {
    for name in [
        "../evil.bin",
        "psdup-x.bin",
        "psdup-.bin",
        "sub/psdup-1.bin",
        "C:\\Windows\\evil.bin",
    ] {
        let dir = data_dir("load-name");
        write_pointer(&dir, 1, name);
        std::fs::write(dir.join(DUP_MIRROR_DIR).join("psdup-1.bin"), b"body").expect("body");
        assert!(load_current(&dir).is_none(), "{name} must never be read");
    }
}

#[test]
fn load_current_refuses_a_snapshot_larger_than_the_reader_cap() {
    with_trace_sink(|| {
        let dir = data_dir("load-oversize");
        write_pointer(&dir, 9, "psdup-9.bin");
        let file = dir.join(DUP_MIRROR_DIR).join("psdup-9.bin");
        let handle = std::fs::File::create(&file).expect("sparse file");
        handle
            .set_len(MAX_MIRROR_FILE_BYTES + 1)
            .expect("extend beyond cap");
        drop(handle);
        assert!(load_current(&dir).is_none());
    });
}

#[test]
fn load_current_requires_the_pointer_and_body_to_agree() {
    let dir = data_dir("load-agree");
    let body = snapshot_one_group().encode().expect("encode");
    write_pointer(&dir, 9, "psdup-9.bin");
    std::fs::write(dir.join(DUP_MIRROR_DIR).join("psdup-9.bin"), &body).expect("body");
    assert!(
        load_current(&dir).is_none(),
        "a body whose revision disagrees is not trusted"
    );

    write_pointer(&dir, 7, "psdup-7.bin");
    std::fs::write(dir.join(DUP_MIRROR_DIR).join("psdup-7.bin"), &body).expect("body");
    let loaded = load_current(&dir).expect("agreeing pointer and body load");
    assert_eq!(loaded.revision(), 7);

    std::fs::write(dir.join(DUP_MIRROR_DIR).join("psdup-7.bin"), b"junk").expect("junk");
    assert!(
        load_current(&dir).is_none(),
        "an undecodable body fails closed"
    );

    std::fs::remove_file(dir.join(DUP_MIRROR_DIR).join("psdup-7.bin")).expect("remove body");
    assert!(load_current(&dir).is_none(), "a missing body fails closed");

    write_pointer(&dir, 7, "psdup-7.bin");
    std::fs::remove_file(dir.join(DUP_MIRROR_DIR).join(DUP_MIRROR_CURRENT)).expect("remove ptr");
    assert!(
        load_current(&dir).is_none(),
        "a missing pointer fails closed"
    );
}

#[test]
fn json_helpers_reject_missing_fields_and_unparsable_values() {
    assert_eq!(
        json_number(r#"{"revision":42,"file":"x"}"#, "revision"),
        Some(42)
    );
    assert!(json_number("{}", "revision").is_none());
    assert!(json_number(r#"{"revision":}"#, "revision").is_none());
    assert!(json_number(r#"{"revision":99999999999999999999999}"#, "revision").is_none());
    assert_eq!(
        json_string(r#"{"file":"psdup-1.bin"}"#, "file").as_deref(),
        Some("psdup-1.bin")
    );
    assert!(json_string("{}", "file").is_none());
    assert!(json_string(r#"{"file":"unclosed"#, "file").is_none());
}

// ---------------------------------------------------------------- query mirror

fn age_mirror_clock(source: &MirrorSource) {
    let mut guard = source
        .last_probe
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Instant::now() - Duration::from_millis(MIRROR_REFRESH_MS + 500);
}

#[test]
fn mirror_starts_empty_and_advances_only_when_the_refresh_clock_expires() {
    let dir = data_dir("mirror-advance");
    let source = MirrorSource::new(&dir);
    assert_eq!(source.snapshot().group_count(), 0);

    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    publish_bounded(&dir, &store, 5, 64, 64).expect("publish");
    assert_eq!(
        source.snapshot().group_count(),
        0,
        "a fresh clock must not re-read the pointer on every lookup"
    );
    age_mirror_clock(&source);
    let advanced = source.snapshot();
    assert_eq!(advanced.group_count(), 1);
    assert_eq!(advanced.revision(), 5);
    assert_eq!(DupPlane::mirror(&dir).view().pointer(10), Some(hash_of(1)));
}

#[test]
fn mirror_keeps_the_last_good_snapshot_when_the_pointer_disappears() {
    let dir = data_dir("mirror-keep");
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    publish_bounded(&dir, &store, 6, 64, 64).expect("publish");
    let source = MirrorSource::new(&dir);
    assert_eq!(source.snapshot().revision(), 6);
    std::fs::remove_file(dir.join(DUP_MIRROR_DIR).join(DUP_MIRROR_CURRENT)).expect("remove ptr");
    age_mirror_clock(&source);
    assert_eq!(source.snapshot().revision(), 6);
    assert_eq!(source.snapshot().group_count(), 1);
}

#[test]
fn refresh_due_allows_exactly_one_probe_per_interval() {
    let clock = Mutex::new(Instant::now());
    assert!(!refresh_due(&clock), "a brand new clock is not due");
    *clock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Instant::now() - Duration::from_millis(MIRROR_REFRESH_MS + 500);
    assert!(refresh_due(&clock), "an expired clock is due once");
    assert!(
        !refresh_due(&clock),
        "and the probe itself resets the clock"
    );
}

#[test]
fn refresh_due_recovers_from_a_poisoned_clock() {
    let clock = Arc::new(Mutex::new(
        Instant::now() - Duration::from_millis(MIRROR_REFRESH_MS + 500),
    ));
    let poisoned = Arc::clone(&clock);
    let _ = std::thread::spawn(move || {
        let _guard = poisoned.lock().expect("clock");
        panic!("poison the refresh clock");
    })
    .join();
    assert!(clock.lock().is_err(), "clock must be poisoned");
    assert!(refresh_due(&clock), "a poisoned clock still reports due");
    assert!(!refresh_due(&clock), "and still throttles after the probe");
}

#[test]
fn mirror_advances_through_poisoned_locks_and_logs_the_new_revision() {
    let dir = data_dir("mirror-poisoned");
    let source = Arc::new(MirrorSource::new(&dir));
    let poisoned = Arc::clone(&source);
    let _ = std::thread::spawn(move || {
        let _guard = poisoned.current.write().expect("mirror write");
        panic!("poison the mirror lock");
    })
    .join();
    assert!(
        source.current.read().is_err(),
        "mirror lock must be poisoned"
    );

    let snapshot = snapshot_one_group();
    std::fs::create_dir_all(dir.join(DUP_MIRROR_DIR)).expect("mirror dir");
    std::fs::write(
        dir.join(DUP_MIRROR_DIR).join("psdup-7.bin"),
        snapshot.encode().expect("encode"),
    )
    .expect("snapshot");
    write_pointer(&dir, 7, "psdup-7.bin");
    age_mirror_clock(&source);

    let advanced = with_trace_sink(|| source.snapshot());
    assert_eq!(advanced.revision(), 7);
    assert_eq!(advanced.group_count(), 1);
    assert_eq!(source.snapshot().revision(), 7);
}

// ---------------------------------------------------------------- fold views

#[test]
fn the_fold_sees_the_same_answers_from_state_and_from_a_published_mirror() {
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]);
    let plane = DupPlane::state(Arc::new(store));
    let view = plane.view();
    assert_eq!(view.pointer(10), Some(hash_of(1)));
    assert_eq!(view.pointer(99), None);
    let row = view.group_row(&hash_of(1)).expect("state row");
    assert_eq!(row.members, vec![(1, 10), (1, 11)]);
    assert!(view.group_row(&hash_of(7)).is_none());
    assert_eq!(view.member_mtime(1, 10), Some(1000));
    assert_eq!(view.member_mtime(1, 99), None);
    assert_eq!(view.member_path(1, 11), Some(b"C:/dup/11.txt".to_vec()));
    assert_eq!(view.member_path(1, 99), None);

    let mirror = DupView::Mirror(Arc::new(snapshot_one_group()));
    assert_eq!(mirror.pointer(10), Some(hash_of(1)));
    assert_eq!(mirror.pointer(99), None);
    assert_eq!(
        mirror.group_row(&hash_of(1)).expect("mirror row").members,
        vec![(1, 10), (1, 11)]
    );
    assert!(mirror.group_row(&hash_of(7)).is_none());
    assert_eq!(mirror.member_mtime(1, 10), Some(111));
    assert_eq!(mirror.member_mtime(9, 9), None);
    assert_eq!(mirror.member_path(1, 10), Some(b"C:\\dup\\a.txt".to_vec()));
    assert_eq!(mirror.member_path(1, 11), None, "a meta without a path");
    assert_eq!(mirror.member_path(9, 9), None);
}

#[test]
fn the_state_plane_reports_unreadable_rows_as_unknown() {
    let store = store_with_group(hash_of(1), &[(1, 10), (1, 11)]).fail_get();
    let plane = DupPlane::state(Arc::new(store));
    let view = plane.view();
    assert_eq!(view.pointer(10), None);
    assert_eq!(view.group_row(&hash_of(1)), None);
    assert_eq!(view.member_mtime(1, 10), None);
    assert_eq!(view.member_path(1, 10), None);
}

#[test]
fn load_current_refuses_a_pointer_file_above_its_cap() {
    with_trace_sink(|| {
        let dir = data_dir("load-pointer-cap");
        std::fs::create_dir_all(dir.join(DUP_MIRROR_DIR)).expect("mirror dir");
        let mut pointer = b"{\"revision\":1,\"file\":\"psdup-1.bin\"}".to_vec();
        pointer.resize(
            usize::try_from(DUP_POINTER_MAX_BYTES).expect("cap fits") + 2,
            b' ',
        );
        std::fs::write(dir.join(DUP_MIRROR_DIR).join(DUP_MIRROR_CURRENT), &pointer)
            .expect("oversized pointer");
        assert!(
            load_current(&dir).is_none(),
            "an oversized pointer is refused"
        );
    });
}
