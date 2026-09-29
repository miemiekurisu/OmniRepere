//! Bounded per-generation file metadata for user-selected sorting (doc §16).
//!
//! The UI thread never stats files: a small bounded worker pool fetches
//! mtime/created/size through `std::fs::metadata`, and results land on a
//! bounded channel the app drains each frame. Missing results simply leave
//! the cache empty, so an offline NAS or a deleted file orders last instead
//! of stalling the query. Every bound is a named constant (AGENTS §1/§36).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::query::HitSortMeta;

/// Hard cap on cached entries. Results are ≤ 200 rows per query, so this
/// comfortably covers several generations without unbounded growth.
pub const MAX_CACHE_ENTRIES: usize = 1_024;
/// Bounded in-flight request queue; a full queue drops the request (the
/// next batch or drain re-queues it), never blocking the UI thread.
pub const MAX_QUEUE: usize = 256;
/// Concurrent stat worker threads (AGENTS §35 bounded threads). Two leave a
/// free slot while one NAS stat is wedged.
pub const WORKER_THREADS: usize = 2;

/// One metadata request crossing the bounded request channel.
#[derive(Debug, Clone)]
struct MetaRequest {
    id: u64,
    path: PathBuf,
}

/// Best-effort stat of one file. Any failure (permission, offline NAS,
/// deleted-while-listed) yields an all-`None` entry so the caller stops
/// re-requesting it this session.
pub fn fetch_meta(path: &std::path::Path) -> HitSortMeta {
    let Ok(meta) = std::fs::metadata(path) else {
        return HitSortMeta::default();
    };
    HitSortMeta {
        mtime_ms: meta.modified().ok().and_then(epoch_ms),
        created_ms: meta.created().ok().and_then(epoch_ms),
        size: Some(meta.len()),
    }
}

fn epoch_ms(t: SystemTime) -> Option<u64> {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
}

/// Bounded metadata store owned by the app. The worker pool is spawned once
/// at construction and lives for the app lifetime; the app never waits on it
/// at shutdown, so a wedged NAS stat costs at most its own worker slot.
pub struct SortMetaStore {
    cache: HashMap<u64, HitSortMeta>,
    /// Object ids whose fetch is queued or in flight (dedup).
    inflight: HashSet<u64>,
    req_tx: mpsc::SyncSender<MetaRequest>,
    req_rx: Arc<Mutex<mpsc::Receiver<MetaRequest>>>,
    res_rx: mpsc::Receiver<(u64, HitSortMeta)>,
    res_tx: mpsc::Sender<(u64, HitSortMeta)>,
}

impl SortMetaStore {
    pub fn new() -> Self {
        let (req_tx, req_rx) = mpsc::sync_channel(MAX_QUEUE);
        let (res_tx, res_rx) = mpsc::channel();
        let store = Self {
            cache: HashMap::with_capacity(128),
            inflight: HashSet::with_capacity(128),
            req_tx,
            req_rx: Arc::new(Mutex::new(req_rx)),
            res_rx,
            res_tx,
        };
        for _ in 0..WORKER_THREADS {
            store.spawn_worker();
        }
        store
    }

    fn spawn_worker(&self) {
        let req_rx = Arc::clone(&self.req_rx);
        let res_tx = self.res_tx.clone();
        std::thread::spawn(move || {
            loop {
                let request = {
                    let guard = req_rx
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.recv()
                };
                let Ok(request) = request else {
                    break; // store dropped: request channel closed.
                };
                let meta = fetch_meta(&request.path);
                let _ = res_tx.send((request.id, meta));
            }
        });
    }

    /// Looks up a cached entry; `None` when unknown (order last).
    pub fn get(&self, object_id: u64) -> Option<HitSortMeta> {
        self.cache.get(&object_id).copied()
    }

    /// Requests metadata for one hit unless it is cached or already
    /// in flight. Drops silently on a full queue (bounded backpressure).
    pub fn request(&mut self, id: u64, path: &std::path::Path) {
        if self.cache.contains_key(&id) || !self.inflight.insert(id) {
            return;
        }
        if self
            .req_tx
            .try_send(MetaRequest {
                id,
                path: path.to_path_buf(),
            })
            .is_err()
        {
            self.inflight.remove(&id);
        }
    }

    /// Drains completed results into the cache. Returns the ids whose
    /// metadata changed, so the caller can re-sort and repaint.
    pub fn drain(&mut self) -> Vec<u64> {
        let mut updated = Vec::new();
        while let Ok((id, meta)) = self.res_rx.try_recv() {
            self.inflight.remove(&id);
            if self.cache.get(&id) != Some(&meta) {
                self.cache.insert(id, meta);
                updated.push(id);
            }
        }
        // One bounded bookkeeping sweep: the cache never exceeds its cap.
        let over = self.cache.len().saturating_sub(MAX_CACHE_ENTRIES);
        if over > 0 {
            let evict: Vec<u64> = self.cache.keys().copied().take(over).collect();
            for id in evict {
                self.cache.remove(&id);
            }
        }
        updated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Repo-internal tmp for tests (AGENTS.md §15.2):
    /// `<repo>/_tmp/tests/ps-gui-sortmeta/<name>-<nanos>/`.
    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let run = format!(
            "{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-gui-sortmeta")
            .join(run)
    }

    #[test]
    fn fetch_meta_reads_a_real_local_file() {
        let dir = tmp_dir("fetch");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("probe.txt");
        std::fs::write(&path, b"hello sortmeta").unwrap();
        let meta = fetch_meta(&path);
        assert_eq!(meta.size, Some(14));
        assert!(meta.mtime_ms.is_some());
        #[cfg(windows)]
        assert!(meta.created_ms.is_some(), "Windows exposes birth time");
    }

    #[test]
    fn fetch_meta_missing_file_is_all_none() {
        let dir = tmp_dir("missing");
        std::fs::create_dir_all(&dir).unwrap();
        let meta = fetch_meta(&dir.join("does-not-exist.txt"));
        assert_eq!(meta, HitSortMeta::default());
    }

    #[test]
    fn request_dedups_inflight_and_cache() {
        let mut store = SortMetaStore::new();
        let p = std::path::Path::new("D:/x/a.txt");
        store.request(1, p);
        store.request(1, p); // dedup via inflight
        assert!(store.get(1).is_none());
        store
            .req_tx
            .send(MetaRequest {
                id: 1,
                path: p.to_path_buf(),
            })
            .unwrap();
        // Drive the worker pool synchronously through the public drain loop.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut got = false;
        while std::time::Instant::now() < deadline {
            if store.drain().contains(&1) {
                got = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(got, "worker should answer within the deadline");
        assert!(store.inflight.is_empty());
        store.request(1, p); // cached now: no re-request
        assert!(store.inflight.is_empty());
    }

    #[test]
    fn drain_returns_updated_ids_and_inserts_cache() {
        let mut store = SortMetaStore::new();
        store
            .res_tx
            .send((
                7,
                HitSortMeta {
                    size: Some(1),
                    ..Default::default()
                },
            ))
            .unwrap();
        assert_eq!(store.drain(), vec![7]);
        assert_eq!(store.get(7).unwrap().size, Some(1));
        // Same value again is not "updated".
        store
            .res_tx
            .send((
                7,
                HitSortMeta {
                    size: Some(1),
                    ..Default::default()
                },
            ))
            .unwrap();
        assert!(store.drain().is_empty());
    }

    #[test]
    fn cache_never_exceeds_the_hard_cap() {
        let mut store = SortMetaStore::new();
        for id in 0..MAX_CACHE_ENTRIES + 50 {
            store
                .res_tx
                .send((id as u64, HitSortMeta::default()))
                .unwrap();
            let _ = store.drain();
        }
        assert!(store.cache.len() <= MAX_CACHE_ENTRIES);
    }

    #[test]
    fn queue_full_drops_request_without_blocking() {
        let (tx, _rx) = mpsc::sync_channel(0);
        let mut store = SortMetaStore::new();
        // A saturated request channel must not block or panic.
        let _old = std::mem::replace(&mut store.req_tx, tx);

        store.request(2, std::path::Path::new("D:/x/b.txt"));
        assert!(store.inflight.is_empty(), "dropped request releases dedup");
    }
}
