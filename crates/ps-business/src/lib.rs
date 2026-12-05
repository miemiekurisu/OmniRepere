//! Business Plane — the only SQLite authority for user-created application
//! data (authority doc §18): notes, bookmarks, collections, schedule,
//! settings, source-root configuration.
//!
//! Zero coupling: this crate must not reference search/IPC/model types. The
//! BusinessProjector (later phase) is the only bridge into search planes.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};

/// Current schema version; every incompatible change requires a migration fn.
pub const SCHEMA_VERSION: i64 = 10;

/// Dynamic collections are query definitions, not result snapshots. The
/// bound keeps listing O(1) and prevents hostile files from growing tables.
pub const MAX_SMART_COLLECTIONS: usize = 64;

/// File-favorite and tag stores are bounded so GUI-triggered writes cannot
/// grow user metadata without a visible failure (authority doc §68).
pub const MAX_FILE_FAVORITES: usize = 4_096;
pub const MAX_FILE_TAGS: usize = 4_096;
pub const MAX_FILE_TAG_BYTES: usize = 128;
pub const MAX_FILE_METADATA_PATH_BYTES: usize = 32_767;

pub type Result<T> = std::result::Result<T, BusinessError>;

#[derive(Debug, thiserror::Error)]
pub enum BusinessError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Validation(String),
}

impl BusinessError {
    /// True when SQLite refused a read because a hot rollback journal is
    /// pending and this handle is read-only: SQLite cannot roll the journal
    /// back, so it surfaces `SQLITE_READONLY` (extended
    /// `SQLITE_READONLY_ROLLBACK`) instead of a journal-specific code.
    pub fn is_readonly_rollback(&self) -> bool {
        matches!(
            self,
            BusinessError::Sqlite(rusqlite::Error::SqliteFailure(code, _))
                if code.code == rusqlite::ErrorCode::ReadOnly
        )
    }
}

pub struct Note {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A short note attached to one file (authority doc §25.3). One note per
/// path (`note_files.path` is UNIQUE): the note body lives in `notes`, the
/// binding row records which file it belongs to.
pub struct FileNote {
    pub id: i64,
    /// `notes.id` this binding points at (the search projection identity).
    pub note_id: i64,
    pub path: String,
    pub title: String,
    pub body: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A quick-revisit binding for one file (authority doc §25.1/§68). `path`
/// is UNIQUE; the boolean is implicit in row existence.
pub struct FileFavorite {
    pub id: i64,
    pub path: String,
    pub created_at_ms: i64,
}

/// A user-defined searchable attribute attached to one file (authority doc
/// §68). `(path, tag)` is UNIQUE, so re-adding is idempotent.
pub struct FileTag {
    pub id: i64,
    pub path: String,
    pub tag: String,
    pub created_at_ms: i64,
}

pub struct Bookmark {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub note: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub struct Collection {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A collection plus the number of files it currently references (doc
/// §25.2: lightweight logical references, no file copies).
pub struct CollectionWithCount {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub member_count: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A collection a given file has been added to (doc §25.2).
pub struct CollectionRef {
    pub id: i64,
    pub title: String,
    pub description: String,
}

/// A persisted dynamic query definition (doc §56 Smart Collection).
pub struct SmartCollection {
    pub id: i64,
    pub title: String,
    pub query: String,
    pub filter_snapshot: Option<String>,
    pub view: Option<String>,
    pub type_filter: Option<String>,
    pub builder: Option<String>,
    pub builder_expr: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub struct ScheduleEntry {
    pub id: i64,
    pub title: String,
    pub starts_at_ms: i64,
    pub ends_at_ms: Option<i64>,
    pub note: String,
}

pub struct SourceRoot {
    pub id: i64,
    pub path: String,
    pub label: String,
    pub enabled: bool,
}

pub struct Setting {
    pub id: i64,
    pub key: String,
    pub value: String,
}

/// Batch 4C hierarchy spine (authority doc §Batch 4C):
/// `Book → Chapter` and `Movie → Scene`. Chunk/Shot children live in the
/// media/index planes — the business plane only stores user-curated
/// structure.
pub struct Book {
    pub id: i64,
    pub title: String,
    pub author: String,
    pub note: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub struct Chapter {
    pub id: i64,
    pub book_id: i64,
    pub title: String,
    pub position: i64,
    pub note: String,
}

pub struct Movie {
    pub id: i64,
    pub title: String,
    pub year: Option<i64>,
    pub note: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub struct Scene {
    pub id: i64,
    pub movie_id: i64,
    pub title: String,
    pub position: i64,
    pub note: String,
}

pub struct BusinessStore {
    conn: Connection,
}

const SCHEMA_V2: &str = "
CREATE TABLE notes (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT NOT NULL,
    body          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE bookmarks (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT NOT NULL,
    url           TEXT NOT NULL,
    note          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE collections (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT NOT NULL,
    description   TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE schedule_entries (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    title        TEXT NOT NULL,
    starts_at_ms INTEGER NOT NULL,
    ends_at_ms   INTEGER,
    note         TEXT NOT NULL
);
CREATE TABLE settings (
    id    INTEGER PRIMARY KEY AUTOINCREMENT,
    key   TEXT NOT NULL UNIQUE,
    value TEXT NOT NULL
);
CREATE TABLE source_roots (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    path    TEXT NOT NULL UNIQUE,
    label   TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1))
);
CREATE INDEX idx_schedule_starts ON schedule_entries (starts_at_ms);
CREATE INDEX idx_notes_updated ON notes (updated_at_ms);
CREATE INDEX idx_bookmarks_updated ON bookmarks (updated_at_ms);
";

const MIGRATE_V2_TO_V3: &str = "
CREATE TABLE books (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT NOT NULL,
    author        TEXT NOT NULL,
    note          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE chapters (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    book_id   INTEGER NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    title     TEXT NOT NULL,
    position  INTEGER NOT NULL,
    note      TEXT NOT NULL
);
CREATE INDEX idx_chapters_book ON chapters (book_id, position, id);
CREATE TABLE movies (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT NOT NULL,
    year          INTEGER,
    note          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE scenes (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    movie_id  INTEGER NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    title     TEXT NOT NULL,
    position  INTEGER NOT NULL,
    note      TEXT NOT NULL
);
CREATE INDEX idx_scenes_movie ON scenes (movie_id, position, id);
";

/// Batch 4C-v2: file binding tables. A path binds to at most one book
/// (UNIQUE path per table) — the projector reads these to answer
/// "which entity owns this hit".
const MIGRATE_V3_TO_V4: &str = "
CREATE TABLE book_files (
    book_id INTEGER NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    path    TEXT NOT NULL UNIQUE
);
CREATE INDEX idx_book_files_book ON book_files (book_id);
CREATE TABLE movie_files (
    movie_id INTEGER NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    path     TEXT NOT NULL UNIQUE
);
CREATE INDEX idx_movie_files_movie ON movie_files (movie_id);
";

/// doc §25.3: one short note per file. The note body lives in `notes`; this
/// binding row records which file it is attached to. `path` is UNIQUE so a
/// re-save upserts instead of duplicating.
const MIGRATE_V4_TO_V5: &str = "
CREATE TABLE note_files (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    path          TEXT NOT NULL UNIQUE,
    note_id       INTEGER NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL
);
";

const MIGRATE_V7_TO_V8: &str = "
ALTER TABLE smart_collections ADD COLUMN filter_snapshot TEXT;
ALTER TABLE smart_collections ADD COLUMN view TEXT;
";

const MIGRATE_V8_TO_V9: &str = "
ALTER TABLE smart_collections ADD COLUMN type_filter TEXT;
ALTER TABLE smart_collections ADD COLUMN builder TEXT;
ALTER TABLE smart_collections ADD COLUMN builder_expr TEXT;
";

/// doc §65/§68: favorites are one-per-file quick revisit bindings; tags are
/// searchable user metadata. Unique keys make upsert/delete idempotent.
const MIGRATE_V9_TO_V10: &str = "
CREATE TABLE file_favorites (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    path          TEXT NOT NULL UNIQUE,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_file_favorites_recent ON file_favorites (created_at_ms DESC, path);
CREATE TABLE file_tags (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    path          TEXT NOT NULL,
    tag           TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(path, tag)
);
CREATE INDEX idx_file_tags_path ON file_tags (path, tag);
CREATE INDEX idx_file_tags_tag ON file_tags (tag, path);
";

/// doc §25.2: lightweight collections hold logical file references only —
/// no copies. A file may belong to many collections, so the key is the pair
/// `(collection_id, path)`; the path index answers "which collections is
/// this file in?".
const MIGRATE_V5_TO_V6: &str = "
CREATE TABLE collection_files (
    collection_id INTEGER NOT NULL REFERENCES collections (id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (collection_id, path)
);
CREATE INDEX idx_collection_files_path ON collection_files (path);
";

/// Smart Collections execute their query live at every open. Only the
/// definition is durable truth; results and counts are never persisted.
const MIGRATE_V6_TO_V7: &str = "
CREATE TABLE smart_collections (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT NOT NULL UNIQUE,
    query         TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
";

const MIGRATE_V1_TO_V2: &str = "
CREATE TABLE settings_new (
    id    INTEGER PRIMARY KEY AUTOINCREMENT,
    key   TEXT NOT NULL UNIQUE,
    value TEXT NOT NULL
);
INSERT INTO settings_new (id, key, value) SELECT rowid, key, value FROM settings;
DROP TABLE settings;
ALTER TABLE settings_new RENAME TO settings;
";

fn open_connection(file: &Path) -> Result<Connection> {
    let conn = Connection::open(file)?;
    configure(&conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5_000)?;
    Ok(())
}

/// Copies `source` into a fresh `target` through `VACUUM INTO`, which reads one
/// consistent snapshot (committed WAL frames included) instead of a raw file
/// copy that can catch a half-written page.
///
/// Deliberately does not check `user_version`: restore accepts older user
/// backups, and the later `BusinessStore::open(target)` validates or migrates
/// them. Does not set `query_only` — `VACUUM INTO` needs to write its
/// destination and a query-only connection rejects it.
pub fn snapshot_database_into(source: &Path, target: &Path) -> Result<()> {
    if target.exists() {
        return Err(BusinessError::Validation(
            "snapshot target already exists".into(),
        ));
    }
    let Some(target_str) = target.to_str() else {
        return Err(BusinessError::Validation(
            "snapshot path not valid utf-8".into(),
        ));
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(source, flags)?;
    conn.busy_timeout(Duration::from_millis(300))?;
    let escaped = target_str.replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{escaped}';"))?;
    Ok(())
}

impl BusinessStore {
    /// Opens or creates the business db and migrates to `SCHEMA_VERSION`.
    /// WAL + FULL sync: every committed transaction survives a hard kill.
    pub fn open(file: &Path) -> Result<Self> {
        let conn = open_connection(file)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// Read-only query handle. Requires the database to already be at
    /// `SCHEMA_VERSION`: it never creates the file, never migrates and never
    /// writes PRAGMAs, so a query process can share the file with the single
    /// writer without taking a write lock or perturbing WAL state.
    pub fn open_read_only(file: &Path) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(file, flags)?;
        conn.busy_timeout(Duration::from_millis(300))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(BusinessError::Validation(format!(
                "business db schema version {version} does not match supported {SCHEMA_VERSION}"
            )));
        }
        Ok(Self { conn })
    }

    fn migrate(&self) -> Result<()> {
        let current: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if current > SCHEMA_VERSION {
            return Err(BusinessError::Validation(format!(
                "business db schema version {current} is newer than supported {SCHEMA_VERSION}"
            )));
        }
        self.apply_migrations(current, MIGRATIONS)
    }

    /// Walk the ladder until `SCHEMA_VERSION`. Each rung commits its own
    /// transaction and stamps `user_version` with its own target, so a crash
    /// between rungs leaves the database at the last completed rung and the
    /// next open resumes there instead of accepting a half-migrated schema.
    /// A ladder that cannot land exactly on the target is rejected: this build
    /// must not keep operating on a schema it does not own.
    fn apply_migrations(&self, current: i64, rungs: &[Migration]) -> Result<()> {
        let mut version = current;
        let mut steps = 0_usize;
        while version < SCHEMA_VERSION {
            let Some(rung) = rungs.iter().find(|rung| rung.from == version) else {
                return Err(unreachable_schema(current));
            };
            self.conn.execute_batch(&format!(
                "BEGIN; {} PRAGMA user_version = {}; COMMIT;",
                rung.sql, rung.to
            ))?;
            version = rung.to;
            steps = steps.saturating_add(1);
            if steps > MAX_MIGRATION_RUNGS {
                return Err(unreachable_schema(current));
            }
        }
        if version != SCHEMA_VERSION {
            return Err(unreachable_schema(current));
        }
        Ok(())
    }
    /// In-memory variant for tests; same schema and rules.
    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
    }

    // ---- notes ----

    pub fn add_note(&self, title: &str, body: &str) -> Result<i64> {
        validate_non_empty("note title", title)?;
        let now = Self::now_ms();
        self.conn.execute(
            "INSERT INTO notes (title, body, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?3)",
            rusqlite::params![title, body, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_notes(&self) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, body, created_at_ms, updated_at_ms FROM notes ORDER BY updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Note {
                id: row.get(0)?,
                title: row.get(1)?,
                body: row.get(2)?,
                created_at_ms: row.get(3)?,
                updated_at_ms: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn get_note(&self, id: i64) -> Result<Option<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, body, created_at_ms, updated_at_ms FROM notes WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map([id], |row| {
            Ok(Note {
                id: row.get(0)?,
                title: row.get(1)?,
                body: row.get(2)?,
                created_at_ms: row.get(3)?,
                updated_at_ms: row.get(4)?,
            })
        })?;
        rows.next().transpose().map_err(BusinessError::from)
    }

    pub fn update_note(&self, id: i64, title: &str, body: &str) -> Result<bool> {
        validate_non_empty("note title", title)?;
        let now = Self::now_ms();
        let changed = self.conn.execute(
            "UPDATE notes SET title = ?1, body = ?2, updated_at_ms = ?3 WHERE id = ?4",
            rusqlite::params![title, body, now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_note(&self, id: i64) -> Result<bool> {
        let changed = self.conn.execute("DELETE FROM notes WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    /// Deletes every note and file-note binding in one transaction. The
    /// returned rows are the pre-delete identities needed to remove search
    /// projections; the database write itself remains atomic.
    pub fn clear_notes(&self) -> Result<(Vec<Note>, Vec<FileNote>)> {
        let notes = self.list_notes()?;
        let file_notes = self.list_file_notes()?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM note_files", [])?;
        tx.execute("DELETE FROM notes", [])?;
        tx.commit()?;
        Ok((notes, file_notes))
    }

    // ---- file notes (doc §25.3) ----

    /// Upserts the short note attached to `path` (one note per file). Returns
    /// the binding id. Creating or updating the note and its binding commit
    /// atomically.
    pub fn put_file_note(&self, path: &str, title: &str, body: &str) -> Result<i64> {
        validate_non_empty("file note path", path)?;
        validate_non_empty("file note title", title)?;
        let tx = self.conn.unchecked_transaction()?;
        let now = Self::now_ms();
        let existing: Option<i64> = tx
            .query_row(
                "SELECT note_id FROM note_files WHERE path = ?1",
                [path],
                |row| row.get(0),
            )
            .optional()?;
        let note_id = match existing {
            Some(note_id) => {
                tx.execute(
                    "UPDATE notes SET title = ?1, body = ?2, updated_at_ms = ?3 WHERE id = ?4",
                    rusqlite::params![title, body, now, note_id],
                )?;
                note_id
            }
            None => {
                tx.execute(
                    "INSERT INTO notes (title, body, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?3)",
                    rusqlite::params![title, body, now],
                )?;
                tx.last_insert_rowid()
            }
        };
        tx.execute(
            "INSERT INTO note_files (path, note_id, created_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET note_id = excluded.note_id",
            rusqlite::params![path, note_id, now],
        )?;
        // `last_insert_rowid` is unreliable after an ON CONFLICT update, so
        // read the binding id back (always present after the upsert).
        let binding_id: i64 =
            tx.query_row("SELECT id FROM note_files WHERE path = ?1", [path], |row| {
                row.get(0)
            })?;
        tx.commit()?;
        Ok(binding_id)
    }

    /// The note attached to `path`, if any.
    pub fn get_file_note(&self, path: &str) -> Result<Option<FileNote>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.note_id, f.path, n.title, n.body, n.created_at_ms, n.updated_at_ms
             FROM note_files f JOIN notes n ON n.id = f.note_id
             WHERE f.path = ?1",
        )?;
        let mut rows = stmt.query_map([path], |row| {
            Ok(FileNote {
                id: row.get(0)?,
                note_id: row.get(1)?,
                path: row.get(2)?,
                title: row.get(3)?,
                body: row.get(4)?,
                created_at_ms: row.get(5)?,
                updated_at_ms: row.get(6)?,
            })
        })?;
        rows.next().transpose().map_err(BusinessError::from)
    }

    /// Removes the note attached to `path` (binding and its note). Returns
    /// whether anything was deleted.
    pub fn delete_file_note(&self, path: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let note_id: Option<i64> = tx
            .query_row(
                "SELECT note_id FROM note_files WHERE path = ?1",
                [path],
                |row| row.get(0),
            )
            .optional()?;
        let Some(note_id) = note_id else {
            return Ok(false);
        };
        tx.execute("DELETE FROM note_files WHERE path = ?1", [path])?;
        // The note is bound 1:1 to this path, so it is orphaned once the
        // binding is gone; delete it with the binding.
        tx.execute("DELETE FROM notes WHERE id = ?1", [note_id])?;
        tx.commit()?;
        Ok(true)
    }

    /// All file notes, newest binding first (engine restart projection).
    pub fn list_file_notes(&self) -> Result<Vec<FileNote>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.note_id, f.path, n.title, n.body, n.created_at_ms, n.updated_at_ms
             FROM note_files f JOIN notes n ON n.id = f.note_id
             ORDER BY f.id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(FileNote {
                id: row.get(0)?,
                note_id: row.get(1)?,
                path: row.get(2)?,
                title: row.get(3)?,
                body: row.get(4)?,
                created_at_ms: row.get(5)?,
                updated_at_ms: row.get(6)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    /// Paths that currently have at least one attached file note. The
    /// `limit` is an allocation guard; exceeding it is a caller-visible
    /// validation error rather than a silently truncated answer.
    pub fn noted_paths_limited(&self, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path FROM note_files ORDER BY path LIMIT ?1")?;
        let raw_limit = i64::try_from(limit)
            .map_err(|_| BusinessError::Validation("note path limit overflow".to_owned()))?;
        let fetch_limit = raw_limit
            .checked_add(1)
            .ok_or_else(|| BusinessError::Validation("note path limit overflow".to_owned()))?;
        let rows = stmt.query_map([fetch_limit], |row| row.get(0))?;
        let mut paths = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if paths.len() > limit {
            return Err(BusinessError::Validation(format!(
                "note relation filter exceeds {limit} paths"
            )));
        }
        paths.sort();
        Ok(paths)
    }

    /// The file path a standalone note is attached to, if any (used by the
    /// search backfill so a note hit can carry its file path).
    pub fn file_path_for_note(&self, note_id: i64) -> Result<Option<String>> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM note_files WHERE note_id = ?1",
                [note_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(path)
    }

    // ---- file favorites and tags (authority doc §25.1/§68) ----

    /// Sets the one-per-file favorite binding. Returns the resulting state;
    /// inserting a duplicate favorite is idempotent and does not reset age.
    pub fn set_file_favorite(&self, path: &str, favorite: bool) -> Result<bool> {
        validate_file_metadata_path(path)?;
        if favorite {
            let count: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM file_favorites WHERE path <> ?1",
                [path],
                |row| row.get(0),
            )?;
            if count >= MAX_FILE_FAVORITES as i64 {
                return Err(BusinessError::Validation(
                    "file favorite store is full".into(),
                ));
            }
            let now = Self::now_ms();
            self.conn.execute(
                "INSERT OR IGNORE INTO file_favorites (path, created_at_ms) VALUES (?1, ?2)",
                rusqlite::params![path, now],
            )?;
        } else {
            self.conn
                .execute("DELETE FROM file_favorites WHERE path = ?1", [path])?;
        }
        Ok(favorite)
    }

    pub fn file_favorite(&self, path: &str) -> Result<bool> {
        validate_file_metadata_path(path)?;
        let favorite: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM file_favorites WHERE path = ?1)",
            [path],
            |row| row.get(0),
        )?;
        Ok(favorite)
    }

    /// Bounded favorite-path scan for backend filters. Exceeding `limit`
    /// is a caller-visible error, never a silent truncation.
    pub fn favorite_paths_limited(&self, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path FROM file_favorites ORDER BY path LIMIT ?1")?;
        let raw_limit = i64::try_from(limit)
            .map_err(|_| BusinessError::Validation("favorite path limit overflow".to_owned()))?;
        let fetch_limit = raw_limit
            .checked_add(1)
            .ok_or_else(|| BusinessError::Validation("favorite path limit overflow".to_owned()))?;
        let rows = stmt.query_map([fetch_limit], |row| row.get(0))?;
        let paths = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if paths.len() > limit {
            return Err(BusinessError::Validation(format!(
                "favorite relation filter exceeds {limit} paths"
            )));
        }
        Ok(paths)
    }

    /// Adds one bounded, user-defined tag. Idempotent for the same
    /// `(path, tag)` pair.
    pub fn add_file_tag(&self, path: &str, tag: &str) -> Result<bool> {
        validate_file_metadata_path(path)?;
        validate_file_tag(tag)?;
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM file_tags WHERE path <> ?1 OR tag <> ?2",
            rusqlite::params![path, tag],
            |row| row.get(0),
        )?;
        if count >= MAX_FILE_TAGS as i64 {
            return Err(BusinessError::Validation("file tag store is full".into()));
        }
        let now = Self::now_ms();
        let changed = self.conn.execute(
            "INSERT OR IGNORE INTO file_tags (path, tag, created_at_ms) VALUES (?1, ?2, ?3)",
            rusqlite::params![path, tag, now],
        )?;
        Ok(changed > 0)
    }

    pub fn remove_file_tag(&self, path: &str, tag: &str) -> Result<bool> {
        validate_file_metadata_path(path)?;
        validate_file_tag(tag)?;
        let changed = self.conn.execute(
            "DELETE FROM file_tags WHERE path = ?1 AND tag = ?2",
            rusqlite::params![path, tag],
        )?;
        Ok(changed > 0)
    }

    /// Tags for one path in deterministic Unicode-byte order.
    pub fn file_tags(&self, path: &str) -> Result<Vec<String>> {
        validate_file_metadata_path(path)?;
        let mut stmt = self
            .conn
            .prepare("SELECT tag FROM file_tags WHERE path = ?1 ORDER BY tag")?;
        let rows = stmt.query_map([path], |row| row.get(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    // ---- bookmarks ----

    pub fn add_bookmark(&self, title: &str, url: &str, note: &str) -> Result<i64> {
        validate_non_empty("bookmark url", url)?;
        let now = Self::now_ms();
        self.conn.execute(
            "INSERT INTO bookmarks (title, url, note, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?4)",
            rusqlite::params![title, url, note, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_bookmarks(&self) -> Result<Vec<Bookmark>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, url, note, created_at_ms, updated_at_ms FROM bookmarks ORDER BY updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                title: row.get(1)?,
                url: row.get(2)?,
                note: row.get(3)?,
                created_at_ms: row.get(4)?,
                updated_at_ms: row.get(5)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    /// Paths that currently belong to at least one collection. The `limit`
    /// is an allocation guard; exceeding it is a caller-visible validation
    /// error rather than a silently truncated answer.
    pub fn collected_paths_limited(&self, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT path FROM collection_files ORDER BY path LIMIT ?1")?;
        let raw_limit = i64::try_from(limit)
            .map_err(|_| BusinessError::Validation("collection path limit overflow".to_owned()))?;
        let fetch_limit = raw_limit.checked_add(1).ok_or_else(|| {
            BusinessError::Validation("collection path limit overflow".to_owned())
        })?;
        let rows = stmt.query_map([fetch_limit], |row| row.get(0))?;
        let mut paths = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if paths.len() > limit {
            return Err(BusinessError::Validation(format!(
                "collection relation filter exceeds {limit} paths"
            )));
        }
        paths.sort();
        Ok(paths)
    }

    pub fn get_bookmark(&self, id: i64) -> Result<Option<Bookmark>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, url, note, created_at_ms, updated_at_ms FROM bookmarks WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map([id], |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                title: row.get(1)?,
                url: row.get(2)?,
                note: row.get(3)?,
                created_at_ms: row.get(4)?,
                updated_at_ms: row.get(5)?,
            })
        })?;
        rows.next().transpose().map_err(BusinessError::from)
    }

    pub fn delete_bookmark(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM bookmarks WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    /// Deletes every bookmark in one transaction. Returned rows preserve the
    /// identities required to remove search projections atomically.
    pub fn clear_bookmarks(&self) -> Result<Vec<Bookmark>> {
        let bookmarks = self.list_bookmarks()?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM bookmarks", [])?;
        tx.commit()?;
        Ok(bookmarks)
    }

    // ---- collections ----

    pub fn add_collection(&self, title: &str, description: &str) -> Result<i64> {
        validate_non_empty("collection title", title)?;
        let now = Self::now_ms();
        self.conn.execute(
            "INSERT INTO collections (title, description, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?3)",
            rusqlite::params![title, description, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_collections(&self) -> Result<Vec<Collection>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, description, created_at_ms, updated_at_ms FROM collections ORDER BY updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Collection {
                id: row.get(0)?,
                title: row.get(1)?,
                description: row.get(2)?,
                created_at_ms: row.get(3)?,
                updated_at_ms: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn delete_collection(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM collections WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    // ---- collection file bindings (doc §25.2) ----

    /// Adds `path` to a collection (idempotent). Fails cleanly when the
    /// collection does not exist or the path is empty.
    pub fn add_file_to_collection(&self, collection_id: i64, path: &str) -> Result<bool> {
        validate_non_empty("collection file path", path)?;
        let exists: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM collections WHERE id = ?1)",
                [collection_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(BusinessError::Validation(format!(
                "collection {collection_id} does not exist"
            )));
        }
        let now = Self::now_ms();
        let changed = self.conn.execute(
            "INSERT OR IGNORE INTO collection_files (collection_id, path, created_at_ms)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![collection_id, path, now],
        )?;
        Ok(changed > 0)
    }

    /// Removes `path` from a collection. Returns whether anything changed.
    pub fn remove_file_from_collection(&self, collection_id: i64, path: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "DELETE FROM collection_files WHERE collection_id = ?1 AND path = ?2",
            rusqlite::params![collection_id, path],
        )?;
        Ok(changed > 0)
    }

    /// The files referenced by a collection, insertion order.
    pub fn list_collection_files(&self, collection_id: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT path FROM collection_files WHERE collection_id = ?1 ORDER BY created_at_ms, path",
        )?;
        let rows = stmt.query_map([collection_id], |row| row.get(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    /// Every collection that references `path` (doc §25.2: "哪个收藏里有这
    /// 个文件").
    pub fn file_collections(&self, path: &str) -> Result<Vec<CollectionRef>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.title, c.description
             FROM collection_files f JOIN collections c ON c.id = f.collection_id
             WHERE f.path = ?1 ORDER BY c.title",
        )?;
        let rows = stmt.query_map([path], |row| {
            Ok(CollectionRef {
                id: row.get(0)?,
                title: row.get(1)?,
                description: row.get(2)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    /// All collections with their member counts, newest update first.
    pub fn list_collections_with_counts(&self) -> Result<Vec<CollectionWithCount>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.title, c.description, c.created_at_ms, c.updated_at_ms,
                    (SELECT COUNT(*) FROM collection_files f WHERE f.collection_id = c.id)
             FROM collections c ORDER BY c.updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(CollectionWithCount {
                id: row.get(0)?,
                title: row.get(1)?,
                description: row.get(2)?,
                created_at_ms: row.get(3)?,
                updated_at_ms: row.get(4)?,
                member_count: row.get(5)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    /// Creates a dynamic collection, or atomically updates the definition
    /// when the title already exists. Title is the stable user-facing key.
    #[allow(clippy::too_many_arguments)]
    pub fn put_smart_collection(
        &mut self,
        title: &str,
        query: &str,
        filter_snapshot: Option<&str>,
        view: Option<&str>,
        type_filter: Option<&str>,
        builder: Option<&str>,
        builder_expr: Option<&str>,
    ) -> Result<i64> {
        const MAX_QUERY_BYTES: usize = 4096;
        const MAX_FILTER_BYTES: usize = 4096;
        const MAX_VIEW_BYTES: usize = 32;
        if title.trim().is_empty() || title.len() > 256 {
            return Err(BusinessError::Validation(
                "smart collection title must be 1..=256 bytes".into(),
            ));
        }
        if let Some(filter) = filter_snapshot
            && (filter.is_empty() || filter.len() > MAX_FILTER_BYTES)
        {
            return Err(BusinessError::Validation(format!(
                "smart collection filter must be 1..={MAX_FILTER_BYTES} bytes"
            )));
        }
        if let Some(view) = view
            && (view.is_empty() || view.len() > MAX_VIEW_BYTES)
        {
            return Err(BusinessError::Validation(format!(
                "smart collection view must be 1..={MAX_VIEW_BYTES} bytes"
            )));
        }
        for snapshot in [type_filter, builder, builder_expr] {
            if let Some(snapshot) = snapshot
                && (snapshot.is_empty() || snapshot.len() > MAX_FILTER_BYTES)
            {
                return Err(BusinessError::Validation(format!(
                    "smart collection snapshot must be 1..={MAX_FILTER_BYTES} bytes"
                )));
            }
        }
        if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES {
            return Err(BusinessError::Validation(format!(
                "smart collection query must be 1..={MAX_QUERY_BYTES} bytes"
            )));
        }
        let transaction = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM smart_collections WHERE title <> ?1",
            [title],
            |row| row.get(0),
        )?;
        if count >= MAX_SMART_COLLECTIONS as i64 {
            return Err(BusinessError::Validation(
                "smart collection store is full".into(),
            ));
        }
        let now = Self::now_ms();
        transaction.execute(
            "INSERT INTO smart_collections (title, query, filter_snapshot, view, type_filter, builder, builder_expr, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                 ON CONFLICT(title) DO UPDATE SET
                   query = excluded.query,
                   filter_snapshot = excluded.filter_snapshot,
                   view = excluded.view,
                   type_filter = excluded.type_filter,
                   builder = excluded.builder,
                   builder_expr = excluded.builder_expr,
                   updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![title, query, filter_snapshot, view, type_filter, builder, builder_expr, now],
        )?;
        let id = transaction.query_row(
            "SELECT id FROM smart_collections WHERE title = ?1",
            [title],
            |row| row.get(0),
        )?;
        transaction.commit()?;
        Ok(id)
    }

    /// Bounded dynamic-collection list, newest update first.
    pub fn list_smart_collections(&self) -> Result<Vec<SmartCollection>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, query, filter_snapshot, view, type_filter, builder, builder_expr, created_at_ms, updated_at_ms
             FROM smart_collections
             ORDER BY updated_at_ms DESC, id DESC
             LIMIT ?1",
        )?;
        let max_rows = i64::try_from(MAX_SMART_COLLECTIONS).unwrap_or(i64::MAX);
        let rows = stmt
            .query_map([max_rows], |row| {
                Ok(SmartCollection {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    query: row.get(2)?,
                    filter_snapshot: row.get(3)?,
                    view: row.get(4)?,
                    type_filter: row.get(5)?,
                    builder: row.get(6)?,
                    builder_expr: row.get(7)?,
                    created_at_ms: row.get(8)?,
                    updated_at_ms: row.get(9)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_smart_collection(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM smart_collections WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    // ---- schedule ----

    pub fn add_schedule_entry(
        &self,
        title: &str,
        starts_at_ms: i64,
        ends_at_ms: Option<i64>,
        note: &str,
    ) -> Result<i64> {
        validate_non_empty("schedule title", title)?;
        if let Some(end) = ends_at_ms
            && end < starts_at_ms
        {
            return Err(BusinessError::Validation(
                "schedule end before start".into(),
            ));
        }
        self.conn.execute(
            "INSERT INTO schedule_entries (title, starts_at_ms, ends_at_ms, note) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![title, starts_at_ms, ends_at_ms, note],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_schedule_entries_between(
        &self,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<ScheduleEntry>> {
        if from_ms > to_ms {
            return Err(BusinessError::Validation("range start after end".into()));
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, title, starts_at_ms, ends_at_ms, note FROM schedule_entries
             WHERE starts_at_ms <= ?2 AND coalesce(ends_at_ms, starts_at_ms) >= ?1
             ORDER BY starts_at_ms",
        )?;
        let rows = stmt.query_map(rusqlite::params![from_ms, to_ms], |row| {
            Ok(ScheduleEntry {
                id: row.get(0)?,
                title: row.get(1)?,
                starts_at_ms: row.get(2)?,
                ends_at_ms: row.get(3)?,
                note: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn list_schedule_entries(&self) -> Result<Vec<ScheduleEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, starts_at_ms, ends_at_ms, note FROM schedule_entries ORDER BY starts_at_ms, id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ScheduleEntry {
                id: row.get(0)?,
                title: row.get(1)?,
                starts_at_ms: row.get(2)?,
                ends_at_ms: row.get(3)?,
                note: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn delete_schedule_entry(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM schedule_entries WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    // ---- books / chapters (Batch 4C hierarchy) ----

    pub fn add_book(&self, title: &str, author: &str, note: &str) -> Result<i64> {
        validate_non_empty("book title", title)?;
        let now = Self::now_ms();
        self.conn.execute(
            "INSERT INTO books (title, author, note, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?4)",
            rusqlite::params![title, author, note, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn book_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Book> {
        Ok(Book {
            id: row.get(0)?,
            title: row.get(1)?,
            author: row.get(2)?,
            note: row.get(3)?,
            created_at_ms: row.get(4)?,
            updated_at_ms: row.get(5)?,
        })
    }

    const BOOK_COLUMNS: &str = "id, title, author, note, created_at_ms, updated_at_ms";

    pub fn list_books(&self) -> Result<Vec<Book>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM books ORDER BY updated_at_ms DESC, id",
            Self::BOOK_COLUMNS
        ))?;
        let rows = stmt.query_map([], Self::book_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn get_book(&self, id: i64) -> Result<Option<Book>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM books WHERE id = ?1",
            Self::BOOK_COLUMNS
        ))?;
        let mut rows = stmt.query_map([id], Self::book_from_row)?;
        rows.next().transpose().map_err(BusinessError::from)
    }

    pub fn update_book(&self, id: i64, title: &str, author: &str, note: &str) -> Result<bool> {
        validate_non_empty("book title", title)?;
        let now = Self::now_ms();
        let changed = self.conn.execute(
            "UPDATE books SET title = ?1, author = ?2, note = ?3, updated_at_ms = ?4 WHERE id = ?5",
            rusqlite::params![title, author, note, now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_book(&self, id: i64) -> Result<bool> {
        let changed = self.conn.execute("DELETE FROM books WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    pub fn add_chapter(&self, book_id: i64, title: &str, position: i64, note: &str) -> Result<i64> {
        validate_non_empty("chapter title", title)?;
        if position < 0 {
            return Err(BusinessError::Validation(
                "chapter position must not be negative".into(),
            ));
        }
        if self.get_book(book_id)?.is_none() {
            return Err(BusinessError::Validation(format!(
                "book {book_id} does not exist"
            )));
        }
        self.conn.execute(
            "INSERT INTO chapters (book_id, title, position, note) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![book_id, title, position, note],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_chapters(&self, book_id: i64) -> Result<Vec<Chapter>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, book_id, title, position, note FROM chapters
             WHERE book_id = ?1 ORDER BY position, id",
        )?;
        let rows = stmt.query_map([book_id], |row| {
            Ok(Chapter {
                id: row.get(0)?,
                book_id: row.get(1)?,
                title: row.get(2)?,
                position: row.get(3)?,
                note: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn delete_chapter(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM chapters WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    // ---- movies / scenes (Batch 4C hierarchy) ----

    pub fn add_movie(&self, title: &str, year: Option<i64>, note: &str) -> Result<i64> {
        validate_non_empty("movie title", title)?;
        let now = Self::now_ms();
        self.conn.execute(
            "INSERT INTO movies (title, year, note, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?4)",
            rusqlite::params![title, year, note, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn movie_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Movie> {
        Ok(Movie {
            id: row.get(0)?,
            title: row.get(1)?,
            year: row.get(2)?,
            note: row.get(3)?,
            created_at_ms: row.get(4)?,
            updated_at_ms: row.get(5)?,
        })
    }

    const MOVIE_COLUMNS: &str = "id, title, year, note, created_at_ms, updated_at_ms";

    pub fn list_movies(&self) -> Result<Vec<Movie>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM movies ORDER BY updated_at_ms DESC, id",
            Self::MOVIE_COLUMNS
        ))?;
        let rows = stmt.query_map([], Self::movie_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn get_movie(&self, id: i64) -> Result<Option<Movie>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM movies WHERE id = ?1",
            Self::MOVIE_COLUMNS
        ))?;
        let mut rows = stmt.query_map([id], Self::movie_from_row)?;
        rows.next().transpose().map_err(BusinessError::from)
    }

    pub fn update_movie(
        &self,
        id: i64,
        title: &str,
        year: Option<i64>,
        note: &str,
    ) -> Result<bool> {
        validate_non_empty("movie title", title)?;
        let now = Self::now_ms();
        let changed = self.conn.execute(
            "UPDATE movies SET title = ?1, year = ?2, note = ?3, updated_at_ms = ?4 WHERE id = ?5",
            rusqlite::params![title, year, note, now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_movie(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM movies WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    pub fn add_scene(&self, movie_id: i64, title: &str, position: i64, note: &str) -> Result<i64> {
        validate_non_empty("scene title", title)?;
        if position < 0 {
            return Err(BusinessError::Validation(
                "scene position must not be negative".into(),
            ));
        }
        if self.get_movie(movie_id)?.is_none() {
            return Err(BusinessError::Validation(format!(
                "movie {movie_id} does not exist"
            )));
        }
        self.conn.execute(
            "INSERT INTO scenes (movie_id, title, position, note) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![movie_id, title, position, note],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_scenes(&self, movie_id: i64) -> Result<Vec<Scene>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, movie_id, title, position, note FROM scenes
             WHERE movie_id = ?1 ORDER BY position, id",
        )?;
        let rows = stmt.query_map([movie_id], |row| {
            Ok(Scene {
                id: row.get(0)?,
                movie_id: row.get(1)?,
                title: row.get(2)?,
                position: row.get(3)?,
                note: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn delete_scene(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM scenes WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    // ---- file bindings (Batch 4C-v2) ----

    pub fn bind_book_file(&self, book_id: i64, path: &str) -> Result<()> {
        validate_non_empty("book file path", path)?;
        if self.get_book(book_id)?.is_none() {
            return Err(BusinessError::Validation(format!(
                "book {book_id} does not exist"
            )));
        }
        self.conn.execute(
            "INSERT INTO book_files (book_id, path) VALUES (?1, ?2)
             ON CONFLICT(path) DO UPDATE SET book_id = excluded.book_id",
            rusqlite::params![book_id, path],
        )?;
        Ok(())
    }

    pub fn unbind_book_file(&self, path: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM book_files WHERE path = ?1", [path])?;
        Ok(changed > 0)
    }

    pub fn list_book_files(&self, book_id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path FROM book_files WHERE book_id = ?1 ORDER BY path")?;
        let rows = stmt.query_map([book_id], |row| row.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn bind_movie_file(&self, movie_id: i64, path: &str) -> Result<()> {
        validate_non_empty("movie file path", path)?;
        if self.get_movie(movie_id)?.is_none() {
            return Err(BusinessError::Validation(format!(
                "movie {movie_id} does not exist"
            )));
        }
        self.conn.execute(
            "INSERT INTO movie_files (movie_id, path) VALUES (?1, ?2)
             ON CONFLICT(path) DO UPDATE SET movie_id = excluded.movie_id",
            rusqlite::params![movie_id, path],
        )?;
        Ok(())
    }

    pub fn unbind_movie_file(&self, path: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM movie_files WHERE path = ?1", [path])?;
        Ok(changed > 0)
    }

    pub fn list_movie_files(&self, movie_id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path FROM movie_files WHERE movie_id = ?1 ORDER BY path")?;
        let rows = stmt.query_map([movie_id], |row| row.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    // ---- settings ----

    pub fn set_setting(&self, key: &str, value: &str) -> Result<i64> {
        validate_non_empty("setting key", key)?;
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value],
        )?;
        self.get_setting_id(key)
    }

    pub fn get_setting_id(&self, key: &str) -> Result<i64> {
        self.conn
            .query_row("SELECT id FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .map_err(BusinessError::from)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = stmt.query_map([key], |row| row.get::<_, String>(0))?;
        match rows.next() {
            Some(row) => row.map(Some).map_err(BusinessError::from),
            None => Ok(None),
        }
    }

    pub fn list_settings(&self) -> Result<Vec<Setting>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, key, value FROM settings ORDER BY id")?;
        let rows = stmt.query_map([], |row| {
            Ok(Setting {
                id: row.get(0)?,
                key: row.get(1)?,
                value: row.get(2)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn delete_setting(&self, key: &str) -> Result<Option<i64>> {
        if self.get_setting(key)?.is_none() {
            return Ok(None);
        }
        let id = self.get_setting_id(key)?;
        self.conn
            .execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(Some(id))
    }

    // ---- source roots ----

    pub fn add_source_root(&self, path: &str, label: &str) -> Result<i64> {
        validate_non_empty("source root path", path)?;
        self.conn.execute(
            "INSERT INTO source_roots (path, label) VALUES (?1, ?2)",
            rusqlite::params![path, label],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_source_roots(&self) -> Result<Vec<SourceRoot>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, path, label, enabled FROM source_roots ORDER BY id")?;
        let rows = stmt.query_map([], |row| {
            Ok(SourceRoot {
                id: row.get(0)?,
                path: row.get(1)?,
                label: row.get(2)?,
                enabled: row.get::<_, i64>(3)? != 0,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(BusinessError::from)
    }

    pub fn set_source_root_enabled(&self, id: i64, enabled: bool) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE source_roots SET enabled = ?1 WHERE id = ?2",
            rusqlite::params![i64::from(enabled), id],
        )?;
        Ok(changed > 0)
    }

    pub fn remove_source_root(&self, id: i64) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM source_roots WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    // ---- backup ----

    /// Runs `PRAGMA wal_checkpoint(TRUNCATE)` and returns
    /// `(busy, log_frames, checkpointed_frames)`.
    ///
    /// `busy != 0` means another connection still holds a read lock, so the WAL
    /// could not be truncated and the `-wal` file must not be deleted: the
    /// caller retries a bounded number of times and otherwise abandons the
    /// swap instead of corrupting the database.
    pub fn checkpoint_truncate(&self) -> Result<(i64, i64, i64)> {
        let mut statement = self.conn.prepare("PRAGMA wal_checkpoint(TRUNCATE)")?;
        let row = statement.query_row([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        Ok(row)
    }

    /// Consistent snapshot into `target_file` while the store stays usable
    /// (VACUUM INTO takes a shared read lock). Target must not exist.
    pub fn backup_into(&self, target_file: &Path) -> Result<()> {
        if target_file.exists() {
            return Err(BusinessError::Validation(
                "backup target already exists".into(),
            ));
        }
        // rusqlite parameter binding does not apply to VACUUM INTO; escape the
        // single quotes and reject control chars (SQLite path is a literal).
        if target_file.to_str().is_none() {
            return Err(BusinessError::Validation(
                "backup path not valid utf-8".into(),
            ));
        }
        let escaped = target_file.to_string_lossy().replace('\'', "''");
        self.conn
            .execute_batch(&format!("VACUUM INTO '{escaped}';"))?;
        Ok(())
    }
}

/// One rung of the durable schema ladder. `to` is the version the database
/// reaches once `sql` has committed, so `user_version` advances rung by rung
/// instead of jumping to the final version before the work is done.
struct Migration {
    from: i64,
    to: i64,
    sql: &'static str,
}

/// The whole ladder is a bounded table: `migrate` looks up the next rung by
/// `from`, so adding a schema version means adding one row here.
const MIGRATIONS: &[Migration] = &[
    Migration {
        from: 0,
        to: 2,
        sql: SCHEMA_V2,
    },
    Migration {
        from: 1,
        to: 2,
        sql: MIGRATE_V1_TO_V2,
    },
    Migration {
        from: 2,
        to: 3,
        sql: MIGRATE_V2_TO_V3,
    },
    Migration {
        from: 3,
        to: 4,
        sql: MIGRATE_V3_TO_V4,
    },
    Migration {
        from: 4,
        to: 5,
        sql: MIGRATE_V4_TO_V5,
    },
    Migration {
        from: 5,
        to: 6,
        sql: MIGRATE_V5_TO_V6,
    },
    Migration {
        from: 6,
        to: 7,
        sql: MIGRATE_V6_TO_V7,
    },
    Migration {
        from: 7,
        to: 8,
        sql: MIGRATE_V7_TO_V8,
    },
    Migration {
        from: 8,
        to: 9,
        sql: MIGRATE_V8_TO_V9,
    },
    Migration {
        from: 9,
        to: SCHEMA_VERSION,
        sql: MIGRATE_V9_TO_V10,
    },
];

/// Hard ceiling on ladder walk length, so a malformed rung table can never
/// turn migration into an infinite loop.
const MAX_MIGRATION_RUNGS: usize = 64;

fn unreachable_schema(current: i64) -> BusinessError {
    BusinessError::Validation(format!(
        "business db schema version {current} cannot reach supported {SCHEMA_VERSION}"
    ))
}

fn validate_non_empty(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(BusinessError::Validation(format!(
            "{field} must not be empty"
        )));
    }
    Ok(())
}

fn validate_file_metadata_path(path: &str) -> Result<()> {
    validate_non_empty("file metadata path", path)?;
    if path.contains('\0') || path.len() > MAX_FILE_METADATA_PATH_BYTES {
        return Err(BusinessError::Validation(format!(
            "file metadata path must contain no NUL and be 1..={MAX_FILE_METADATA_PATH_BYTES} bytes"
        )));
    }
    Ok(())
}

fn validate_file_tag(tag: &str) -> Result<()> {
    validate_non_empty("file tag", tag)?;
    if tag.contains('\0') || tag.len() > MAX_FILE_TAG_BYTES {
        return Err(BusinessError::Validation(format!(
            "file tag must contain no NUL and be 1..={MAX_FILE_TAG_BYTES} bytes"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Repo-local _tmp per AGENTS.md; never the system temp dir.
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
            .join("ps-business")
            .join(&id);
        std::fs::create_dir_all(&dir).expect("create _tmp run dir");
        dir
    }

    #[test]
    fn migration_sets_schema_version() {
        let dir = tmp_run_dir("migrate");
        let store = BusinessStore::open(&dir.join("business.db")).unwrap();
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn migration_rejects_newer_schema() {
        let dir = tmp_run_dir("future");
        let file = dir.join("business.db");
        {
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
                .unwrap();
        }
        match BusinessStore::open(&file) {
            Err(BusinessError::Validation(_)) => {}
            Err(e) => panic!("unexpected error kind: {e}"),
            Ok(_) => panic!("future schema must be rejected"),
        }
    }

    #[test]
    fn in_memory_same_migrations() {
        let store = BusinessStore::in_memory().unwrap();
        assert_eq!(store.list_notes().unwrap().len(), 0);
    }

    #[test]
    fn note_crud_lifecycle() {
        let store = BusinessStore::in_memory().unwrap();
        let id = store.add_note("auto", "hello").unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "auto");
        assert!(notes[0].updated_at_ms > 0);
        assert!(store.update_note(id, "auto2", "changed").unwrap());
        let notes = store.list_notes().unwrap();
        assert_eq!(notes[0].title, "auto2");
        assert_eq!(notes[0].body, "changed");
        assert!(store.delete_note(id).unwrap());
        assert!(!store.delete_note(id).unwrap());
        assert_eq!(store.list_notes().unwrap().len(), 0);
    }

    #[test]
    fn clear_notes_removes_standalone_and_file_notes() {
        let store = BusinessStore::in_memory().unwrap();
        store.add_note("standalone", "body").unwrap();
        store
            .put_file_note(r"D:\docs\a.txt", "attached", "body")
            .unwrap();
        let (notes, file_notes) = store.clear_notes().unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(file_notes.len(), 1);
        assert_eq!(file_notes[0].path, r"D:\docs\a.txt");
        assert_eq!(store.list_notes().unwrap().len(), 0);
        assert_eq!(store.list_file_notes().unwrap().len(), 0);
    }

    #[test]
    fn empty_note_title_rejected() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_note("  ", "x").is_err());
        let id = store.add_note("ok", "").unwrap();
        assert!(store.update_note(id, "", "x").is_err());
    }

    #[test]
    fn bookmark_crud_and_url_required() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_bookmark("t", "  ", "").is_err());
        let id = store
            .add_bookmark("rust", "https://rust-lang.org", "docs")
            .unwrap();
        let list = store.list_bookmarks().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].url, "https://rust-lang.org");
        assert!(store.delete_bookmark(id).unwrap());
        assert_eq!(store.list_bookmarks().unwrap().len(), 0);
    }

    #[test]
    fn clear_bookmarks_removes_every_bookmark() {
        let store = BusinessStore::in_memory().unwrap();
        store
            .add_bookmark("one", "https://one.invalid", "")
            .unwrap();
        store
            .add_bookmark("two", "https://two.invalid", "")
            .unwrap();
        let bookmarks = store.clear_bookmarks().unwrap();
        assert_eq!(bookmarks.len(), 2);
        assert_eq!(store.list_bookmarks().unwrap().len(), 0);
    }

    #[test]
    fn collections_crud() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_collection("", "d").is_err());
        let id = store.add_collection("movies", "curated").unwrap();
        let list = store.list_collections().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "movies");
        assert!(store.delete_collection(id).unwrap());
        assert_eq!(store.list_collections().unwrap().len(), 0);
    }

    #[test]
    fn migration_v5_to_v6_preserves_entities_and_enables_collection_files() {
        let dir = tmp_run_dir("v5-to-v6");
        let file = dir.join("business.db");
        {
            // Genuine v5 build: v2 schema + v3/v4/v5 tables + a seed collection.
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} {MIGRATE_V2_TO_V3} {MIGRATE_V3_TO_V4} {MIGRATE_V4_TO_V5} PRAGMA user_version = 5; COMMIT;"
            ))
            .unwrap();
            raw.execute(
                "INSERT INTO collections (title, description, created_at_ms, updated_at_ms) VALUES ('old', '', 1, 1)",
                [],
            )
            .unwrap();
        }
        let store = BusinessStore::open(&file).unwrap();
        assert_eq!(store.list_collections().unwrap()[0].title, "old");
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        // The v6 table is live after migration.
        let id = store.list_collections().unwrap()[0].id;
        assert!(store.add_file_to_collection(id, r"D:\a.txt").unwrap());
        assert_eq!(store.list_collection_files(id).unwrap().len(), 1);
    }

    #[test]
    fn migration_v6_to_v7_enables_smart_collections() {
        let dir = tmp_run_dir("v6-to-v7");
        let file = dir.join("business.db");
        {
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} {MIGRATE_V2_TO_V3} {MIGRATE_V3_TO_V4} {MIGRATE_V4_TO_V5} {MIGRATE_V5_TO_V6} PRAGMA user_version = 6; COMMIT;"
            ))
            .unwrap();
        }
        let mut store = BusinessStore::open(&file).unwrap();
        let id = store
            .put_smart_collection("recent", "mtime:>today", None, None, None, None, None)
            .unwrap();
        assert_eq!(
            store.list_smart_collections().unwrap()[0].query,
            "mtime:>today"
        );
        assert!(store.delete_smart_collection(id).unwrap());
        assert_eq!(store.list_smart_collections().unwrap().len(), 0);
    }

    #[test]
    fn migration_v7_to_v8_preserves_smart_collections_and_enables_snapshots() {
        let dir = tmp_run_dir("v7-to-v8");
        let file = dir.join("business.db");
        {
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} {MIGRATE_V2_TO_V3} {MIGRATE_V3_TO_V4} {MIGRATE_V4_TO_V5} {MIGRATE_V5_TO_V6} {MIGRATE_V6_TO_V7} PRAGMA user_version = 7; COMMIT;"
            ))
            .unwrap();
            raw.execute(
                "INSERT INTO smart_collections (title, query, created_at_ms, updated_at_ms) VALUES ('old', 'kind:image', 1, 1)",
                [],
            )
            .unwrap();
        }
        let mut store = BusinessStore::open(&file).unwrap();
        let old = &store.list_smart_collections().unwrap()[0];
        assert_eq!(old.title, "old");
        assert_eq!(old.filter_snapshot, None);
        assert_eq!(old.view, None);
        store
            .put_smart_collection(
                "old",
                "kind:video",
                Some(r#"{"extension":"mp4"}"#),
                Some("gallery"),
                None,
                None,
                None,
            )
            .unwrap();
        let migrated = &store.list_smart_collections().unwrap()[0];
        assert_eq!(migrated.query, "kind:video");
        assert_eq!(
            migrated.filter_snapshot.as_deref(),
            Some(r#"{"extension":"mp4"}"#)
        );
        assert_eq!(migrated.view.as_deref(), Some("gallery"));
    }

    #[test]
    fn migration_v8_to_v9_preserves_smart_collections_and_enables_full_state() {
        let dir = tmp_run_dir("v8-to-v9");
        let file = dir.join("business.db");
        {
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} {MIGRATE_V2_TO_V3} {MIGRATE_V3_TO_V4} {MIGRATE_V4_TO_V5} {MIGRATE_V5_TO_V6} {MIGRATE_V6_TO_V7} {MIGRATE_V7_TO_V8} PRAGMA user_version = 8; COMMIT;"
            ))
            .unwrap();
            raw.execute(
                "INSERT INTO smart_collections (title, query, filter_snapshot, view, created_at_ms, updated_at_ms) VALUES ('old', 'kind:image', '{\"extension\":\"png\"}', 'gallery', 1, 1)",
                [],
            )
            .unwrap();
        }
        let store = BusinessStore::open(&file).unwrap();
        let old = &store.list_smart_collections().unwrap()[0];
        assert_eq!(old.title, "old");
        assert_eq!(
            old.filter_snapshot.as_deref(),
            Some(r#"{"extension":"png"}"#)
        );
        assert_eq!(old.view.as_deref(), Some("gallery"));
        assert_eq!(old.type_filter, None);
        assert_eq!(old.builder, None);
        assert_eq!(old.builder_expr, None);
    }

    #[test]
    fn smart_collection_full_state_roundtrip_rejects_snapshot_bounds() {
        let mut store = BusinessStore::in_memory().unwrap();
        assert!(
            store
                .put_smart_collection("bad", "q", None, None, Some(""), None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("bad", "q", None, None, None, Some(&"b".repeat(4097)), None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("bad", "q", None, None, None, None, Some(&"e".repeat(4097)))
                .is_err()
        );
        store
            .put_smart_collection(
                "photos",
                "kind:image recent",
                Some(r#"{"extension":"png"}"#),
                Some("gallery"),
                Some(r#"{"extension":"png"}"#),
                Some(r#"{"conditions":[{"field":"name","value":"a"}]}"#),
                Some(r#"{"all":[{"kind":{"Equal":"name"}}]}"#),
            )
            .unwrap();
        let row = &store.list_smart_collections().unwrap()[0];
        assert_eq!(row.type_filter.as_deref(), Some(r#"{"extension":"png"}"#));
        assert_eq!(
            row.builder.as_deref(),
            Some(r#"{"conditions":[{"field":"name","value":"a"}]}"#)
        );
        assert_eq!(
            row.builder_expr.as_deref(),
            Some(r#"{"all":[{"kind":{"Equal":"name"}}]}"#)
        );
    }
    #[test]
    fn smart_collection_crud_upserts_title_and_rejects_bounds() {
        let mut store = BusinessStore::in_memory().unwrap();
        assert!(
            store
                .put_smart_collection("  ", "q", None, None, None, None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("t", "  ", None, None, None, None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection(&"t".repeat(257), "q", None, None, None, None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("t", &"q".repeat(4097), None, None, None, None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("t", "q", Some(""), None, None, None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("t", "q", Some(&"f".repeat(4097)), None, None, None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("t", "q", None, Some(""), None, None, None)
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("t", "q", None, Some(&"v".repeat(33)), None, None, None)
                .is_err()
        );
        for index in 0..MAX_SMART_COLLECTIONS {
            store
                .put_smart_collection(
                    &format!("collection-{index:02}"),
                    "kind:image",
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
        }
        assert!(
            store
                .put_smart_collection(
                    "collection-over",
                    "kind:image",
                    None,
                    None,
                    None,
                    None,
                    None
                )
                .is_err()
        );
        assert!(
            store
                .put_smart_collection("collection-00", "kind:video", None, None, None, None, None)
                .is_ok()
        );
        assert!(store.delete_smart_collection(1).unwrap());
        let first = store
            .put_smart_collection("photos", "kind:image", None, None, None, None, None)
            .unwrap();
        let updated = store
            .put_smart_collection(
                "photos",
                "kind:image green",
                Some(r#"{"extension":"png"}"#),
                Some("details"),
                None,
                None,
                None,
            )
            .unwrap();
        let rows = store.list_smart_collections().unwrap();
        assert_eq!(first, updated);
        assert_eq!(rows.len(), MAX_SMART_COLLECTIONS);
        assert_eq!(
            rows.iter().find(|row| row.id == first).unwrap().query,
            "kind:image green"
        );
        assert!(store.delete_smart_collection(first).unwrap());
        assert!(!store.delete_smart_collection(first).unwrap());
    }

    #[test]
    fn collection_file_bindings_are_many_to_many_and_idempotent() {
        let store = BusinessStore::in_memory().unwrap();
        let a = store.add_collection("a", "").unwrap();
        let b = store.add_collection("b", "").unwrap();
        assert!(store.add_file_to_collection(a, r"D:\x.txt").unwrap());
        // Re-adding is a no-op.
        assert!(!store.add_file_to_collection(a, r"D:\x.txt").unwrap());
        // One file can live in several collections.
        assert!(store.add_file_to_collection(b, r"D:\x.txt").unwrap());
        assert_eq!(
            store.list_collection_files(a).unwrap(),
            [r"D:\x.txt".to_owned()]
        );
        let refs = store.file_collections(r"D:\x.txt").unwrap();
        assert_eq!(refs.len(), 2);
        assert!(refs.iter().any(|r| r.id == a));
        // Removal is exact per collection.
        assert!(store.remove_file_from_collection(a, r"D:\x.txt").unwrap());
        assert!(!store.remove_file_from_collection(a, r"D:\x.txt").unwrap());
        let refs = store.file_collections(r"D:\x.txt").unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].id, b);
    }

    #[test]
    fn collection_file_bindings_validate_and_cascade() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_file_to_collection(999, r"D:\x.txt").is_err());
        assert!(store.add_file_to_collection(1, "").is_err());
        let id = store.add_collection("c", "").unwrap();
        store.add_file_to_collection(id, r"D:\a.txt").unwrap();
        store.add_file_to_collection(id, r"D:\b.txt").unwrap();
        let counts = store.list_collections_with_counts().unwrap();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].member_count, 2);
        // Deleting the collection cascades its bindings.
        assert!(store.delete_collection(id).unwrap());
        assert!(store.list_collection_files(id).unwrap().is_empty());
        assert_eq!(store.list_collections_with_counts().unwrap().len(), 0);
    }

    #[test]
    fn schedule_end_before_start_rejected() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_schedule_entry("", 100, None, "").is_err());
        assert!(store.add_schedule_entry("x", 100, Some(99), "").is_err());
        let id = store.add_schedule_entry("x", 100, Some(200), "").unwrap();
        assert!(store.add_schedule_entry("p", 50, None, "").is_ok());
        let range = store.list_schedule_entries_between(50, 150).unwrap();
        assert_eq!(range.len(), 2, "point entries count as active at start");
        assert_eq!(range[0].starts_at_ms, 50);
        assert_eq!(range[1].ends_at_ms, Some(200));
        assert!(store.list_schedule_entries_between(200, 100).is_err());
        assert_eq!(store.list_schedule_entries().unwrap().len(), 2);
        assert!(store.delete_schedule_entry(id).unwrap());
        assert_eq!(store.list_schedule_entries().unwrap().len(), 1);
    }

    #[test]
    fn migration_v1_preserves_setting_ids() {
        let dir = tmp_run_dir("settings-v1-to-v2");
        let file = dir.join("business.db");
        {
            let raw = Connection::open(&file).unwrap();
            raw.execute_batch(
                "BEGIN;
                 CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO settings (key, value) VALUES ('theme', 'dark'), ('locale', 'zh-CN');
                 PRAGMA user_version = 1;
                 COMMIT;",
            )
            .unwrap();
        }
        let store = BusinessStore::open(&file).unwrap();
        let settings = store.list_settings().unwrap();
        assert_eq!(
            settings
                .iter()
                .map(|setting| (setting.id, setting.key.as_str()))
                .collect::<Vec<_>>(),
            vec![(1, "theme"), (2, "locale")]
        );
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(store.set_setting("extra", "x").unwrap(), 3);
    }

    #[test]
    fn settings_upsert() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.get_setting("missing").unwrap().is_none());
        let id = store.set_setting("theme", "dark").unwrap();
        assert_eq!(id, store.get_setting_id("theme").unwrap());
        let id2 = store.set_setting("theme", "light").unwrap();
        assert_eq!(id, id2, "upsert keeps the row identity");
        assert_eq!(
            store.get_setting("theme").unwrap().as_deref(),
            Some("light")
        );
        assert!(store.set_setting("", "v").is_err());
    }

    #[test]
    fn settings_list_and_delete_return_row_identity() {
        let store = BusinessStore::in_memory().unwrap();
        let id = store.set_setting("theme", "dark").unwrap();
        store.set_setting("locale", "zh-CN").unwrap();
        let settings = store.list_settings().unwrap();
        assert_eq!(settings.len(), 2);
        assert_eq!(settings[0].id, id);
        assert_eq!(settings[0].key, "theme");
        assert_eq!(settings[1].value, "zh-CN");
        assert_eq!(store.delete_setting("locale").unwrap(), Some(id + 1));
        assert_eq!(store.delete_setting("locale").unwrap(), None);
        assert_eq!(store.list_settings().unwrap().len(), 1);
        assert!(matches!(
            store.get_setting_id("missing"),
            Err(BusinessError::Sqlite(_))
        ));
    }

    #[test]
    fn source_roots_enable_and_conflict() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_source_root("", "l").is_err());
        let id = store.add_source_root("D:/books", "books").unwrap();
        assert!(
            store.add_source_root("D:/books", "dup").is_err(),
            "path unique"
        );
        assert!(store.list_source_roots().unwrap()[0].enabled);
        assert!(store.set_source_root_enabled(id, false).unwrap());
        assert!(!store.list_source_roots().unwrap()[0].enabled);
        assert!(!store.set_source_root_enabled(id + 999, false).unwrap());
        assert!(!store.remove_source_root(id + 999).unwrap());
        assert!(store.remove_source_root(id).unwrap());
        assert!(!store.remove_source_root(id).unwrap());
        assert!(store.list_source_roots().unwrap().is_empty());
    }

    #[test]
    fn crud_survives_reopen_wal_recovery() {
        let dir = tmp_run_dir("wal");
        let file = dir.join("business.db");
        let id = {
            let store = BusinessStore::open(&file).unwrap();
            store.add_note("persist", "kill-safe").unwrap()
        }; // connection dropped without explicit close = simulated crash
        let store = BusinessStore::open(&file).unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, id);
        assert_eq!(notes[0].body, "kill-safe");
    }

    #[test]
    fn backup_contains_data_then_overwrite_rejected() {
        let dir = tmp_run_dir("backup");
        let db = dir.join("business.db");
        let backup = dir.join("business.db.bak");
        let store = BusinessStore::open(&db).unwrap();
        store.add_note("snap", "in backup").unwrap();
        store.backup_into(&backup).unwrap();
        assert!(backup.exists());
        assert!(store.backup_into(&backup).is_err(), "no overwrite");
        let restored = BusinessStore::open(&backup).unwrap();
        let notes = restored.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "snap");
    }

    #[test]
    fn migration_v2_to_v3_preserves_existing_data() {
        let dir = tmp_run_dir("v2-to-v3");
        let file = dir.join("business.db");
        {
            // Build a genuine v2 store: v2 schema + marker + seed rows.
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} PRAGMA user_version = 2; COMMIT;"
            ))
            .unwrap();
            raw.execute(
                "INSERT INTO notes (title, body, created_at_ms, updated_at_ms) VALUES ('old note', 'body', 1, 1)",
                [],
            )
            .unwrap();
            raw.execute(
                "INSERT INTO settings (key, value) VALUES ('theme', 'dark')",
                [],
            )
            .unwrap();
        }
        let store = BusinessStore::open(&file).unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "old note");
        assert_eq!(store.get_setting("theme").unwrap().as_deref(), Some("dark"));
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert!(store.list_books().unwrap().is_empty());
    }

    #[test]
    fn book_crud_and_chapter_cascade() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_book("  ", "a", "").is_err());
        let id = store.add_book("斗破苍穹", "天蚕土豆", "小说").unwrap();
        let books = store.list_books().unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].title, "斗破苍穹");
        assert!(books[0].updated_at_ms > 0);

        let c0 = store.add_chapter(id, "第一章", 0, "").unwrap();
        let c1 = store.add_chapter(id, "第二章", 1, "").unwrap();
        let c10 = store.add_chapter(id, "第十章", 10, "").unwrap();
        assert!(store.add_chapter(id, "neg", -1, "").is_err());
        assert!(store.add_chapter(id + 999, "ghost", 0, "").is_err());
        assert!(store.add_chapter(id, "", 3, "").is_err());

        let chapters = store.list_chapters(id).unwrap();
        let positions: Vec<i64> = chapters.iter().map(|c| c.position).collect();
        assert_eq!(positions, [0, 1, 10]);
        assert_eq!(chapters[0].id, c0);

        assert!(store.update_book(id, "新标题", "作者", "").unwrap());
        assert!(!store.update_book(id + 999, "x", "", "").unwrap());

        // Deleting the book cascades to its chapters.
        assert!(store.delete_chapter(c1).unwrap());
        assert!(store.delete_book(id).unwrap());
        assert!(!store.delete_book(id).unwrap());
        assert!(store.list_chapters(id).unwrap().is_empty());
        let _ = c10;
    }

    #[test]
    fn movie_crud_scene_cascade_and_year() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.add_movie("", None, "").is_err());
        let id = store.add_movie("疯狂的麦克斯", Some(2015), "飙车").unwrap();
        let movies = store.list_movies().unwrap();
        assert_eq!(movies.len(), 1);
        assert_eq!(movies[0].year, Some(2015));
        assert!(store.get_movie(id).unwrap().is_some());

        let s0 = store.add_scene(id, "公路追逐", 0, "opening").unwrap();
        store.add_scene(id, "夜战", 1, "").unwrap();
        assert!(store.add_scene(id, "neg", -1, "").is_err());
        assert!(store.add_scene(id + 999, "ghost", 0, "").is_err());

        let scenes = store.list_scenes(id).unwrap();
        assert_eq!(scenes.len(), 2);
        assert_eq!(scenes[0].id, s0);

        assert!(store.update_movie(id, "改title", None, "").unwrap());
        assert_eq!(store.get_movie(id).unwrap().unwrap().year, None);

        assert!(store.delete_movie(id).unwrap());
        assert!(store.list_scenes(id).unwrap().is_empty());
        assert!(store.get_movie(id).unwrap().is_none());
    }

    #[test]
    fn book_chapter_boundary_positions() {
        let store = BusinessStore::in_memory().unwrap();
        let id = store.add_book("b", "", "").unwrap();
        let max = store.add_chapter(id, "last", i64::MAX, "").unwrap();
        let zero = store.add_chapter(id, "first", 0, "").unwrap();
        let chapters = store.list_chapters(id).unwrap();
        assert_eq!(chapters[0].id, zero, "position 0 sorts before i64::MAX");
        assert_eq!(chapters[1].id, max);
    }

    #[test]
    fn hierarchy_survives_reopen_wal_recovery() {
        let dir = tmp_run_dir("hierarchy-wal");
        let file = dir.join("business.db");
        let (book_id, scene_ids) = {
            let store = BusinessStore::open(&file).unwrap();
            let book_id = store.add_book("novel", "author", "").unwrap();
            store.add_chapter(book_id, "ch1", 0, "").unwrap();
            let movie_id = store.add_movie("film", None, "").unwrap();
            let s1 = store.add_scene(movie_id, "s1", 0, "").unwrap();
            let s2 = store.add_scene(movie_id, "s2", 1, "").unwrap();
            (book_id, (s1, s2))
        }; // crash-simulated drop
        let store = BusinessStore::open(&file).unwrap();
        assert_eq!(store.list_chapters(book_id).unwrap().len(), 1);
        let movie_id = store.list_movies().unwrap()[0].id;
        let scenes = store.list_scenes(movie_id).unwrap();
        assert_eq!(
            scenes.iter().map(|s| s.id).collect::<Vec<_>>(),
            [scene_ids.0, scene_ids.1]
        );
    }

    #[test]
    fn migration_v3_to_v4_preserves_entities() {
        let dir = tmp_run_dir("v3-to-v4");
        let file = dir.join("business.db");
        {
            // Genuine v3 build: v2 schema + v3 tables + marker + seed rows.
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} {MIGRATE_V2_TO_V3} PRAGMA user_version = 3; COMMIT;"
            ))
            .unwrap();
            raw.execute(
                "INSERT INTO books (title, author, note, created_at_ms, updated_at_ms) VALUES ('b', '', '', 1, 1)",
                [],
            )
            .unwrap();
        }
        let store = BusinessStore::open(&file).unwrap();
        assert_eq!(store.list_books().unwrap()[0].title, "b");
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn book_file_binding_idempotent_rebind_and_cascade() {
        let store = BusinessStore::in_memory().unwrap();
        let id = store.add_book("book", "", "").unwrap();
        store.bind_book_file(id, r"D:\books\a.txt").unwrap();
        store.bind_book_file(id, r"D:\books\a.txt").unwrap(); // idempotent
        assert!(store.bind_book_file(id + 999, r"D:\x").is_err());
        assert!(store.bind_book_file(id, "").is_err());

        // Rebinding a path moves it to the new book (ON CONFLICT DO UPDATE).
        let other = store.add_book("book2", "", "").unwrap();
        store.bind_book_file(other, r"D:\books\a.txt").unwrap();
        assert!(store.list_book_files(id).unwrap().is_empty());
        assert_eq!(
            store.list_book_files(other).unwrap(),
            [r"D:\books\a.txt".to_string()]
        );

        store.bind_book_file(other, r"D:\books\b.txt").unwrap();
        assert!(store.unbind_book_file(r"D:\books\b.txt").unwrap());
        assert!(!store.unbind_book_file(r"D:\books\b.txt").unwrap());

        // Deleting the book cascades its bindings.
        store.bind_book_file(other, r"D:\books\c.txt").unwrap();
        assert!(store.delete_book(other).unwrap());
        assert!(store.list_book_files(other).unwrap().is_empty());
    }

    #[test]
    fn movie_file_binding_and_cascade() {
        let store = BusinessStore::in_memory().unwrap();
        let id = store.add_movie("film", None, "").unwrap();
        store.bind_movie_file(id, r"D:\movies\f.mkv").unwrap();
        store.bind_movie_file(id, r"D:\movies\f.mkv").unwrap();
        assert_eq!(
            store.list_movie_files(id).unwrap(),
            [r"D:\movies\f.mkv".to_string()]
        );
        assert!(store.bind_movie_file(id + 999, r"D:\x").is_err());
        assert!(store.delete_movie(id).unwrap());
        assert!(store.list_movie_files(id).unwrap().is_empty());
    }

    #[test]
    fn migration_v4_to_v5_preserves_entities_and_enables_file_notes() {
        let dir = tmp_run_dir("v4-to-v5");
        let file = dir.join("business.db");
        {
            // Genuine v4 build: v2 schema + v3/v4 tables + marker + seed.
            let raw = Connection::open(&file).unwrap();
            raw.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} {MIGRATE_V2_TO_V3} {MIGRATE_V3_TO_V4} PRAGMA user_version = 4; COMMIT;"
            ))
            .unwrap();
            raw.execute(
                "INSERT INTO notes (title, body, created_at_ms, updated_at_ms) VALUES ('old', '', 1, 1)",
                [],
            )
            .unwrap();
        }
        let store = BusinessStore::open(&file).unwrap();
        assert_eq!(store.list_notes().unwrap()[0].title, "old");
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        // The v5 table is live: a file note can be written after migration.
        let id = store.put_file_note(r"D:\docs\a.txt", "注意", "a").unwrap();
        assert_eq!(
            store.get_file_note(r"D:\docs\a.txt").unwrap().unwrap().id,
            id
        );
    }

    #[test]
    fn file_note_upsert_creates_then_updates_in_place() {
        let store = BusinessStore::in_memory().unwrap();
        let first = store
            .put_file_note(r"D:\docs\a.txt", "注意", "初版")
            .unwrap();
        let second = store
            .put_file_note(r"D:\docs\a.txt", "注意2", "改过")
            .unwrap();
        // Same binding row, updated note body.
        assert_eq!(first, second);
        let note = store.get_file_note(r"D:\docs\a.txt").unwrap().unwrap();
        assert_eq!(note.title, "注意2");
        assert_eq!(note.body, "改过");
        assert_eq!(store.list_file_notes().unwrap().len(), 1);
    }

    #[test]
    fn file_note_get_missing_is_none_and_fields_roundtrip() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.get_file_note(r"D:\missing.txt").unwrap().is_none());
        store
            .put_file_note(r"D:\docs\b.txt", "标题", "正文")
            .unwrap();
        let note = store.get_file_note(r"D:\docs\b.txt").unwrap().unwrap();
        assert_eq!(note.path, r"D:\docs\b.txt");
        assert_eq!(note.title, "标题");
        assert_eq!(note.body, "正文");
        assert!(note.created_at_ms > 0);
        assert!(note.updated_at_ms >= note.created_at_ms);
        assert_eq!(
            store.file_path_for_note(note.id).unwrap().as_deref(),
            Some(r"D:\docs\b.txt")
        );
    }

    #[test]
    fn file_note_delete_removes_binding_and_note_then_reports_absent() {
        let store = BusinessStore::in_memory().unwrap();
        store.put_file_note(r"D:\docs\c.txt", "t", "b").unwrap();
        assert!(store.delete_file_note(r"D:\docs\c.txt").unwrap());
        assert!(!store.delete_file_note(r"D:\docs\c.txt").unwrap());
        assert!(store.get_file_note(r"D:\docs\c.txt").unwrap().is_none());
        // The bound note is gone from `notes` too (1:1 ownership).
        assert!(store.list_notes().unwrap().is_empty());
    }

    #[test]
    fn file_note_validation_rejects_empty_path_and_title() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.put_file_note("", "t", "b").is_err());
        assert!(store.put_file_note(r"D:\x", "", "b").is_err());
        assert!(store.put_file_note(r"D:\x", " ", "b").is_err());
        // Empty body is legal (a note can be just a title).
        assert!(store.put_file_note(r"D:\x", "t", "").is_ok());
    }

    #[test]
    fn deleting_the_note_cascades_its_file_binding() {
        let store = BusinessStore::in_memory().unwrap();
        store.put_file_note(r"D:\docs\d.txt", "t", "b").unwrap();
        let note_id = store.get_file_note(r"D:\docs\d.txt").unwrap().unwrap().id;
        assert!(store.delete_note(note_id).unwrap());
        assert!(store.get_file_note(r"D:\docs\d.txt").unwrap().is_none());
        assert!(store.list_file_notes().unwrap().is_empty());
    }

    #[test]
    fn list_file_notes_orders_by_newest_binding() {
        let store = BusinessStore::in_memory().unwrap();
        store.put_file_note(r"D:\a.txt", "a", "").unwrap();
        store.put_file_note(r"D:\b.txt", "b", "").unwrap();
        let paths: Vec<String> = store
            .list_file_notes()
            .unwrap()
            .into_iter()
            .map(|note| note.path)
            .collect();
        assert_eq!(paths, [r"D:\b.txt".to_owned(), r"D:\a.txt".to_owned()]);
    }

    #[test]
    fn noted_paths_limited_lists_each_bound_file_once() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.noted_paths_limited(2).unwrap().is_empty());
        store.put_file_note(r"D:\a.txt", "a", "").unwrap();
        store.put_file_note(r"D:\b.txt", "b", "").unwrap();
        store.put_file_note(r"D:\a.txt", "a updated", "").unwrap();
        assert_eq!(
            store.noted_paths_limited(2).unwrap(),
            vec![r"D:\a.txt".to_owned(), r"D:\b.txt".to_owned()]
        );
        assert!(store.noted_paths_limited(1).is_err());
    }

    #[test]
    fn file_favorite_upsert_is_idempotent_and_toggles_off() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(!store.file_favorite(r"D:\a.txt").unwrap());
        assert!(store.set_file_favorite(r"D:\a.txt", true).unwrap());
        let first = store
            .conn
            .query_row(
                "SELECT created_at_ms FROM file_favorites WHERE path = ?1",
                [r"D:\a.txt"],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert!(store.set_file_favorite(r"D:\a.txt", true).unwrap());
        let unchanged = store
            .conn
            .query_row(
                "SELECT created_at_ms FROM file_favorites WHERE path = ?1",
                [r"D:\a.txt"],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(unchanged, first);
        assert!(store.favorite_paths_limited(1).unwrap() == [r"D:\a.txt".to_owned()]);
        assert!(!store.set_file_favorite(r"D:\a.txt", false).unwrap());
        assert!(!store.file_favorite(r"D:\a.txt").unwrap());
        assert!(store.favorite_paths_limited(1).unwrap().is_empty());
    }

    #[test]
    fn file_metadata_validation_rejects_empty_nul_and_oversized_values() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.set_file_favorite("", true).is_err());
        assert!(store.set_file_favorite("D\0x", true).is_err());
        assert!(
            store
                .set_file_favorite("p".repeat(MAX_FILE_METADATA_PATH_BYTES + 1).as_str(), true)
                .is_err()
        );
        assert!(store.add_file_tag(r"D:\a.txt", "").is_err());
        assert!(store.add_file_tag(r"D:\a.txt", "x\0y").is_err());
        assert!(
            store
                .add_file_tag(r"D:\a.txt", "x".repeat(MAX_FILE_TAG_BYTES + 1).as_str())
                .is_err()
        );
    }

    #[test]
    fn file_tags_round_trip_deterministically_and_are_idempotent() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.file_tags(r"D:\a.txt").unwrap().is_empty());
        assert!(store.add_file_tag(r"D:\a.txt", "汽车").unwrap());
        assert!(!store.add_file_tag(r"D:\a.txt", "汽车").unwrap());
        assert!(store.add_file_tag(r"D:\a.txt", "AI").unwrap());
        assert_eq!(
            store.file_tags(r"D:\a.txt").unwrap(),
            ["AI".to_owned(), "汽车".to_owned()]
        );
        assert!(store.remove_file_tag(r"D:\a.txt", "AI").unwrap());
        assert!(!store.remove_file_tag(r"D:\a.txt", "AI").unwrap());
        assert_eq!(store.file_tags(r"D:\a.txt").unwrap(), ["汽车".to_owned()]);
    }

    #[test]
    fn collected_paths_limited_lists_each_bound_file_once() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.collected_paths_limited(2).unwrap().is_empty());
        let collection_id = store.add_collection("Videos", "collection").unwrap();
        store
            .add_file_to_collection(collection_id, r"D:\b.txt")
            .unwrap();
        store
            .add_file_to_collection(collection_id, r"D:\a.txt")
            .unwrap();
        store
            .add_file_to_collection(collection_id, r"D:\a.txt")
            .unwrap();
        assert_eq!(
            store.collected_paths_limited(2).unwrap(),
            vec![r"D:\a.txt".to_owned(), r"D:\b.txt".to_owned()]
        );
        assert!(store.collected_paths_limited(1).is_err());
    }

    // ---- lookups, bounded scans and store caps ----

    #[test]
    fn get_note_returns_the_stored_row_and_none_for_a_missing_id() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.get_note(1).unwrap().is_none());
        let id = store.add_note("猫照片", "siberian").unwrap();
        let note = store.get_note(id).unwrap().expect("note must round trip");
        assert_eq!(note.id, id);
        assert_eq!(note.title, "猫照片");
        assert_eq!(note.body, "siberian");
        assert!(note.created_at_ms <= note.updated_at_ms);
        assert!(store.get_note(id + 1_000).unwrap().is_none());
    }

    #[test]
    fn get_bookmark_returns_the_stored_row_and_none_for_a_missing_id() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.get_bookmark(7).unwrap().is_none());
        let id = store
            .add_bookmark("Everything", "https://www.voidtools.com/", "参考")
            .unwrap();
        let bookmark = store
            .get_bookmark(id)
            .unwrap()
            .expect("bookmark must round trip");
        assert_eq!(bookmark.id, id);
        assert_eq!(bookmark.title, "Everything");
        assert_eq!(bookmark.url, "https://www.voidtools.com/");
        assert_eq!(bookmark.note, "参考");
        assert!(store.get_bookmark(id + 1_000).unwrap().is_none());
    }

    #[test]
    fn delete_scene_reports_whether_a_row_was_removed() {
        let store = BusinessStore::in_memory().unwrap();
        let movie = store.add_movie("末路狂花", Some(1991), "").unwrap();
        let scene = store.add_scene(movie, "公路追逐", 0, "").unwrap();
        assert!(store.delete_scene(scene).unwrap());
        assert!(!store.delete_scene(scene).unwrap());
        assert!(store.list_scenes(movie).unwrap().is_empty());
    }

    #[test]
    fn unbind_movie_file_reports_whether_a_binding_existed() {
        let store = BusinessStore::in_memory().unwrap();
        let movie = store.add_movie("末路狂花", None, "").unwrap();
        store.bind_movie_file(movie, r"D:\movie.mkv").unwrap();
        assert!(store.unbind_movie_file(r"D:\movie.mkv").unwrap());
        assert!(!store.unbind_movie_file(r"D:\movie.mkv").unwrap());
        assert!(store.list_movie_files(movie).unwrap().is_empty());
    }

    #[test]
    fn favorite_paths_limited_refuses_instead_of_truncating() {
        let store = BusinessStore::in_memory().unwrap();
        assert!(store.favorite_paths_limited(0).unwrap().is_empty());
        store.set_file_favorite(r"D:\a.txt", true).unwrap();
        store.set_file_favorite(r"D:\b.txt", true).unwrap();
        assert_eq!(store.favorite_paths_limited(2).unwrap().len(), 2);
        match store.favorite_paths_limited(1) {
            Err(BusinessError::Validation(message)) => {
                assert_eq!(message, "favorite relation filter exceeds 1 paths");
            }
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(paths) => panic!("over-limit scan must fail, got {} paths", paths.len()),
        }
    }

    #[test]
    fn collected_paths_limited_rejects_limits_it_cannot_ask_sqlite_for() {
        let store = BusinessStore::in_memory().unwrap();
        let collection = store.add_collection("Videos", "collection").unwrap();
        store
            .add_file_to_collection(collection, r"D:\a.txt")
            .unwrap();
        // `limit` becomes an i64 statement parameter and the scan asks for
        // `limit + 1`, so both of these are unrepresentable rather than
        // silently meaning "no ceiling".
        for limit in [usize::MAX, i64::MAX as usize] {
            match store.collected_paths_limited(limit) {
                Err(BusinessError::Validation(message)) => {
                    assert_eq!(message, "collection path limit overflow");
                }
                Err(error) => panic!("unexpected error kind: {error}"),
                Ok(paths) => panic!("limit {limit} must fail, got {} paths", paths.len()),
            }
        }
    }

    #[test]
    fn the_favorite_store_refuses_the_entry_beyond_its_cap() {
        let store = BusinessStore::in_memory().unwrap();
        store
            .conn
            .execute_batch(&format!(
                "WITH RECURSIVE rung(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM rung WHERE x < {cap})
                 INSERT INTO file_favorites (path, created_at_ms)
                 SELECT 'D:\\fav' || x, x FROM rung;",
                cap = MAX_FILE_FAVORITES
            ))
            .unwrap();
        assert_eq!(
            store
                .favorite_paths_limited(MAX_FILE_FAVORITES)
                .unwrap()
                .len(),
            MAX_FILE_FAVORITES
        );
        match store.set_file_favorite(r"D:\one-too-many.txt", true) {
            Err(BusinessError::Validation(message)) => {
                assert_eq!(message, "file favorite store is full");
            }
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(_) => panic!("the cap must refuse the next favorite"),
        }
        assert!(!store.file_favorite(r"D:\one-too-many.txt").unwrap());
        // The cap counts *other* paths only, so an already-favorite file can
        // still be re-set (and its own row re-affirmed) at a full store.
        assert!(store.set_file_favorite(r"D:\fav1", true).unwrap());
    }

    #[test]
    fn the_tag_store_refuses_the_entry_beyond_its_cap() {
        let store = BusinessStore::in_memory().unwrap();
        store
            .conn
            .execute_batch(&format!(
                "WITH RECURSIVE rung(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM rung WHERE x < {cap})
                 INSERT INTO file_tags (path, tag, created_at_ms)
                 SELECT 'D:\\tag' || x, 't' || x, x FROM rung;",
                cap = MAX_FILE_TAGS
            ))
            .unwrap();
        assert_eq!(store.file_tags(r"D:\tag1").unwrap(), ["t1".to_owned()]);
        match store.add_file_tag(r"D:\one-too-many.txt", "new") {
            Err(BusinessError::Validation(message)) => {
                assert_eq!(message, "file tag store is full");
            }
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(_) => panic!("the cap must refuse the next tag"),
        }
        // The idempotent pair is excluded from the count, so re-adding a tag
        // the user already has never fails because the store is full.
        assert!(!store.add_file_tag(r"D:\tag1", "t1").unwrap());
    }

    // ---- schema ladder ----

    fn assert_cannot_reach(outcome: Result<()>) {
        match outcome {
            Err(BusinessError::Validation(message)) => {
                assert!(
                    message.contains("cannot reach supported"),
                    "wrong rejection: {message}"
                );
            }
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(()) => panic!("an incomplete ladder must be refused"),
        }
    }

    #[test]
    fn the_shipped_ladder_lands_exactly_on_the_schema_version() {
        let mut version = 0;
        let mut steps = 0_usize;
        while version < SCHEMA_VERSION {
            let rung = MIGRATIONS
                .iter()
                .find(|rung| rung.from == version)
                .unwrap_or_else(|| panic!("no rung starts at schema version {version}"));
            assert!(rung.to > version, "a rung must make progress");
            version = rung.to;
            steps = steps.saturating_add(1);
            assert!(steps <= MAX_MIGRATION_RUNGS, "ladder walk is unbounded");
        }
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn a_ladder_that_cannot_land_on_the_target_is_refused() {
        let store = BusinessStore::in_memory().unwrap();
        // No rung at all: the first step is already missing.
        assert_cannot_reach(store.apply_migrations(0, &[]));
        // A rung that never advances would spin forever without the walk cap.
        let looping = [Migration {
            from: 0,
            to: 0,
            sql: "",
        }];
        assert_cannot_reach(store.apply_migrations(0, &looping));
        // Overshooting lands on a schema this build does not own.
        let overshoot = [Migration {
            from: 0,
            to: SCHEMA_VERSION + 5,
            sql: "",
        }];
        assert_cannot_reach(store.apply_migrations(0, &overshoot));
    }

    #[test]
    fn a_completed_rung_stays_durable_when_the_ladder_stops_short() {
        let store = BusinessStore::in_memory().unwrap();
        store.conn.pragma_update(None, "user_version", 0).unwrap();
        let partial = [Migration {
            from: 0,
            to: 2,
            sql: "",
        }];
        assert_cannot_reach(store.apply_migrations(0, &partial));
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            version, 2,
            "the committed rung must survive the refusal so the next open resumes"
        );
    }

    // ---- backup ----

    #[cfg(windows)]
    fn non_utf8_path() -> PathBuf {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        // U+D800 is an unpaired low surrogate: legal in a Windows path, but it
        // cannot be encoded as UTF-8, and VACUUM INTO takes a SQL literal.
        PathBuf::from(OsString::from_wide(&[
            0x0050, 0xD800, 0x002E, 0x0064, 0x0062,
        ]))
    }

    #[cfg(not(windows))]
    fn non_utf8_path() -> PathBuf {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(OsString::from_vec(b"backup-\xff.db".to_vec()))
    }

    #[test]
    fn backup_refuses_a_path_that_is_not_valid_utf8() {
        let store = BusinessStore::in_memory().unwrap();
        match store.backup_into(&non_utf8_path()) {
            Err(BusinessError::Validation(message)) => {
                assert_eq!(message, "backup path not valid utf-8");
            }
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(()) => panic!("a non-UTF-8 backup path must be refused"),
        }
    }

    // ---- read-only open / consistent snapshot ----

    #[test]
    fn open_read_only_never_creates_a_missing_file() {
        let dir = tmp_run_dir("ro-missing");
        let file = dir.join("business.db");
        assert!(BusinessStore::open_read_only(&file).is_err());
        assert!(
            !file.exists(),
            "read-only open must never create the database"
        );
    }

    #[test]
    fn open_read_only_rejects_schema_mismatch_without_migrating() {
        let dir = tmp_run_dir("ro-schema");

        let behind = dir.join("behind.db");
        {
            let raw = Connection::open(&behind).unwrap();
            raw.execute_batch("CREATE TABLE marker(x INTEGER); PRAGMA user_version = 5;")
                .unwrap();
        }
        match BusinessStore::open_read_only(&behind) {
            Err(BusinessError::Validation(message)) => {
                assert!(
                    message.contains("does not match"),
                    "wrong rejection: {message}"
                );
            }
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(_) => panic!("an older schema must be refused by the query side"),
        }
        let version: i64 = {
            let raw = Connection::open(&behind).unwrap();
            raw.query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(version, 5, "read-only open must not migrate");

        let ahead = dir.join("ahead.db");
        {
            let raw = Connection::open(&ahead).unwrap();
            raw.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
                .unwrap();
        }
        assert!(BusinessStore::open_read_only(&ahead).is_err());
    }

    #[test]
    fn open_read_only_serves_queries_and_refuses_writes() {
        let dir = tmp_run_dir("ro-serve");
        let file = dir.join("business.db");
        {
            let writer = BusinessStore::open(&file).unwrap();
            writer.add_source_root("D:/media", "media").unwrap();
        }
        let reader = BusinessStore::open_read_only(&file).unwrap();
        let roots = reader.list_source_roots().unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].path, "D:/media");
        assert!(
            reader.add_source_root("D:/other", "other").is_err(),
            "a read-only handle must refuse writes"
        );
    }

    #[test]
    fn snapshot_copies_committed_wal_data_into_a_fresh_target() {
        let dir = tmp_run_dir("snapshot-wal");
        let source = dir.join("business.db");
        let writer = BusinessStore::open(&source).unwrap();
        writer.add_source_root("D:/a", "a").unwrap();
        writer.add_source_root("D:/b", "b").unwrap();
        assert!(
            dir.join("business.db-wal").exists(),
            "writer keeps a live WAL"
        );
        let target = dir.join("snapshot.db");
        snapshot_database_into(&source, &target).unwrap();
        let copy = BusinessStore::open(&target).unwrap();
        assert_eq!(copy.list_source_roots().unwrap().len(), 2);
        drop(writer);
    }

    #[test]
    fn snapshot_accepts_an_older_schema_and_preserves_its_version() {
        let dir = tmp_run_dir("snapshot-old");
        let source = dir.join("old.db");
        {
            let raw = Connection::open(&source).unwrap();
            raw.execute_batch(
                "CREATE TABLE marker(x INTEGER); INSERT INTO marker VALUES(1); PRAGMA user_version = 5;",
            )
            .unwrap();
        }
        let target = dir.join("snapshot.db");
        snapshot_database_into(&source, &target).unwrap();
        let raw = Connection::open(&target).unwrap();
        let version: i64 = raw
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            version, 5,
            "the snapshot must preserve the source schema version"
        );
        let rows: i64 = raw
            .query_row("SELECT count(*) FROM marker", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn snapshot_refuses_an_existing_target() {
        let dir = tmp_run_dir("snapshot-exists");
        let source = dir.join("business.db");
        BusinessStore::open(&source).unwrap();
        let target = dir.join("snapshot.db");
        std::fs::write(&target, b"occupied").unwrap();
        match snapshot_database_into(&source, &target) {
            Err(BusinessError::Validation(message)) => {
                assert_eq!(message, "snapshot target already exists");
            }
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(()) => panic!("an existing target must be refused"),
        }
    }

    #[test]
    fn snapshot_rejects_a_non_database_source_without_leaving_a_target() {
        let dir = tmp_run_dir("snapshot-garbage");
        let source = dir.join("garbage.db");
        std::fs::write(&source, b"this is not a sqlite database".repeat(100)).unwrap();
        let target = dir.join("snapshot.db");
        match snapshot_database_into(&source, &target) {
            Err(BusinessError::Sqlite(_)) => {}
            Err(error) => panic!("unexpected error kind: {error}"),
            Ok(()) => panic!("a non-database source must fail"),
        }
        assert!(
            !target.exists(),
            "a failed snapshot must not leave a target file"
        );
    }

    #[test]
    fn snapshot_reports_a_missing_source() {
        let dir = tmp_run_dir("snapshot-missing");
        let target = dir.join("snapshot.db");
        assert!(snapshot_database_into(&dir.join("absent.db"), &target).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn snapshot_escapes_a_single_quote_in_the_target_path() {
        let dir = tmp_run_dir("snapshot-quote");
        let source = dir.join("business.db");
        BusinessStore::open(&source).unwrap();
        let target = dir.join("snap 'quoted'.db");
        snapshot_database_into(&source, &target).unwrap();
        assert!(target.exists());
        assert!(BusinessStore::open_read_only(&target).is_ok());
    }

    #[test]
    fn checkpoint_truncate_empties_a_clean_wal() {
        let dir = tmp_run_dir("checkpoint-clean");
        let file = dir.join("business.db");
        let writer = BusinessStore::open(&file).unwrap();
        writer.add_source_root("D:/a", "a").unwrap();

        // SQLite reports the counters after the checkpoint runs: a clean
        // TRUNCATE returns (0, 0, 0). Callers act on `busy` only.
        let (busy, _log, _checkpointed) = writer.checkpoint_truncate().unwrap();
        assert_eq!(busy, 0, "no concurrent reader may report busy");
        let wal = dir.join("business.db-wal");
        assert_eq!(
            std::fs::metadata(&wal).map(|meta| meta.len()).unwrap_or(0),
            0,
            "TRUNCATE must leave a zero-length -wal"
        );
    }

    #[test]
    fn checkpoint_truncate_reports_busy_while_a_reader_holds_a_snapshot() {
        let dir = tmp_run_dir("checkpoint-busy");
        let file = dir.join("business.db");
        let writer = BusinessStore::open(&file).unwrap();
        writer.add_source_root("D:/a", "a").unwrap();
        // Keep the busy wait short so the assertion runs in milliseconds; the
        // production handle uses the configured 5s timeout.
        writer
            .conn
            .busy_timeout(std::time::Duration::from_millis(50))
            .unwrap();
        writer.checkpoint_truncate().unwrap();
        writer.add_source_root("D:/b", "b").unwrap();

        let reader = BusinessStore::open_read_only(&file).unwrap();
        reader.conn.execute_batch("BEGIN").unwrap();
        let seen: i64 = reader
            .conn
            .query_row("SELECT count(*) FROM source_roots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(seen, 2, "the reader snapshot must see both committed roots");

        let (busy, _log, _checkpointed) = writer.checkpoint_truncate().unwrap();
        assert_ne!(busy, 0, "a live read snapshot must block TRUNCATE");
        let wal = dir.join("business.db-wal");
        assert!(
            std::fs::metadata(&wal).map(|meta| meta.len()).unwrap_or(0) > 0,
            "a busy checkpoint must not truncate the WAL"
        );

        reader.conn.execute_batch("COMMIT").unwrap();
        let (busy, _log, _checkpointed) = writer.checkpoint_truncate().unwrap();
        assert_eq!(busy, 0, "after COMMIT the truncate succeeds");
        assert_eq!(
            std::fs::metadata(&wal).map(|meta| meta.len()).unwrap_or(0),
            0
        );
    }
}
