//! TextStore interface (authority doc §35.3): large extracted bodies live
//! out-of-index; the backend only stores snippet-able tokens. Batch 0D
//! ships the interface + a bounded in-memory reference impl; the file-backed
//! chunked store lands with ContentIndex (Batch 0E→1D).

use std::collections::HashMap;

use thiserror::Error;

use crate::ContentId;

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

    #[test]
    fn put_get_delete_roundtrip() {
        let store = InMemoryTextStore::new(1024);
        let id = ContentId(7);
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
}
