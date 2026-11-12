//! TextStore interface (authority doc §35.3): large extracted bodies live
//! out-of-index; the backend only stores snippet-able tokens. Batch 0D
//! ships the interface + a bounded in-memory reference impl; the file-backed
//! chunked store lands with ContentIndex (Batch 0E→1D).

use std::collections::HashMap;

use thiserror::Error;

use crate::ContentId;

/// Hard ceiling for one `get_range` read (doc §1 bounded I/O). Callers
/// (segment preview, evidence) already cap below this; the store enforces it
/// so a corrupt segment map can never ask for a multi-MB allocation.
pub const MAX_RANGE_BYTES: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum TextStoreError {
    #[error("text store full: {needed} bytes need, {available} free")]
    Full { needed: u64, available: u64 },
    #[error("content {} not found", .0.0)]
    NotFound(ContentId),
    #[error("text store error: {0}")]
    Other(String),
}

pub type TextResult<T> = std::result::Result<T, TextStoreError>;

impl TextStoreError {
    pub(crate) fn from_io(err: std::io::Error) -> Self {
        Self::Other(err.to_string())
    }

    pub(crate) fn poisoned() -> Self {
        Self::Other("text store lock poisoned".into())
    }
}

/// Hard byte budget keeper: caches/stores must declare a max (doc §37).
pub trait TextStore: Send + Sync {
    fn put(&self, id: ContentId, body: &[u8]) -> TextResult<()>;
    fn get(&self, id: ContentId) -> TextResult<Vec<u8>>;
    /// Best-effort bounded read: at most `max` bytes of the body. The
    /// default reads the full body then truncates; file-backed stores
    /// override with a partial read so snippet queries never pay for a
    /// whole multi-MB body (bounded I/O, doc §11.2/§33).
    fn get_prefix(&self, id: ContentId, max: usize) -> TextResult<Vec<u8>> {
        self.get(id).map(|mut data| {
            data.truncate(max);
            data
        })
    }
    /// Bounded random-access read: at most `len` bytes starting at
    /// `offset`, capped by [`MAX_RANGE_BYTES`]. The default reads the whole
    /// body and slices it; the file-backed store overrides this with a seek +
    /// bounded read so a segment preview never pays for a multi-MB body
    /// (doc §11.2/§33). A range starting past the end is an error, never a
    /// silent empty read, so a stale segment map is detectable.
    fn get_range(&self, id: ContentId, offset: u64, len: usize) -> TextResult<Vec<u8>> {
        let data = self.get(id)?;
        let start = usize::try_from(offset)
            .map_err(|_| TextStoreError::Other("range offset exceeds usize".into()))?;
        if start > data.len() {
            return Err(TextStoreError::Other(format!(
                "range offset {offset} past body length {}",
                data.len()
            )));
        }
        let end = start
            .saturating_add(len.min(MAX_RANGE_BYTES))
            .min(data.len());
        Ok(data[start..end].to_vec())
    }
    /// Stored body length in bytes. `NotFound` when the body is absent so a
    /// caller can distinguish "empty body" from "no body".
    fn len(&self, id: ContentId) -> TextResult<u64>;
    fn delete(&self, id: ContentId) -> TextResult<()>;
    fn exists(&self, id: ContentId) -> TextResult<bool>;
    fn used_bytes(&self) -> u64;
    fn max_bytes(&self) -> u64;
}

/// Reference implementation with a strict byte budget. Body limit is
/// deduped by replacing prior content — total usage never exceeds budget.
pub struct InMemoryTextStore {
    max_bytes: u64,
    inner: std::sync::Mutex<Inner>,
}

struct Inner {
    bodies: HashMap<ContentId, Vec<u8>>,
    used: u64,
}

impl InMemoryTextStore {
    pub fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            inner: std::sync::Mutex::new(Inner {
                bodies: HashMap::new(),
                used: 0,
            }),
        }
    }
}

impl TextStore for InMemoryTextStore {
    fn put(&self, id: ContentId, body: &[u8]) -> TextResult<()> {
        let len = u64::try_from(body.len())
            .map_err(|_| TextStoreError::Other("body length exceeds u64".into()))?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| TextStoreError::Other("text store lock poisoned".into()))?;
        let prior = u64::try_from(inner.bodies.get(&id).map_or(0, Vec::len)).unwrap_or(0);
        let needed = inner.used + len - prior;
        if needed > self.max_bytes {
            return Err(TextStoreError::Full {
                needed,
                available: self.max_bytes.saturating_sub(inner.used),
            });
        }
        inner.used = needed;
        inner.bodies.insert(id, body.to_vec());
        Ok(())
    }

    fn get(&self, id: ContentId) -> TextResult<Vec<u8>> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| TextStoreError::Other("text store lock poisoned".into()))?;
        inner
            .bodies
            .get(&id)
            .cloned()
            .ok_or(TextStoreError::NotFound(id))
    }

    fn get_range(&self, id: ContentId, offset: u64, len: usize) -> TextResult<Vec<u8>> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| TextStoreError::Other("text store lock poisoned".into()))?;
        let body = inner.bodies.get(&id).ok_or(TextStoreError::NotFound(id))?;
        let start = usize::try_from(offset)
            .map_err(|_| TextStoreError::Other("range offset exceeds usize".into()))?;
        if start > body.len() {
            return Err(TextStoreError::Other(format!(
                "range offset {offset} past body length {}",
                body.len()
            )));
        }
        let end = start
            .saturating_add(len.min(MAX_RANGE_BYTES))
            .min(body.len());
        Ok(body[start..end].to_vec())
    }

    fn len(&self, id: ContentId) -> TextResult<u64> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| TextStoreError::Other("text store lock poisoned".into()))?;
        let body = inner.bodies.get(&id).ok_or(TextStoreError::NotFound(id))?;
        Ok(u64::try_from(body.len()).unwrap_or(u64::MAX))
    }

    fn delete(&self, id: ContentId) -> TextResult<()> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| TextStoreError::Other("text store lock poisoned".into()))?;
        if let Some(body) = inner.bodies.remove(&id) {
            inner.used = inner
                .used
                .saturating_sub(u64::try_from(body.len()).unwrap_or(u64::MAX));
        }
        Ok(())
    }

    fn exists(&self, id: ContentId) -> TextResult<bool> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| TextStoreError::Other("text store lock poisoned".into()))?;
        Ok(inner.bodies.contains_key(&id))
    }

    fn used_bytes(&self) -> u64 {
        self.inner.lock().map(|i| i.used).unwrap_or(u64::MAX)
    }

    fn max_bytes(&self) -> u64 {
        self.max_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Store that relies on the trait's default `get_prefix`/`get_range`
    /// bodies, so those fallbacks stay covered.
    struct BareStore(std::sync::Mutex<HashMap<ContentId, Vec<u8>>>);

    impl TextStore for BareStore {
        fn put(&self, id: ContentId, body: &[u8]) -> TextResult<()> {
            self.0.lock().unwrap().insert(id, body.to_vec());
            Ok(())
        }

        fn get(&self, id: ContentId) -> TextResult<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .get(&id)
                .cloned()
                .ok_or(TextStoreError::NotFound(id))
        }

        fn len(&self, id: ContentId) -> TextResult<u64> {
            Ok(self.get(id)?.len() as u64)
        }

        fn delete(&self, id: ContentId) -> TextResult<()> {
            self.0.lock().unwrap().remove(&id);
            Ok(())
        }

        fn exists(&self, id: ContentId) -> TextResult<bool> {
            Ok(self.0.lock().unwrap().contains_key(&id))
        }

        fn used_bytes(&self) -> u64 {
            self.0
                .lock()
                .unwrap()
                .values()
                .map(|b| b.len() as u64)
                .sum()
        }

        fn max_bytes(&self) -> u64 {
            u64::MAX
        }
    }

    #[test]
    fn trait_default_prefix_and_range_read_the_body() {
        let store = BareStore(std::sync::Mutex::new(HashMap::new()));
        let id = ContentId(11);
        store.put(id, b"0123456789").unwrap();
        assert_eq!(store.get_prefix(id, 4).unwrap(), b"0123");
        assert_eq!(store.get_prefix(id, 0).unwrap(), b"");
        assert_eq!(store.get_prefix(id, 99).unwrap(), b"0123456789");
        assert_eq!(store.get_range(id, 3, 4).unwrap(), b"3456");
        assert_eq!(store.get_range(id, 10, 4).unwrap(), b"");
        assert_eq!(store.get_range(id, 8, 999).unwrap(), b"89");
        assert!(store.get_range(id, 11, 1).is_err());
        let wide = vec![7u8; MAX_RANGE_BYTES + 10];
        store.put(id, &wide).unwrap();
        assert_eq!(
            store.get_range(id, 0, MAX_RANGE_BYTES + 10).unwrap().len(),
            MAX_RANGE_BYTES
        );
        assert_eq!(store.len(id).unwrap(), wide.len() as u64);
        assert!(store.exists(id).unwrap());
        assert_eq!(store.used_bytes(), wide.len() as u64);
        assert_eq!(store.max_bytes(), u64::MAX);
        store.delete(id).unwrap();
        assert!(!store.exists(id).unwrap());
    }

    #[test]
    fn poisoned_constructor_is_a_structured_error() {
        assert!(matches!(
            TextStoreError::poisoned(),
            TextStoreError::Other(_)
        ));
    }

    #[test]
    fn poisoned_lock_surfaces_an_error_instead_of_panicking() {
        let store = InMemoryTextStore::new(16);
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                let _guard = store.inner.lock().unwrap();
                panic!("poison the text store mutex");
            });
            assert!(handle.join().is_err());
            let id = ContentId(1);
            assert!(matches!(store.put(id, b"x"), Err(TextStoreError::Other(_))));
            assert!(matches!(store.get(id), Err(TextStoreError::Other(_))));
            assert!(matches!(
                store.get_range(id, 0, 1),
                Err(TextStoreError::Other(_))
            ));
            assert!(matches!(store.len(id), Err(TextStoreError::Other(_))));
            assert!(matches!(store.delete(id), Err(TextStoreError::Other(_))));
            assert!(matches!(store.exists(id), Err(TextStoreError::Other(_))));
            assert_eq!(store.used_bytes(), u64::MAX);
        });
    }

    #[test]
    fn put_get_delete_roundtrip() {
        let store = InMemoryTextStore::new(1024);
        let id = ContentId(7);
        assert_eq!(store.max_bytes(), 1024);
        assert!(!store.exists(id).unwrap());
        store.put(id, b"hello body").unwrap();
        assert!(store.exists(id).unwrap());
        assert_eq!(store.get(id).unwrap(), b"hello body");
        assert_eq!(store.used_bytes(), 10);
        store.delete(id).unwrap();
        assert!(!store.exists(id).unwrap());
        assert!(matches!(store.get(id), Err(TextStoreError::NotFound(_))));
    }

    #[test]
    fn budget_is_enforced() {
        // below / at / above the limit
        let store = InMemoryTextStore::new(8);
        store.put(ContentId(1), b"12345678").unwrap();
        assert!(matches!(
            store.put(ContentId(2), b"9"),
            Err(TextStoreError::Full { .. })
        ));
        store.delete(ContentId(1)).unwrap();
        store.put(ContentId(2), b"9").unwrap();
        // replace keeps accounting exact
        store.put(ContentId(2), b"1234").unwrap();
        assert_eq!(store.used_bytes(), 4);
    }

    #[test]
    fn get_range_reads_only_the_requested_window() {
        let store = InMemoryTextStore::new(1024);
        let id = ContentId(3);
        store.put(id, b"0123456789").unwrap();
        assert_eq!(store.get_range(id, 0, 4).unwrap(), b"0123");
        assert_eq!(store.get_range(id, 4, 4).unwrap(), b"4567");
        // at the last byte / one past it / clamp past the end
        assert_eq!(store.get_range(id, 9, 1).unwrap(), b"9");
        assert_eq!(store.get_range(id, 10, 1).unwrap(), b"");
        assert_eq!(store.get_range(id, 8, 999).unwrap(), b"89");
        // len = 0 is always empty, even at the exact end
        assert_eq!(store.get_range(id, 10, 0).unwrap(), b"");
        assert!(store.get_range(id, 11, 1).is_err());
        assert_eq!(store.len(id).unwrap(), 10);
        assert!(matches!(
            store.len(ContentId(4)),
            Err(TextStoreError::NotFound(_))
        ));
    }

    #[test]
    fn get_range_on_empty_body_is_empty() {
        let store = InMemoryTextStore::new(1024);
        let id = ContentId(5);
        store.put(id, b"").unwrap();
        assert_eq!(store.get_range(id, 0, 8).unwrap(), b"");
        assert_eq!(store.len(id).unwrap(), 0);
    }
}
