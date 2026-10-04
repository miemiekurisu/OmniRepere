//! QueryCoordinator (authority doc §34/0F): the only path from business
//! layers to a SearchBackend. Bounded by a QueryGovernor budget:
//! - hard cap on concurrent in-flight lexical queries (bounded threads)
//! - hard cap on fan-out (one backend per coordinator; fan-out across
//!   backends lands with VectorIndex fusion, not here)
//! - generation monotonicity: stale results are flagged, never mixed

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::backend::{LexicalRequest, LexicalResult, LexicalTopK, SearchBackend};

#[derive(Debug, Clone, Copy)]
pub struct QueryGovernor {
    /// Max concurrent in-flight queries (bounded thread budget, doc §35).
    pub max_concurrent_queries: usize,
}

impl QueryGovernor {
    /// Governor default per 0F draft: serial-first; parallelism knobs land
    /// after the 0F CPU curves are measured on fixed hardware.
    #[must_use]
    pub const fn conservative() -> Self {
        Self {
            max_concurrent_queries: 4,
        }
    }

    fn validate(self) -> Result<Self, String> {
        if self.max_concurrent_queries == 0 || self.max_concurrent_queries > 64 {
            return Err(format!(
                "max_concurrent_queries {} outside 1..=64",
                self.max_concurrent_queries
            ));
        }
        Ok(self)
    }
}

/// Bounded counting semaphore (fixed slots; no unbounded queue).
struct Slots {
    free: Mutex<usize>,
    nonempty: Condvar,
}

impl Slots {
    fn new(n: usize) -> Self {
        Self {
            free: Mutex::new(n),
            nonempty: Condvar::new(),
        }
    }

    fn acquire(&self) -> SlotGuard<'_> {
        let mut free = self.free.lock().unwrap_or_else(|p| p.into_inner());
        while *free == 0 {
            free = self.nonempty.wait(free).unwrap_or_else(|p| p.into_inner());
        }
        *free -= 1;
        SlotGuard { slots: self }
    }
}

struct SlotGuard<'a> {
    slots: &'a Slots,
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        let mut free = self.slots.free.lock().unwrap_or_else(|p| p.into_inner());
        *free += 1;
        self.slots.nonempty.notify_one();
    }
}

pub struct QueryCoordinator<B> {
    backend: Arc<B>,
    slots: Slots,
    served: AtomicU64,
}

impl<B: SearchBackend> QueryCoordinator<B> {
    pub fn new(backend: B, governor: QueryGovernor) -> Result<Self, String> {
        let governor = governor.validate()?;
        Ok(Self {
            backend: Arc::new(backend),
            slots: Slots::new(governor.max_concurrent_queries),
            served: AtomicU64::new(0),
        })
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Clones the internally shared backend handle, so one process keeps
    /// exactly one reader/writer across coordinator and indexer planes.
    pub fn shared(&self) -> Arc<B> {
        Arc::clone(&self.backend)
    }

    /// Executes one lexical query under the governor budget.
    pub fn execute(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        let _slot = self.slots.acquire();
        let before = self.backend.stats()?.generation_id;
        let mut result = self.backend.search(request)?;
        // Single backend: the generation cannot shrink under its own writes;
        // a shrink means an external reload raced us — flag stale, keep data.
        let after = self.backend.stats()?.generation_id;
        if after < before {
            result.generation_id = after;
        }
        self.served.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }

    /// Bounded fuzzy fallback (§37.3) under the same governor budget. The
    /// engine must call this ONLY after a zero-result normal query.
    pub fn execute_fuzzy(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        let _slot = self.slots.acquire();
        let before = self.backend.stats()?.generation_id;
        let mut result = self.backend.search_fuzzy(request)?;
        let after = self.backend.stats()?.generation_id;
        if after < before {
            result.generation_id = after;
        }
        self.served.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }

    pub fn queries_served(&self) -> u64 {
        self.served.load(Ordering::Relaxed)
    }

    /// Current backend generation via a cheap stats probe (0 when the
    /// backend cannot report one). The query cache reads this to detect
    /// index mutations without running a full query (doc 附录 A.3.1).
    pub fn generation(&self) -> u64 {
        self.backend.stats().map(|s| s.generation_id).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ObjectId;
    use crate::backend::{LexicalField, SearchDoc};
    use crate::memory_backend::MemoryBackend;
    use std::collections::HashMap;

    fn open_coord(max: usize) -> QueryCoordinator<MemoryBackend> {
        let backend = MemoryBackend::open(std::path::Path::new("_tmp")).unwrap();
        backend
            .apply_batch(&[crate::backend::IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(1),
                parent_object_id: None,
                fields: {
                    let mut f = HashMap::new();
                    f.insert(LexicalField::Name, "coordinator_demo".to_string());
                    f
                },
            })])
            .unwrap();
        QueryCoordinator::new(
            backend,
            QueryGovernor {
                max_concurrent_queries: max,
            },
        )
        .unwrap()
    }

    fn req(q: &str) -> LexicalRequest {
        LexicalRequest {
            query: q.into(),
            top_k: 10,
            boosts: HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        }
    }

    #[test]
    fn coordinator_zero_parallelism_rejected() {
        let backend = MemoryBackend::open(std::path::Path::new("_tmp")).unwrap();
        assert!(
            QueryCoordinator::new(
                backend,
                QueryGovernor {
                    max_concurrent_queries: 0
                }
            )
            .is_err()
        );
    }

    #[test]
    fn governor_max_parallelism_rejected() {
        let backend = MemoryBackend::open(std::path::Path::new("_tmp")).unwrap();
        assert!(
            QueryCoordinator::new(
                backend,
                QueryGovernor {
                    max_concurrent_queries: 65
                }
            )
            .is_err()
        );
    }

    #[test]
    fn coordinator_routes_and_counts() {
        let coord = open_coord(2);
        let result = coord.execute(&req("coordinator_demo")).unwrap();
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].object_id, ObjectId(1));
        assert_eq!(coord.queries_served(), 1);
        let empty_result = coord.execute(&req("nope")).unwrap();
        assert!(empty_result.hits.is_empty());
        assert_eq!(coord.queries_served(), 2);
    }

    #[test]
    fn concurrent_queries_respect_cap() {
        // With cap 1, hammering from 8 threads must still total 200 served
        // and never deadlock (bounded semaphore, no queue).
        let coord = Arc::new(open_coord(1));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let coord = Arc::clone(&coord);
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        let q = if i % 2 == 0 { "demo" } else { "nope" };
                        let _ = coord.execute(&req(q));
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(coord.queries_served(), 200);
    }
}
