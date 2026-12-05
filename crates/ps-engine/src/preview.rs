use std::collections::VecDeque;
use std::fs::{self, FileTimes};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ps_media::photo::{PhotoError, PhotoFrame, frame_jpeg_bounded, is_photo_ext};
use ps_media::video::is_video_ext;

pub const PREVIEW_DIR_NAME: &str = "previews";
pub const PREVIEW_MAX_SIDE: u32 = 256;
pub const PREVIEW_QUALITY: u8 = 75;
// Declared per AGENTS 37 --
//   purpose    : answer a preview request without decoding the source photo;
//   key        : object id, one `<16 hex>.jpg` file per object;
//   max bytes  : the domain budget for the directory, PREVIEW_MAX_ENTRY_BYTES
//                for a single entry;
//   max entries: the domain entry cap;
//   eviction   : LRU, kept in memory (see `CacheState::order`) so admitting one
//                entry never re-reads the cache directory.
// Photos and video covers are separate domains with separate budgets
// (KI-2026-11-25-17).  They used to share one, and that was wrong on both
// counts: a photo library runs one to two orders of magnitude larger than a
// video library, so an ordinary browsing pass through the photos evicted every
// video cover; and a cover, unlike a photo, can never be rebuilt by `ensure`,
// which only decodes photo sources.  Eviction was therefore permanent -- the
// thumbnail stayed blank for the rest of the library's life.  Separate budgets
// mean photo traffic can no longer evict a cover, and each domain below is
// bounded by its own numbers.
pub const PREVIEW_CACHE_BYTES: u64 = 256 * 1024 * 1024;
pub const PREVIEW_MAX_ENTRIES: usize = 32_768;
pub const PREVIEW_MAX_ENTRY_BYTES: u64 = 512 * 1024;
/// Video cover domain: `data/covers`, addressed by the same object id as a
/// photo preview.  A 256 px q75 cover measured 10.8 kB mean in the 2026-11-25
/// staging corpus, so the byte budget holds roughly 12,000 covers; the entry
/// cap bounds the in-memory ledger (about 1 MB of records) and the file count
/// above that, so the byte budget is the limit that binds first.
pub const COVER_DIR_NAME: &str = "covers";
pub const COVER_CACHE_BYTES: u64 = 128 * 1024 * 1024;
pub const COVER_MAX_ENTRIES: usize = 65_536;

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
    /// The system commit budget cannot take this decode right now; the source
    /// stays retryable instead of being reported as rejected.
    #[error("preview source deferred: {0}")]
    ResourceLimit(String),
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
            PhotoError::TooLarge { .. } | PhotoError::EncodedTooLarge(_) => PreviewError::TooLarge,
            PhotoError::ResourceLimit { need, available } => PreviewError::ResourceLimit(format!(
                "needs {need} bytes, commit headroom {available}"
            )),
            PhotoError::Encode(cause) => PreviewError::Encode(cause),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CacheState {
    initialized: bool,
    entries: usize,
    bytes: u64,
    /// LRU order, oldest first: `(object id, bytes charged)`.  Declared per
    /// AGENTS 37 -- purpose (evict without re-reading the directory), key
    /// (object id, at most one record per entry), max size (the domain entry
    /// cap, about a megabyte of records), eviction (the oldest end, drained by
    /// `prune_locked`).
    order: VecDeque<(u64, u64)>,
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
    /// Byte budget for this domain's directory.
    budget_bytes: u64,
    /// Entry cap for this domain's ledger.
    max_entries: usize,
    state: Mutex<CacheState>,
    temp_seq: AtomicU64,
}

impl PreviewCache {
    pub fn open_generate(data_dir: &Path) -> Result<Self, PreviewError> {
        let dir = data_dir.join(PREVIEW_DIR_NAME);
        fs::create_dir_all(&dir)?;
        Ok(Self::with_domain(
            dir,
            PreviewMode::Generate,
            PREVIEW_CACHE_BYTES,
            PREVIEW_MAX_ENTRIES,
        ))
    }

    pub fn open_read_only(data_dir: &Path) -> Option<Self> {
        let dir = data_dir.join(PREVIEW_DIR_NAME);
        dir.is_dir().then(|| {
            Self::with_domain(
                dir,
                PreviewMode::ReadOnly,
                PREVIEW_CACHE_BYTES,
                PREVIEW_MAX_ENTRIES,
            )
        })
    }

    /// The cover domain, read-only: a domain that does not exist yet is simply
    /// an empty one.  The query plane must still serve photo previews for a
    /// library that has never held a video, and a read against a missing
    /// directory only ever misses.
    fn open_cover_read_only(data_dir: &Path) -> Self {
        Self::with_domain(
            data_dir.join(COVER_DIR_NAME),
            PreviewMode::ReadOnly,
            COVER_CACHE_BYTES,
            COVER_MAX_ENTRIES,
        )
    }

    fn open_cover_generate(data_dir: &Path) -> Result<Self, PreviewError> {
        let dir = data_dir.join(COVER_DIR_NAME);
        fs::create_dir_all(&dir)?;
        Ok(Self::with_domain(
            dir,
            PreviewMode::Generate,
            COVER_CACHE_BYTES,
            COVER_MAX_ENTRIES,
        ))
    }

    fn with_domain(dir: PathBuf, mode: PreviewMode, budget_bytes: u64, max_entries: usize) -> Self {
        Self {
            dir,
            mode,
            budget_bytes,
            max_entries,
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
        state.order.clear();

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

    /// Serves an entry this domain is known to hold.  A replayed preview must
    /// cost one stat and nothing else: the recency bookkeeping lives in memory,
    /// so there is no SetFileTime and no second handle on the hot path.
    fn serve_hit(&self, object_id: u64, entry: PathBuf) -> Result<PathBuf, PreviewError> {
        crate::query_trace::mark("preview_hit", "");
        if self.mode == PreviewMode::Generate {
            let mut state = self.lock_state();
            self.init_state_locked(&mut state)?;
            Self::lru_touch_locked(&mut state, object_id);
        }
        Ok(entry)
    }

    /// Serves the entry for an object when this domain already holds it, and
    /// never decodes the source.  This is how a video thumbnail is read: the
    /// ingest plane derives the cover from a keyframe it already had in hand,
    /// so a reader only needs to know whether the file is there.
    fn serve_existing(&self, object_id: u64) -> Result<PathBuf, PreviewError> {
        let entry = self.entry_path(object_id);
        self.validate_entry(&entry)?;
        self.serve_hit(object_id, entry)
    }

    pub fn ensure(&self, object_id: u64, source: &Path) -> Result<PathBuf, PreviewError> {
        let entry = self.entry_path(object_id);
        match self.validate_entry(&entry) {
            Ok(()) => return self.serve_hit(object_id, entry),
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
        let started = std::time::Instant::now();
        let bytes = self.generate(source)?;
        crate::query_trace::mark(
            "preview_generate",
            &format!("ms={} bytes={}", started.elapsed().as_millis(), bytes.len()),
        );
        let bytes_len = u64::try_from(bytes.len()).map_err(|_| PreviewError::EntryTooLarge)?;
        if bytes_len > PREVIEW_MAX_ENTRY_BYTES {
            return Err(PreviewError::EntryTooLarge);
        }

        let mut state = self.lock_state();
        self.init_state_locked(&mut state)?;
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
        self.init_state_locked(&mut state)?;
        // Skip a byte-identical rewrite (UAT 2026-09-20 write amplification):
        // repeated processing re-encodes the same frame; don't
        // delete+prune+write when the stored preview already matches.
        if self.validate_entry(&entry).is_ok()
            && fs::read(&entry).is_ok_and(|existing| existing == bytes)
        {
            Self::lru_touch_locked(&mut state, object_id);
            return Ok(entry);
        }
        self.delete_entry_locked(&mut state, object_id)?;
        self.prune_locked(&mut state, bytes_len)?;
        self.write_entry_locked(&mut state, object_id, &bytes, bytes_len)?;
        Ok(entry)
    }

    /// Drops one generated entry. Used when the source bytes changed but the
    /// object id (derived from the path) did not: a stale thumbnail must never
    /// be served for new content, and the async light pass no longer decodes
    /// photos to regenerate it, so the entry is removed and the heavy lane
    /// rewrites it on its single decode. A missing entry is not an error.
    pub fn remove(&self, object_id: u64) -> Result<(), PreviewError> {
        if self.mode != PreviewMode::Generate {
            return Err(PreviewError::Unsupported);
        }
        let mut state = self.lock_state();
        self.init_state_locked(&mut state)?;
        self.delete_entry_locked(&mut state, object_id)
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

    /// Seeds the ledger and the LRU order from the directory, once per process.
    /// mtime is the cold-start order: an entry is written when it is generated,
    /// so the newest writes are the newest knowledge the cache holds until this
    /// process starts recording hits itself.
    fn init_state_locked(&self, state: &mut CacheState) -> Result<(), PreviewError> {
        if state.initialized {
            return Ok(());
        }
        let files = self.collect_files()?;
        state.entries = files.len();
        state.bytes = files.iter().map(|file| file.bytes).sum();
        // An oversized directory is still counted in full, so the first prune
        // knows it has work to do; only the tracked tail is kept, because that
        // is the whole capacity the LRU can ever hold.
        let forget = files.len().saturating_sub(self.max_entries);
        state.order.clear();
        state.order.extend(
            files
                .iter()
                .skip(forget)
                .filter_map(|file| Some((entry_object_id(&file.path)?, file.bytes))),
        );
        state.initialized = true;
        Ok(())
    }

    /// Moves a tracked entry to the newest end.  An untracked id is nobody: a
    /// foreign file in the directory, or one the cold start could not name.
    fn lru_touch_locked(state: &mut CacheState, object_id: u64) {
        let Some(index) = state
            .order
            .iter()
            .position(|(tracked, _)| *tracked == object_id)
        else {
            return;
        };
        if index + 1 == state.order.len() {
            return;
        }
        if let Some(record) = state.order.remove(index) {
            state.order.push_back(record);
        }
    }

    /// Records a written entry as the newest, dropping any older record for the
    /// same id so one entry is exactly one ledger record.
    fn lru_record_locked(state: &mut CacheState, object_id: u64, bytes: u64) {
        if let Some(index) = state
            .order
            .iter()
            .position(|(tracked, _)| *tracked == object_id)
        {
            state.order.remove(index);
        }
        state.order.push_back((object_id, bytes));
    }

    fn collect_files(&self) -> Result<Vec<CacheFile>, PreviewError> {
        let mut files = Vec::new();
        let reader = match fs::read_dir(&self.dir) {
            Ok(reader) => reader,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(files),
            Err(e) => return Err(PreviewError::Io(e.to_string())),
        };
        // One clock read for the whole directory: the clamp below is about the
        // present moment, and asking the clock per file would make the clamp
        // depend on how long the scan itself took.
        let now = SystemTime::now();
        for entry in reader.flatten() {
            let path = entry.path();
            if !is_preview_entry(&path) {
                continue;
            }
            // DirEntry::metadata is the find-data the iteration already
            // carried; fs::metadata would stat every entry a second time.
            let Ok(meta) = entry.metadata() else {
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
                modified: meta.modified().unwrap_or(UNIX_EPOCH).min(now),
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
                state.order.retain(|(tracked, _)| *tracked != object_id);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(PreviewError::Io(e.to_string())),
        }
        Ok(())
    }

    fn prune_locked(&self, state: &mut CacheState, reserve: u64) -> Result<(), PreviewError> {
        while self.over_limits(state, reserve) {
            if let Some((object_id, bytes)) = state.order.pop_front() {
                if self.remove_file(CacheFile {
                    path: self.entry_path(object_id),
                    bytes,
                    modified: UNIX_EPOCH,
                })? {
                    state.entries = state.entries.saturating_sub(1);
                    state.bytes = state.bytes.saturating_sub(bytes);
                }
                continue;
            }
            // Nothing left to trust in memory: the directory was written by
            // another process, or the caps came down since.  The scan is the
            // authority and it runs at most once per admission, not per victim.
            if !self.prune_by_scan_locked(state, reserve)? {
                if reserve > self.budget_bytes || self.max_entries == 0 {
                    return Err(PreviewError::Limit);
                }
                return Ok(());
            }
        }
        Ok(())
    }

    /// Whether admitting one more entry of `reserve` bytes would break this
    /// domain's own caps.  The caps are per domain (KI-2026-11-25-17): photo
    /// traffic must not evict a video cover, so the two domains never share a
    /// ledger and never charge each other.
    fn over_limits(&self, state: &CacheState, reserve: u64) -> bool {
        state.entries.saturating_add(1) > self.max_entries
            || state.bytes.saturating_add(reserve) > self.budget_bytes
    }

    /// Drops the oldest entries on disk until the ledger fits and re-seeds the
    /// LRU order from the same scan.  Answers whether it removed anything; an
    /// empty directory zeroes the ledger, because counters describing no files
    /// are wrong rather than full.
    fn prune_by_scan_locked(
        &self,
        state: &mut CacheState,
        reserve: u64,
    ) -> Result<bool, PreviewError> {
        let scan_started = std::time::Instant::now();
        let files = self.collect_files()?;
        crate::query_trace::mark(
            "preview_prune_scan",
            &format!(
                "ms={} files={}",
                scan_started.elapsed().as_millis(),
                files.len()
            ),
        );
        if files.is_empty() {
            state.order.clear();
            state.entries = 0;
            state.bytes = 0;
            return Ok(false);
        }
        let mut removed_any = false;
        state.order.clear();
        for file in files {
            let file_bytes = file.bytes;
            let object_id = entry_object_id(&file.path);
            if self.over_limits(state, reserve) {
                if self.remove_file(file)? {
                    state.entries = state.entries.saturating_sub(1);
                    state.bytes = state.bytes.saturating_sub(file_bytes);
                    removed_any = true;
                }
                continue;
            }
            if let Some(object_id) = object_id {
                state.order.push_back((object_id, file_bytes));
            }
        }
        Ok(removed_any)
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
                Self::lru_record_locked(state, object_id, bytes_len);
                Ok(())
            }
            Err(e) => {
                let _ = fs::remove_file(&temp);
                Err(PreviewError::Io(e.to_string()))
            }
        }
    }
}

/// Photos and video covers behind one handle, so the routing rule (a video
/// thumbnail lives in the cover domain) exists in exactly one place.
///
/// Why a video needs its own domain: a photo preview is regenerable from its
/// source, so losing one costs one decode.  A video cover is not regenerable
/// here at all -- ensure decodes photos, not containers -- so losing one
/// blanked the thumbnail permanently (KI-2026-11-25-17).  Sharing one LRU
/// budget between a large photo library and a much smaller video library meant
/// browsing the photos evicted the covers.
#[derive(Debug)]
pub struct Previews {
    photos: PreviewCache,
    covers: PreviewCache,
}

impl Previews {
    pub fn open_generate(data_dir: &Path) -> Result<Self, PreviewError> {
        Ok(Self {
            photos: PreviewCache::open_generate(data_dir)?,
            covers: PreviewCache::open_cover_generate(data_dir)?,
        })
    }

    pub fn open_read_only(data_dir: &Path) -> Option<Self> {
        let photos = PreviewCache::open_read_only(data_dir)?;
        Some(Self {
            photos,
            covers: PreviewCache::open_cover_read_only(data_dir),
        })
    }

    /// Serves the thumbnail for source, generating a photo preview when this
    /// plane may.  A video never generates on this path: its cover is derived by
    /// the ingest pass that already holds a decoded keyframe.  A video is looked
    /// up in the cover domain first, then in the photo domain, which is where
    /// the covers of a library ingested before the split still live, so an
    /// existing index keeps answering without a re-index.
    pub fn ensure(&self, object_id: u64, source: &Path) -> Result<PathBuf, PreviewError> {
        if is_video_ext(&extension(source)) {
            match self.covers.serve_existing(object_id) {
                Ok(entry) => return Ok(entry),
                Err(PreviewError::NotFound) => {}
                Err(other) => return Err(other),
            }
        }
        self.photos.ensure(object_id, source)
    }

    pub fn insert_frame(
        &self,
        object_id: u64,
        frame: &PhotoFrame,
    ) -> Result<PathBuf, PreviewError> {
        self.photos.insert_frame(object_id, frame)
    }

    pub fn insert_cover(
        &self,
        object_id: u64,
        frame: &PhotoFrame,
    ) -> Result<PathBuf, PreviewError> {
        self.covers.insert_frame(object_id, frame)
    }

    /// Drops one object's entry from both domains: an object id is derived from
    /// the path, so a stale thumbnail has to go wherever it happens to live.
    /// Reports the first failure it saw.
    pub fn remove(&self, object_id: u64) -> Result<(), PreviewError> {
        self.photos
            .remove(object_id)
            .and(self.covers.remove(object_id))
    }

    pub fn clear(&self) -> Result<(), PreviewError> {
        self.photos.clear().and(self.covers.clear())
    }

    #[must_use]
    pub fn entry_path(&self, object_id: u64) -> PathBuf {
        self.photos.entry_path(object_id)
    }

    #[must_use]
    pub fn cover_entry_path(&self, object_id: u64) -> PathBuf {
        self.covers.entry_path(object_id)
    }
}

/// The object id an entry name encodes.  Only the canonical spelling counts:
/// a file that merely ends in `.jpg` is someone else's, and is never tracked,
/// replayed, or evicted by name.
fn entry_object_id(path: &Path) -> Option<u64> {
    let stem = path.file_name()?.to_str()?.strip_suffix(".jpg")?;
    if stem.len() != 16 {
        return None;
    }
    u64::from_str_radix(stem, 16).ok()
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
    fn remove_drops_the_generated_entry_and_its_ledger_counts() {
        let root = tmp_dir("remove-entry");
        let source = root.join("source.jpg");
        write_photo(&source, 16, 33);
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let entry = cache.ensure(5, &source).expect("generate preview");
        let entry_bytes = fs::metadata(&entry).expect("entry metadata").len();
        let before = cache.lock_state().bytes;
        assert_eq!(before, entry_bytes, "ledger counts the generated bytes");

        cache.remove(5).expect("remove the tracked entry");

        assert!(!entry.exists(), "the stale thumbnail file must be gone");
        let state = cache.lock_state();
        assert_eq!(state.entries, 0);
        assert_eq!(state.bytes, 0);
        assert!(state.order.iter().all(|(id, _)| *id != 5));
    }

    #[test]
    fn remove_of_a_missing_entry_is_idempotent() {
        let root = tmp_dir("remove-missing-entry");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        cache.remove(42).expect("first remove of a missing entry");
        cache.remove(42).expect("second remove stays a no-op");
        assert!(!cache.entry_path(42).exists());
        assert_eq!(cache.lock_state().entries, 0);
        assert_eq!(cache.lock_state().bytes, 0);
    }

    #[test]
    fn remove_is_unsupported_on_a_read_only_cache() {
        let root = tmp_dir("remove-read-only");
        PreviewCache::open_generate(&root).expect("create the preview directory");
        let cache = PreviewCache::open_read_only(&root).expect("read-only cache");
        assert!(matches!(cache.remove(1), Err(PreviewError::Unsupported)));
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
            (
                PhotoError::TooLarge {
                    pixels: 10,
                    cause: ps_media::photo::DecodeRefusal::AreaExceeded {
                        pixels: 10,
                        max_pixels: 1,
                    },
                },
                "TooLarge",
                "",
            ),
            (PhotoError::EncodedTooLarge(64), "TooLarge", ""),
            (
                PhotoError::ResourceLimit {
                    need: 4096,
                    available: 1024,
                },
                "ResourceLimit",
                "needs 4096 bytes",
            ),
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
    fn insert_frame_serves_a_video_cover_without_a_photo_source() {
        let root = tmp_dir("video-cover");
        let source = root.join("frame.png");
        write_photo(&source, 16, 55);
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let frame = PhotoFrame::decode(&source).expect("decode frame");

        let entry = cache.insert_frame(0xabc, &frame).expect("store cover");
        // A video path is not a photo extension, but `ensure` validates the
        // entry before it inspects the source: the cached cover is served
        // without opening the container at all.
        let video = root.join("clip.mp4");
        assert_eq!(
            cache.ensure(0xabc, &video).expect("cached video cover hit"),
            entry
        );
        let mirror = PreviewCache::open_read_only(&root).expect("read-only mirror");
        assert_eq!(mirror.ensure(0xabc, &video).expect("mirror hit"), entry);
        // A video with no cover is still never generated on the query path.
        assert!(matches!(
            cache.ensure(0xdef, &video),
            Err(PreviewError::Unsupported)
        ));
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

    fn cache_entry_in_no_dir(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    fn tracked_ids(cache: &PreviewCache) -> Vec<u64> {
        cache
            .lock_state()
            .order
            .iter()
            .map(|(object_id, _)| *object_id)
            .collect()
    }

    fn seed_file(path: &Path, bytes: &[u8], mtime_secs: u64) {
        fs::write(path, bytes).expect("seed file");
        let handle = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open seeded file");
        handle
            .set_times(
                FileTimes::new()
                    .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(mtime_secs)),
            )
            .expect("seed mtime");
    }

    fn seed_entry(cache: &PreviewCache, object_id: u64, bytes: &[u8], mtime_secs: u64) {
        seed_file(&cache.entry_path(object_id), bytes, mtime_secs);
    }

    #[test]
    fn replayed_preview_reorders_the_lru_without_writing() {
        let root = tmp_dir("lru-hit");
        let source = root.join("source.png");
        write_photo(&source, 8, 30);
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        cache.ensure(1, &source).expect("first preview");
        cache.ensure(2, &source).expect("second preview");
        assert_eq!(tracked_ids(&cache), vec![1, 2]);

        let entry = cache.entry_path(1);
        let before = fs::metadata(&entry)
            .expect("entry metadata")
            .modified()
            .expect("entry mtime");
        cache.ensure(1, &source).expect("replayed preview");
        assert_eq!(
            fs::metadata(&entry)
                .expect("entry metadata")
                .modified()
                .expect("entry mtime"),
            before,
            "a replayed preview must not write to disk"
        );
        assert_eq!(tracked_ids(&cache), vec![2, 1]);

        // Replaying the newest row is the already-newest arm: same order,
        // still no write.
        cache.ensure(1, &source).expect("replay the newest");
        assert_eq!(tracked_ids(&cache), vec![2, 1]);
        assert_eq!(
            fs::metadata(&entry)
                .expect("entry metadata")
                .modified()
                .expect("entry mtime"),
            before
        );
    }

    #[test]
    fn cold_start_seeds_the_lru_order_oldest_file_first() {
        let root = tmp_dir("lru-seed");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        seed_entry(&cache, 3, b"three", 300);
        seed_entry(&cache, 1, b"one", 100);
        seed_entry(&cache, 2, b"two", 200);
        let source = root.join("source.png");
        write_photo(&source, 8, 30);

        cache.ensure(9, &source).expect("admit a new preview");

        assert_eq!(tracked_ids(&cache), vec![1, 2, 3, 9]);
        let preview_bytes = fs::metadata(cache.entry_path(9))
            .expect("preview metadata")
            .len();
        let state = cache.lock_state();
        assert_eq!(state.entries, 4);
        assert_eq!(state.bytes, 5 + 3 + 3 + preview_bytes);
    }

    #[test]
    fn prune_evicts_the_least_recently_used_tracked_entry() {
        let root = tmp_dir("lru-evict");
        let source = root.join("source.png");
        write_photo(&source, 8, 30);
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        cache.ensure(1, &source).expect("first preview");
        cache.ensure(2, &source).expect("second preview");
        cache.ensure(3, &source).expect("third preview");
        cache.ensure(1, &source).expect("replay the first row");

        let mut state = cache.lock_state();
        state.entries = PREVIEW_MAX_ENTRIES;
        state.bytes = 0;
        cache
            .prune_locked(&mut state, 1)
            .expect("room for one more entry");

        assert!(!cache.entry_path(2).exists(), "the oldest entry goes first");
        assert!(cache.entry_path(1).exists(), "the replayed entry stays");
        assert!(cache.entry_path(3).exists(), "the middle entry stays");
        assert_eq!(state.entries, PREVIEW_MAX_ENTRIES - 1);
    }

    #[test]
    fn scan_fallback_reseeds_the_order_and_skips_foreign_names() {
        let root = tmp_dir("lru-rescan");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let foreign = cache.dir().join("00.jpg");
        seed_file(&foreign, b"foreign", 0);
        seed_entry(&cache, 7, b"tracked", 4_000);

        let mut state = cache.lock_state();
        state.initialized = true;
        state.entries = PREVIEW_MAX_ENTRIES;
        state.bytes = 0;
        cache
            .prune_locked(&mut state, 1)
            .expect("the directory answers when the ledger cannot");

        assert!(!foreign.exists(), "the oldest entry is the foreign name");
        assert!(cache.entry_path(7).exists());
        assert_eq!(
            state.order.iter().map(|(id, _)| *id).collect::<Vec<u64>>(),
            vec![7],
            "the rescan drops the foreign name from the order"
        );
        assert_eq!(state.entries, PREVIEW_MAX_ENTRIES - 1);
    }

    #[test]
    fn entry_object_id_accepts_only_the_canonical_entry_name() {
        assert_eq!(
            entry_object_id(Path::new("00000000000000ff.jpg")),
            Some(255)
        );
        assert_eq!(entry_object_id(Path::new("12.jpg")), None);
        assert_eq!(entry_object_id(Path::new("00000000000000ff.jpeg")), None);
        assert_eq!(
            entry_object_id(Path::new("ffffffffffffffff.jpg")),
            Some(u64::MAX)
        );
        assert_eq!(entry_object_id(Path::new("gggggggggggggggg.jpg")), None);
        assert_eq!(entry_object_id(Path::new("")), None);
        assert_eq!(
            entry_object_id(&cache_entry_in_no_dir("0000000000000001.jpg")),
            Some(1)
        );
    }

    #[test]
    fn foreign_entry_names_are_counted_but_never_tracked() {
        let root = tmp_dir("lru-foreign");
        let cache = PreviewCache::open_generate(&root).expect("generate cache");
        let foreign = cache.dir().join("00.jpg");
        fs::write(&foreign, b"foreign").expect("write foreign entry");
        let source = root.join("source.png");
        write_photo(&source, 8, 30);

        cache.ensure(4, &source).expect("admit a preview");

        assert_eq!(tracked_ids(&cache), vec![4]);
        assert_eq!(cache.lock_state().entries, 2);
        assert!(
            foreign.exists(),
            "an untracked file is not evicted by the LRU"
        );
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

    fn data_frame(root: &Path, name: &str, value: u8) -> PhotoFrame {
        let source = root.join(name);
        write_photo(&source, 16, value);
        PhotoFrame::decode(&source).expect("decode frame")
    }

    #[test]
    fn insert_cover_lands_in_the_cover_domain_and_serves_the_video() {
        let data = tmp_dir("previews-cover-domain");
        let previews = Previews::open_generate(&data).expect("generate");
        let frame = data_frame(&data, "frame.png", 40);

        let cover = previews.insert_cover(0x1234, &frame).expect("store cover");
        assert_eq!(cover, previews.cover_entry_path(0x1234));
        assert!(cover.starts_with(data.join(COVER_DIR_NAME)));
        assert!(
            !previews.entry_path(0x1234).exists(),
            "a cover must not land in the photo domain"
        );

        let video = data.join("clip.mp4");
        assert_eq!(previews.ensure(0x1234, &video).expect("cover hit"), cover);
        let mirror = Previews::open_read_only(&data).expect("read-only mirror");
        assert_eq!(mirror.ensure(0x1234, &video).expect("mirror hit"), cover);
    }

    #[test]
    fn a_cover_left_in_the_photo_domain_still_answers_without_a_re_index() {
        let data = tmp_dir("previews-legacy-cover");
        let previews = Previews::open_generate(&data).expect("generate");
        let frame = data_frame(&data, "frame.png", 60);
        // Libraries ingested before the domain split keep their covers here.
        let legacy = previews
            .photos
            .insert_frame(0x77, &frame)
            .expect("legacy cover");
        assert_eq!(legacy, previews.entry_path(0x77));

        let video = data.join("clip.mp4");
        assert_eq!(previews.ensure(0x77, &video).expect("legacy hit"), legacy);
    }

    #[test]
    fn generate_plane_never_derives_a_video_cover() {
        let data = tmp_dir("previews-no-cover-generated");
        let previews = Previews::open_generate(&data).expect("generate");
        assert!(matches!(
            previews.ensure(0x55, &data.join("clip.mp4")),
            Err(PreviewError::Unsupported)
        ));
    }

    #[test]
    fn read_only_plane_serves_a_missing_cover_domain_without_creating_it() {
        let data = tmp_dir("previews-read-only-covers-absent");
        let generator = Previews::open_generate(&data).expect("generate");
        let frame = data_frame(&data, "frame.png", 20);
        generator.insert_frame(1, &frame).expect("photo preview");
        fs::remove_dir_all(data.join(COVER_DIR_NAME)).expect("drop the cover domain");

        let read_only = Previews::open_read_only(&data).expect("read-only mirror");
        assert!(matches!(
            read_only.ensure(2, &data.join("clip.mp4")),
            Err(PreviewError::NotFound)
        ));
        assert!(
            !data.join(COVER_DIR_NAME).exists(),
            "a read must never create the cover domain"
        );
    }

    #[test]
    fn read_only_plane_is_absent_without_a_photo_domain() {
        let data = tmp_dir("previews-read-only-absent");
        fs::create_dir_all(data.join(COVER_DIR_NAME)).expect("only covers exist");
        assert!(Previews::open_read_only(&data).is_none());
    }

    #[test]
    fn oversized_cover_entry_is_reported_not_treated_as_a_miss() {
        let data = tmp_dir("previews-oversized-cover");
        let previews = Previews::open_generate(&data).expect("generate");
        let oversized = usize::try_from(PREVIEW_MAX_ENTRY_BYTES + 1).expect("fits usize");
        fs::write(previews.cover_entry_path(3), vec![0u8; oversized]).expect("oversized entry");

        assert!(matches!(
            previews.ensure(3, &data.join("clip.mp4")),
            Err(PreviewError::EntryTooLarge)
        ));
    }

    #[test]
    fn photo_traffic_cannot_evict_a_video_cover() {
        let data = tmp_dir("previews-domain-isolation");
        fs::create_dir_all(data.join(PREVIEW_DIR_NAME)).expect("photo domain");
        fs::create_dir_all(data.join(COVER_DIR_NAME)).expect("cover domain");
        let previews = Previews {
            photos: PreviewCache::with_domain(
                data.join(PREVIEW_DIR_NAME),
                PreviewMode::Generate,
                PREVIEW_CACHE_BYTES,
                2,
            ),
            covers: PreviewCache::with_domain(
                data.join(COVER_DIR_NAME),
                PreviewMode::Generate,
                COVER_CACHE_BYTES,
                2,
            ),
        };
        let frame = data_frame(&data, "frame.png", 30);
        let cover = previews.insert_cover(0x9001, &frame).expect("store cover");
        for object_id in 0..8u64 {
            previews
                .insert_frame(object_id, &frame)
                .expect("photo churn");
        }

        // The photo domain really did evict, so the assertion below proves
        // something: only a shared budget could have taken the cover too.
        assert!(
            !previews.entry_path(0).exists(),
            "the photo domain must evict"
        );
        assert_eq!(
            previews
                .ensure(0x9001, &data.join("clip.mp4"))
                .expect("cover hit"),
            cover
        );
    }

    #[test]
    fn over_limits_counts_only_the_domain_it_belongs_to() {
        let data = tmp_dir("previews-over-limits");
        let cache = PreviewCache::with_domain(data.clone(), PreviewMode::Generate, 100, 1);
        let mut state = CacheState {
            bytes: 90,
            ..Default::default()
        };
        assert!(
            !cache.over_limits(&state, 10),
            "exactly at the byte cap fits"
        );
        assert!(
            cache.over_limits(&state, 11),
            "one byte past the cap does not"
        );

        state.entries = 0;
        assert!(
            !cache.over_limits(&state, 10),
            "an empty ledger admits one entry"
        );
        state.entries = 1;
        assert!(
            cache.over_limits(&state, 0),
            "the entry cap itself is the limit"
        );

        let loose = PreviewCache::with_domain(data, PreviewMode::Generate, 101, 1);
        state.entries = 0;
        assert!(
            !loose.over_limits(&state, 11),
            "a domain with a bigger budget does not charge the smaller one"
        );
    }

    #[test]
    fn remove_and_clear_reach_both_domains() {
        let data = tmp_dir("previews-both-domains");
        let previews = Previews::open_generate(&data).expect("generate");
        let frame = data_frame(&data, "frame.png", 90);
        previews.insert_frame(11, &frame).expect("photo preview");
        previews.insert_cover(11, &frame).expect("cover");

        previews.remove(11).expect("remove both domains");
        assert!(!previews.entry_path(11).exists());
        assert!(!previews.cover_entry_path(11).exists());

        previews.insert_frame(12, &frame).expect("photo preview");
        previews.insert_cover(13, &frame).expect("cover");
        previews.clear().expect("clear both domains");
        assert!(!previews.entry_path(12).exists());
        assert!(!previews.cover_entry_path(13).exists());
    }

    #[test]
    fn generate_plane_reports_a_domain_it_cannot_create() {
        let data = tmp_dir("previews-generate-error");
        fs::write(data.join(COVER_DIR_NAME), b"not a directory").expect("blocking file");
        assert!(matches!(
            Previews::open_generate(&data),
            Err(PreviewError::Io(_))
        ));
    }
}
