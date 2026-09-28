//! File-backed TextStore (authority doc §35.3): extracted bodies live
//! out-of-index in `textstore/` as one compressed/inline file per content id,
//! sharded by id byte. Hard byte budget (doc §37/§52); accounting rebuilds by
//! scanning shards on open, so a killed daemon recomputes usage exactly.
//! Writes are tmp-file + rename: crash leaves either the old or no record.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::ContentId;
use super::textstore::{TextResult, TextStore, TextStoreError};

const SHARD_DIRS: u32 = 256;
const FILE_SUFFIX: &str = "bin";

struct Inner {
    used: u64,
}

pub struct FileTextStore {
    root: PathBuf,
    max_bytes: u64,
    /// Write access guard: the query mirror opens the same textstore
    /// read-only (ADR-EXEC-002) so evidence snippets can read bodies the
    /// ingest process wrote, without ever mutating the shared files.
    read_only: bool,
    inner: Mutex<Inner>,
}

impl FileTextStore {
    /// Opens (or creates) the store directory and recomputes accounting.
    /// Stale tmp files from crashed writes are dropped. Write-capable.
    pub fn open(dir: impl Into<PathBuf>, max_bytes: u64) -> TextResult<Self> {
        let root = dir.into();
        fs::create_dir_all(&root).map_err(TextStoreError::from_io)?;
        let mut used = 0u64;
        for shard in shard_entries(&root)? {
            for entry in dir_entries(&shard)? {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".tmp") {
                    // crashed rename leftover: never a valid record
                    let _ = fs::remove_file(entry.path());
                    continue;
                }
                if !name.ends_with(FILE_SUFFIX) {
                    continue;
                }
                let meta = entry.metadata().map_err(TextStoreError::from_io)?;
                used += meta.len();
            }
        }
        Ok(Self {
            root,
            max_bytes,
            read_only: false,
            inner: Mutex::new(Inner { used }),
        })
    }

    /// Opens the store for read-only query access (ADR-EXEC-002 query
    /// mirror): never creates directories and never removes stale tmp
    /// files — the query plane must not mutate the ingest-owned tree.
    /// `put`/`delete` are rejected; `get`/`get_prefix`/`exists` read the
    /// ingest-written bodies for evidence snippets. A missing tree (fresh
    /// data dir, cold start) opens successfully with zero bodies.
    pub fn open_read_only(dir: impl Into<PathBuf>) -> TextResult<Self> {
        let root = dir.into();
        let mut used = 0u64;
        if let Ok(shards) = shard_entries(&root) {
            for shard in shards {
                for entry in dir_entries(&shard)? {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !name.ends_with(FILE_SUFFIX) {
                        continue;
                    }
                    let meta = entry.metadata().map_err(TextStoreError::from_io)?;
                    used += meta.len();
                }
            }
        }
        Ok(Self {
            root,
            max_bytes: 0,
            read_only: true,
            inner: Mutex::new(Inner { used }),
        })
    }

    fn reject_write(&self) -> TextResult<()> {
        Err(TextStoreError::Other(
            "textstore is read-only (query plane)".into(),
        ))
    }

    fn path_of(&self, id: ContentId) -> (PathBuf, PathBuf) {
        let shard = (id.0 % u64::from(SHARD_DIRS)) as u32;
        let dir = self.root.join(format!("{shard:02x}"));
        let file = dir.join(format!("{:016x}.{FILE_SUFFIX}", id.0));
        (dir, file)
    }
}

fn shard_entries(root: &Path) -> TextResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(root).map_err(TextStoreError::from_io)? {
        let entry = entry.map_err(TextStoreError::from_io)?;
        if entry.file_type().map_err(TextStoreError::from_io)?.is_dir() {
            out.push(entry.path());
        }
    }
    Ok(out)
}

fn dir_entries(dir: &Path) -> TextResult<Vec<fs::DirEntry>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).map_err(TextStoreError::from_io)? {
        out.push(entry.map_err(TextStoreError::from_io)?);
    }
    Ok(out)
}

impl TextStore for FileTextStore {
    fn put(&self, id: ContentId, body: &[u8]) -> TextResult<()> {
        if self.read_only {
            return self.reject_write();
        }
        let len = u64::try_from(body.len())
            .map_err(|_| TextStoreError::Other("body length exceeds u64".into()))?;
        let mut inner = self.inner.lock().map_err(|_| TextStoreError::poisoned())?;
        let prior = used_of_file(&self.path_of(id).1);
        let needed = inner
            .used
            .checked_sub(prior)
            .and_then(|rest| rest.checked_add(len));
        let Some(needed) = needed else {
            return Err(TextStoreError::Other("usage accounting overflow".into()));
        };
        if needed > self.max_bytes {
            return Err(TextStoreError::Full {
                needed,
                available: self.max_bytes.saturating_sub(inner.used),
            });
        }
        let (dir, file) = self.path_of(id);
        // Skip a byte-identical rewrite (UAT 2026-09-20 write amplification):
        // the re-extraction path (parser bump / force rescan) commonly re-puts
        // the same body, and a tmp+fsync+rename per call is pure amplification.
        // Only read to compare when the length already matches.
        if prior == len && fs::read(&file).is_ok_and(|existing| existing == body) {
            inner.used = needed;
            return Ok(());
        }
        fs::create_dir_all(&dir).map_err(TextStoreError::from_io)?;
        let tmp = dir.join(format!("{:016x}.{FILE_SUFFIX}.tmp", id.0));
        {
            let mut out = fs::File::create(&tmp).map_err(TextStoreError::from_io)?;
            std::io::Write::write_all(&mut out, body).map_err(TextStoreError::from_io)?;
            out.sync_all().map_err(TextStoreError::from_io)?;
        }
        fs::rename(&tmp, &file).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            TextStoreError::from_io(e)
        })?;
        // commit point: the renamed file is now authoritative
        inner.used = needed;
        Ok(())
    }

    fn get(&self, id: ContentId) -> TextResult<Vec<u8>> {
        let (_, file) = self.path_of(id);
        match fs::read(&file) {
            Ok(data) => Ok(data),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TextStoreError::NotFound(id)),
            Err(e) => Err(TextStoreError::from_io(e)),
        }
    }

    fn get_prefix(&self, id: ContentId, max: usize) -> TextResult<Vec<u8>> {
        use std::io::Read;
        let (_, file) = self.path_of(id);
        match fs::File::open(&file) {
            Ok(handle) => {
                let mut buf = Vec::with_capacity(max.min(64 * 1024));
                handle
                    .take(u64::try_from(max).unwrap_or(u64::MAX))
                    .read_to_end(&mut buf)
                    .map_err(TextStoreError::from_io)?;
                Ok(buf)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TextStoreError::NotFound(id)),
            Err(e) => Err(TextStoreError::from_io(e)),
        }
    }

    fn delete(&self, id: ContentId) -> TextResult<()> {
        if self.read_only {
            return self.reject_write();
        }
        // The lock serializes the size probe with remove/rename. Otherwise a
        // concurrent `put` could publish a new file between the probe and
        // remove, leaving the old size charged and the new body missing.
        let mut inner = self.inner.lock().map_err(|_| TextStoreError::poisoned())?;
        let (_, file) = self.path_of(id);
        let prior = used_of_file(&file);
        match fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(TextStoreError::from_io(e)),
        }
        inner.used = inner.used.saturating_sub(prior);
        Ok(())
    }

    fn exists(&self, id: ContentId) -> TextResult<bool> {
        let (_, file) = self.path_of(id);
        file.try_exists().map_err(TextStoreError::from_io)
    }

    fn used_bytes(&self) -> u64 {
        self.inner.lock().map_or(u64::MAX, |inner| inner.used)
    }

    fn max_bytes(&self) -> u64 {
        self.max_bytes
    }
}

fn used_of_file(file: &Path) -> u64 {
    file.metadata().map_or(0, |m| m.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textstore::TextStore;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        let run = format!(
            "{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-search-textstore")
            .join(run);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn put_get_delete_roundtrip() {
        let dir = tmp_dir("roundtrip");
        let store = FileTextStore::open(&dir, 1024).unwrap();
        let id = ContentId(7);
        assert!(!store.exists(id).unwrap());
        store.put(id, b"hello body").unwrap();
        assert!(store.exists(id).unwrap());
        assert_eq!(store.get(id).unwrap(), b"hello body");
        assert_eq!(store.used_bytes(), 10);
        store.delete(id).unwrap();
        assert!(!store.exists(id).unwrap());
        assert!(store.get(id).is_err());
    }

    #[test]
    fn read_only_store_reads_written_bodies_and_rejects_writes() {
        let dir = tmp_dir("read-only");
        let writer = FileTextStore::open(&dir, 1024).unwrap();
        let id = ContentId(11);
        writer
            .put(id, "小朋友 在 公园 里 看 猴子 。".as_bytes())
            .unwrap();
        let reader = FileTextStore::open_read_only(&dir).unwrap();
        // Reads (and bounded prefixes) work exactly like the writer side.
        assert!(reader.exists(id).unwrap());
        assert_eq!(
            reader.get(id).unwrap(),
            "小朋友 在 公园 里 看 猴子 。".as_bytes()
        );
        let prefix = reader.get_prefix(id, 12).unwrap();
        assert!(String::from_utf8_lossy(&prefix).starts_with("小朋友"));
        assert!(reader.get(ContentId(9999)).is_err(), "missing body errors");
        assert_eq!(
            reader.used_bytes(),
            writer.used_bytes(),
            "accounting agrees"
        );
        // Writes are rejected, never silently dropped.
        assert!(reader.put(ContentId(12), b"x").is_err());
        assert!(reader.delete(id).is_err());
        assert!(reader.exists(id).unwrap(), "delete was rejected");
    }

    #[test]
    fn read_only_store_opens_missing_tree_without_creating_it() {
        let dir = tmp_dir("read-only-missing");
        let missing = dir.join("absent");
        let reader = FileTextStore::open_read_only(&missing).unwrap();
        assert_eq!(reader.used_bytes(), 0);
        assert!(reader.get(ContentId(1)).is_err());
        assert!(!missing.exists(), "read-only open must not create the tree");
    }

    #[test]
    fn put_skips_byte_identical_rewrite() {
        use std::time::{Duration, SystemTime};
        let dir = tmp_dir("skip-identical");
        let store = FileTextStore::open(&dir, 1 << 20).unwrap();
        let id = ContentId(1);
        store.put(id, b"hello world").unwrap();
        let (_, path) = store.path_of(id);
        // Pin a sentinel mtime; an identical re-put must not rewrite the file
        // (the skip path never touches disk), so the mtime survives.
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        store.put(id, b"hello world").unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            old,
            "identical body must not rewrite the file"
        );
        assert_eq!(store.used_bytes(), 11, "accounting stays exact on skip");
        // A changed body still overwrites (overwrite contract preserved).
        store.put(id, b"changed body!!").unwrap();
        assert_eq!(store.get(id).unwrap(), b"changed body!!");
        assert_ne!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            old,
            "changed body must rewrite the file"
        );
    }

    #[test]
    fn budget_bounds_enforced() {
        let dir = tmp_dir("budget");
        let store = FileTextStore::open(&dir, 8).unwrap();
        store.put(ContentId(1), b"12345678").unwrap();
        assert!(matches!(
            store.put(ContentId(2), b"9"),
            Err(TextStoreError::Full { .. })
        ));
        store.delete(ContentId(1)).unwrap();
        store.put(ContentId(2), b"9").unwrap();
        store.put(ContentId(2), b"12345678").unwrap();
        assert_eq!(store.used_bytes(), 8, "replacement accounting is exact");
        // oversized single body cannot exceed the whole budget
        let fresh = FileTextStore::open(tmp_dir("budget2"), 4).unwrap();
        assert!(matches!(
            fresh.put(ContentId(3), b"12345"),
            Err(TextStoreError::Full { .. })
        ));
    }

    #[test]
    fn accounting_survives_restart() {
        let dir = tmp_dir("restart");
        {
            let store = FileTextStore::open(&dir, 4096).unwrap();
            store.put(ContentId(100), b"body-100").unwrap();
            store.put(ContentId(200), b"body-200-plus").unwrap();
        }
        // reopen recomputes from disk, tmp artifacts cleaned
        fs::write(
            dir.join("64")
                .join(format!("{:016x}.{}.tmp", 999, FILE_SUFFIX)),
            b"crash",
        )
        .unwrap();
        let store = FileTextStore::open(&dir, 4096).unwrap();
        assert_eq!(store.used_bytes(), 8 + 13);
        assert!(store.exists(ContentId(100)).unwrap());
        assert_eq!(store.get(ContentId(200)).unwrap(), b"body-200-plus");
        assert!(!store.exists(ContentId(999)).unwrap(), "tmp removed");
    }

    #[test]
    fn delete_missing_is_ok() {
        let store = FileTextStore::open(tmp_dir("delmiss"), 10).unwrap();
        store.delete(ContentId(4_242)).unwrap();
        assert_eq!(store.used_bytes(), 0);
    }

    #[test]
    fn concurrent_put_delete_keeps_usage_exact() {
        let dir = tmp_dir("concurrent-accounting");
        let store = FileTextStore::open(&dir, 64).unwrap();
        let id = ContentId(7);
        let payload = vec![b'x'; 8];

        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..250 {
                    store.put(id, &payload).unwrap();
                }
            });
            scope.spawn(|| {
                for _ in 0..250 {
                    store.delete(id).unwrap();
                }
            });
        });

        let actual = used_of_file(&store.path_of(id).1);
        assert_eq!(store.used_bytes(), actual);
        if store.exists(id).unwrap() {
            assert_eq!(store.get(id).unwrap(), payload);
        }
    }

    #[test]
    fn thousand_ids_shard_into_many_dirs() {
        let dir = tmp_dir("shards");
        let store = FileTextStore::open(&dir, 64 * 1024).unwrap();
        for (i, payload) in (0..300u64)
            .map(|i| (i, format!("payload-{i}")))
            .collect::<Vec<_>>()
        {
            store.put(ContentId(i), payload.as_bytes()).unwrap();
        }
        let expected: u64 = (0..300u64)
            .map(|i| format!("payload-{i}").len() as u64)
            .sum();
        assert_eq!(store.used_bytes(), expected);
        // spot-check across shard boundaries
        assert_eq!(store.get(ContentId(0)).unwrap(), b"payload-0");
        assert_eq!(store.get(ContentId(255)).unwrap(), b"payload-255");
        assert_eq!(store.get(ContentId(256)).unwrap(), b"payload-256");
    }

    #[test]
    fn get_existing_directory_source_maps_to_io_error() {
        let dir = tmp_dir("get-dir");
        let store = FileTextStore::open(&dir, 16).unwrap();
        let id = ContentId(5);
        let (_, file) = store.path_of(id);
        fs::create_dir_all(&file).unwrap();

        assert!(
            matches!(store.get(id), Err(TextStoreError::Other(_))),
            "a directory at the stored-body path must not be treated as a missing body"
        );
        assert_eq!(store.used_bytes(), 0);
    }

    #[test]
    fn delete_directory_source_surfaces_error_and_preserves_usage() {
        let dir = tmp_dir("delete-dir");
        let store = FileTextStore::open(&dir, 16).unwrap();
        let id = ContentId(6);
        let (_, file) = store.path_of(id);
        fs::create_dir_all(&file).unwrap();

        assert!(
            store.delete(id).is_err(),
            "delete must not silently ignore a non-file stored-path failure"
        );
        assert_eq!(store.used_bytes(), 0);
    }

    #[test]
    fn open_rejects_non_directory_path() {
        let dir = tmp_dir("open-file");
        let file = dir.join("not-a-store");
        fs::write(&file, b"body").unwrap();
        let Err(err) = FileTextStore::open(&file, 16) else {
            panic!("opening a regular file as a text-store directory must fail");
        };
        assert!(matches!(err, TextStoreError::Other(_)));
    }

    #[test]
    fn reopen_ignores_foreign_entries_and_cleans_tmp_files() {
        let dir = tmp_dir("foreign");
        let store = FileTextStore::open(&dir, 1024).unwrap();
        store.put(ContentId(100), b"body-100").unwrap();
        drop(store);

        fs::write(dir.join("stray.txt"), b"ignored-by-shard-scan").unwrap();
        fs::write(dir.join("64").join("notes.txt"), b"ignored-by-suffix").unwrap();
        fs::write(
            dir.join("64")
                .join(format!("{:016x}.{FILE_SUFFIX}.tmp", 999)),
            b"stale",
        )
        .unwrap();

        let reopened = FileTextStore::open(&dir, 1024).unwrap();
        assert_eq!(reopened.used_bytes(), 8);
        assert_eq!(reopened.get(ContentId(100)).unwrap(), b"body-100");
        assert!(!reopened.exists(ContentId(999)).unwrap());
        assert!(
            !dir.join("64")
                .join(format!("{:016x}.{FILE_SUFFIX}.tmp", 999))
                .exists()
        );
    }
}
