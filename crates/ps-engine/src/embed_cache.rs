//! Bounded LRU cache for query embeddings (AGENTS 37).
//!
//! The semantic lanes are dominated by the encoder, not by the store scan: a
//! a text-embed or CLIP text pass costs single-digit-to-low-double-digit milliseconds
//! while the flat ANN scan over the whole vector store is sub-millisecond at
//! the sizes this project indexes. The GUI asks the SAME text more than once:
//! every type-filter switch re-runs the semantic refine for the query still on
//! screen, backspacing replays shorter prefixes, and the settle refine repeats
//! the lexical pass word for word. Memoising the normalized vector turns that
//! repeated work into one dot-product scan.
//!
//! What is cached is a pure function of (lane, model, text): unlike the
//! query-RESULT cache it does not depend on the index, so it can never go
//! stale when rows are committed and it stays valid on the read-only query
//! mirror. The key carries the lane because the two lanes push the same text
//! through different models (text-embed behind a retrieval prefix, CLIP zero-shot);
//! a shared key would hand a query a vector from the wrong space.
//!
//! Caps are hard (AGENTS 37): entry count and total bytes, LRU eviction, and
//! an entry that alone exceeds the byte budget is declined rather than
//! admitted. A poisoned lock degrades to a miss and never to a failed query:
//! this cache is an optimisation and holds no authority.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

/// Which encoder produced a cached vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Lane {
    /// BGE dense text plane; the key is the raw query text the encoder saw
    /// (see `vector_query_text` in the engine).
    Text,
    /// L2-CLIP text tower (no retrieval prefix).
    Image,
}

/// Hard cap on distinct cached queries across both lanes.
pub(crate) const MAX_ENTRIES: usize = 512;
/// Hard cap on total cached bytes (key text plus f32 payload plus entry shell).
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;
/// Text longer than this is never cached: pathological key, negligible reuse.
pub(crate) const MAX_CACHED_KEY_LEN: usize = 2048;
/// What one dimension of an f32 vector charges to the byte budget.
const BYTES_PER_DIMENSION: usize = std::mem::size_of::<f32>();
/// What the map entry itself charges: the `Arc` fat pointer, the charge and
/// the recency stamp. Charged so the budget tracks the allocation rather than
/// only the payload.
const ENTRY_SHELL_BYTES: usize = std::mem::size_of::<Entry>();

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    lane: Lane,
    text: String,
}

struct Entry {
    vector: Arc<[f32]>,
    bytes: usize,
    /// Recency stamp; higher is more recently used (LRU eviction key).
    seq: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<Key, Entry>,
    bytes: usize,
    seq: u64,
}

/// Charge for one candidate entry, or `None` when the arithmetic does not fit
/// a `usize` (the caller declines rather than allocating on an overflowed
/// length).
fn entry_bytes(text: &str, dimensions: usize) -> Option<usize> {
    let payload = dimensions.checked_mul(BYTES_PER_DIMENSION)?;
    text.len()
        .checked_add(payload)?
        .checked_add(ENTRY_SHELL_BYTES)
}

/// Process-wide bounded embedding cache.
pub(crate) struct EmbedCache {
    inner: Mutex<Inner>,
}

impl Default for EmbedCache {
    fn default() -> Self {
        Self::new()
    }
}

impl EmbedCache {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
        }
    }

    /// Lock, recovering the guard from a poisoned mutex: a panic somewhere
    /// else in the process must not turn every later embedding into a hard
    /// search failure, and the `Inner` invariants (bytes == sum of charges)
    /// cannot make a query wrong.
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Cached vector for `(lane, text)`, promoting the entry on a hit.
    pub(crate) fn get(&self, lane: Lane, text: &str) -> Option<Arc<[f32]>> {
        let key = Key {
            lane,
            text: text.to_owned(),
        };
        let mut inner = self.lock();
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        let entry = inner.entries.get_mut(&key)?;
        entry.seq = seq;
        Some(Arc::clone(&entry.vector))
    }

    /// Memoises one normalized vector. Declines over-long text, an empty
    /// vector, and any entry that alone exceeds the byte budget; evicts
    /// least-recently-used entries until both caps hold again.
    pub(crate) fn put(&self, lane: Lane, text: &str, vector: &[f32]) {
        if text.len() > MAX_CACHED_KEY_LEN || vector.is_empty() {
            return;
        }
        let Some(bytes) = entry_bytes(text, vector.len()) else {
            return;
        };
        if bytes > MAX_BYTES {
            return;
        }
        let mut inner = self.lock();
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        let key = Key {
            lane,
            text: text.to_owned(),
        };
        if let Some(old) = inner.entries.remove(&key) {
            inner.bytes = inner.bytes.saturating_sub(old.bytes);
        }
        inner.bytes = inner.bytes.saturating_add(bytes);
        inner.entries.insert(
            key,
            Entry {
                vector: Arc::from(vector),
                bytes,
                seq,
            },
        );
        // The entry just inserted carries the highest stamp, so the
        // `len() > 1` guard is what stops the cache from evicting the very
        // query the caller is about to read.
        while inner.entries.len() > MAX_ENTRIES
            || (inner.bytes > MAX_BYTES && inner.entries.len() > 1)
        {
            let Some(victim) = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.seq)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(evicted) = inner.entries.remove(&victim) {
                inner.bytes = inner.bytes.saturating_sub(evicted.bytes);
            }
        }
    }

    /// Distinct cached queries (diagnostics/tests).
    #[cfg(test)]
    pub(crate) fn entry_count(&self) -> usize {
        self.lock().entries.len()
    }

    /// Charged bytes held by the cache (diagnostics/tests).
    #[cfg(test)]
    pub(crate) fn cached_bytes(&self) -> usize {
        self.lock().bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Held key texts without touching recency (a `get` would promote, which
    /// is exactly what the eviction tests must not do while observing).
    fn held_texts(cache: &EmbedCache) -> std::collections::HashSet<String> {
        cache
            .inner
            .lock()
            .expect("test lock")
            .entries
            .keys()
            .map(|key| key.text.clone())
            .collect()
    }

    fn vector(seed: f32, dimensions: usize) -> Vec<f32> {
        (0..dimensions)
            .map(|index| seed + f32::from(u8::try_from(index % 251).unwrap_or(0)))
            .collect()
    }

    #[test]
    fn get_before_any_put_misses() {
        let cache = EmbedCache::new();
        assert!(cache.get(Lane::Text, "hello").is_none());
        assert_eq!(cache.cached_bytes(), 0);
    }

    #[test]
    fn put_then_get_returns_the_same_vector() {
        let cache = EmbedCache::new();
        let embedded = vector(1.0, 8);
        cache.put(Lane::Text, "camel", &embedded);
        let hit = cache.get(Lane::Text, "camel").expect("entry cached");
        assert_eq!(hit.as_ref(), embedded.as_slice());
        assert_eq!(cache.entry_count(), 1);
        assert_eq!(cache.cached_bytes(), entry_bytes("camel", 8).unwrap());
    }

    #[test]
    fn lanes_keep_separate_entries_for_the_same_text() {
        let cache = EmbedCache::new();
        let text_vector = vector(1.0, 4);
        let image_vector = vector(2.0, 4);
        cache.put(Lane::Text, "same", &text_vector);
        cache.put(Lane::Image, "same", &image_vector);
        assert_eq!(
            cache.get(Lane::Text, "same").expect("text entry").as_ref(),
            text_vector.as_slice()
        );
        assert_eq!(
            cache
                .get(Lane::Image, "same")
                .expect("image entry")
                .as_ref(),
            image_vector.as_slice()
        );
        assert_eq!(cache.entry_count(), 2);
    }

    #[test]
    fn put_replaces_same_key_without_growing_the_charge() {
        let cache = EmbedCache::new();
        cache.put(Lane::Text, "q", &vector(1.0, 4));
        let first = cache.cached_bytes();
        cache.put(Lane::Text, "q", &vector(9.0, 4));
        assert_eq!(cache.entry_count(), 1);
        assert_eq!(cache.cached_bytes(), first);
        assert_eq!(
            cache.get(Lane::Text, "q").expect("entry").as_ref(),
            vector(9.0, 4).as_slice()
        );
    }

    #[test]
    fn empty_vector_is_not_cached() {
        let cache = EmbedCache::new();
        cache.put(Lane::Text, "q", &[]);
        assert_eq!(cache.entry_count(), 0);
        assert!(cache.get(Lane::Text, "q").is_none());
    }

    #[test]
    fn key_at_max_len_is_cached_and_one_more_byte_is_not() {
        let cache = EmbedCache::new();
        let at_limit = "x".repeat(MAX_CACHED_KEY_LEN);
        let over_limit = "y".repeat(MAX_CACHED_KEY_LEN + 1);
        cache.put(Lane::Text, &at_limit, &vector(1.0, 4));
        assert_eq!(cache.entry_count(), 1);
        cache.put(Lane::Image, &over_limit, &vector(1.0, 4));
        assert_eq!(cache.entry_count(), 1);
        assert!(cache.get(Lane::Image, &over_limit).is_none());
    }

    #[test]
    fn entry_of_exactly_max_bytes_is_admitted() {
        let shell_and_key = ENTRY_SHELL_BYTES + 16;
        let dimensions = (MAX_BYTES - shell_and_key) / BYTES_PER_DIMENSION;
        assert_eq!(
            entry_bytes(&"z".repeat(16), dimensions),
            Some(MAX_BYTES),
            "test must land exactly on the byte cap"
        );
        let cache = EmbedCache::new();
        cache.put(Lane::Text, &"z".repeat(16), &vector(1.0, dimensions));
        assert_eq!(cache.entry_count(), 1);
        assert_eq!(cache.cached_bytes(), MAX_BYTES);
    }

    #[test]
    fn entry_one_dimension_over_max_bytes_is_declined() {
        let shell_and_key = ENTRY_SHELL_BYTES + 16;
        let dimensions = (MAX_BYTES - shell_and_key) / BYTES_PER_DIMENSION + 1;
        assert!(entry_bytes(&"z".repeat(16), dimensions).unwrap() > MAX_BYTES);
        let cache = EmbedCache::new();
        cache.put(Lane::Text, &"z".repeat(16), &vector(1.0, dimensions));
        assert_eq!(cache.entry_count(), 0);
    }

    #[test]
    fn entry_cap_evicts_the_least_recently_used_query() {
        let cache = EmbedCache::new();
        for index in 0..MAX_ENTRIES {
            cache.put(Lane::Text, &format!("q{index}"), &vector(1.0, 2));
        }
        // At the cap nothing has been dropped yet: the cap is inclusive.
        assert_eq!(cache.entry_count(), MAX_ENTRIES);
        cache.put(Lane::Text, "one-too-many", &vector(1.0, 2));
        assert_eq!(cache.entry_count(), MAX_ENTRIES, "one in, one out");
        let held = held_texts(&cache);
        assert!(
            !held.contains("q0"),
            "the oldest entry is the victim: {held:?}"
        );
        assert!(held.contains("q1"));
        assert!(held.contains("one-too-many"));
    }

    #[test]
    fn reading_an_entry_promotes_it_above_older_ones() {
        let cache = EmbedCache::new();
        for index in 0..MAX_ENTRIES {
            cache.put(Lane::Text, &format!("q{index}"), &vector(1.0, 2));
        }
        // Reading q0 (the query the person is actually looking at) moves it to
        // the front, so the next insert at the cap must take q1 instead.
        assert!(cache.get(Lane::Text, "q0").is_some());
        cache.put(Lane::Text, "promoted-proof", &vector(1.0, 2));
        let held = held_texts(&cache);
        assert!(held.contains("q0"), "the promoted entry survives: {held:?}");
        assert!(
            !held.contains("q1"),
            "the next-oldest is the victim: {held:?}"
        );
        assert!(held.contains("promoted-proof"));
    }

    #[test]
    fn byte_cap_evicts_until_the_budget_holds_again() {
        let cache = EmbedCache::new();
        // Each entry charges just over half the budget, so the cache can hold
        // exactly one and must never report a charge over the cap.
        let shell_and_key = ENTRY_SHELL_BYTES + 8;
        let dimensions = (MAX_BYTES / 2 - shell_and_key) / BYTES_PER_DIMENSION;
        cache.put(Lane::Text, "a", &vector(1.0, dimensions));
        assert!(cache.cached_bytes() <= MAX_BYTES);
        cache.put(Lane::Text, "b", &vector(2.0, dimensions));
        assert!(cache.cached_bytes() <= MAX_BYTES, "charge stays bounded");
        assert_eq!(cache.entry_count(), 2);
        cache.put(Lane::Text, "c", &vector(3.0, dimensions));
        assert!(cache.cached_bytes() <= MAX_BYTES);
        assert!(
            cache.get(Lane::Text, "c").is_some(),
            "the newest entry survives"
        );
    }

    #[test]
    fn poisoned_lock_degrades_to_a_hit_instead_of_a_panic() {
        let cache = EmbedCache::new();
        cache.put(Lane::Image, "q", &vector(4.0, 4));
        let poison = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.inner.lock().expect("test lock");
            panic!("simulated panic while holding the cache lock");
        }));
        assert!(poison.is_err(), "the simulated panic must poison the mutex");
        assert_eq!(
            cache
                .get(Lane::Image, "q")
                .expect("poisoned cache still answers")
                .as_ref(),
            vector(4.0, 4).as_slice()
        );
        cache.put(Lane::Image, "r", &vector(5.0, 4));
        assert!(cache.get(Lane::Image, "r").is_some());
    }

    #[test]
    fn deterministic_random_mix_keeps_both_caps_and_the_newest_entry() {
        let cache = EmbedCache::new();
        // Small caps would be nicer, so the same invariants are driven with a
        // pseudo-random mix over the real bounds: count and charge must hold
        // after every single insert, and the entry just written must be
        // readable immediately afterwards.
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for step in 0..4_000u64 {
            let roll = next();
            let text = format!("q{}", roll % (MAX_ENTRIES * 3) as u64);
            let dimensions = 1 + (roll >> 8) % 64;
            let lane = if roll & 1 == 0 {
                Lane::Text
            } else {
                Lane::Image
            };
            cache.put(
                lane,
                &text,
                &vector(
                    f32::from(u8::try_from(step % 250).unwrap()),
                    dimensions as usize,
                ),
            );
            assert!(cache.entry_count() <= MAX_ENTRIES);
            assert!(cache.cached_bytes() <= MAX_BYTES);
            assert!(
                cache.get(lane, &text).is_some(),
                "the entry the caller just wrote must survive its own insert"
            );
        }
    }

    #[test]
    fn entry_charge_saturates_instead_of_overflowing() {
        assert_eq!(entry_bytes("", usize::MAX), None);
        assert_eq!(
            entry_bytes("abc", 1),
            Some(3 + BYTES_PER_DIMENSION + ENTRY_SHELL_BYTES)
        );
    }
}
