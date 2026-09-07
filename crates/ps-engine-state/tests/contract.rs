//! Contract tests shared by every EngineStateStore backend (crates rule §20).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ps_engine_state::{
    EngineStateStore, JournalConfig, JournalState, RedbState, StateBackend, StateError,
    open_state_store, u64_key,
};

fn tmp_run_dir(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let id = format!(
        "{name}-{}-{}-{}",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-engine-state")
        .join(format!("{backend}-{id}", backend = name));
    std::fs::create_dir_all(&dir).expect("create _tmp run dir");
    dir
}

fn kv(n: u64, value: u8) -> (Vec<u8>, Vec<u8>) {
    (u64_key(n).to_vec(), vec![value; 24])
}

fn contract(
    store: Box<dyn EngineStateStore>,
    reopen: PathBuf,
    fresh: fn(&Path) -> Box<dyn EngineStateStore>,
) {
    // empty range + missing key
    assert_eq!(store.scan_range(&[0], &[1], 10).unwrap().len(), 0);
    assert_eq!(store.get(&kv(7, 0).0).unwrap(), None);

    // single put via batch, visible immediately
    store.put_batch(&[kv(7, 1)]).unwrap();
    assert_eq!(
        store.get(&kv(7, 0).0).unwrap().as_deref(),
        Some(&[1u8; 24][..])
    );

    // batch overwrite
    store.put_batch(&[kv(7, 2), kv(8, 3)]).unwrap();
    assert_eq!(
        store.get(&kv(7, 0).0).unwrap().as_deref(),
        Some(&[2u8; 24][..])
    );
    assert_eq!(
        store.get(&kv(8, 0).0).unwrap().as_deref(),
        Some(&[3u8; 24][..])
    );
    assert_eq!(store.entry_count().unwrap(), 2);

    // ordered bounded scan
    for n in 0..64u64 {
        store.put_batch(&[kv(n, 9)]).unwrap();
    }
    let scan = store.scan_range(&u64_key(10), &u64_key(20), 100).unwrap();
    assert_eq!(scan.len(), 10);
    assert!(scan.windows(2).all(|w| w[0].0 < w[1].0));

    // max_items hard cap
    let capped = store.scan_range(&u64_key(0), &u64_key(64), 5).unwrap();
    assert_eq!(capped.len(), 5);

    // empty window
    assert_eq!(
        store
            .scan_range(&u64_key(1000), &u64_key(1000), 5)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        store.scan_range(&[9], &[5], 10).unwrap().len(),
        0,
        "start>=end"
    );

    // delete semantics incl. previously absent key
    store
        .remove_batch(&[kv(9, 0).0.clone(), kv(9999, 0).0])
        .unwrap();
    assert_eq!(store.get(&kv(9, 0).0).unwrap(), None);
    assert_eq!(store.entry_count().unwrap(), 63);

    // reopen: durability without any explicit close-time flush; the 0..64
    // bulk loop makes every 0..=63 key hold value [9u8; 24] (last write won)
    drop(store);
    let reopened = fresh(&reopen);
    assert_eq!(reopened.entry_count().unwrap(), 63);
    assert_eq!(
        reopened.get(&kv(7, 0).0).unwrap().as_deref(),
        Some(&[9u8; 24][..])
    );
    assert_eq!(reopened.get(&kv(9, 0).0).unwrap(), None);
    let rescan = reopened.scan_range(&u64_key(30), &u64_key(33), 10).unwrap();
    assert_eq!(rescan.len(), 3);
}

fn redb_fresh(dir: &Path) -> Box<dyn EngineStateStore> {
    Box::new(RedbState::open(dir.join("engine.redb")).unwrap())
}

fn journal_fresh(dir: &Path) -> Box<dyn EngineStateStore> {
    Box::new(
        JournalState::open(
            dir,
            JournalConfig {
                compact_after_bytes: 1024, // force compaction during the test
                ..JournalConfig::default()
            },
        )
        .unwrap(),
    )
}

fn assert_store_error_matches(err: &StateError) {
    assert!(matches!(err, StateError::Corrupt(_) | StateError::Other(_)));
}

#[test]
fn redb_backend_contract() {
    let dir = tmp_run_dir("redb");
    let store = open_state_store(StateBackend::Redb, &dir).unwrap();
    contract(store, dir.clone(), redb_fresh);
}

#[test]
fn journal_backend_contract() {
    let dir = tmp_run_dir("journal");
    let store = open_state_store(StateBackend::Journal, &dir).unwrap();
    contract(store, dir.clone(), journal_fresh);
}

#[test]
fn journal_survives_snapshot_plus_wal_roundtrip() {
    let dir = tmp_run_dir("journal-compact");
    let store = JournalState::open(
        &dir,
        JournalConfig {
            compact_after_bytes: 1024, // force compaction during fills
            ..JournalConfig::default()
        },
    )
    .unwrap();
    for n in 0..500u64 {
        store.put_batch(&[kv(n, 4)]).unwrap();
    }
    store.compact_now().unwrap();
    store.remove_batch(&[kv(1, 0).0, kv(2, 0).0]).unwrap();
    // tombstone after snapshot must survive reopen too
    let fresh = journal_fresh(&dir);
    assert_eq!(fresh.entry_count().unwrap(), 498);
    assert_eq!(fresh.get(&kv(1, 0).0).unwrap(), None);
    assert_eq!(
        fresh.get(&kv(499, 0).0).unwrap().as_deref(),
        Some(&[4u8; 24][..])
    );
}

#[test]
fn journal_cut_tail_is_ignored_and_healed() {
    let dir = tmp_run_dir("journal-cut");
    let store = journal_fresh(&dir);
    for n in 0..50u64 {
        store.put_batch(&[kv(n, 6)]).unwrap();
    }
    drop(store);
    // simulate torn tail: chop the final record mid-payload
    let wal = dir.join("state.wal");
    let mut data = std::fs::read(&wal).unwrap();
    let cut = data.len() - 7;
    data.truncate(cut);
    std::fs::write(&wal, &data).unwrap();
    let healed = journal_fresh(&dir);
    assert_eq!(healed.entry_count().unwrap(), 49);
    assert_eq!(healed.get(&kv(49, 0).0).unwrap(), None);
}

#[test]
fn journal_corrupt_record_is_reported() {
    let dir = tmp_run_dir("journal-corrupt");
    let store = JournalState::open(&dir, JournalConfig::default()).unwrap();
    for n in 0..10u64 {
        store.put_batch(&[kv(n, 8)]).unwrap();
    }
    drop(store);
    let wal = dir.join("state.wal");
    let mut data = std::fs::read(&wal).unwrap();
    // flip a byte inside the first record's KEY to guarantee a crc break
    data[12 + 4] ^= 0xFF;
    std::fs::write(&wal, &data).unwrap();
    match JournalState::open(&dir, JournalConfig::default()) {
        Err(e) => assert_store_error_matches(&e),
        Ok(fresh) => panic!("corrupted wal accepted: {}", fresh.entry_count().unwrap()),
    }
}

#[test]
fn journal_empty_value_distinct_from_absent() {
    let dir = tmp_run_dir("journal-empty");
    let store = journal_fresh(&dir);
    store
        .put_batch(&[(u64_key(5).to_vec(), Vec::new())])
        .unwrap();
    assert_eq!(store.get(&u64_key(5)).unwrap(), Some(Vec::new()));
    drop(store);
    let fresh = journal_fresh(&dir);
    assert_eq!(fresh.get(&u64_key(5)).unwrap(), Some(Vec::new()));
}

#[test]
fn redb_empty_value_distinct_from_absent() {
    let dir = tmp_run_dir("redb-empty");
    let store = redb_fresh(&dir);
    store
        .put_batch(&[(u64_key(5).to_vec(), Vec::new())])
        .unwrap();
    assert_eq!(store.get(&u64_key(5)).unwrap(), Some(Vec::new()));
    drop(store);
    let fresh = redb_fresh(&dir);
    assert_eq!(fresh.get(&u64_key(5)).unwrap(), Some(Vec::new()));
}

#[test]
fn batch_ordering_last_write_wins() {
    fn order_contract(backend: StateBackend, fresh: fn(&Path) -> Box<dyn EngineStateStore>) {
        let dir = tmp_run_dir("lww");
        let store = open_state_store(backend, &dir).unwrap();
        store.put_batch(&[kv(1, 1), kv(1, 2), kv(1, 3)]).unwrap();
        assert_eq!(
            store.get(&kv(1, 0).0).unwrap().as_deref(),
            Some(&[3u8; 24][..])
        );
        drop(store);
        let fresh = fresh(&dir);
        assert_eq!(
            fresh.get(&kv(1, 0).0).unwrap().as_deref(),
            Some(&[3u8; 24][..])
        );
    }
    order_contract(StateBackend::Redb, redb_fresh);
    order_contract(StateBackend::Journal, journal_fresh);
}
