//! §52 hard-budgeted Decoded-metadata cache (doc 附录 §52).
//!
//! PURPOSE: `identity_row` re-runs the audio probe, video ffprobe and photo
//! metrics decode on EVERY upsert of a media file — even when the reuse path
//! already skipped the full-file hash (heavy-worker forced rescans re-upsert
//! stat-identical files). This cache keeps those decoded tails so a
//! stat-identical re-upsert skips the probe entirely.
//!
//! KEY: `(dev, ino, size, mtime_ms)` — the same physical-identity +
//! stat-vector the digest-reuse gate trusts. When dev/ino are unavailable
//! (dev==0 || ino==0, e.g. the Windows pre-USN identity fallback) the cache
//! is bypassed (always miss): `(size, mtime)` alone is too weak a key to
//! risk a stale tail.
//!
//! MAX BYTES: 8 MiB (hard). MAX ENTRIES: 512 (hard).
//! EVICTION: LRU by recency stamp, both caps enforced on insert.
//! INVALIDATION: none needed — a changed file changes size/mtime (and a
//! mutated-in-place file with preserved size+mtime changes its inode on
//! every real platform the project targets), so a key can only re-hit for
//! truly unchanged content. The persisted identity store remains the source
//! of truth; this is a purely in-memory optimization and drops with the
//! process.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::identity::{TailAudio, TailPhoto, TailVideo};

/// Hard cap on distinct cached files.
pub(crate) const MAX_ENTRIES: usize = 512;
/// Hard cap on total cached bytes (approximate; the point is boundedness).
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;

/// Physical identity + stat vector; the digest-reuse gate's exact trust set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MetaKey {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ms: u64,
}

impl MetaKey {
    /// A usable key requires a real physical identity. `None` (Windows
    /// pre-USN fallback, unstat-able path) bypasses the cache entirely.
    pub fn of(dev: u64, ino: u64, size: u64, mtime_ms: u64) -> Option<Self> {
        (dev != 0 && ino != 0).then_some(Self {
            dev,
            ino,
            size,
            mtime_ms,
        })
    }
}

/// One decoded metadata tail per media kind.
#[derive(Debug, Clone)]
pub(crate) enum DecodedMeta {
    Photo(TailPhoto),
    Audio(TailAudio),
    Video(TailVideo),
}

struct Entry {
    meta: DecodedMeta,
    bytes: usize,
    /// Recency stamp for LRU eviction (higher = more recently used).
    seq: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<MetaKey, Entry>,
    bytes: usize,
    seq: u64,
}

/// Per-root in-memory decoded-metadata cache with hard caps (AGENTS §37).
pub(crate) struct DecodedMetaCache {
    inner: Mutex<Inner>,
    max_entries: usize,
    max_bytes: usize,
    /// Test-only cache-hit counter: proves stat-identical rescans are
    /// served from the cache instead of re-decoding (stripped in release).
    #[cfg(test)]
    hits: std::sync::atomic::AtomicU64,
}

impl DecodedMetaCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            max_entries: MAX_ENTRIES,
            max_bytes: MAX_BYTES,
            #[cfg(test)]
            hits: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Test-only constructor: a tiny budget exercises the oversize-reject
    /// and byte-cap-eviction paths without multi-MiB fixtures.
    #[cfg(test)]
    pub fn with_budget(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            max_entries,
            max_bytes,
            hits: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Test-only cumulative cache-hit count.
    #[cfg(test)]
    pub fn hit_count(&self) -> u64 {
        self.hits.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Returns the decoded tail for `key`, bumping its recency. A key that
    /// cannot be trusted (no physical identity) is always a miss.
    pub fn get(&self, key: Option<MetaKey>) -> Option<DecodedMeta> {
        let key = key?;
        let mut inner = self.inner.lock().expect("decoded-meta cache lock");
        if !inner.entries.contains_key(&key) {
            return None;
        }
        #[cfg(test)]
        self.hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        let entry = inner.entries.get_mut(&key).expect("checked present");
        entry.seq = seq;
        Some(entry.meta.clone())
    }

    /// Inserts (or replaces) a decoded tail, evicting least-recently-used
    /// entries to honor the hard caps. Entries larger than the whole budget
    /// are not cached.
    pub fn put(&self, key: Option<MetaKey>, meta: DecodedMeta) {
        let Some(key) = key else {
            return;
        };
        let bytes = meta_bytes(&meta);
        if bytes > self.max_bytes {
            return;
        }
        let mut inner = self.inner.lock().expect("decoded-meta cache lock");
        if let Some(old) = inner.entries.remove(&key) {
            inner.bytes = inner.bytes.saturating_sub(old.bytes);
        }
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        inner.bytes = inner.bytes.saturating_add(bytes);
        inner.entries.insert(key, Entry { meta, bytes, seq });
        while inner.entries.len() > self.max_entries || inner.bytes > self.max_bytes {
            let Some(victim) = inner
                .entries
                .iter()
                .min_by_key(|(_, e)| e.seq)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(entry) = inner.entries.remove(&victim) {
                inner.bytes = inner.bytes.saturating_sub(entry.bytes);
            }
        }
    }
}

/// Approximate resident size of one decoded tail (fixed struct + heap
/// strings/Vecs). Only needs to be a monotone proxy for the budget.
fn meta_bytes(meta: &DecodedMeta) -> usize {
    match meta {
        DecodedMeta::Photo(_) => std::mem::size_of::<TailPhoto>(),
        DecodedMeta::Audio(a) => {
            std::mem::size_of::<TailAudio>()
                + a.title.as_deref().map_or(0, str::len)
                + a.artist.as_deref().map_or(0, str::len)
                + a.album.as_deref().map_or(0, str::len)
                + a.genre.as_deref().map_or(0, str::len)
                + a.date.as_deref().map_or(0, str::len)
        }
        DecodedMeta::Video(v) => {
            std::mem::size_of::<TailVideo>()
                + v.subtitle_langs.iter().map(String::len).sum::<usize>()
                + v.phashes.len() * std::mem::size_of::<u64>()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio_key(n: u64) -> Option<MetaKey> {
        MetaKey::of(1, n, 100, 1_000)
    }

    fn tail(n: u64) -> DecodedMeta {
        DecodedMeta::Audio(TailAudio {
            duration_ms: Some(n),
            title: Some(format!("title-{n}")),
            ..TailAudio::default()
        })
    }

    #[test]
    fn missing_or_weak_key_is_a_miss() {
        let cache = DecodedMetaCache::new();
        assert!(cache.get(None).is_none());
        assert!(cache.get(MetaKey::of(0, 0, 1, 1)).is_none());
        cache.put(MetaKey::of(0, 0, 1, 1), tail(1));
        assert!(cache.get(MetaKey::of(0, 0, 1, 1)).is_none());
        assert_eq!(cache.entry_count(), 0, "weak keys are never stored");
    }

    #[test]
    fn put_then_get_roundtrips_and_bumps_recency() {
        let cache = DecodedMetaCache::new();
        let key = audio_key(7);
        assert!(cache.get(key).is_none());
        cache.put(key, tail(7));
        let got = cache.get(key).expect("hit");
        match got {
            DecodedMeta::Audio(a) => assert_eq!(a.duration_ms, Some(7)),
            _ => panic!("wrong variant"),
        }
        cache.put(audio_key(8), tail(8));
        assert!(cache.get(audio_key(7)).is_some(), "recent entry survives");
    }

    #[test]
    fn evicts_lru_when_entry_cap_exceeded() {
        let cache = DecodedMetaCache::new();
        for n in 0..(MAX_ENTRIES as u64 + 1) {
            cache.put(audio_key(n), tail(n));
        }
        assert!(cache.get(audio_key(0)).is_none(), "oldest evicted");
        assert!(cache.get(audio_key(MAX_ENTRIES as u64)).is_some());
        assert!(cache.entry_count() <= MAX_ENTRIES);
        assert!(cache.resident_bytes() <= MAX_BYTES);
    }

    #[test]
    fn lru_recent_entries_survive_cap_eviction() {
        let cache = DecodedMetaCache::new();
        for n in 0..MAX_ENTRIES as u64 {
            cache.put(audio_key(n), tail(n));
        }
        // touch 1..MAX so 0 becomes the single LRU victim
        for n in 1..MAX_ENTRIES as u64 {
            let _ = cache.get(audio_key(n));
        }
        cache.put(audio_key(MAX_ENTRIES as u64), tail(MAX_ENTRIES as u64));
        assert!(cache.get(audio_key(0)).is_none(), "LRU (untouched) evicted");
        assert!(cache.get(audio_key(1)).is_some(), "recent survivor");
    }

    #[test]
    fn replace_same_key_updates_and_keeps_budget() {
        let cache = DecodedMetaCache::new();
        cache.put(audio_key(1), tail(1));
        cache.put(audio_key(1), tail(2));
        match cache.get(audio_key(1)).expect("replaced") {
            DecodedMeta::Audio(a) => assert_eq!(a.duration_ms, Some(2)),
            _ => panic!("wrong variant"),
        }
        assert_eq!(cache.entry_count(), 1);
    }

    #[test]
    fn oversize_entry_is_rejected_not_cached() {
        let cache = DecodedMetaCache::with_budget(MAX_ENTRIES, 64);
        let key = audio_key(9);
        let oversized = DecodedMeta::Audio(TailAudio {
            title: Some("x".repeat(128)),
            ..TailAudio::default()
        });
        cache.put(key, oversized);
        assert_eq!(cache.entry_count(), 0, "entry over budget is not cached");
        assert!(cache.get(key).is_none());
    }

    #[test]
    fn byte_budget_evicts_lru_entries() {
        let cache = DecodedMetaCache::with_budget(MAX_ENTRIES, 200);
        // each entry is ~100+ bytes (TailAudio + 40-byte title string)
        for n in 0..3u64 {
            cache.put(audio_key(n), tail_with_title(n, 40));
        }
        assert!(cache.resident_bytes() <= 200, "byte budget honored");
        assert!(cache.get(audio_key(0)).is_none(), "LRU byte-evicted");
        assert!(cache.get(audio_key(2)).is_some(), "newest survives");
    }

    fn tail_with_title(n: u64, len: usize) -> DecodedMeta {
        DecodedMeta::Audio(TailAudio {
            duration_ms: Some(n),
            title: Some("t".repeat(len)),
            ..TailAudio::default()
        })
    }

    #[test]
    fn key_of_requires_real_physical_identity() {
        assert!(MetaKey::of(1, 2, 3, 4).is_some());
        assert!(MetaKey::of(0, 2, 3, 4).is_none());
        assert!(MetaKey::of(1, 0, 3, 4).is_none());
    }

    impl DecodedMetaCache {
        fn entry_count(&self) -> usize {
            self.inner.lock().expect("lock").entries.len()
        }

        fn resident_bytes(&self) -> usize {
            self.inner.lock().expect("lock").bytes
        }
    }
}
