//! Portable filesystem access (Batch 1A/1B, authority doc §12-§15).
//!
//! - `scan_tree`: streaming recursive enumeration, junction/symlink-safe,
//!   bounded by ScanLimits. On Windows a whole-volume "FSCTL_ENUM_USN_DATA"
//!   fast path runs when the scan root is a volume root; subfolders, UNC,
//!   non-NTFS volumes and denied volume access take the portable folder walk.
//! - `watcher`: normalized change events (doc §11); watchers are hints,
//!   reconciliation is the correctness path.

mod path;
#[cfg(windows)]
mod portable;
mod queue;
mod watcher;

pub use path::{WinPath, display_str, is_verbatim, lexical_normalize, strip_verbatim, to_verbatim};
pub use queue::{BoundedQueue, PushTimeout};
pub use watcher::{
    ChangeSource, InotifyLimits, WatchEvent, WatchEventKind, WatchMode, hidden_below_root,
    inotify_limits,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum FsError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("watcher error: {0}")]
    Watcher(#[from] notify::Error),
    #[error("usn journal invalidated (expected journal id {expected:#x}): full rescan required")]
    JournalInvalidated {
        /// The journal id the stale cursor still refers to.
        expected: u64,
    },
    #[error("root is not a directory: {0}")]
    NotADirectory(PathBuf),
}

pub type FsResult<T> = std::result::Result<T, FsError>;

/// One enumerated file. Identity: `path` is the physical identity (OsStr;
/// callers hash it for a stable ObjectId per §20.2 — never lossy strings).
#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub path: PathBuf,
    pub file_name: String,
    pub extension: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Resource bounds (doc §5: bounded everything).
#[derive(Debug, Clone)]
pub struct ScanLimits {
    pub max_files: u64,
    pub max_depth: u32,
    /// Hard ceiling on directories the walk may **enqueue** (already visited
    /// plus still pending). Directories never consume `max_files`, so without
    /// this cap a wide tree grows the explicit walk stack without bound
    /// (AGENTS 1/37: bounded queues). The stack therefore never holds more
    /// than `max_dirs` path tuples.
    pub max_dirs: u64,
    /// Index dot-prefixed (POSIX) and Windows-hidden files/directories.
    pub include_hidden: bool,
    /// Backend-owned excluded roots, constructed once per policy change.
    pub exclusions: Arc<Exclusions>,
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            max_files: 1_000_000,
            max_depth: 64,
            max_dirs: 1_000_000,
            include_hidden: false,
            exclusions: Arc::new(Exclusions::default()),
        }
    }
}

/// True when enqueueing one more directory would break the walk bound
/// `dirs_visited + pending <= max_dirs`. One place owns the arithmetic so the
/// POSIX and Windows walkers cannot drift apart.
#[must_use]
pub(crate) fn dir_budget_exhausted(dirs_visited: u64, pending: usize, max_dirs: u64) -> bool {
    let pending = u64::try_from(pending).unwrap_or(u64::MAX);
    dirs_visited.saturating_add(pending) >= max_dirs
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanSummary {
    pub files_visited: u64,
    pub dirs_visited: u64,
    /// True when the scan is **incomplete**: the `max_files` cap stopped
    /// feeding the visitor, a `max_depth` or `max_dirs` cap pruned a subtree,
    /// the visitor aborted, or an I/O failure made a subtree unreachable.
    /// Callers must never treat a truncated scan as full truth.
    pub truncated: bool,
    /// Directories or entries skipped because the OS refused access
    /// (Linux `EACCES`/`EPERM`, Windows `ERROR_ACCESS_DENIED`). The scan
    /// keeps going; callers surface this count to the user instead of
    /// silently dropping a subtree (DevNotes: PermissionDenied UX).
    pub permission_denied: u64,
    /// Entries skipped by policy rather than by an OS error: hidden / `dot`
    /// names, symlinks and reparse points (never followed), exclusion rules,
    /// and entries whose metadata raced away mid-scan. Counted per entry for
    /// files and directories alike; entries *inside* a skipped directory are
    /// never enumerated, so this remains a lower bound on resident entries.
    /// Callers use `files_visited + files_skipped` as the honest scan
    /// denominator (Settings "共 N 个文件" total).
    pub files_skipped: u64,
    /// Subset of `files_skipped` caused by an exclude rule. Kept separate so
    /// the status line can say "excluded" instead of blaming hidden files or
    /// permission errors for a deliberate policy prune.
    pub files_excluded: u64,
}

/// True when `err` is an OS-level access denial (not sharing violations /
/// transient states, which stay errors). Per DevNotes Windows mapping:
/// `os error 5` maps to PermissionDenied, `os error 32` must NOT.
pub fn is_permission_denied(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied
}

/// True when `err` carries a Windows network-unreachable signature: the
/// share or UNC name vanished (`ERROR_BAD_NETPATH` 53, `ERROR_BAD_NET_NAME`
/// 67), the network stack reported an unexpected loss (59, 64), or the
/// network itself is unreachable (1231). These MUST be treated as transient:
/// the remote media is not gone, only unreachable, so a reconcile pass must
/// never tombstone index rows on one of them. The set is intentionally narrow
/// and Windows-only: raw codes on POSIX denote unrelated errnos.
#[must_use]
pub fn is_unreachable_network_error(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(err.raw_os_error(), Some(53 | 59 | 64 | 67 | 1231))
    }
    #[cfg(not(windows))]
    {
        let _ = err;
        false
    }
}

/// True when `path`'s root component is remote: a UNC share
/// (`\\server\share`, `\\?\UNC\server\share`) or, on Windows, a
/// mapped drive whose volume type is `DRIVE_REMOTE`. Reconcile treats a
/// vanished root of such a source as a disconnect, never as deletion proof —
/// Windows maps a dropped share to `NotFound`, which would otherwise
/// tombstone the whole index in one pass.
#[must_use]
pub fn is_network_root(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        match path.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => true,
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => drive_is_remote(letter),
                _ => false,
            },
            _ => false,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(windows)]
fn drive_is_remote(letter: u8) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0u16];
    // SAFETY: `root` is a NUL-terminated UTF-16 buffer that outlives the
    // call, and `GetDriveTypeW` only reads it.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

/// Reconcile policy for a root-level scan failure. `true` means the failure
/// is transient (unreachable or denied root): the caller must mark the source
/// offline, back off, and defer every removal. `false` means the root is
/// genuinely gone — never the case for a network root — and the caller may
/// run the empty-scan confirmation window.
#[must_use]
pub fn root_scan_failure_is_transient(err: &FsError, root: &Path) -> bool {
    match err {
        FsError::Io(e) => {
            if is_unreachable_network_error(e) {
                return true;
            }
            // A missing root on a NETWORK source is a disconnect signature;
            // only a local root that is actually gone may confirm deletion.
            if e.kind() == std::io::ErrorKind::NotFound {
                return is_network_root(root);
            }
            // ACL denial on the root and every other I/O failure defer.
            true
        }
        FsError::NotADirectory(_) => is_network_root(root),
        FsError::JournalInvalidated { .. } | FsError::Watcher(_) => false,
    }
}

/// `WinBase.h` attributes that mark an **online-only cloud placeholder**
/// (OneDrive "Free up space", iCloud dataless files, Dropbox online-only):
/// the bytes are not resident on this machine, so opening the file makes the
/// storage provider download it. A background indexer must never trigger that
/// download — bounded I/O (AGENTS 1) and the user's data plan both say so —
/// hence every content lane skips these files. The values are inlined rather
/// than imported from `windows-sys` so the classifier stays platform-neutral
/// pure logic that unit-tests identically on every target.
pub(crate) const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
pub(crate) const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub(crate) const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// Union of the online-only flags tested by [`is_online_only_attributes`].
pub(crate) const ONLINE_ONLY_ATTRIBUTES: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

/// True when raw file attributes mark a file whose data lives only with the
/// cloud provider. Non-Windows platforms never set these bits, so the
/// classifier is total, cheap and meaningful on every target.
#[must_use]
pub fn is_online_only_attributes(attributes: u32) -> bool {
    attributes & ONLINE_ONLY_ATTRIBUTES != 0
}

/// Metadata projection of [`is_online_only_attributes`]. `symlink_metadata`
/// reports the recall flags without reading any file content, which makes
/// this the free pre-open gate in front of every content lane; it is always
/// false off Windows, where no placeholder concept exists.
#[must_use]
pub fn is_online_only_metadata(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        is_online_only_attributes(meta.file_attributes())
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}
/// Streaming sink for enumerated files; keeps memory bounded at 1M+ files.
pub trait ScanVisitor {
    /// Return false to abort the scan early (caller treats as truncation).
    fn visit(&mut self, file: &ScannedFile) -> bool;
}

mod cloud;
mod exclude;
mod usn_record;
pub use cloud::{
    CloudGuard, MAX_SYNC_ROOTS, ONEDRIVE_ENV_VARS, PROFILE_ONEDRIVE_FOLDER, sync_root_candidates,
};
pub use exclude::{Exclusions, MAX_RULES};
pub use usn_record::{UsnRecord, parse_usn_record};

#[cfg(windows)]
mod usn;

#[cfg(windows)]
pub use usn::{physical_file_identity, usn_debug};

// Pure journal logic (events, cursor codec) compiles on every OS; the
// Win32 calls are inside the `ffi` submodule gated on windows.
pub mod usn_journal;

// Journal-backed watcher bridge (1B-J): pure FRN→path core on every OS,
// Win32 table seeding + poll thread gated on windows.
pub mod journal_watch;

pub use journal_watch::{DirTable, journal_supported};

pub use usn_journal::{CursorError, JournalEvent, RenamePending, UsnCursor, derive_events};

/// Visits every file under `root` in bounded depth, junction/symlink-safe.
///
/// On Windows this dispatches to the MFT fast path (doc §12.1 "Fast Volume
/// Path") ONLY when `root` is a volume root — a whole-volume
/// `FSCTL_ENUM_USN_DATA` enumeration pays off only when the scan covers the
/// whole volume. Subfolders, non-NTFS volumes, missing volume privilege and
/// UNC paths all take the portable folder walk below. Once the fast path
/// has started feeding the visitor, failures surface as errors instead of
/// falling back (the visitor must never see a file twice).
pub fn scan_tree(
    root: &Path,
    limits: &ScanLimits,
    visitor: &mut dyn ScanVisitor,
) -> FsResult<ScanSummary> {
    // The MFT fast path is a whole-volume enumeration (doc §12.1 "Fast
    // Volume Path"): its two full-MFT passes only pay off when the scan
    // root IS the volume root. Subfolders take the Portable Folder Path
    // below — enumerating the whole volume to visit a small subtree would
    // be pathologically slow.
    #[cfg(windows)]
    {
        if usn::is_volume_root(root)
            && let Some(summary) = usn::try_fast_scan(root, limits, visitor)?
        {
            return Ok(summary);
        }
        // Portable Folder Path (doc §12.2): FindFirstFileExW + LARGE_FETCH,
        // verbatim long-path opens, single find-data read for metadata.
        portable::scan_walk(root, limits, visitor)
    }
    #[cfg(not(windows))]
    {
        scan_walk_read_dir(root, limits, visitor)
    }
}

/// Portable folder walk driven by `std::fs::read_dir` — the POSIX fallback,
/// kept byte-for-byte stable so Linux / macOS behavior never moves with
/// Windows changes. Windows dispatches to `portable::scan_walk` instead.
#[cfg(not(windows))]
fn scan_walk_read_dir(
    root: &Path,
    limits: &ScanLimits,
    visitor: &mut dyn ScanVisitor,
) -> FsResult<ScanSummary> {
    let meta = fs::metadata(root)?;
    if !meta.is_dir() {
        return Err(FsError::NotADirectory(root.to_path_buf()));
    }
    let mut summary = ScanSummary {
        files_visited: 0,
        dirs_visited: 0,
        truncated: false,
        permission_denied: 0,
        files_skipped: 0,
        files_excluded: 0,
    };
    if limits.exclusions.is_excluded(root) {
        summary.files_skipped += 1;
        summary.files_excluded += 1;
        return Ok(summary);
    }
    // Explicit stack: no unbounded recursion; depth capped by max_depth.
    let mut stack: Vec<(PathBuf, u32)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        summary.dirs_visited += 1;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // read-only mounts and denied ACLs must not kill the whole
            // scan: skip the subtree, count it, let the UI advise the user
            Err(err) if is_permission_denied(&err) => {
                summary.permission_denied += 1;
                continue;
            }
            // Non-denial open failure (transient I/O, sharing violation):
            // the subtree is unreachable but the walk keeps going; flag the
            // scan incomplete so callers never treat it as a full scan.
            Err(_) => {
                summary.files_skipped += 1;
                summary.truncated = true;
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                summary.files_skipped += 1;
                continue;
            };
            let Ok(file_type) = entry.file_type() else {
                summary.files_skipped += 1;
                continue;
            };
            let path = entry.path();
            if file_type.is_symlink() {
                summary.files_skipped += 1; // junctions/symlinks: never followed
                continue;
            }
            let file_name = file_name_lossy(&path);
            // AppleDouble sidecars are metadata, never content: hard-skip
            // even when the user opted hidden files in.
            if is_apple_double_path(&path) {
                summary.files_skipped += 1;
                continue;
            }
            // Hidden dirs AND files are skipped wholesale (privacy default);
            // event consumers apply the same rule so both stay consistent.
            let hidden =
                (file_name.starts_with('.') || hidden_attribute(&path)) && !limits.include_hidden;
            if hidden {
                summary.files_skipped += 1;
                continue;
            }
            if limits.exclusions.is_excluded(&entry.path) {
                summary.files_skipped += 1;
                summary.files_excluded += 1;
                continue;
            }
            if file_type.is_dir() {
                if depth >= limits.max_depth {
                    summary.truncated = true;
                    continue;
                }
                // Directory budget: a subtree is pruned rather than allowed
                // to grow the stack past max_dirs (root is always visited,
                // only pushes are gated -- same shape as the depth cap).
                if dir_budget_exhausted(summary.dirs_visited, stack.len(), limits.max_dirs) {
                    summary.truncated = true;
                    continue;
                }
                stack.push((path, depth + 1));
                continue;
            }
            if !file_type.is_file() {
                summary.files_skipped += 1;
                continue;
            }
            let file_meta = match entry.metadata() {
                Ok(meta) => meta,
                // access denied on the entry itself: counted, others stay
                // silent because they are transient races (unlinked mid-scan)
                Err(err) if is_permission_denied(&err) => {
                    summary.permission_denied += 1;
                    continue;
                }
                Err(_) => {
                    summary.files_skipped += 1;
                    continue;
                }
            };
            if summary.files_visited == limits.max_files {
                // cap reached: stop feeding the visitor; report truncation
                summary.truncated = true;
                return Ok(summary);
            }
            let file = ScannedFile {
                file_name,
                extension: extension_of(&path),
                size: file_meta.len(),
                modified: file_meta.modified().ok(),
                path,
            };
            summary.files_visited += 1;
            if !visitor.visit(&file) {
                summary.truncated = true;
                return Ok(summary);
            }
        }
    }
    Ok(summary)
}

/// Windows hidden-file attribute check. POSIX hidden semantics are the
/// dot-prefix rule checked by callers; the platform attribute lookup must
/// still be applied to files as well as directories.
pub(crate) fn hidden_attribute(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if let Ok(meta) = fs::symlink_metadata(path) {
            const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
            return (meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN) != 0;
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false // POSIX semantics come with the dot-prefix check
    }
}

/// macOS AppleDouble metadata sidecar (`._*`).
///
/// These files carry a resource fork / extended attributes for a sibling
/// file; they never carry user content of their own. They are skipped
/// unconditionally -- including when `include_hidden` opts ordinary dotfiles
/// in -- so a media directory copied from a Mac cannot flood the index with
/// empty `._movie.mkv` records. The check is a byte prefix so a non-UTF-8
/// POSIX name still matches.
#[must_use]
pub fn is_apple_double_name(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b"._")
}

/// [`is_apple_double_name`] over a full path's final component. A path with
/// no file name (a drive root, `..`) is never AppleDouble.
#[must_use]
pub fn is_apple_double_path(path: &Path) -> bool {
    path.file_name().is_some_and(is_apple_double_name)
}

/// Display projection only — identity stays on `path: PathBuf` (doc §34).
#[cfg(not(windows))]
fn file_name_lossy(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}
#[cfg(not(windows))]
fn extension_of(path: &Path) -> String {
    path.extension()
        .map_or_else(String::new, |ext| ext.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_only_attributes_flag_every_cloud_placeholder_bit() {
        assert!(is_online_only_attributes(FILE_ATTRIBUTE_OFFLINE));
        assert!(is_online_only_attributes(FILE_ATTRIBUTE_RECALL_ON_OPEN));
        assert!(is_online_only_attributes(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));
        assert!(is_online_only_attributes(
            ONLINE_ONLY_ATTRIBUTES | 0x10 // DIRECTORY alongside the flags
        ));
        assert!(is_online_only_attributes(
            0x80 | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS // NORMAL + recall
        ));
        assert!(!is_online_only_attributes(0));
        assert!(!is_online_only_attributes(
            0x10 | 0x2 | 0x80 // DIRECTORY | HIDDEN | NORMAL
        ));
        // Adjacent-but-different bits must not be mistaken for a placeholder.
        assert!(!is_online_only_attributes(0x0022_0800));
        assert!(!is_online_only_attributes(
            !ONLINE_ONLY_ATTRIBUTES // every bit except the placeholder flags
        ));
    }

    #[test]
    fn online_only_metadata_is_false_for_a_resident_file() {
        let dir = tmp_root("online-only-metadata");
        let file = dir.join("local.txt");
        fs::write(&file, b"resident bytes").expect("write");
        let meta = fs::symlink_metadata(&file).expect("metadata");
        assert!(!is_online_only_metadata(&meta));
    }

    fn collect(root: &Path) -> (ScanSummary, Vec<String>) {
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let summary = scan_tree(root, &ScanLimits::default(), &mut visitor).unwrap();
        (summary, visitor.files)
    }

    fn tmp_root(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-fs")
            .join(format!(
                "{name}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct Collector {
        files: Vec<String>,
        stop_after: Option<u64>,
        seen: u64,
    }

    impl ScanVisitor for Collector {
        fn visit(&mut self, file: &ScannedFile) -> bool {
            self.files.push(file.file_name.clone());
            self.seen += 1;
            self.stop_after.is_none_or(|cap| self.seen < cap)
        }
    }

    #[test]
    fn empty_root_visits_nothing() {
        let root = tmp_root("empty");
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let summary = scan_tree(&root, &ScanLimits::default(), &mut visitor).unwrap();
        assert_eq!(summary.files_visited, 0);
        assert!(!summary.truncated);
    }

    #[test]
    fn tree_with_unicode_and_depth() {
        let root = tmp_root("tree");
        fs::write(root.join("摩托车.txt"), b"x").unwrap();
        fs::write(root.join("emoji🎉.md"), b"x").unwrap();
        let deep = root.join("a").join("中文").join("deeper");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("data.bin"), b"data").unwrap();
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let summary = scan_tree(&root, &ScanLimits::default(), &mut visitor).unwrap();
        assert_eq!(summary.files_visited, 3);
        assert!(visitor.files.contains(&"摩托车.txt".to_string()));
        assert!(visitor.files.contains(&"data.bin".to_string()));
    }

    #[test]
    fn file_cap_truncates() {
        let root = tmp_root("cap");
        for i in 0..50u32 {
            fs::write(root.join(format!("f{i}.txt")), b"x").unwrap();
        }
        let limits = ScanLimits {
            max_files: 10,
            max_depth: 8,
            include_hidden: false,
            ..ScanLimits::default()
        };
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let summary = scan_tree(&root, &limits, &mut visitor).unwrap();
        assert!(summary.truncated);
        // cap hit on the 11th file: exactly 10 were fed to the visitor
        assert_eq!(summary.files_visited, 10);
        assert_eq!(visitor.seen, 10);
        assert_eq!(visitor.files.len(), 10);
    }

    #[test]
    fn scanner_prunes_excluded_subtrees() {
        let root = tmp_root("exclude");
        fs::create_dir_all(root.join("跳过")).unwrap();
        fs::write(root.join("跳过").join("secret.txt"), b"x").unwrap();
        fs::write(root.join("visible.txt"), b"x").unwrap();
        let limits = ScanLimits {
            exclusions: Arc::new(Exclusions::new(
                [root.join("跳过").display().to_string()],
                cfg!(windows),
            )),
            ..ScanLimits::default()
        };
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let summary = scan_tree(&root, &limits, &mut visitor).unwrap();
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.files_skipped, 1);
        assert_eq!(summary.files_excluded, 1);
        assert_eq!(visitor.files, vec!["visible.txt".to_string()]);
    }

    #[test]
    fn visitor_stop_aborts_early() {
        let root = tmp_root("stop");
        for i in 0..30u32 {
            fs::write(root.join(format!("s{i}.txt")), b"x").unwrap();
        }
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: Some(5),
            seen: 0,
        };
        let summary = scan_tree(&root, &ScanLimits::default(), &mut visitor).unwrap();
        assert!(summary.truncated);
        assert_eq!(summary.files_visited, 5);
        assert_eq!(visitor.seen, 5);
    }

    #[test]
    fn non_file_root_is_rejected() {
        let root = tmp_root("badroot");
        let file_path = root.join("plain.txt");
        fs::write(&file_path, b"x").unwrap();
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        assert!(matches!(
            scan_tree(&file_path, &ScanLimits::default(), &mut visitor),
            Err(FsError::NotADirectory(_))
        ));
    }

    #[test]
    fn scanner_skips_dot_hidden_files_and_directories() {
        let root = tmp_root("dot-hidden");
        fs::write(root.join("visible.txt"), b"x").unwrap();
        fs::write(root.join(".hidden.txt"), b"x").unwrap();
        fs::create_dir_all(root.join(".config")).unwrap();
        fs::write(root.join(".config").join("inside.txt"), b"x").unwrap();

        let (summary, files) = collect(&root);
        assert_eq!(summary.files_visited, 1);
        assert_eq!(files, vec!["visible.txt".to_owned()]);
    }

    #[test]
    fn scanner_hidden_policy_includes_hidden_files_and_directories() {
        let root = tmp_root("dot-hidden-included");
        fs::write(root.join("visible.txt"), b"x").unwrap();
        fs::write(root.join(".hidden.txt"), b"x").unwrap();
        fs::write(root.join("._movie.mkv"), b"x").unwrap();
        fs::create_dir_all(root.join(".config")).unwrap();
        fs::write(root.join(".config").join("inside.txt"), b"x").unwrap();

        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let summary = scan_tree(
            &root,
            &ScanLimits {
                include_hidden: true,
                ..ScanLimits::default()
            },
            &mut visitor,
        )
        .unwrap();
        assert_eq!(summary.files_visited, 3);
        assert!(visitor.files.contains(&".hidden.txt".to_owned()));
        assert!(visitor.files.contains(&"inside.txt".to_owned()));
        assert!(
            !visitor.files.iter().any(|name| name.starts_with("._")),
            "AppleDouble sidecars stay hidden even with include_hidden"
        );
    }

    #[cfg(windows)]
    #[test]
    fn scanner_skips_windows_hidden_attribute_files() {
        use std::process::Command;

        let root = tmp_root("windows-hidden");
        fs::write(root.join("visible.txt"), b"x").unwrap();
        let hidden = root.join("hidden.txt");
        fs::write(&hidden, b"x").unwrap();
        let ok = Command::new("attrib")
            .args(["+h", &hidden.to_string_lossy()])
            .status()
            .is_ok_and(|status| status.success());
        if !ok {
            eprintln!("skip: attrib is unavailable on this Windows host");
            return;
        }

        let (summary, files) = collect(&root);
        assert_eq!(summary.files_visited, 1);
        assert_eq!(files, vec!["visible.txt".to_owned()]);
    }

    #[test]
    fn scan_limits_default_is_bounded() {
        let limits = ScanLimits::default();
        assert_eq!(limits.max_files, 1_000_000);
        assert_eq!(limits.max_depth, 64);
        assert_eq!(limits.max_dirs, 1_000_000);
    }

    #[test]
    fn dir_budget_exhausted_covers_boundaries() {
        // Boundary-1 / boundary / boundary+1 on the enqueue budget.
        assert!(!dir_budget_exhausted(0, 0, 1));
        assert!(dir_budget_exhausted(1, 0, 1));
        assert!(dir_budget_exhausted(2, 0, 1));
        // Pending stack entries count: 1 visited + 1 pending == cap 2.
        assert!(!dir_budget_exhausted(1, 0, 2));
        assert!(!dir_budget_exhausted(0, 1, 2));
        assert!(dir_budget_exhausted(1, 1, 2));
        // Zero cap refuses every push (root itself is never a push).
        assert!(dir_budget_exhausted(0, 0, 0));
        // Saturating: a huge pending count must never wrap into "allowed".
        assert!(dir_budget_exhausted(u64::MAX, 16, u64::MAX));
        assert!(dir_budget_exhausted(u64::MAX - 1, usize::MAX, u64::MAX));
    }

    #[test]
    fn dir_cap_bounds_the_walk_at_boundary() {
        // root(+root.txt) with three subdirectories, one file each. The root
        // always consumes one budget unit; only child pushes are gated, so the
        // explicit stack can never exceed max_dirs pending paths.
        let root = tmp_root("dir-cap");
        for name in ["one", "two", "three"] {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join("leaf.txt"), b"x").unwrap();
        }
        fs::write(root.join("root.txt"), b"x").unwrap();
        for (max_dirs, dirs, truncated) in [(1, 1, true), (2, 2, true), (3, 3, true), (4, 4, false)]
        {
            let mut visitor = Collector {
                files: Vec::new(),
                stop_after: None,
                seen: 0,
            };
            let summary = scan_tree(
                &root,
                &ScanLimits {
                    max_files: 10,
                    max_depth: 8,
                    max_dirs,
                    include_hidden: false,
                    ..ScanLimits::default()
                },
                &mut visitor,
            )
            .unwrap();
            assert_eq!(
                (summary.dirs_visited, summary.truncated),
                (dirs, truncated),
                "max_dirs={max_dirs}"
            );
            // Every pruned subtree is reported as incomplete, never as truth.
            assert_eq!(summary.files_visited, dirs, "max_dirs={max_dirs}");
        }
    }

    #[test]
    fn permission_denied_detection_uses_error_kind() {
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert!(is_permission_denied(&denied));
        assert!(!is_permission_denied(&std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "missing"
        )));
    }

    #[cfg(windows)]
    #[test]
    fn windows_network_error_codes_are_transient() {
        for code in [53, 59, 64, 67, 1231] {
            assert!(
                is_unreachable_network_error(&std::io::Error::from_raw_os_error(code)),
                "code {code} is a network-unreachable signature"
            );
        }
        // Local absence/permission errors must never be classified as network.
        for code in [0, 2, 3, 5, 32] {
            assert!(
                !is_unreachable_network_error(&std::io::Error::from_raw_os_error(code)),
                "code {code} is not a network-unreachable signature"
            );
        }
        assert!(!is_unreachable_network_error(&std::io::Error::other(
            "no raw code"
        )));
    }

    #[cfg(not(windows))]
    #[test]
    fn network_error_codes_are_windows_only() {
        assert!(!is_unreachable_network_error(
            &std::io::Error::from_raw_os_error(53)
        ));
        assert!(!is_unreachable_network_error(
            &std::io::Error::from_raw_os_error(67)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn unc_and_verbatim_unc_roots_are_network() {
        assert!(is_network_root(Path::new(r"\\server\share\dir")));
        assert!(is_network_root(Path::new(r"\\?\UNC\server\share\dir")));
        assert!(!is_network_root(Path::new(r"relative\dir")));
    }

    #[test]
    fn root_scan_failure_policy_keeps_local_missing_root_as_gone() {
        let local = tmp_root("policy-local");
        // Raw 2 is ENOENT on POSIX and ERROR_FILE_NOT_FOUND on Windows.
        let missing = std::io::Error::from_raw_os_error(2);
        assert!(
            !root_scan_failure_is_transient(&FsError::Io(missing), &local),
            "a local root that vanished may confirm deletion after the window"
        );
        assert!(!root_scan_failure_is_transient(
            &FsError::NotADirectory(local.clone()),
            &local
        ));
        assert!(
            root_scan_failure_is_transient(
                &FsError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "denied"
                )),
                &local
            ),
            "an ACL-denied root is transient"
        );
    }

    #[cfg(windows)]
    #[test]
    fn network_root_failures_are_always_transient() {
        let remote = Path::new(r"\\server\share\dir");
        assert!(root_scan_failure_is_transient(
            &FsError::Io(std::io::Error::from_raw_os_error(53)),
            Path::new(r"C:\local")
        ));
        assert!(root_scan_failure_is_transient(
            &FsError::Io(std::io::Error::from_raw_os_error(2)),
            remote
        ));
        assert!(root_scan_failure_is_transient(
            &FsError::NotADirectory(remote.to_path_buf()),
            remote
        ));
        assert!(!root_scan_failure_is_transient(
            &FsError::Io(std::io::Error::from_raw_os_error(2)),
            Path::new(r"C:\local")
        ));
    }

    #[test]
    fn missing_root_returns_io_error() {
        let root = tmp_root("missing").join("never-created");
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        assert!(matches!(
            scan_tree(&root, &ScanLimits::default(), &mut visitor),
            Err(FsError::Io(_))
        ));
    }

    #[test]
    fn depth_cap_covers_boundary_minus_one_and_boundary() {
        let root = tmp_root("depth");
        fs::create_dir_all(root.join("one").join("two")).unwrap();
        fs::write(root.join("one").join("two").join("leaf.txt"), b"x").unwrap();

        for (max_depth, expected_files, expected_truncated) in
            [(0, 0, true), (1, 0, true), (2, 1, false)]
        {
            let mut visitor = Collector {
                files: Vec::new(),
                stop_after: None,
                seen: 0,
            };
            let summary = scan_tree(
                &root,
                &ScanLimits {
                    max_files: 10,
                    max_depth,
                    include_hidden: false,
                    ..ScanLimits::default()
                },
                &mut visitor,
            )
            .unwrap();
            assert_eq!(
                (summary.files_visited, summary.truncated),
                (expected_files, expected_truncated),
                "max_depth={max_depth}"
            );
        }
    }

    #[test]
    fn scanner_reports_file_metadata_and_extension_projection() {
        let root = tmp_root("metadata");
        fs::write(root.join("note.txt"), b"hello").unwrap();
        fs::write(root.join("archive"), b"archive").unwrap();
        let mut projections = Vec::new();
        struct Projector<'a>(&'a mut Vec<(String, String, u64)>);
        impl ScanVisitor for Projector<'_> {
            fn visit(&mut self, file: &ScannedFile) -> bool {
                self.0
                    .push((file.file_name.clone(), file.extension.clone(), file.size));
                true
            }
        }
        let summary = scan_tree(
            &root,
            &ScanLimits::default(),
            &mut Projector(&mut projections),
        )
        .unwrap();
        assert_eq!(summary.files_visited, 2);
        projections.sort();
        assert_eq!(
            projections,
            vec![
                ("archive".to_string(), String::new(), 7),
                ("note.txt".to_string(), "txt".to_string(), 5),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn scanner_does_not_follow_symlinks() {
        let root = tmp_root("symlink");
        let target = root.join("visible.txt");
        fs::write(&target, b"x").unwrap();
        let link = root.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let (summary, files) = collect(&root);
        assert_eq!(summary.files_visited, 1);
        assert_eq!(files, vec!["visible.txt".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn permission_denied_subtree_is_counted_without_killing_scan() {
        use std::os::unix::fs::PermissionsExt;

        let root = tmp_root("permission");
        fs::write(root.join("visible.txt"), b"x").unwrap();
        let locked = root.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("inside.txt"), b"x").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

        let scan_is_denied = fs::read_dir(&locked).is_err();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if !scan_is_denied {
            eprintln!("skip: this host can read mode-000 directories as current user");
            return;
        }

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let result = scan_tree(&root, &ScanLimits::default(), &mut visitor);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

        let summary = result.unwrap();
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.permission_denied, 1);
    }

    #[test]
    fn unicode_long_names_alive() {
        let root = tmp_root("names");
        // 200-char mixed name (Unicode + ASCII)
        let mut long_name = String::new();
        for i in 0..20 {
            long_name.push_str("长名_");
            long_name.push_str(&format!("part{i}"));
        }
        fs::write(root.join(&long_name), b"x").unwrap();
        let mut visitor = Collector {
            files: Vec::new(),
            stop_after: None,
            seen: 0,
        };
        let summary = scan_tree(&root, &ScanLimits::default(), &mut visitor).unwrap();
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0], long_name);
    }
}
