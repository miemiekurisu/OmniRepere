//! Concepts Plane 鈥?the independent object-information store of the photo
//! lanes (authority doc 搂5.1, ADR-MODEL-005 搂4c L1 wiring). Every photo
//! that carries L1 detector hits contributes one canonical row per class
//! (`concept` = COCO slug; the zh alias never keys the ledger), and the
//! store keeps corpus aggregates:
//!
//! - `obj_concept`: one row per (photo, concept) with the photo-side best
//!   score 鈥?the lifecycle twin of the photo object row, so file deletion
//!   drops its evidence exactly once.
//! - `concept_df`: `df` (photos carrying the concept) plus `score_sum`
//!   (rolling sum of per-photo best scores) 鈥?the corpus-wide inputs of
//!
//!   ObjectInformation(c) = IDF(c) 脳 Confidence(c),
//!   IDF(c) = ln((N+1)/(df(c)+1)),
//!   Confidence(c) = score_sum(c)/df(c).
//!
//! The store owns NOTHING about query ranking: the engine reads the
//! aggregates through `aggregate` and turns them into lexical field
//! boosts under its own lever. Zero coupling: no search/IPC/model types;
//! identity is the plain `u64` object id, so this crate does not even
//! depend on ps-domain.
//!
//! Resource bounds (AGENTS): rows are photos 脳 classes (鈮?0/photo) and
//! aggregate rows are distinct concepts (鈮?0 for the elected model), so
//! both grow only with real corpus content and are purged with it.

use std::path::Path;

use rusqlite::Connection;
use thiserror::Error;

/// Current schema version; incompatible layout changes bump this and add
/// a migration (never mutate meaning in place).
pub const SCHEMA_VERSION: i64 = 1;

/// Upper bound of the corpus-scaled lexical boost for rare concepts
/// (authority doc 搂5.1). 1.0 = neutral; the engine adds this span times
/// the IDF share so the multiplier stays in `[1.0, 1.0 + SPAN]` for any
/// corpus size (ln(N) normalizes the unbounded log).
pub const WEIGHT_SPAN: f64 = 2.0;

/// Per-query concept-term match cap 鈥?the engine's query side folds at
/// most this many stored labels into a boost decision (bounded work).
pub const MAX_TERMS_PER_QUERY: usize = 8;

pub type Result<T> = std::result::Result<T, ConceptError>;

#[derive(Debug, Error)]
pub enum ConceptError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Validation(String),
    #[error("concept store corrupt: {0}")]
    Corrupt(String),
}

/// One canonical detector hit of a photo: the COCO slug plus the class's
/// best score in that photo (0 < score 鈮?1 by the L1 contract).
#[derive(Debug, Clone, PartialEq)]
pub struct ConceptHit {
    pub concept: String,
    pub score: f32,
}

/// A photo's concept set as the photo lane decided it (one hit per class,
/// highest score wins 鈥?engine-side dedupe keeps the store free of it).
#[derive(Debug, Clone, PartialEq)]
pub struct ConceptDoc {
    pub object_id: u64,
    pub hits: Vec<ConceptHit>,
}

/// Corpus aggregate read back for one concept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aggregate {
    pub df: u64,
    pub score_sum: f64,
}

impl Aggregate {
    /// Per authority doc 搂5.1: `Confidence = score_sum / df`; `df` is
    /// always 鈮?1 when this struct exists (the store never keeps an
    /// aggregate without a photo backing it).
    #[must_use]
    pub fn confidence(self) -> f64 {
        self.score_sum / (self.df.max(1) as f64)
    }
}

fn open_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS obj_concept (
            obj INTEGER NOT NULL,
            concept TEXT NOT NULL,
            score REAL NOT NULL,
            PRIMARY KEY (obj, concept)
        );
        CREATE INDEX IF NOT EXISTS obj_concept_concept ON obj_concept (concept);
        CREATE TABLE IF NOT EXISTS concept_df (
            concept TEXT PRIMARY KEY,
            df INTEGER NOT NULL,
            score_sum REAL NOT NULL
        );
        CREATE TABLE IF NOT EXISTS concept_meta (
            key TEXT PRIMARY KEY,
            value INTEGER NOT NULL
        );",
    )?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        // Fresh file: stamp the build's schema version.
        return conn
            .execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
            .map_err(ConceptError::from);
    }
    if version != SCHEMA_VERSION {
        // Any other stamp (older or newer) is foreign to this build;
        // migrations own the file. This never guesses.
        return Err(ConceptError::Corrupt(format!(
            "schema version {version} does not match build {SCHEMA_VERSION}; migration required"
        )));
    }
    Ok(())
}

/// The L1 key is a model-fixed COCO slug, but the store defends itself
/// against label/ score drift anyway (empty, oversized, NUL-bearing).
fn validate_row(concept: &str, score: f32) -> Result<()> {
    if concept.is_empty() || concept.len() > 64 || concept.contains('\0') {
        return Err(ConceptError::Validation(format!(
            "concept label rejected: {concept:?}"
        )));
    }
    if !(score.is_finite() && score > 0.0 && score <= 1.0) {
        return Err(ConceptError::Validation(format!(
            "concept score rejected: {score}"
        )));
    }
    Ok(())
}

/// Object-identity encoding for the SQLite INTEGER column: the engine's
/// `path_object_id` is an FNV hash living on the full u64 range, so a
/// `try_from` would reject half the namespace. The store instead uses a
/// LOSSLESS bitcast (`u64 as i64`, two's complement) 鈥?deterministic on
/// every platform and an exact inverse on the query side.
fn obj_i64(object_id: u64) -> i64 {
    object_id as i64
}

fn bump_n(tx: &rusqlite::Transaction<'_>, delta: i64) -> std::result::Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO concept_meta (key, value) VALUES ('n_docs', ?1)
         ON CONFLICT(key) DO UPDATE SET value = value + ?1",
        [delta],
    )?;
    Ok(())
}

/// The independent store; one connection per process plane (ingest
/// writes, query mirror opens read 鈥?the caller decides).
pub struct ConceptStore {
    // Sync contract (Arc-shared with indexer threads): rusqlite's
    // Connection is Send-but-not-Sync; one serialized ledger connection
    // is exactly the write profile a single SQLite file supports anyway.
    conn: std::sync::Mutex<Connection>,
}

impl std::fmt::Debug for ConceptStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConceptStore").finish_non_exhaustive()
    }
}

impl ConceptStore {
    /// Locks the single ledger connection; a poisoned guard means a
    /// sibling thread panicked mid-transaction 鈥?surface it instead of
    /// silently double-counting a half-applied ledger.
    fn conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| {
            ConceptError::Sqlite(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                Some("concept ledger connection poisoned".into()),
            ))
        })
    }

    /// Opens (creating as needed) the store at `path` 鈥?`data_dir/
    /// concepts.sqlite` in production. Note: the engine planes own
    /// `create_dir_all` for `data_dir`; this opener relies on that and
    /// surfaces SQLite's own errors otherwise (single-mover principle,
    /// no half-created trees on a query-mirror path).
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        open_schema(&conn)?;
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
        })
    }

    /// Query-plane opener (ADR-EXEC-002): the ingest process owns writes
    /// and schema stamping; a read-only mirror surface only reads. The
    /// file must already carry this build's schema 鈥?read-only errors
    /// surface verbatim (a reader never creates or migrates the file).
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(ConceptError::Corrupt(format!(
                "schema version {version} does not match build {SCHEMA_VERSION}; \
                 read-only mirror requires the ingest-created file"
            )));
        }
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
        })
    }

    /// Tests/failed-plane stand-ins: a fresh store whose lifetime equals
    /// the connection (nothing touches disk).
    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        open_schema(&conn)?;
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
        })
    }

    /// Mirrors the photo into the ledger idempotently: concepts that are
    /// new for the photo raise the aggregate df, vanished ones lower it,
    /// rescored ones shift `score_sum` by the delta 鈥?`df` stays the
    /// photo count and re-runs of the same photo never double-count.
    pub fn upsert_photo(&self, doc: &ConceptDoc) -> Result<()> {
        if doc.hits.is_empty() {
            // Nothing to model 鈥?but a photo that carried rows before
            // must lose them (the concept set has shrunk to nothing).
            return self.remove_photo(doc.object_id);
        }
        if doc.hits.len() > 80 {
            return Err(ConceptError::Validation(format!(
                "concept hits rejected: {} > 80",
                doc.hits.len()
            )));
        }
        let conn = self.conn()?;
        let tx = conn.unchecked_transaction()?;
        let mut dedup: Vec<ConceptHit> = Vec::with_capacity(doc.hits.len());
        for hit in &doc.hits {
            validate_row(&hit.concept, hit.score)?;
            if !dedup.iter().any(|kept| kept.concept == hit.concept) {
                dedup.push(hit.clone());
            }
        }
        let obj_id = obj_i64(doc.object_id);
        let fresh: bool = tx
            .query_row(
                "SELECT COUNT(*) FROM obj_concept WHERE obj = ?1 LIMIT 1",
                [obj_id],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count == 0)?;
        if fresh {
            bump_n(&tx, 1)?;
        }
        let old: Vec<(String, f64)> = {
            let mut stmt =
                tx.prepare_cached("SELECT concept, score FROM obj_concept WHERE obj = ?1")?;
            stmt.query_map([obj_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        tx.execute("DELETE FROM obj_concept WHERE obj = ?1", [obj_id])?;
        // Aggregates walk the OLD rows down first (concept-level deltas
        // stay exact even when the photo keeps a concept but rescores).
        for (concept, score) in &old {
            tx.execute(
                "UPDATE concept_df SET df = df - 1, score_sum = score_sum - ?2
                 WHERE concept = ?1 AND df > 0",
                rusqlite::params![concept, score],
            )?;
        }
        // Aggregates no photo backs anymore are stale by definition
        // (df floored at 0 by the guard above).
        tx.execute("DELETE FROM concept_df WHERE df <= 0", [])?;
        for hit in &dedup {
            tx.execute(
                "INSERT INTO obj_concept (obj, concept, score) VALUES (?1, ?2, ?3)",
                rusqlite::params![obj_id, hit.concept, f64::from(hit.score)],
            )?;
            tx.execute(
                "INSERT INTO concept_df (concept, df, score_sum) VALUES (?1, 1, ?2)
                 ON CONFLICT(concept) DO UPDATE SET df = df + 1, score_sum = score_sum + ?2",
                rusqlite::params![hit.concept, f64::from(hit.score)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops a photo's evidence entirely (file deletion / re-homed);
    /// photos that never carried rows are a no-op, so double-removal is
    /// safe and the n ledger stays truthful (it only counts backers).
    pub fn remove_photo(&self, object_id: u64) -> Result<()> {
        let obj_id = obj_i64(object_id);
        let conn = self.conn()?;
        let tx = conn.unchecked_transaction()?;
        let hits: Vec<(String, f64)> = {
            let mut stmt =
                tx.prepare_cached("SELECT concept, score FROM obj_concept WHERE obj = ?1")?;
            stmt.query_map([obj_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        if hits.is_empty() {
            return Ok(());
        }
        tx.execute("DELETE FROM obj_concept WHERE obj = ?1", [obj_id])?;
        for (concept, score) in &hits {
            tx.execute(
                "UPDATE concept_df SET df = df - 1, score_sum = score_sum - ?2
                 WHERE concept = ?1 AND df > 0",
                rusqlite::params![concept, score],
            )?;
        }
        tx.execute("DELETE FROM concept_df WHERE df <= 0", [])?;
        bump_n(&tx, -1)?;
        tx.commit()?;
        Ok(())
    }

    /// Aggregate for one concept; `None` = no photo carries it.
    pub fn aggregate(&self, concept: &str) -> Result<Option<Aggregate>> {
        let conn = self.conn()?;
        let mut stmt =
            conn.prepare_cached("SELECT df, score_sum FROM concept_df WHERE concept = ?1")?;
        let row = stmt
            .query_row([concept], |row| {
                Ok(Aggregate {
                    df: u64::try_from(row.get::<_, i64>(0)?).map_err(|_| {
                        rusqlite::Error::InvalidColumnType(
                            1,
                            "df".into(),
                            rusqlite::types::Type::Integer,
                        )
                    })?,
                    score_sum: row.get(1)?,
                })
            })
            .map(Some)
            .or_else(|err| {
                if err == rusqlite::Error::QueryReturnedNoRows {
                    Ok(None)
                } else {
                    Err(err)
                }
            })?;
        Ok(row)
    }

    /// Corpus extent used by the IDF normalizer: photos that carry at
    /// least one concept row (ledger-truthful even mid-flight).
    pub fn n_docs(&self) -> u64 {
        // A poisoned sibling (or any read failure) reads 0 = unweighted:
        // ranking degrades to the pre-ledger neutral multiplier, never
        // to a guessed corpus size.
        let Ok(conn) = self.conn.lock() else {
            return 0;
        };
        conn.query_row(
            "SELECT value FROM concept_meta WHERE key = 'n_docs'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|v| u64::try_from(v).unwrap_or(0))
        .unwrap_or(0)
    }

    /// Ranking helper (authority doc 搂5.1): the corpus-scaled lexical
    /// boost for a matched concept. `1.0` is neutral; the range is
    /// `[1.0, 1.0 + WEIGHT_SPAN)` with the open top reached in the limit
    /// df鈫? (unreachable: an aggregate exists only with df 鈮?1), so a df=1
    /// rare concept in a corpus of N lands just under the top. Wrong-shape
    /// inputs round-trip to neutral (the caller only adds weight).
    #[must_use]
    pub fn weight_for(n: u64, agg: Option<Aggregate>) -> f64 {
        let Some(agg) = agg else {
            return 1.0;
        };
        if agg.df == 0 || n == 0 {
            return 1.0;
        }
        let n_f = n as f64;
        let df_f = agg.df as f64;
        // ln() over any u64+1 magnitude is finite, so both lns are;
        // a corrupt ledger (df > N) yields negative idf 鈥?the clamp
        // degrades it to neutral instead of trusting the garbage.
        let idf = ((n_f + 1.0).ln()) - ((df_f + 1.0).ln());
        let max = (n_f + 1.0).ln();
        let share = (idf / max).clamp(0.0, 1.0);
        1.0 + WEIGHT_SPAN * share
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repo-local scratch root (AGENTS 搂15 + owner rule: zero writes
    /// outside the project folder 鈥?system temp is off-limits).
    fn scratch_root() -> std::path::PathBuf {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-concepts");
        std::fs::create_dir_all(&dir).expect("scratch root");
        dir
    }

    fn hit(concept: &str, score: f32) -> ConceptHit {
        ConceptHit {
            concept: concept.to_owned(),
            score,
        }
    }

    fn doc(object_id: u64, hits: Vec<ConceptHit>) -> ConceptDoc {
        ConceptDoc { object_id, hits }
    }

    #[test]
    fn in_memory_store_opens_with_schema() {
        let store = ConceptStore::in_memory().expect("in-memory store");
        assert_eq!(store.n_docs(), 0);
        assert_eq!(store.aggregate("person").expect("aggregate read"), None);
    }

    #[test]
    fn open_creates_schema_at_path() {
        let dir = scratch_root().join("ps-concepts-open");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(format!("store-{}.sqlite", std::process::id()));
        let store = ConceptStore::open(&path).expect("open");
        store
            .upsert_photo(&doc(1, vec![hit("person", 0.9)]))
            .expect("upsert");
        drop(store);
        // Reopen keeps the row (schema survives the process boundary).
        let store = ConceptStore::open(&path).expect("reopen");
        assert_eq!(store.n_docs(), 1);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn open_read_only_reads_ingest_created_file() {
        let dir = scratch_root().join("ps-concepts-readonly");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(format!("ro-{}.sqlite", std::process::id()));
        {
            let store = ConceptStore::open(&path).expect("ingest open");
            store
                .upsert_photo(&doc(9, vec![hit("zebra", 0.8)]))
                .expect("upsert");
        }
        let ro = ConceptStore::open_read_only(&path).expect("read-only mirror");
        assert_eq!(ro.n_docs(), 1);
        let zebra = ro.aggregate("zebra").expect("agg").expect("present");
        assert_eq!(zebra.df, 1);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn open_read_only_rejects_missing_file() {
        let dir = scratch_root().join("ps-concepts-readonly-missing");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(format!("missing-{}.sqlite", std::process::id()));
        let err = ConceptStore::open_read_only(&path).expect_err("missing file");
        assert!(matches!(err, ConceptError::Sqlite(_)), "{err:?}");
        assert!(!path.exists(), "read-only must never create the file");
    }

    #[test]
    fn open_read_only_rejects_foreign_schema() {
        let dir = scratch_root().join("ps-concepts-readonly-schema");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(format!("stale-{}.sqlite", std::process::id()));
        {
            let conn = Connection::open(&path).expect("raw open");
            open_schema(&conn).expect("stamp");
            conn.execute("PRAGMA user_version = 99", [])
                .expect("foreign version");
        }
        let err = ConceptStore::open_read_only(&path).expect_err("newer schema");
        assert!(matches!(err, ConceptError::Corrupt(_)), "{err:?}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn upsert_counts_df_and_n() {
        let store = ConceptStore::in_memory().expect("store");
        store
            .upsert_photo(&doc(1, vec![hit("person", 0.9), hit("dog", 0.5)]))
            .expect("upsert 1");
        store
            .upsert_photo(&doc(2, vec![hit("person", 0.7)]))
            .expect("upsert 2");
        let person = store.aggregate("person").expect("agg").expect("present");
        assert_eq!(person.df, 2);
        // f32 storage precision (L1 scores are f32 by contract).
        assert!((person.score_sum - 1.6).abs() < 1e-6, "{person:?}");
        let dog = store.aggregate("dog").expect("agg").expect("present");
        assert_eq!(dog.df, 1);
        assert_eq!(store.n_docs(), 2);
    }

    #[test]
    fn upsert_is_idempotent_and_rescores_in_place() {
        let store = ConceptStore::in_memory().expect("store");
        store
            .upsert_photo(&doc(1, vec![hit("person", 0.9), hit("dog", 0.5)]))
            .expect("upsert");
        // Same photo, new score set: df stays 2/1, score_sum moves with
        // the deltas, and the N ledger does NOT double-count.
        store
            .upsert_photo(&doc(1, vec![hit("person", 0.6), hit("cat", 0.8)]))
            .expect("rescore");
        assert_eq!(store.n_docs(), 1);
        let person = store.aggregate("person").expect("agg").expect("present");
        assert_eq!(person.df, 1);
        assert!((person.score_sum - 0.6).abs() < 1e-6, "{person:?}");
        let dog = store.aggregate("dog").expect("agg");
        assert_eq!(dog, None, "photo dropped dog 鈫?aggregate gone");
        let cat = store.aggregate("cat").expect("agg").expect("present");
        assert_eq!(cat.df, 1);
    }

    #[test]
    fn remove_photo_decrements_and_missing_is_noop() {
        let store = ConceptStore::in_memory().expect("store");
        store
            .upsert_photo(&doc(7, vec![hit("pig", 0.4)]))
            .expect("upsert");
        store.remove_photo(7).expect("remove");
        assert_eq!(store.n_docs(), 0);
        assert_eq!(store.aggregate("pig").expect("agg"), None);
        // Double removal and never-indexed removal are no-ops.
        store.remove_photo(7).expect("remove again");
        store.remove_photo(9).expect("remove ghost");
        assert_eq!(store.n_docs(), 0);
    }

    #[test]
    fn empty_hit_set_shrinks_to_nothing() {
        let store = ConceptStore::in_memory().expect("store");
        store
            .upsert_photo(&doc(3, vec![hit("sheep", 0.5)]))
            .expect("upsert");
        store.upsert_photo(&doc(3, Vec::new())).expect("shrink");
        assert_eq!(store.n_docs(), 0);
        assert_eq!(store.aggregate("sheep").expect("agg"), None);
    }

    #[test]
    fn invalid_labels_and_scores_are_rejected() {
        let store = ConceptStore::in_memory().expect("store");
        for (concept, score) in [
            ("", 0.5f32),
            ("\0nul", 0.5),
            (&*("x".repeat(65)), 0.5),
            ("motorcycle", 0.0),
            ("motorcycle", -0.1),
            ("motorcycle", 1.1),
            ("motorcycle", f32::NAN),
        ] {
            let err = store
                .upsert_photo(&doc(5, vec![hit(concept, score)]))
                .expect_err("must reject");
            assert!(
                matches!(err, ConceptError::Validation(_)),
                "got {err:?} for ({concept:?},{score})"
            );
        }
        assert_eq!(store.n_docs(), 0, "rejections must not leak rows");
    }

    #[test]
    fn oversized_hit_set_is_rejected() {
        let store = ConceptStore::in_memory().expect("store");
        let hits: Vec<ConceptHit> = (0..81).map(|i| hit(&format!("c{i}"), 0.5)).collect();
        let err = store
            .upsert_photo(&doc(4, hits))
            .expect_err("81 classes rejected");
        assert!(matches!(err, ConceptError::Validation(_)), "{err:?}");
    }

    #[test]
    fn duplicate_concepts_inside_one_photo_dedupe() {
        let store = ConceptStore::in_memory().expect("store");
        store
            .upsert_photo(&doc(6, vec![hit("bird", 0.9), hit("bird", 0.4)]))
            .expect("dupes");
        let bird = store.aggregate("bird").expect("agg").expect("present");
        assert_eq!(bird.df, 1, "one row per (photo,class)");
        assert!((bird.score_sum - 0.9).abs() < 1e-6, "{bird:?}");
    }

    #[test]
    fn schema_version_mismatch_is_corrupt() {
        let dir = scratch_root().join("ps-concepts-schema");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(format!("newer-{}.sqlite", std::process::id()));
        {
            let conn = Connection::open(&path).expect("sqlite open");
            conn.execute_batch("PRAGMA user_version = 99;")
                .expect("ver");
        }
        let err = ConceptStore::open(&path).expect_err("newer schema rejected");
        assert!(matches!(err, ConceptError::Corrupt(_)), "{err:?}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn aggregate_confidence_is_normalized_mean() {
        let agg = Aggregate {
            df: 4,
            score_sum: 3.2,
        };
        assert!((agg.confidence() - 0.8).abs() < 1e-9);
        // Defensive floor: df=0 must not divide by zero.
        let zero = Aggregate {
            df: 0,
            score_sum: 1.0,
        };
        assert!(zero.confidence().is_finite());
    }

    #[test]
    fn weight_bounds_across_corpus_extents() {
        // Missing aggregate 鈫?neutral.
        assert_eq!(ConceptStore::weight_for(0, None), 1.0);
        // Degenerate shapes 鈫?neutral (df zero, n zero).
        assert_eq!(
            ConceptStore::weight_for(
                0,
                Some(Aggregate {
                    df: 1,
                    score_sum: 0.5,
                })
            ),
            1.0
        );
        assert_eq!(
            ConceptStore::weight_for(
                10,
                Some(Aggregate {
                    df: 0,
                    score_sum: 0.5,
                })
            ),
            1.0
        );
        // Common concept in a big corpus: near-neutral but still positive.
        let common = ConceptStore::weight_for(
            1_000,
            Some(Aggregate {
                df: 900,
                score_sum: 90.0,
            }),
        );
        assert!(common > 1.0 && common < 1.1, "common got {common}");
        // Rare concept: ranks just under the open top (df=1 share =
        // ln((N+1)/2)/ln(N+1) 鈮?0.8997 at N=1k; grows 鈫?).
        let rare = ConceptStore::weight_for(
            1_000,
            Some(Aggregate {
                df: 1,
                score_sum: 0.9,
            }),
        );
        assert!(
            rare > 1.0 + 0.89 * WEIGHT_SPAN && rare < 1.0 + WEIGHT_SPAN,
            "rare got {rare}"
        );
        // Any N, any df: weight stays inside [1, 1+SPAN].
        for n in [1u64, 10, 1_000, u64::MAX] {
            let w = ConceptStore::weight_for(
                n,
                Some(Aggregate {
                    df: 1,
                    score_sum: 0.9,
                }),
            );
            assert!((1.0..=1.0 + WEIGHT_SPAN).contains(&w), "n={n} w={w}");
        }
    }

    #[test]
    fn store_debug_renders_without_body_noise() {
        let store = ConceptStore::in_memory().expect("store");
        let rendered = format!("{store:?}");
        assert!(rendered.contains("ConceptStore"), "{rendered}");
    }

    #[test]
    fn schema_errors_map_to_structured_sqlite_error() {
        // An exclusively-locked database makes the CREATE batch busy:
        // the schema error arm must surface as ConceptError::Sqlite
        // (never a panic, never a silent partial open).
        let dir = scratch_root().join("ps-concepts-busy");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(format!("busy-{}.sqlite", std::process::id()));
        let locker = Connection::open(&path).expect("locker");
        locker
            .execute_batch("BEGIN EXCLUSIVE; CREATE TABLE t(a);")
            .expect("lock");
        let err = ConceptStore::open(&path).expect_err("busy");
        assert!(matches!(err, ConceptError::Sqlite(_)), "{err:?}");
        locker.close().expect("locker close");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn object_id_bitcast_losses_go_round_trip() {
        // The FNV object ids span the whole u64 range; values that would
        // blow a `try_from` must still round-trip through the ledger
        // encoding exactly (upsert by id 鈫?remove by the same id).
        for id in [0u64, 1, i64::MAX as u64, i64::MAX as u64 + 1, u64::MAX] {
            let store = ConceptStore::in_memory().expect("store");
            store
                .upsert_photo(&doc(id, vec![hit("person", 0.9)]))
                .unwrap_or_else(|e| panic!("bitcast id {id} rejected: {e:?}"));
            assert_eq!(store.n_docs(), 1, "id {id}");
            assert!(store.aggregate("person").expect("agg").is_some());
            store.remove_photo(id).expect("remove bitcast id");
            assert_eq!(store.n_docs(), 0, "id {id} removed");
        }
    }

    #[test]
    fn corrupted_by_poisoned_guard_reads_neutral_and_errors() {
        let store = ConceptStore::in_memory().expect("store");
        // Take the ledger lock and panic inside it: the guard poisons
        // the Mutex exactly like a sibling thread crash would.
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = store.conn.lock().expect("lock");
            panic!("intentional poison (guard drop)");
        }))
        .is_err();
        assert!(poisoned);
        // Write path surfaces the structured poison error...
        let err = store
            .upsert_photo(&doc(1, vec![hit("person", 0.9)]))
            .expect_err("poisoned write");
        assert!(matches!(err, ConceptError::Sqlite(_)), "{err:?}");
        // ...read path degrades the aggregate to a structured error...
        let err = store.aggregate("person").expect_err("poisoned read");
        assert!(matches!(err, ConceptError::Sqlite(_)), "{err:?}");
        // ...and the corpus-extent read degrades NEUTRAL (weight math
        // falls back to 1.0 multiplier chains, never a guessed number).
        assert_eq!(store.n_docs(), 0);
    }

    #[test]
    fn corrupt_negative_df_surfaces_structured_error() {
        let store = ConceptStore::in_memory().expect("store");
        store
            .upsert_photo(&doc(1, vec![hit("cow", 0.5)]))
            .expect("upsert");
        store
            .conn()
            .expect("conn")
            .execute("UPDATE concept_df SET df = -1", [])
            .expect("ledger corrupt");
        let err = store.aggregate("cow").expect_err("negative df rejected");
        assert!(matches!(err, ConceptError::Sqlite(_)), "{err:?}");
    }

    #[test]
    fn corrupt_df_above_n_clamps_to_neutral_weight() {
        // A ledger bent out of shape (df > N 鈬?negative idf) must not
        // produce boosts above the span 鈥?the clamp lands on neutral.
        let w = ConceptStore::weight_for(
            2,
            Some(Aggregate {
                df: 9,
                score_sum: 0.5,
            }),
        );
        assert_eq!(w, 1.0);
    }

    #[test]
    fn min_max_and_boundary_scores_are_stored() {
        let store = ConceptStore::in_memory().expect("store");
        // Minimum legal score (just above zero) and maximum (1.0).
        store
            .upsert_photo(&doc(
                1,
                vec![hit("zebra", f32::MIN_POSITIVE), hit("cow", 1.0)],
            ))
            .expect("min/max scores");
        assert_eq!(store.n_docs(), 1);
        let zebra = store.aggregate("zebra").expect("agg").expect("present");
        assert_eq!(zebra.df, 1);
    }
}
