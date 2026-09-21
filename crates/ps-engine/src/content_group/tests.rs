use super::*;
use ps_engine_state::{StateBackend, StateError, open_state_store};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Default)]
struct FakeStore {
    rows: Mutex<HashMap<Vec<u8>, Vec<u8>>>,
    fail_get: std::sync::atomic::AtomicBool,
    fail_put: std::sync::atomic::AtomicBool,
    fail_remove: std::sync::atomic::AtomicBool,
    fail_scan: std::sync::atomic::AtomicBool,
    put_calls: std::sync::atomic::AtomicUsize,
    remove_calls: std::sync::atomic::AtomicUsize,
}

impl FakeStore {
    fn with_row(self, key: Vec<u8>, value: Vec<u8>) -> Self {
        self.rows.lock().expect("rows").insert(key, value);
        self
    }
    fn fail_get(self) -> Self {
        self.fail_get
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self
    }
    fn fail_put(self) -> Self {
        self.fail_put
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self
    }
    fn fail_remove(self) -> Self {
        self.fail_remove
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self
    }
    fn fail_scan(self) -> Self {
        self.fail_scan
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self
    }
}

impl EngineStateStore for FakeStore {
    fn get(&self, key: &[u8]) -> ps_engine_state::Result<Option<Vec<u8>>> {
        if self.fail_get.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StateError::Other("fake get".into()));
        }
        Ok(self.rows.lock().expect("rows").get(key).cloned())
    }
    fn put_batch(&self, batch: &[(Vec<u8>, Vec<u8>)]) -> ps_engine_state::Result<()> {
        self.put_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.fail_put.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StateError::Other("fake put".into()));
        }
        let mut rows = self.rows.lock().expect("rows");
        for (key, value) in batch {
            rows.insert(key.clone(), value.clone());
        }
        Ok(())
    }
    fn remove_batch(&self, keys: &[Vec<u8>]) -> ps_engine_state::Result<()> {
        self.remove_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.fail_remove.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StateError::Other("fake remove".into()));
        }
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
        if self.fail_scan.load(std::sync::atomic::Ordering::Relaxed) {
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

fn tmp_dir(name: &str) -> PathBuf {
    crate::test_support::tmp_dir("ps-engine-content-group", name)
}

fn store_at(name: &str) -> Box<dyn EngineStateStore> {
    open_state_store(StateBackend::Redb, &tmp_dir(name)).expect("state store opens")
}

fn hash_of(seed: u8) -> Hash {
    let mut hash = [0u8; 32];
    hash[0] = seed;
    hash
}

#[test]
fn group_row_encodes_members_and_overflow_flag() {
    let empty = ContentGroupRow::default();
    assert_eq!(
        ContentGroupRow::decode(&empty.encode()).as_ref(),
        Some(&empty)
    );
    let row = ContentGroupRow {
        members: vec![(1, 12), (2, 34)],
        overflow: false,
    };
    assert_eq!(ContentGroupRow::decode(&row.encode()), Some(row));
    let saturated = ContentGroupRow {
        members: (0..CONTENT_GROUP_MAX_MEMBERS)
            .map(|i| (i as u64, i as u64))
            .collect(),
        overflow: true,
    };
    assert_eq!(
        ContentGroupRow::decode(&saturated.encode()),
        Some(saturated)
    );
}

#[test]
fn group_row_rejects_truncated_and_oversized() {
    assert_eq!(ContentGroupRow::decode(&[]), None);
    assert_eq!(ContentGroupRow::decode(&[2, 0]), None);
    // claimed 1 member, 16 bytes payload promised, 15 present
    let malformed = ContentGroupRow {
        members: vec![(1, 1)],
        overflow: false,
    };
    let mut bytes = malformed.encode();
    bytes.pop();
    assert_eq!(ContentGroupRow::decode(&bytes), None);
}

#[test]
fn remove_all_state_rows_clears_group_and_pointer_keyspaces() {
    let store = store_at("remove-all-rows");
    let coordinator = ContentGroupCoordinator::new();
    let first = hash_of(11);
    let second = hash_of(12);
    coordinator.apply(
        store.as_ref(),
        &[
            GroupDelta::Join(ConfirmedMember {
                hash: first,
                member: (1, 10),
            }),
            GroupDelta::Join(ConfirmedMember {
                hash: second,
                member: (2, 20),
            }),
        ],
    );
    let unrelated_key = b"O1keep".to_vec();
    store
        .put_batch(&[(unrelated_key.clone(), b"keep".to_vec())])
        .expect("unrelated row");

    let removed = remove_all_state_rows(store.as_ref(), 1, 10).expect("clear groups");
    assert_eq!(removed, 4, "two group rows plus two pointer rows");
    assert!(
        store
            .get(&content_group_key(&first))
            .expect("get")
            .is_none()
    );
    assert!(
        store
            .get(&content_group_key(&second))
            .expect("get")
            .is_none()
    );
    assert!(store.get(&member_pointer_key(10)).expect("get").is_none());
    assert!(store.get(&member_pointer_key(20)).expect("get").is_none());
    assert!(store.get(&unrelated_key).expect("get").is_some());
}

#[test]
fn remove_all_state_rows_stops_at_cap() {
    let store = store_at("remove-all-cap");
    let coordinator = ContentGroupCoordinator::new();
    for seed in 1..=5 {
        coordinator.apply(
            store.as_ref(),
            &[GroupDelta::Join(ConfirmedMember {
                hash: hash_of(seed),
                member: (1, u64::from(seed)),
            })],
        );
    }
    let err = remove_all_state_rows(store.as_ref(), 2, 3)
        .expect_err("three-row cap must stop before five group+pointer rows");
    assert!(err.contains("exceeded"), "typed cap error: {err}");
}

#[test]
fn join_creates_group_and_pointer_then_leave_cleans_both() {
    let store = store_at("join-leave-basic");
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(7);
    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (3, 91),
        })],
    );
    let row = store.get(&content_group_key(&hash)).expect("row get");
    assert_eq!(
        ContentGroupRow::decode(&row.expect("row exists")),
        Some(ContentGroupRow {
            members: vec![(3, 91)],
            overflow: false
        })
    );
    assert_eq!(
        store
            .get(&member_pointer_key(91))
            .expect("pointer get")
            .expect("pointer exists"),
        hash.to_vec()
    );

    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Leave {
            hash,
            member: (3, 91),
        }],
    );
    assert!(store.get(&content_group_key(&hash)).expect("get").is_none());
    assert!(store.get(&member_pointer_key(91)).expect("get").is_none());
}

#[test]
fn join_across_roots_accumulates_and_leave_dedupes_members() {
    let store = store_at("join-multi-root");
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(2);
    for (root, obj) in [(3u64, 91u64), (9, 137), (3, 42)] {
        coordinator.apply(
            store.as_ref(),
            &[GroupDelta::Join(ConfirmedMember {
                hash,
                member: (root, obj),
            })],
        );
    }
    let bytes = store
        .get(&content_group_key(&hash))
        .expect("get")
        .expect("row");
    assert_eq!(
        ContentGroupRow::decode(&bytes),
        Some(ContentGroupRow {
            members: vec![(3, 91), (9, 137), (3, 42)],
            overflow: false
        })
    );
    // Same-object re-join (re-scan) stays a single member.
    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (9, 137),
        })],
    );
    let bytes = store
        .get(&content_group_key(&hash))
        .expect("get")
        .expect("row");
    assert_eq!(
        ContentGroupRow::decode(&bytes).expect("row").members.len(),
        3
    );

    // Dropping one member of three keeps the group alive with the
    // remaining two.
    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Leave {
            hash,
            member: (3, 91),
        }],
    );
    let bytes = store
        .get(&content_group_key(&hash))
        .expect("get")
        .expect("row");
    let row = ContentGroupRow::decode(&bytes).expect("row");
    assert_eq!(row.members, vec![(9, 137), (3, 42)]);
    assert!(store.get(&member_pointer_key(91)).expect("get").is_none());
    assert!(store.get(&member_pointer_key(137)).expect("get").is_some());
}

#[test]
fn member_cap_holds_at_64_and_sets_overflow() {
    let store = store_at("join-cap");
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(1);
    for index in 0..(CONTENT_GROUP_MAX_MEMBERS as u64 + 5) {
        coordinator.apply(
            store.as_ref(),
            &[GroupDelta::Join(ConfirmedMember {
                hash,
                member: (1, index + 1),
            })],
        );
    }
    let bytes = store
        .get(&content_group_key(&hash))
        .expect("get")
        .expect("row");
    let row = ContentGroupRow::decode(&bytes).expect("row");
    assert_eq!(
        row.members.len(),
        CONTENT_GROUP_MAX_MEMBERS,
        "membership freezes at the cap"
    );
    assert!(row.overflow, "cap saturation sets the honest overflow flag");
    // Pointer rows still exist for every joined member (fold works).
    assert!(
        store
            .get(&member_pointer_key(CONTENT_GROUP_MAX_MEMBERS as u64 + 5))
            .expect("get")
            .is_some()
    );
}

#[test]
fn leave_below_the_cap_clears_a_stale_overflow_claim() {
    let store = store_at("leave-clears-overflow");
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(28);
    for index in 0..(CONTENT_GROUP_MAX_MEMBERS as u64 + 1) {
        coordinator.apply(
            store.as_ref(),
            &[GroupDelta::Join(ConfirmedMember {
                hash,
                member: (1, index + 1),
            })],
        );
    }
    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Leave {
            hash,
            member: (1, 1),
        }],
    );
    let row = ContentGroupRow::decode(
        &store
            .get(&content_group_key(&hash))
            .expect("get")
            .expect("row"),
    )
    .expect("row");
    assert_eq!(row.members.len(), CONTENT_GROUP_MAX_MEMBERS - 1);
    assert!(
        !row.overflow,
        "a live group below the cap must not claim unseen members"
    );
}

#[test]
fn encode_freezes_oversized_memory_rows_at_the_storage_cap() {
    let row = ContentGroupRow {
        members: (0..=CONTENT_GROUP_MAX_MEMBERS as u64)
            .map(|index| (index, index))
            .collect(),
        overflow: false,
    };
    let decoded = ContentGroupRow::decode(&row.encode()).expect("truncated row decodes");
    assert_eq!(decoded.members.len(), CONTENT_GROUP_MAX_MEMBERS);
    assert_eq!(decoded.members.last().copied(), Some((63, 63)));
    assert!(!decoded.overflow);
}

#[test]
fn pointer_available_for_members_removed_from_ever_missing_group_row() {
    let store = store_at("pointer-first");
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(9);
    // Leave before any join: no group row yet; leave must not error
    // and must be a no-op for pointers that do not exist.
    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Leave {
            hash,
            member: (1, 1),
        }],
    );
    assert!(store.get(&member_pointer_key(1)).expect("get").is_none());
    // Joining later still works (the earlier leave left no tombstone).
    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 1),
        })],
    );
    assert!(store.get(&content_group_key(&hash)).expect("get").is_some());
}

#[test]
fn group_member_update_batch_covering_multiple_hashes_grouped() {
    // Batches spanning several contents all land under one lock scope.
    let store = store_at("join-batch");
    let coordinator = ContentGroupCoordinator::new();
    let first = hash_of(1);
    let second = hash_of(2);
    coordinator.apply(
        store.as_ref(),
        &[
            GroupDelta::Join(ConfirmedMember {
                hash: first,
                member: (1, 10),
            }),
            GroupDelta::Join(ConfirmedMember {
                hash: second,
                member: (1, 20),
            }),
        ],
    );
    assert!(
        store
            .get(&content_group_key(&first))
            .expect("get")
            .is_some()
    );
    assert!(
        store
            .get(&content_group_key(&second))
            .expect("get")
            .is_some()
    );
}

#[test]
fn group_row_rejects_member_count_above_the_hard_cap() {
    let mut bytes = vec![(CONTENT_GROUP_MAX_MEMBERS + 1) as u16]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.push(0);
    bytes.extend_from_slice(&vec![0u8; std::mem::size_of::<MemberId>()]);
    assert_eq!(ContentGroupRow::decode(&bytes), None);
}

#[test]
fn coordinator_leave_reports_each_store_write_failure() {
    let hash = hash_of(26);
    let last_row = ContentGroupRow {
        members: vec![(1, 1)],
        overflow: false,
    };
    let last_store = FakeStore::default()
        .with_row(content_group_key(&hash), last_row.encode())
        .with_row(member_pointer_key(1), hash.to_vec())
        .fail_remove();
    ContentGroupCoordinator::new().apply(
        &last_store,
        &[GroupDelta::Leave {
            hash,
            member: (1, 1),
        }],
    );
    assert!(
        last_store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&content_group_key(&hash))
    );
    assert!(
        last_store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&member_pointer_key(1))
    );

    let group_hash = hash_of(27);
    let group_row = ContentGroupRow {
        members: vec![(1, 1), (1, 2)],
        overflow: false,
    };
    let remaining_store = FakeStore::default()
        .with_row(content_group_key(&group_hash), group_row.encode())
        .with_row(member_pointer_key(1), group_hash.to_vec())
        .with_row(member_pointer_key(2), group_hash.to_vec())
        .fail_remove();
    ContentGroupCoordinator::new().apply(
        &remaining_store,
        &[GroupDelta::Leave {
            hash: group_hash,
            member: (1, 1),
        }],
    );
    let updated = ContentGroupRow::decode(
        &remaining_store.rows.lock().expect("rows")[&content_group_key(&group_hash)],
    )
    .expect("updated row");
    assert_eq!(updated.members, vec![(1, 2)]);

    let corrupt_store = FakeStore::default()
        .with_row(content_group_key(&hash), vec![255, 255, 255])
        .with_row(member_pointer_key(1), hash.to_vec())
        .fail_remove();
    ContentGroupCoordinator::new().apply(
        &corrupt_store,
        &[GroupDelta::Leave {
            hash,
            member: (1, 1),
        }],
    );
    assert!(
        corrupt_store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&member_pointer_key(1)),
        "unreadable-row leave must not report success after remove failure"
    );
}

#[test]
fn fake_store_scan_range_sorts_and_applies_the_hard_cap() {
    let store = FakeStore::default()
        .with_row(b"C1c".to_vec(), b"3".to_vec())
        .with_row(b"C1a".to_vec(), b"1".to_vec())
        .with_row(b"C1b".to_vec(), b"2".to_vec());
    let rows = store.scan_range(b"C1", b"C2", 2).expect("scan fake store");
    assert_eq!(
        rows.into_iter().map(|(key, _)| key).collect::<Vec<_>>(),
        vec![b"C1a".to_vec(), b"C1b".to_vec()]
    );
}

#[test]
fn fake_store_backs_a_complete_join_and_leave_and_reports_entries() {
    let store = FakeStore::default();
    let hash = hash_of(25);
    let coordinator = ContentGroupCoordinator::new();
    coordinator.apply(
        &store,
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 1),
        })],
    );
    assert_eq!(store.entry_count().expect("entry count"), 2);
    coordinator.apply(
        &store,
        &[GroupDelta::Leave {
            hash,
            member: (1, 1),
        }],
    );
    assert_eq!(store.entry_count().expect("entry count"), 0);
}

#[test]
fn remove_all_state_rows_reports_scan_and_remove_failures() {
    let scan_store = FakeStore::default().fail_scan();
    let err = remove_all_state_rows(&scan_store, 1, 10).expect_err("scan error must surface");
    assert!(err.contains("rescan"), "{err}");

    let remove_store = FakeStore::default()
        .with_row(content_group_key(&hash_of(1)), vec![0, 0, 0])
        .fail_remove();
    let err = remove_all_state_rows(&remove_store, 1, 10).expect_err("remove error must surface");
    assert!(err.contains("remove"), "{err}");
}

#[test]
fn coordinator_empty_delta_performs_no_store_io() {
    let store = FakeStore::default().fail_get();
    ContentGroupCoordinator::new().apply(&store, &[]);
}

#[test]
fn coordinator_join_survives_read_write_and_corruption_failures() {
    let hash = hash_of(21);
    let read_store = FakeStore::default().fail_get();
    ContentGroupCoordinator::new().apply(
        &read_store,
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 1),
        })],
    );

    let corrupt_store =
        FakeStore::default().with_row(content_group_key(&hash), vec![255, 255, 255]);
    ContentGroupCoordinator::new().apply(
        &corrupt_store,
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 1),
        })],
    );
    assert_eq!(
        corrupt_store.rows.lock().expect("rows").len(),
        1,
        "corrupt group row must not be rewritten by a failed join"
    );

    let write_store = FakeStore::default().fail_put();
    ContentGroupCoordinator::new().apply(
        &write_store,
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 1),
        })],
    );
    assert!(write_store.rows.lock().expect("rows").is_empty());
}

#[test]
fn coordinator_leave_clears_pointer_when_group_row_is_unreadable() {
    let hash = hash_of(22);
    let store = FakeStore::default()
        .with_row(content_group_key(&hash), vec![255, 255, 255])
        .with_row(member_pointer_key(9), hash.to_vec());
    ContentGroupCoordinator::new().apply(
        &store,
        &[GroupDelta::Leave {
            hash,
            member: (1, 9),
        }],
    );
    assert!(
        store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&content_group_key(&hash)),
        "unreadable aggregate is left fail-closed"
    );
    assert!(
        !store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&member_pointer_key(9)),
        "stale reverse pointer must still be cleared"
    );
}

#[test]
fn coordinator_leave_reports_pointer_remove_failure() {
    let store = FakeStore::default()
        .with_row(member_pointer_key(9), hash_of(23).to_vec())
        .fail_remove();
    ContentGroupCoordinator::new().apply(
        &store,
        &[GroupDelta::Leave {
            hash: hash_of(23),
            member: (1, 9),
        }],
    );
    assert!(
        store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&member_pointer_key(9))
    );
}

#[test]
fn coordinator_recovers_from_poisoned_write_lock() {
    let coordinator = std::sync::Arc::new(ContentGroupCoordinator::new());
    let poison_owner = std::sync::Arc::clone(&coordinator);
    let poison = std::thread::spawn(move || {
        let _guard = poison_owner
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        panic!("poison test");
    });
    assert!(poison.join().is_err(), "poison owner must panic");

    let store = store_at("poisoned-write-lock");
    let hash = hash_of(24);
    coordinator.apply(
        store.as_ref(),
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 99),
        })],
    );
    assert!(store.get(&content_group_key(&hash)).expect("get").is_some());
}

#[test]
fn apply_batch_of_many_joins_uses_one_put_batch() {
    // Write-amplification guard: a flush-sized batch of N joins must land
    // as a constant number of store transactions, not one per delta (the
    // pre-batch path issued one redb commit per file).
    let store = FakeStore::default();
    let coordinator = ContentGroupCoordinator::new();
    let deltas: Vec<GroupDelta> = (0..3000)
        .map(|index| {
            let hash = hash_of((index % 7) as u8 + 1);
            GroupDelta::Join(ConfirmedMember {
                hash,
                member: (1, index + 1),
            })
        })
        .collect();
    coordinator.apply(&store, &deltas);
    assert_eq!(
        store.put_calls.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "all joins must share one put_batch transaction"
    );
    assert_eq!(
        store
            .remove_calls
            .load(std::sync::atomic::Ordering::Relaxed),
        0,
        "joins must not issue any remove"
    );
    for hash_seed in 1..=7u8 {
        let row = store
            .rows
            .lock()
            .expect("rows")
            .get(&content_group_key(&hash_of(hash_seed)))
            .cloned()
            .expect("group row exists");
        assert_eq!(
            ContentGroupRow::decode(&row).expect("row").members.len(),
            CONTENT_GROUP_MAX_MEMBERS,
            "hash {hash_seed} saturates at the cap"
        );
    }
    for index in 0..3000 {
        assert!(
            store
                .rows
                .lock()
                .expect("rows")
                .contains_key(&member_pointer_key(index + 1)),
            "pointer for object {} installed",
            index + 1
        );
    }
}

#[test]
fn apply_rehash_leave_then_join_resolves_in_one_batch() {
    // A file that re-hashes inside one flush emits Leave(old) then
    // Join(new). The single batched apply must end with the reverse
    // pointer on the new hash, the old group minus the member, the new
    // group plus the member, all in one put plus one remove.
    let store = FakeStore::default();
    let coordinator = ContentGroupCoordinator::new();
    let old = hash_of(40);
    let new = hash_of(41);
    coordinator.apply(
        &store,
        &[
            GroupDelta::Leave {
                hash: old,
                member: (1, 500),
            },
            GroupDelta::Join(ConfirmedMember {
                hash: new,
                member: (1, 500),
            }),
        ],
    );
    assert_eq!(
        store.put_calls.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "pointer + both group rows land in one put"
    );
    assert_eq!(
        store
            .remove_calls
            .load(std::sync::atomic::Ordering::Relaxed),
        0,
        "the leave's remove is subsumed: the final pointer sits on the new hash"
    );
    assert_eq!(
        store
            .rows
            .lock()
            .expect("rows")
            .get(&member_pointer_key(500))
            .cloned(),
        Some(new.to_vec()),
        "pointer must end on the new hash"
    );
    assert!(
        store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&content_group_key(&new)),
        "new group row exists"
    );
    assert!(
        !store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&content_group_key(&old)),
        "emptied old group row is removed"
    );
}

#[test]
fn apply_join_and_leave_same_group_in_one_batch() {
    // Join member A then leave member B (different members, same hash) in
    // one flush: the row reflects both, and the leave's pointer removal
    // does not disturb the join's row write.
    let store = FakeStore::default();
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(50);
    coordinator.apply(
        &store,
        &[
            GroupDelta::Join(ConfirmedMember {
                hash,
                member: (1, 100),
            }),
            GroupDelta::Leave {
                hash,
                member: (1, 101),
            },
        ],
    );
    let row = ContentGroupRow::decode(
        &store
            .rows
            .lock()
            .expect("rows")
            .get(&content_group_key(&hash))
            .cloned()
            .expect("row"),
    )
    .expect("row");
    assert_eq!(row.members, vec![(1, 100)]);
    assert!(
        store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&member_pointer_key(100))
    );
    assert!(
        !store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&member_pointer_key(101))
    );
}

#[test]
fn apply_join_leave_same_member_in_one_batch_leaves_no_row() {
    // Join then leave the *same* member inside one flush: the transient
    // group must not survive as an empty row and the pointer must go.
    let store = FakeStore::default();
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(51);
    coordinator.apply(
        &store,
        &[
            GroupDelta::Join(ConfirmedMember {
                hash,
                member: (1, 300),
            }),
            GroupDelta::Leave {
                hash,
                member: (1, 300),
            },
        ],
    );
    assert!(
        !store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&content_group_key(&hash))
    );
    assert!(
        !store
            .rows
            .lock()
            .expect("rows")
            .contains_key(&member_pointer_key(300))
    );
}

#[test]
fn apply_unmutated_group_row_is_not_rewritten() {
    // Re-join of an already-grouped member must not rewrite the group row
    // (the previous per-delta path only repaired the pointer), and a leave
    // of an unrecorded member must not rewrite the row either.
    let store = FakeStore::default();
    let coordinator = ContentGroupCoordinator::new();
    let hash = hash_of(60);
    coordinator.apply(
        &store,
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 1),
        })],
    );
    assert_eq!(
        store.put_calls.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    coordinator.apply(
        &store,
        &[GroupDelta::Join(ConfirmedMember {
            hash,
            member: (1, 1),
        })],
    );
    assert_eq!(
        store.put_calls.load(std::sync::atomic::Ordering::Relaxed),
        2,
        "re-join repairs the pointer only: one put call, no row rewrite"
    );
    coordinator.apply(
        &store,
        &[GroupDelta::Leave {
            hash,
            member: (1, 999),
        }],
    );
    assert_eq!(
        store
            .remove_calls
            .load(std::sync::atomic::Ordering::Relaxed),
        1,
        "leave of an unrecorded member only removes the pointer"
    );
    assert_eq!(
        store.put_calls.load(std::sync::atomic::Ordering::Relaxed),
        2,
        "group row stays untouched by an unrecorded-member leave"
    );
}
