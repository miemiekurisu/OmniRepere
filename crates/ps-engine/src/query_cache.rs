//! Bounded LRU query-result cache (doc 附录 A.3.1).
//!
//! Keyed by `(query, top_k, fetch)` and validated against a plane [`Signature`]
//! (object + content lexical generations + vector-plane epochs + duplicate-plane
//! revision). A cached
//! entry is served ONLY when its signature still matches the live index, so
//! a hit can never be stale: any index mutation bumps at least one signature
//! component and forces a miss. Hard caps on entry count and bytes keep RAM
//! bounded (AGENTS §37); the query hot path reads it before the fused query
//! and writes it after, only when the signature stayed stable.

use std::collections::HashMap;
use std::sync::Mutex;

use ps_ipc::SearchHit;

/// `(object_generation, content_generation, bge_epoch, clip_image_epoch,
/// duplicate_plane_revision)`. Any mutation that can change a fused result
/// changes at least one component.
///
/// The duplicate-plane revision is its own component because duplicate folding
/// runs inside the query path: a publication that lands after a cached answer
/// was stored must invalidate that answer even though no lexical or vector
/// plane moved.
pub(crate) type Signature = (u64, u64, u64, u64, u64);

/// Hard cap on distinct cached queries.
pub(crate) const MAX_ENTRIES: usize = 256;
/// Hard cap on total cached bytes (approximate; the point is boundedness).
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;
/// Queries longer than this are never cached (pathological keys, low reuse).
pub(crate) const MAX_CACHED_QUERY_LEN: usize = 512;

struct Entry {
    signature: Signature,
    hits: Vec<SearchHit>,
    bytes: usize,
    /// Recency stamp for LRU eviction (higher = more recently used).
    seq: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<(String, usize, usize), Entry>,
    bytes: usize,
    seq: u64,
}

/// Process-wide bounded query cache.
pub(crate) struct QueryCache {
    inner: Mutex<Inner>,
    /// Owner-plane only: the read-only query mirror disables the cache
    /// because its generation cannot observe cross-process commits.
    enabled: bool,
}

impl QueryCache {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            enabled: true,
        }
    }

    /// A cache that never stores or serves anything (query mirror plane).
    pub(crate) fn disabled() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            enabled: false,
        }
    }

    /// Whether the cache is active; the query path skips all signature work
    /// when this is false.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// Returns cached hits when a fresh entry (matching `signature`) exists.
    /// A stale entry (signature changed) is dropped on the spot so the byte
    /// budget only reflects live entries.
    pub(crate) fn get(
        &self,
        query: &str,
        top_k: usize,
        fetch: usize,
        signature: Signature,
    ) -> Option<Vec<SearchHit>> {
        if !self.enabled {
            return None;
        }
        let mut inner = self.inner.lock().expect("query cache lock");
        let key = (query.to_owned(), top_k, fetch);
        match inner.entries.get(&key).map(|e| e.signature) {
            Some(sig) if sig == signature => {
                inner.seq = inner.seq.wrapping_add(1);
                let seq = inner.seq;
                let entry = inner.entries.get_mut(&key).expect("fresh entry present");
                entry.seq = seq;
                Some(entry.hits.clone())
            }
            Some(_) => {
                if let Some(entry) = inner.entries.remove(&key) {
                    inner.bytes = inner.bytes.saturating_sub(entry.bytes);
                }
                None
            }
            None => None,
        }
    }

    /// Inserts (or replaces) an entry, evicting the least-recently-used
    /// entries to honor the hard caps. Over-long queries and single results
    /// larger than the whole budget are not cached.
    pub(crate) fn put(
        &self,
        query: &str,
        top_k: usize,
        fetch: usize,
        signature: Signature,
        hits: &[SearchHit],
    ) {
        if !self.enabled || query.len() > MAX_CACHED_QUERY_LEN {
            return;
        }
        let bytes: usize = hits.iter().map(hit_bytes).sum();
        if bytes > MAX_BYTES {
            return;
        }
        let mut inner = self.inner.lock().expect("query cache lock");
        let key = (query.to_owned(), top_k, fetch);
        if let Some(old) = inner.entries.remove(&key) {
            inner.bytes = inner.bytes.saturating_sub(old.bytes);
        }
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        inner.bytes = inner.bytes.saturating_add(bytes);
        inner.entries.insert(
            key,
            Entry {
                signature,
                hits: hits.to_vec(),
                bytes,
                seq,
            },
        );
        while inner.entries.len() > MAX_ENTRIES || inner.bytes > MAX_BYTES {
            let Some(victim) = inner
                .entries
                .iter()
                .min_by_key(|(_, e)| e.seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(entry) = inner.entries.remove(&victim) {
                inner.bytes = inner.bytes.saturating_sub(entry.bytes);
            }
        }
    }
}

/// Approximate resident size of one hit (heap strings + the fixed struct +
/// the duplicate sample). Only needs to be a monotone proxy for the budget.
fn hit_bytes(hit: &SearchHit) -> usize {
    std::mem::size_of::<SearchHit>()
        + hit.kind.len()
        + hit.name.len()
        + hit.path.len()
        + hit.duplicate_sample.len() * std::mem::size_of::<ps_ipc::GroupSample>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: u64, name: &str) -> SearchHit {
        SearchHit {
            object_id: id,
            name: name.to_owned(),
            path: format!("/p/{name}"),
            ..SearchHit::default()
        }
    }

    #[test]
    fn get_on_empty_is_miss() {
        let cache = QueryCache::new();
        assert!(cache.get("q", 10, 0, (1, 1, 0, 0, 0)).is_none());
    }

    #[test]
    fn put_then_get_same_signature_hits() {
        let cache = QueryCache::new();
        let hits = vec![hit(1, "a"), hit(2, "b")];
        cache.put("q", 10, 0, (3, 4, 5, 6, 0), &hits);
        assert_eq!(cache.get("q", 10, 0, (3, 4, 5, 6, 0)), Some(hits));
    }

    #[test]
    fn different_top_k_is_a_distinct_key() {
        let cache = QueryCache::new();
        cache.put("q", 10, 0, (1, 1, 1, 1, 0), &[hit(1, "a")]);
        assert!(cache.get("q", 20, 0, (1, 1, 1, 1, 0)).is_none());
        assert!(cache.get("q", 10, 0, (1, 1, 1, 1, 0)).is_some());
    }

    #[test]
    fn different_fetch_is_a_distinct_key() {
        // The paged walk asks for `top_k == fetch == fold_fetch_k(page)`,
        // which aliases the `top_k` of a canonical search whose fusion window
        // is `fold_fetch_k(top_k)` -- a deeper, differently ordered ranking.
        // Keying on the window keeps the two apart.
        let cache = QueryCache::new();
        cache.put("q", 200, 800, (1, 1, 1, 1, 0), &[hit(1, "deep")]);
        assert!(cache.get("q", 200, 200, (1, 1, 1, 1, 0)).is_none());
        assert_eq!(
            cache.get("q", 200, 800, (1, 1, 1, 1, 0)),
            Some(vec![hit(1, "deep")])
        );
    }

    #[test]
    fn duplicate_plane_revision_change_is_miss() {
        // Duplicate folding runs inside the query path, so a publication that
        // lands after an answer was cached must invalidate it even when no
        // lexical or vector plane moved.
        let cache = QueryCache::new();
        cache.put("q", 10, 0, (1, 1, 1, 1, 7), &[hit(1, "a")]);
        assert!(cache.get("q", 10, 0, (1, 1, 1, 1, 8)).is_none());
        // The stale entry was dropped, so even the original signature misses.
        assert!(cache.get("q", 10, 0, (1, 1, 1, 1, 7)).is_none());
        cache.put("q", 10, 0, (1, 1, 1, 1, 8), &[hit(1, "b")]);
        assert_eq!(
            cache.get("q", 10, 0, (1, 1, 1, 1, 8)),
            Some(vec![hit(1, "b")])
        );
    }

    #[test]
    fn stale_signature_is_miss_and_evicted() {
        let cache = QueryCache::new();
        cache.put("q", 10, 0, (1, 1, 1, 1, 0), &[hit(1, "a")]);
        // Any component change (object/content/bge/image) invalidates.
        assert!(cache.get("q", 10, 0, (2, 1, 1, 1, 0)).is_none());
        assert!(cache.get("q", 10, 0, (1, 2, 1, 1, 0)).is_none());
        assert!(cache.get("q", 10, 0, (1, 1, 2, 1, 0)).is_none());
        // The image-plane epoch alone must invalidate: the heavy lane commits
        // photo vectors after the lexical pass, so this is the component that
        // stops a cached answer from hiding a just-embedded photo.
        assert!(cache.get("q", 10, 0, (1, 1, 1, 2, 0)).is_none());
        // The stale entry was dropped, so even the original signature misses.
        assert!(cache.get("q", 10, 0, (1, 1, 1, 1, 0)).is_none());
    }

    #[test]
    fn put_replaces_same_key_without_leaking_bytes() {
        let cache = QueryCache::new();
        cache.put("q", 10, 0, (1, 1, 1, 1, 0), &[hit(1, "aaaaaaaa")]);
        cache.put("q", 10, 0, (2, 1, 1, 1, 0), &[hit(1, "b")]);
        // Replaced in place: the newest signature is valid and returns the
        // new hits. A stale get also drops the entry, so check the valid
        // signature FIRST, then confirm the old signature no longer matches.
        assert_eq!(
            cache.get("q", 10, 0, (2, 1, 1, 1, 0)),
            Some(vec![hit(1, "b")])
        );
        assert!(cache.get("q", 10, 0, (1, 1, 1, 1, 0)).is_none());
    }

    #[test]
    fn over_long_query_is_not_cached() {
        let cache = QueryCache::new();
        let long = "x".repeat(MAX_CACHED_QUERY_LEN + 1);
        cache.put(&long, 10, 0, (1, 1, 1, 1, 0), &[hit(1, "a")]);
        assert!(cache.get(&long, 10, 0, (1, 1, 1, 1, 0)).is_none());
    }

    #[test]
    fn single_oversized_result_is_not_cached() {
        let cache = QueryCache::new();
        let huge = hit(1, &"n".repeat(MAX_BYTES + 1));
        cache.put("q", 10, 0, (1, 1, 1, 1, 0), &[huge]);
        assert!(cache.get("q", 10, 0, (1, 1, 1, 1, 0)).is_none());
    }

    #[test]
    fn evicts_lru_when_entry_cap_exceeded() {
        let cache = QueryCache::new();
        for i in 0..MAX_ENTRIES {
            cache.put(
                &format!("q{i}"),
                10,
                0,
                (1, 1, 1, 1, 0),
                &[hit(i as u64, "a")],
            );
        }
        // Touch q0 so it is the most-recently-used, then overflow by one.
        assert!(cache.get("q0", 10, 0, (1, 1, 1, 1, 0)).is_some());
        cache.put("overflow", 10, 0, (1, 1, 1, 1, 0), &[hit(9999, "a")]);
        // Count stays capped; the freshly-touched q0 survives, q1 (LRU) is gone.
        assert!(cache.get("q0", 10, 0, (1, 1, 1, 1, 0)).is_some());
        assert!(cache.get("q1", 10, 0, (1, 1, 1, 1, 0)).is_none());
        assert!(cache.get("overflow", 10, 0, (1, 1, 1, 1, 0)).is_some());
    }

    #[test]
    fn evicts_when_byte_cap_exceeded() {
        let cache = QueryCache::new();
        // hit_bytes counts BOTH name and path (~equal length), so a name of
        // MAX_BYTES/3 makes one entry ~2/3 of the budget: it fits alone, but
        // two together exceed it and force LRU eviction.
        let big = vec![hit(1, &"z".repeat(MAX_BYTES / 3))];
        cache.put("a", 10, 0, (1, 1, 1, 1, 0), &big);
        cache.put("b", 10, 0, (1, 1, 1, 1, 0), &big);
        cache.put("c", 10, 0, (1, 1, 1, 1, 0), &big);
        // Newest ("c") retained; the byte cap keeps at most two entries live.
        let live = ["a", "b", "c"]
            .into_iter()
            .filter(|q| cache.get(q, 10, 0, (1, 1, 1, 1, 0)).is_some())
            .count();
        assert!(live <= 2, "byte budget must bound live entries");
        assert!(cache.get("c", 10, 0, (1, 1, 1, 1, 0)).is_some());
        assert!(cache.get("a", 10, 0, (1, 1, 1, 1, 0)).is_none());
    }

    #[test]
    fn hit_bytes_counts_heap_strings() {
        let small = hit_bytes(&hit(1, "a"));
        let large = hit_bytes(&hit(1, "aaaaaaaaaaaaaaaa"));
        assert!(large > small);
    }

    #[test]
    fn disabled_cache_never_stores_or_serves() {
        let cache = QueryCache::disabled();
        assert!(!cache.enabled());
        cache.put("q", 10, 0, (1, 1, 1, 1, 0), &[hit(1, "a")]);
        assert!(cache.get("q", 10, 0, (1, 1, 1, 1, 0)).is_none());
    }
}
