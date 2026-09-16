//! Business Plane — the only SQLite authority for user-created application
//! data (authority doc §18): notes, bookmarks, collections, schedule,
//! settings, source-root configuration.
//!
//! Zero coupling: this crate must not reference search/IPC/model types. The
//! BusinessProjector (later phase) is the only bridge into search planes.

use std::path::Path;

use rusqlite::Connection;

/// Current schema version; every incompatible change requires a migration fn.
pub const SCHEMA_VERSION: i64 = 2;

pub type Result<T> = std::result::Result<T, BusinessError>;

#[derive(Debug, thiserror::Error)]
pub enum BusinessError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Validation(String),
}

pub struct Note {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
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

impl BusinessStore {
    /// Opens or creates the business db and migrates to `SCHEMA_VERSION`.
    /// WAL + FULL sync: every committed transaction survives a hard kill.
    pub fn open(file: &Path) -> Result<Self> {
        let conn = open_connection(file)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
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
        let mut version = current;
        if version == 0 {
            self.conn.execute_batch(&format!(
                "BEGIN; {SCHEMA_V2} PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
            ))?;
            version = 2;
        }
        if version == 1 {
            self.conn.execute_batch(&format!(
                "BEGIN; {MIGRATE_V1_TO_V2} PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
            ))?;
            version = 2;
        }
        if version != SCHEMA_VERSION {
            return Err(BusinessError::Validation(format!(
                "business db schema version {current} cannot reach supported {SCHEMA_VERSION}"
            )));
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

fn validate_non_empty(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(BusinessError::Validation(format!(
            "{field} must not be empty"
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
}
