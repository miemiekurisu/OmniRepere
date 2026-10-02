use std::fs::{self, FileTimes};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ps_media::photo::{PhotoError, PhotoFrame, frame_jpeg_bounded, is_photo_ext};

pub const PREVIEW_DIR_NAME: &str = "previews";
pub const PREVIEW_MAX_SIDE: u32 = 256;
pub const PREVIEW_QUALITY: u8 = 75;
pub const PREVIEW_CACHE_BYTES: u64 = 64 * 1024 * 1024;
pub const PREVIEW_MAX_ENTRIES: usize = 4096;
pub const PREVIEW_MAX_ENTRY_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    Generate,
    ReadOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PreviewError {
    #[error("preview io error: {0}")]
    Io(String),
    #[error("preview source is not a supported photo")]
    Unsupported,
    #[error("preview source is too large")]
    TooLarge,
    #[error("preview entry exceeds its hard size limit")]
    EntryTooLarge,
    #[error("preview cache cannot admit the requested entry")]
    Limit,
    #[error("preview is not cached")]
    NotFound,
    #[error("preview encode failed: {0}")]
    Encode(String),
}

impl From<std::io::Error> for PreviewError {
    fn from(value: std::io::Error) -> Self {
        PreviewError::Io(value.to_string())
    }
}

impl From<PhotoError> for PreviewError {
    fn from(value: PhotoError) -> Self {
        match value {
            PhotoError::Io(e) => PreviewError::Io(e.to_string()),
            PhotoError::Unsupported => PreviewError::Unsupported,
            PhotoError::Skipped => PreviewError::Unsupported,
            PhotoError::TooLarge(_) => PreviewError::TooLarge,
            PhotoError::Encode(cause) => PreviewError::Encode(cause),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CacheState {
    initialized: bool,
    entries: usize,
    bytes: u64,
}

#[derive(Debug)]
struct CacheFile {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

#[derive(Debug)]
pub struct PreviewCache {
    dir: PathBuf,
    mode: PreviewMode,
    state: Mutex<CacheState>,
    temp_seq: AtomicU64,
}

impl PreviewCache {
    pub fn open_generate(data_dir: &Path) -> Result<Self, PreviewError> {
        let dir = data_dir.join(PREVIEW_DIR_NAME);
        fs::create_dir_all(&dir)?;
        Ok(Self::with_dir(dir, PreviewMode::Generate))
    }

    pub fn open_read_only(data_dir: &Path) -> Option<Self> {
        let dir = data_dir.join(PREVIEW_DIR_NAME);
        dir.is_dir()
            .then(|| Self::with_dir(dir, PreviewMode::ReadOnly))
    }

    fn with_dir(dir: PathBuf, mode: PreviewMode) -> Self {
        Self {
            dir,
            mode,
            state: Mutex::new(CacheState::default()),
            temp_seq: AtomicU64::new(1),
        }
    }

    #[must_use]
    pub const fn mode(&self) -> PreviewMode {
        self.mode
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Removes every generated preview entry. The cache is regenerable, so
    /// this only invalidates derived data and never touches source photos.
    pub fn clear(&self) -> Result<(), PreviewError> {
        if self.mode != PreviewMode::Generate {
            return Err(PreviewError::Unsupported);
        }

        let mut state = self.lock_state();
        let files = self.collect_files()?;
        state.initialized = true;
        state.entries = files.len();
        state.bytes = files.iter().try_fold(0u64, |total, file| {
            total.checked_add(file.bytes).ok_or(PreviewError::Limit)
        })?;

        for file in files {
            let file_bytes = file.bytes;
            self.remove_file(file)?;
            state.entries = state.entries.saturating_sub(1);
            state.bytes = state.bytes.saturating_sub(file_bytes);
        }
        Ok(())
    }

    #[must_use]
    pub fn entry_path(&self, object_id: u64) -> PathBuf {
        self.dir.join(format!("{object_id:016x}.jpg"))
    }

    pub fn ensure(&self, object_id: u64, source: &Path) -> Result<PathBuf, PreviewError> {
        let entry = self.entry_path(object_id);
        match self.validate_entry(&entry) {
            Ok(()) => {
                self.touch(&entry);
                return Ok(entry);
            }
            Err(PreviewError::NotFound | PreviewError::EntryTooLarge)
                if self.mode == PreviewMode::Generate => {}
            Err(PreviewError::NotFound) => return Err(PreviewError::NotFound),
            Err(other) => return Err(other),
        }

        if self.mode == PreviewMode::ReadOnly {
            return Err(PreviewError::NotFound);
        }
        if !is_photo_ext(&extension(source)) {
            return Err(PreviewError::Unsupported);
        }
        match fs::metadata(source) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(PreviewError::Unsupported),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(PreviewError::NotFound);
            }
            Err(e) => return Err(PreviewError::Io(e.to_string())),
        }
        let bytes = self.generate(source)?;
        let bytes_len = u64::try_from(bytes.len()).map_err(|_| PreviewError::EntryTooLarge)?;
        if bytes_len > PREVIEW_MAX_ENTRY_BYTES {
            return Err(PreviewError::EntryTooLarge);
        }

        let mut state = self.lock_state();
        if !state.initialized {
            let (entries, cache_bytes) = self.scan_totals()?;
            state.initialized = true;
            state.entries = entries;
            state.bytes = cache_bytes;
        }
        self.delete_entry_locked(&mut state, object_id)?;
        self.prune_locked(&mut state, bytes_len)?;
        self.write_entry_locked(&mut state, object_id, &bytes, bytes_len)?;
        Ok(entry)
    }

    fn generate(&self, source: &Path) -> Result<Vec<u8>, PreviewError> {
        let frame = PhotoFrame::decode(source)?;
        let bytes = frame_jpeg_bounded(&frame, PREVIEW_MAX_SIDE, PREVIEW_QUALITY)?;
        if bytes.is_empty() {
            return Err(PreviewError::Encode("empty thumbnail payload".into()));
        }
        Ok(bytes)
    }

    pub fn insert_frame(
        &self,
        object_id: u64,
        frame: &PhotoFrame,
    ) -> Result<PathBuf, PreviewError> {
        if self.mode != PreviewMode::Generate {
            return Err(PreviewError::Unsupported);
        }
        let bytes = frame_jpeg_bounded(frame, PREVIEW_MAX_SIDE, PREVIEW_QUALITY)?;
        let bytes_len = u64::try_from(bytes.len()).map_err(|_| PreviewError::EntryTooLarge)?;
        if bytes_len > PREVIEW_MAX_ENTRY_BYTES {
            return Err(PreviewError::EntryTooLarge);
        }
        let entry = self.entry_path(object_id);
        let mut state = self.lock_state();
        if !state.initialized {
            let (entries, cache_bytes) = self.scan_totals()?;
            state.initialized = true;
            state.entries = entries;
            state.bytes = cache_bytes;
        }
        // Skip a byte-identical rewrite (UAT 2026-09-20 write amplification):
        // repeated processing re-encodes the same frame; don't
        // delete+prune+write when the stored preview already matches.
        if self.validate_entry(&entry).is_ok()
            && fs::read(&entry).is_ok_and(|existing| existing == bytes)
        {
            drop(state);
            self.touch(&entry);
            return Ok(entry);
        }
        self.delete_entry_locked(&mut state, object_id)?;
        self.prune_locked(&mut state, bytes_len)?;
        self.write_entry_locked(&mut state, object_id, &bytes, bytes_len)?;
        Ok(entry)
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, CacheState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn validate_entry(&self, entry: &Path) -> Result<(), PreviewError> {
        match fs::metadata(entry) {
            Ok(meta) if meta.is_file() && meta.len() <= PREVIEW_MAX_ENTRY_BYTES => Ok(()),
            Ok(meta) if meta.is_file() => Err(PreviewError::EntryTooLarge),
            Ok(_) => Err(PreviewError::NotFound),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(PreviewError::NotFound),
            Err(e) => Err(PreviewError::Io(e.to_string())),
        }
    }

    fn touch(&self, entry: &Path) {
        if self.mode != PreviewMode::Generate {
            return;
        }
        // Windows requires FILE_WRITE_ATTRIBUTES (a write-mode handle) for
        // SetFileTime; a read-open handle fails os error 5 and must not
        // silently degrade LRU ordering.
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(entry) {
            let _ = file.set_times(FileTimes::new().set_modified(SystemTime::now()));
        }
    }

    fn scan_totals(&self) -> Result<(usize, u64), PreviewError> {
        let files = self.collect_files()?;
        let entries = files.len();
        let bytes = files.iter().map(|file| file.bytes).sum();
        Ok((entries, bytes))
    }

    fn collect_files(&self) -> Result<Vec<CacheFile>, PreviewError> {
        let mut files = Vec::new();
        let reader = match fs::read_dir(&self.dir) {
            Ok(reader) => reader,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(files),
            Err(e) => return Err(PreviewError::Io(e.to_string())),
        };
        for entry in reader.flatten() {
            let path = entry.path();
            if !is_preview_entry(&path) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if meta.len() > PREVIEW_MAX_ENTRY_BYTES {
                let _ = fs::remove_file(&path);
                continue;
            }
            files.push(CacheFile {
                bytes: meta.len(),
                modified: meta.modified().unwrap_or(UNIX_EPOCH).min(SystemTime::now()),
                path,
            });
        }
        files.sort_by_key(|file| file.modified);
        Ok(files)
    }

    fn delete_entry_locked(
        &self,
        state: &mut CacheState,
        object_id: u64,
    ) -> Result<(), PreviewError> {
        let path = self.entry_path(object_id);
        match fs::metadata(&path) {
            Ok(meta) => {
                let bytes = if meta.is_file() { meta.len() } else { 0 };
                fs::remove_file(&path)?;
                state.entries = state.entries.saturating_sub(1);
                state.bytes = state.bytes.saturating_sub(bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(PreviewError::Io(e.to_string())),
        }
        Ok(())
    }

    fn prune_locked(&self, state: &mut CacheState, reserve: u64) -> Result<(), PreviewError> {
        while state.entries.saturating_add(1) > PREVIEW_MAX_ENTRIES
            || state.bytes.saturating_add(reserve) > PREVIEW_CACHE_BYTES
        {
            let files = self.collect_files()?;
            if files.is_empty() {
                state.entries = 0;
                state.bytes = 0;
                if reserve > PREVIEW_CACHE_BYTES || PREVIEW_MAX_ENTRIES == 0 {
                    return Err(PreviewError::Limit);
                }
                return Ok(());
            }
            let mut removed_any = false;
            for file in files {
                let file_bytes = file.bytes;
                if self.remove_file(file)? {
                    state.entries = state.entries.saturating_sub(1);
                    state.bytes = state.bytes.saturating_sub(file_bytes);
                    removed_any = true;
                }
                if state.entries.saturating_add(1) <= PREVIEW_MAX_ENTRIES
                    && state.bytes.saturating_add(reserve) <= PREVIEW_CACHE_BYTES
                {
                    break;
                }
            }
            if !removed_any {
                return Err(PreviewError::Limit);
            }
        }
        Ok(())
    }

    fn remove_file(&self, file: CacheFile) -> Result<bool, PreviewError> {
        if file.path.parent().is_none_or(|parent| parent != self.dir) {
            return Ok(false);
        }
        match fs::remove_file(&file.path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(PreviewError::Io(e.to_string())),
        }
    }

    fn write_entry_locked(
        &self,
        state: &mut CacheState,
        object_id: u64,
        bytes: &[u8],
        bytes_len: u64,
    ) -> Result<(), PreviewError> {
        let seq = self.temp_seq.fetch_add(1, Ordering::Relaxed);
        let temp = self
            .dir
            .join(format!(".preview-{object_id:016x}-{seq:016x}.tmp"));
        match fs::write(&temp, bytes).and_then(|()| {
            // Write-mode handle: SetFileTime needs FILE_WRITE_ATTRIBUTES,
            // a read-open handle is os error 5 on Windows.
            let file = std::fs::OpenOptions::new().write(true).open(&temp)?;
            file.set_times(FileTimes::new().set_modified(SystemTime::now()))?;
            drop(file);
            fs::rename(&temp, self.entry_path(object_id))
        }) {
            Ok(()) => {
                state.entries = state.entries.saturating_add(1);
                state.bytes = state.bytes.saturating_add(bytes_len);
                Ok(())
            }
            Err(e) => {
                let _ = fs::remove_file(&temp);
                Err(PreviewError::Io(e.to_string()))
            }
        }
    }
}

fn is_preview_entry(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.ends_with(".jpg") && !name.starts_with('.')
}

fn extension(path: &Path) -> String {
    path.extension().map_or_else(String::new, |ext| {
        ext.to_string_lossy().to_ascii_lowercase()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-engine/preview")
            .join(name)
            .join(std::process::id().to_string());
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir).expect("tmp dir");
        dir
    }

    fn write_photo(path: &Path, side: u32, value: u8) {
        fs::write(path, ps_media::photo::test_photo_jpeg_bytes(side, value)).expect("save jpeg");
    }

    #[test]
    fn generate_then_read_only_hit_does_not_redecode() {
        let root = tmp_dir("hit");
        let source = root.join("source.png");
        write_photo(&source, 16, 20);
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let path = cache.ensure(0x1234, &source).expect("generate preview");
        assert!(path.exists());
        let entry = cache.entry_path(0x1234);
        let before = fs::metadata(&entry)
            .expect("entry metadata")
            .modified()
            .unwrap();

        let read_only = PreviewCache::open_read_only(&root).expect("read-only cache");
        let hit = read_only.ensure(0x1234, &source).expect("read-only hit");
        assert_eq!(hit, entry);
        assert_eq!(
            fs::metadata(&entry)
                .expect("entry metadata")
                .modified()
                .unwrap(),
            before,
            "read-only cache must not update LRU mtime"
        );
    }

    #[test]
    fn read_only_miss_is_not_found_and_never_creates_dir() {
        let root = tmp_dir("read-only-miss");
        let source = root.join("missing-source.png");
        write_photo(&source, 8, 20);
        assert!(!root.join(PREVIEW_DIR_NAME).exists());
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        assert!(!cache.entry_path(99).exists());

        let read_only = PreviewCache::open_read_only(&root).expect("empty read-only cache");
        assert!(matches!(
            read_only.ensure(99, &source),
            Err(PreviewError::NotFound)
        ));
        assert!(!cache.entry_path(99).exists());
    }

    #[test]
    fn generate_missing_source_is_not_found() {
        let root = tmp_dir("missing");
        let missing = root.join("missing.jpg");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        assert!(matches!(
            cache.ensure(11, &missing),
            Err(PreviewError::NotFound)
        ));
    }

    #[test]
    fn invalid_extension_is_rejected_without_cache_entry() {
        let root = tmp_dir("bad-ext");
        let source = root.join("source.txt");
        fs::write(&source, b"not a photo").expect("write text");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        assert!(matches!(
            cache.ensure(7, &source),
            Err(PreviewError::Unsupported)
        ));
        assert!(!cache.entry_path(7).exists());
    }

    #[test]
    fn corrupt_entry_is_not_admitted_as_hit() {
        let root = tmp_dir("corrupt");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let source = root.join("source.png");
        write_photo(&source, 16, 120);
        let entry = cache.entry_path(8);
        fs::write(
            &entry,
            vec![0u8; usize::try_from(PREVIEW_MAX_ENTRY_BYTES + 1).unwrap()],
        )
        .expect("oversize entry");
        let generated = cache.ensure(8, &source).expect("replace corrupt entry");
        assert_eq!(generated, entry);
        assert!(fs::metadata(&entry).expect("entry metadata").len() <= PREVIEW_MAX_ENTRY_BYTES);
    }

    #[test]
    fn prune_respects_entry_limit_and_removes_oldest_entries() {
        let root = tmp_dir("prune");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let source = root.join("source.png");
        write_photo(&source, 16, 20);
        let first = cache.ensure(1, &source).expect("first preview");
        std::thread::sleep(std::time::Duration::from_millis(5));
        let second = cache.ensure(2, &source).expect("second preview");
        assert!(first.exists());
        assert!(second.exists());
        let entries = fs::read_dir(cache.dir())
            .expect("cache dir")
            .flatten()
            .filter(|entry| is_preview_entry(&entry.path()))
            .count();
        assert_eq!(entries, 2);
    }

    #[test]
    fn preview_cache_mode_and_entry_path_are_stable() {
        let root = tmp_dir("mode");
        fs::create_dir_all(root.join(PREVIEW_DIR_NAME)).unwrap();
        let read_only = PreviewCache::open_read_only(&root).expect("read-only cache");
        assert_eq!(read_only.mode(), PreviewMode::ReadOnly);
        assert_eq!(
            read_only.entry_path(0x2a),
            root.join(PREVIEW_DIR_NAME).join("000000000000002a.jpg")
        );
    }

    #[test]
    fn error_conversions_preserve_preview_error_kinds() {
        let io = PreviewError::from(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
        assert!(matches!(io, PreviewError::Io(message) if message.contains("missing")));

        let mapped = [
            (PhotoError::Io(std::io::Error::other("disk")), "Io", "disk"),
            (PhotoError::Unsupported, "Unsupported", ""),
            (PhotoError::Skipped, "Unsupported", ""),
            (PhotoError::TooLarge(10), "TooLarge", ""),
            (PhotoError::Encode("bad jpeg".into()), "Encode", "bad jpeg"),
        ];
        for (photo, kind, needle) in mapped {
            let preview = PreviewError::from(photo);
            let rendered = format!("{preview:?}");
            assert!(rendered.starts_with(kind), "unexpected mapping: {rendered}");
            assert!(
                needle.is_empty() || rendered.contains(needle),
                "expected {needle} in {rendered}"
            );
        }
    }

    #[test]
    fn generate_rejects_directory_source() {
        let root = tmp_dir("directory-source");
        let source = root.join("photo.png");
        fs::create_dir(&source).unwrap();
        let cache = PreviewCache::open_generate(&root).expect("generate cache");

        assert!(matches!(
            cache.ensure(1, &source),
            Err(PreviewError::Unsupported)
        ));
    }

    #[test]
    fn read_only_rejects_insert_frame_without_replacing_cache() {
        let root = tmp_dir("read-only-insert");
        let source = root.join("source.png");
        write_photo(&source, 8, 20);
        let generator = PreviewCache::open_generate(&root).expect("generate cache");
        generator.ensure(1, &source).expect("seed");
        let frame = PhotoFrame::decode(&source).expect("decode frame");
        let cache = PreviewCache::open_read_only(&root).expect("read-only cache");

        assert!(matches!(
            cache.insert_frame(99, &frame),
            Err(PreviewError::Unsupported)
        ));
        assert!(!cache.entry_path(99).exists());
    }

    #[test]
    fn insert_frame_identical_is_transparent_and_change_rewrites() {
        let root = tmp_dir("insert-frame-skip");
        let source = root.join("source.png");
        write_photo(&source, 16, 40);
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let frame = PhotoFrame::decode(&source).expect("decode frame");
        let count = |cache: &PreviewCache| {
            fs::read_dir(cache.dir())
                .expect("cache dir")
                .flatten()
                .filter(|entry| is_preview_entry(&entry.path()))
                .count()
        };

        let entry = cache.insert_frame(7, &frame).expect("first insert");
        let first_bytes = fs::read(&entry).expect("read preview");
        assert_eq!(count(&cache), 1);

        // Re-inserting the SAME frame takes the byte-identical skip branch: the
        // preview stays byte-for-byte and no duplicate entry is created.
        let again = cache.insert_frame(7, &frame).expect("identical re-insert");
        assert_eq!(again, entry);
        assert_eq!(fs::read(&entry).expect("read preview"), first_bytes);
        assert_eq!(count(&cache), 1);

        // A different frame for the same id takes the rewrite branch.
        let other = root.join("other.png");
        write_photo(&other, 16, 200);
        let other_frame = PhotoFrame::decode(&other).expect("decode other frame");
        let updated = cache
            .insert_frame(7, &other_frame)
            .expect("changed re-insert");
        assert_eq!(updated, entry);
        assert_ne!(fs::read(&entry).expect("read preview"), first_bytes);
        assert_eq!(count(&cache), 1);
    }

    #[test]
    fn clear_removes_generated_entries_and_ignores_foreign_files() {
        let root = tmp_dir("clear");
        let source = root.join("source.png");
        write_photo(&source, 16, 10);
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        cache.ensure(1, &source).expect("first preview");
        cache.ensure(2, &source).expect("second preview");
        let foreign = cache.dir().join("foreign.txt");
        fs::write(&foreign, b"keep").expect("write foreign file");

        cache.clear().expect("clear generated preview cache");

        assert!(!cache.entry_path(1).exists());
        assert!(!cache.entry_path(2).exists());
        assert!(foreign.exists());
        let state = cache.lock_state();
        assert!(state.initialized);
        assert_eq!(state.entries, 0);
        assert_eq!(state.bytes, 0);
    }

    #[test]
    fn read_only_cache_cannot_be_cleared() {
        let root = tmp_dir("clear-read-only");
        let source = root.join("source.png");
        write_photo(&source, 16, 10);
        let generator = PreviewCache::open_generate(&root).expect("generate cache");
        generator.ensure(3, &source).expect("preview");
        let cache = PreviewCache::open_read_only(&root).expect("read-only cache");

        assert!(matches!(cache.clear(), Err(PreviewError::Unsupported)));
        assert!(cache.entry_path(3).exists());
    }

    #[test]
    fn directory_entry_is_treated_as_cache_miss() {
        let root = tmp_dir("directory-entry");
        fs::create_dir_all(root.join(PREVIEW_DIR_NAME)).unwrap();
        fs::create_dir(root.join(PREVIEW_DIR_NAME).join("000000000000007b.jpg")).unwrap();
        let cache = PreviewCache::open_read_only(&root).expect("read-only cache");

        assert!(matches!(
            cache.validate_entry(&cache.entry_path(123)),
            Err(PreviewError::NotFound)
        ));
    }

    #[test]
    fn scan_totals_prunes_oversize_entries_on_first_admission() {
        let root = tmp_dir("oversize-scan");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let source = root.join("source.png");
        write_photo(&source, 16, 30);
        let stale = cache.dir().join("000000000000ffff.jpg");
        fs::write(
            &stale,
            vec![0u8; usize::try_from(PREVIEW_MAX_ENTRY_BYTES + 1).unwrap()],
        )
        .expect("write stale entry");

        let fresh = cache.ensure(1, &source).expect("admit fresh preview");

        assert!(fresh.exists());
        assert!(!stale.exists());
    }

    #[test]
    fn direct_prune_covers_empty_and_reserve_boundaries() {
        let root = tmp_dir("prune-direct");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let mut state = cache.lock_state();
        state.initialized = true;
        state.entries = PREVIEW_MAX_ENTRIES + 1;
        state.bytes = 0;
        cache
            .prune_locked(&mut state, PREVIEW_CACHE_BYTES)
            .expect("empty cache can be cleared for reserve");
        assert_eq!(state.entries, 0);
        assert_eq!(state.bytes, 0);

        state.entries = PREVIEW_MAX_ENTRIES;
        assert!(matches!(
            cache.prune_locked(&mut state, PREVIEW_CACHE_BYTES + 1),
            Err(PreviewError::Limit)
        ));
    }

    #[test]
    fn direct_prune_removes_oldest_entry_to_make_room() {
        let root = tmp_dir("prune-oldest");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let source = root.join("source.png");
        write_photo(&source, 8, 30);
        let old = cache.entry_path(1);
        let new = cache.entry_path(2);
        fs::write(&old, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        let handle = fs::OpenOptions::new().write(true).open(&old).unwrap();
        handle
            .set_times(FileTimes::new().set_modified(SystemTime::UNIX_EPOCH))
            .expect("make entry oldest");
        let old_bytes = fs::metadata(&old).unwrap().len();

        let mut state = cache.lock_state();
        state.initialized = true;
        state.entries = PREVIEW_MAX_ENTRIES;
        state.bytes = old_bytes + fs::metadata(&new).unwrap().len();
        cache
            .prune_locked(&mut state, 1)
            .expect("make room before reaching entry cap");

        assert!(!old.exists());
        assert!(new.exists());
        assert_eq!(state.entries, PREVIEW_MAX_ENTRIES - 1);
        assert_eq!(state.bytes, fs::metadata(&new).unwrap().len());
    }

    #[test]
    fn remove_file_only_touches_entries_inside_cache_dir() {
        let root = tmp_dir("remove-outside");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let outside = root.join("outside.jpg");
        fs::write(&outside, b"keep").unwrap();
        let file = CacheFile {
            path: outside.clone(),
            bytes: 4,
            modified: SystemTime::UNIX_EPOCH,
        };

        assert!(!cache.remove_file(file).expect("outside file is skipped"));
        assert!(outside.exists());
    }

    #[test]
    fn delete_entry_reports_io_error_instead_of_silently_ignoring_directory() {
        let root = tmp_dir("delete-directory");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        fs::create_dir(cache.entry_path(5)).unwrap();
        let mut state = cache.lock_state();

        assert!(matches!(
            cache.delete_entry_locked(&mut state, 5),
            Err(PreviewError::Io(_))
        ));
    }
}
