//! Windows portable folder walk (authority doc §12.2 "Portable Folder Path").
//!
//! The NTFS fast volume path handles whole-volume roots. Everything else —
//! subfolders, non-NTFS volumes, UNC shares, missing volume privilege —
//! is enumerated here with `FindFirstFileExW` + `FIND_FIRST_EX_LARGE_FETCH`
//! (the large directory-query buffer Windows supplies for big folders,
//! §12.2), opening every directory through the verbatim `\\?\` form
//! (long path, doc §74) so deep >MAX_PATH trees and UNC shares stay
//! enumerable. All per-entry metadata (attributes, size, mtime) comes out
//! of the single `WIN32_FIND_DATAW` read — no second open per entry
//! ("one read → fan-out features").
//!
//! STORAGE FORM: `ScannedFile.path` stays the user-facing, verbatim-free
//! spelling the rest of the engine keeps (doc §34); the `\\?\` prefix is
//! purely an FFI-boundary concern applied on the way in and stripped on the
//! way out. Re-prefixing happens once per directory, not once per entry.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::iter::once;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME, GetLastError,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW,
    FindNextFileW, WIN32_FIND_DATAW,
};

use crate::path::{strip_verbatim, to_verbatim};
use crate::{FsError, FsResult, ScanLimits, ScanSummary, ScanVisitor};

/// The OS facts one enumerated child carries. Classified here from the
/// single find-data read; identity policy stays with the caller.
#[derive(Debug, Clone)]
struct PortableEntry {
    /// User-facing (verbatim-free) absolute child path.
    path: PathBuf,
    is_dir: bool,
    is_symlink: bool,
    hidden: bool,
    size: u64,
    modified: Option<SystemTime>,
}

/// Recursive portable walk, depth- and file-count-bounded (doc §12.2).
/// Mirror of the POSIX `scan_walk_read_dir` in `lib.rs`; each side is
/// exercised by real-filesystem tests on its own OS.
pub(crate) fn scan_walk(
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
        let mut search = match Search::open(&dir) {
            Ok(Some(search)) => search,
            Ok(None) => continue, // empty directory: nothing to visit
            Err(err) if crate::is_permission_denied(&err) => {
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
        loop {
            let next = match search.next_entry() {
                Ok(opt) => opt,
                // Access denied on an entry mid-iteration: counted, subtree
                // skipped, scan keeps going (matches the POSIX side).
                Err(err) if crate::is_permission_denied(&err) => {
                    summary.permission_denied += 1;
                    None
                }
                // Non-denial error mid-iteration: stop this directory, keep
                // the rest of the scan, flag the scan incomplete.
                Err(_) => {
                    summary.files_skipped += 1;
                    summary.truncated = true;
                    None
                }
            };
            let Some(entry) = next else { break };
            if entry.is_symlink {
                summary.files_skipped += 1; // junctions/symlinks: never followed
                continue;
            }
            let file_name = display_name(&entry.path);
            // AppleDouble sidecars are metadata, never content: hard-skip
            // even when the user opted hidden files in.
            if crate::is_apple_double_path(&entry.path) {
                summary.files_skipped += 1;
                continue;
            }
            // Hidden dirs AND files are skipped wholesale (privacy default);
            // event consumers apply the same rule so both stay consistent.
            let hidden = entry.hidden || file_name.starts_with('.');
            let hidden = hidden && !limits.include_hidden;
            if hidden {
                summary.files_skipped += 1;
                continue;
            }
            if limits.exclusions.is_excluded(&entry.path) {
                summary.files_skipped += 1;
                summary.files_excluded += 1;
                continue;
            }
            if entry.is_dir {
                if depth >= limits.max_depth {
                    summary.truncated = true;
                    continue;
                }
                // Directory budget, mirroring the POSIX walker: the stack can
                // never exceed max_dirs pending path tuples.
                if crate::dir_budget_exhausted(summary.dirs_visited, stack.len(), limits.max_dirs) {
                    summary.truncated = true;
                    continue;
                }
                stack.push((entry.path, depth + 1));
                continue;
            }
            if summary.files_visited == limits.max_files {
                // cap reached: stop feeding the visitor; report truncation
                summary.truncated = true;
                return Ok(summary);
            }
            let extension = entry
                .path
                .extension()
                .map_or_else(String::new, |ext| ext.to_string_lossy().into_owned());
            let file = crate::ScannedFile {
                path: entry.path,
                file_name,
                extension,
                size: entry.size,
                modified: entry.modified,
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

/// Lossy display projection — identity stays on the `PathBuf` (doc §34).
fn display_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// One live `FindFirstFileExW` search over a directory. The handle is
/// closed on drop so errors mid-iteration never leak the handle; the
/// dirspec stays alive because `FindNextFileW` may touch it on some
/// filesystems, and keeping it costs nothing.
struct Search {
    handle: HANDLE,
    data: WIN32_FIND_DATAW,
    parent: PathBuf, // verbatim namespace parent (child builder)
    first: bool,
    finished: bool,
    _spec: Vec<u16>,
}

impl Search {
    /// Start enumerating `dir`. `Ok(None)` means the directory is empty.
    fn open(dir: &Path) -> io::Result<Option<Search>> {
        let parent = to_verbatim(dir);
        let mut spec: Vec<u16> = parent
            .join("*")
            .as_os_str()
            .encode_wide()
            .chain(once(0))
            .collect();
        let mut data = WIN32_FIND_DATAW::default();
        let mut handle = find_first(&spec, &mut data);
        if handle == INVALID_HANDLE_VALUE {
            let err = last_error();
            if err == ERROR_INVALID_PARAMETER {
                // FIND_FIRST_EX_LARGE_FETCH (and FindExInfoBasic) is
                // unsupported on some legacy volumes/redirectors: retry
                // with the plain flags (§12.2 fallback).
                handle = find_first_plain(&spec, &mut data);
                if handle == INVALID_HANDLE_VALUE {
                    // A large-fetch retry can also hit an empty directory:
                    // a plain call reports ERROR_FILE_NOT_FOUND too.
                    let err = last_error();
                    if err == ERROR_FILE_NOT_FOUND {
                        return Ok(None);
                    }
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
            } else if err == ERROR_FILE_NOT_FOUND {
                return Ok(None); // nothing in this directory
            } else {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        }
        spec.pop(); // drop only the NUL: keep the dirspec text alive
        Ok(Some(Search {
            handle,
            data,
            parent,
            first: true,
            finished: false,
            _spec: spec,
        }))
    }

    /// Next child entry; `Ok(None)` when the directory is exhausted.
    fn next_entry(&mut self) -> io::Result<Option<PortableEntry>> {
        // Find* enumerations yield `.` / `..` as ordinary records (their
        // presence depends on the namespace/FS — the verbatim `\\?\` form
        // includes them on NTFS). Those are not real children: skip them
        // inside this loop so `Ok(None)` means the directory is exhausted.
        loop {
            if !self.first {
                if self.finished {
                    return Ok(None);
                }
                let ok =
                    // SAFETY: handle is a live search handle from
                    // FindFirstFileExW stored in this struct; data points
                    // at a live WIN32_FIND_DATAW the API refills first.
                    unsafe { FindNextFileW(self.handle, &mut self.data) };
                if ok == 0 {
                    let err = last_error();
                    if err == ERROR_NO_MORE_FILES {
                        self.finished = true;
                        return Ok(None);
                    }
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
            } else {
                self.first = false;
            }
            if let Some(entry) = entry_from_data(&self.parent, &self.data) {
                return Ok(Some(entry));
            }
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE {
            // SAFETY: handle is a live search handle owned by this struct;
            // ignoring the BOOL is the documented contract (nothing is
            // leaked either way).
            unsafe {
                FindClose(self.handle);
            }
        }
    }
}

fn find_first(spec: &[u16], data: &mut WIN32_FIND_DATAW) -> HANDLE {
    // SAFETY: spec is a NUL-terminated wide dirspec; data is a live,
    // correctly-sized WIN32_FIND_DATAW the API fills; FindExInfoBasic +
    // FindExSearchNameMatch is a valid level/op pair; the filter pointer is
    // only read for the (unused) FindExSearchLimitToDirectories op.
    unsafe {
        FindFirstFileExW(
            spec.as_ptr(),
            FindExInfoBasic,
            (data as *mut WIN32_FIND_DATAW).cast::<core::ffi::c_void>(),
            FindExSearchNameMatch,
            core::ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    }
}

fn find_first_plain(spec: &[u16], data: &mut WIN32_FIND_DATAW) -> HANDLE {
    // SAFETY: identical preconditions to `find_first`; the only difference
    // is that no additional-found flags are requested.
    unsafe {
        FindFirstFileExW(
            spec.as_ptr(),
            FindExInfoBasic,
            (data as *mut WIN32_FIND_DATAW).cast::<core::ffi::c_void>(),
            FindExSearchNameMatch,
            core::ptr::null(),
            0,
        )
    }
}

fn last_error() -> windows_sys::Win32::Foundation::WIN32_ERROR {
    // SAFETY: GetLastError has no preconditions and no pointer arguments.
    unsafe { GetLastError() }
}

/// Maps one find-data record into a [`PortableEntry`], skipping `.`/`..`
/// (which are always the first two records of a Find* enumeration) and
/// online-only cloud placeholders: their bytes are not resident here, and the
/// content lanes would make the cloud provider download them. Placeholder
/// *directories* still become entries — a cloud folder's directory record is
/// local, and pruning it would hide a whole subtree instead of one file.
fn entry_from_data(parent: &Path, data: &WIN32_FIND_DATAW) -> Option<PortableEntry> {
    let name = wide_name(&data.cFileName)?;
    let attrs = data.dwFileAttributes;
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 && crate::is_online_only_attributes(attrs) {
        return None;
    }
    // Child path built in the verbatim namespace, then stripped: the
    // OS-call form is long-path safe, the stored form stays user-facing.
    let path = strip_verbatim(&parent.join(name.as_os_str()));
    Some(PortableEntry {
        path,
        is_dir: (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0,
        is_symlink: (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0,
        hidden: (attrs & FILE_ATTRIBUTE_HIDDEN) != 0,
        size: (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
        modified: filetime_to_system(data.ftLastWriteTime),
    })
}
/// NUL-terminated UTF-16 component name; `.`/`..` are the traversal
/// records the enumeration always yields and are never real children.
fn wide_name(units: &[u16]) -> Option<OsString> {
    let len = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    let name = OsString::from_wide(&units[..len]);
    if name == "." || name == ".." {
        return None;
    }
    Some(name)
}

/// 100ns-tick `FILETIME` (since 1601-01-01 UTC) to `SystemTime`; zero
/// (filesystems reporting no timestamp) and pre-epoch values yield `None`.
fn filetime_to_system(ft: FILETIME) -> Option<SystemTime> {
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    if ticks == 0 {
        return None;
    }
    let since_1601_secs = ticks / 10_000_000;
    let subsec_hundreds = ticks % 10_000_000;
    // Seconds between 1601-01-01 and the Unix epoch.
    let unix_secs = since_1601_secs.checked_sub(11_644_473_600)?;
    // subsec_hundreds < 10_000_000 ⇒ nanos = subsec*100 < 1_000_000_000.
    let nanos = (subsec_hundreds * 100) as u32;
    Some(UNIX_EPOCH + Duration::new(unix_secs, nanos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn tmp_root(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-fs-portable")
            .join(format!(
                "{name}-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Default)]
    struct Collector {
        files: Vec<String>,
        paths: Vec<PathBuf>,
    }

    impl ScanVisitor for Collector {
        fn visit(&mut self, file: &crate::ScannedFile) -> bool {
            self.files.push(file.file_name.clone());
            self.paths.push(file.path.clone());
            true
        }
    }

    fn collect(root: &Path) -> (ScanSummary, Collector) {
        let mut collector = Collector::default();
        let summary = scan_walk(root, &ScanLimits::default(), &mut collector).unwrap();
        (summary, collector)
    }

    fn find_data(name: &str, attrs: u32, high: u32, low: u32) -> WIN32_FIND_DATAW {
        let mut data = WIN32_FIND_DATAW::default();
        let mut wide: Vec<u16> = name.encode_utf16().collect();
        wide.push(0);
        data.cFileName[..wide.len()].copy_from_slice(&wide);
        data.dwFileAttributes = attrs;
        data.nFileSizeHigh = high;
        data.nFileSizeLow = low;
        data
    }

    fn filetime(low: u32, high: u32) -> FILETIME {
        FILETIME {
            dwLowDateTime: low,
            dwHighDateTime: high,
        }
    }

    #[test]
    fn entry_from_data_maps_file_projection_and_size() {
        let parent = Path::new("C:\\docs");
        let data = find_data("report.txt", 0, 1, 0x8000);
        let entry = entry_from_data(parent, &data).expect("file entry");
        assert!(!entry.is_dir);
        assert!(!entry.is_symlink);
        assert!(!entry.hidden);
        assert_eq!(entry.size, (1u64 << 32) | 0x8000);
        assert_eq!(entry.path, strip_verbatim(&parent.join("report.txt")));
        assert!(!entry.path.to_string_lossy().starts_with(r"\\?\"));
    }

    #[test]
    fn entry_from_data_classifies_dir_hidden_reparse() {
        let parent = Path::new(r"\\?\C:\docs");
        let dir = entry_from_data(parent, &find_data("sub", FILE_ATTRIBUTE_DIRECTORY, 0, 0))
            .expect("dir");
        assert!(dir.is_dir && !dir.is_symlink && !dir.hidden);
        let hidden = entry_from_data(parent, &find_data(".secret", FILE_ATTRIBUTE_HIDDEN, 0, 0))
            .expect("hidden");
        assert!(hidden.hidden && !hidden.is_dir);
        let reparse = entry_from_data(
            parent,
            &find_data("link", FILE_ATTRIBUTE_REPARSE_POINT, 0, 0),
        )
        .expect("reparse");
        assert!(reparse.is_symlink);
    }

    #[test]
    fn entry_from_data_skips_online_only_cloud_placeholder() {
        let parent = Path::new("C:\\Users\\me\\Cloud\\Pictures");
        for attrs in [
            crate::FILE_ATTRIBUTE_OFFLINE,
            crate::FILE_ATTRIBUTE_RECALL_ON_OPEN,
            crate::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            crate::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_HIDDEN,
        ] {
            assert!(
                entry_from_data(parent, &find_data("cloud.jpg", attrs, 0, 0)).is_none(),
                "online-only attribute {attrs:#x} must keep the file unindexed"
            );
        }
        // A placeholder directory keeps its local record: pruning it would
        // hide an entire subtree instead of one non-resident file.
        let dir = find_data(
            "clouddir",
            FILE_ATTRIBUTE_DIRECTORY | crate::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            0,
            0,
        );
        assert!(entry_from_data(parent, &dir).is_some());
    }
    #[test]
    fn entry_from_data_skips_dot_and_dotdot() {
        let parent = Path::new("C:\\");
        assert!(entry_from_data(parent, &find_data(".", 0, 0, 0)).is_none());
        assert!(entry_from_data(parent, &find_data("..", 0, 0, 0)).is_none());
        assert!(
            entry_from_data(
                parent,
                &find_data("real.txt", FILE_ATTRIBUTE_DIRECTORY, 0, 0)
            )
            .is_some()
        );
    }

    #[cfg(windows)]
    #[test]
    fn portable_walk_hidden_policy_includes_hidden_file() {
        use std::process::Command;

        let root = tmp_root("windows-hidden-included");
        let visible = root.join("visible.txt");
        let hidden = root.join("hidden.txt");
        let sidecar = root.join("._movie.mkv");
        fs::write(&visible, b"x").unwrap();
        fs::write(&hidden, b"x").unwrap();
        fs::write(&sidecar, b"x").unwrap();
        let hidden_ok = Command::new("attrib")
            .args(["+h", &hidden.to_string_lossy()])
            .status()
            .is_ok_and(|status| status.success());
        if !hidden_ok {
            eprintln!("skip: attrib is unavailable on this Windows host");
            return;
        }

        let mut collector = Collector::default();
        let summary = scan_walk(
            &root,
            &ScanLimits {
                include_hidden: true,
                ..ScanLimits::default()
            },
            &mut collector,
        )
        .unwrap();
        assert_eq!(summary.files_visited, 2);
        assert!(
            collector
                .files
                .iter()
                .any(|path| path.ends_with("hidden.txt"))
        );
        assert!(
            !collector
                .files
                .iter()
                .any(|path| path.ends_with("._movie.mkv")),
            "AppleDouble sidecars stay hidden even with include_hidden"
        );
    }

    #[test]
    fn wide_name_stops_at_nul_and_handles_full_buffer() {
        assert_eq!(
            wide_name(&[b'a' as u16, b'.' as u16, b't' as u16, 0, 9]),
            Some("a.t".into())
        );
        assert_eq!(wide_name(&[b'x' as u16, b'y' as u16]), Some("xy".into()));
        assert_eq!(wide_name(&[]), Some("".into()));
        assert_eq!(wide_name(&[b'.' as u16, 0]), None);
        assert_eq!(wide_name(&[b'.' as u16, b'.' as u16, 0]), None);
    }

    /// 1601-01-01 00:00:00 UTC, the FILETIME epoch.
    const EPOCH_1601_SECS: u64 = 11_644_473_600;

    #[test]
    fn filetime_zero_means_no_timestamp() {
        assert!(filetime_to_system(filetime(0, 0)).is_none());
    }

    #[test]
    fn filetime_unix_epoch_converts_exactly() {
        // 1970-01-01: exactly EPOCH_1601_SECS seconds of 10ms... 100ns ticks.
        let ticks = EPOCH_1601_SECS * 10_000_000;
        let got = filetime_to_system(filetime(ticks as u32, (ticks >> 32) as u32)).unwrap();
        assert_eq!(got, UNIX_EPOCH);
    }

    #[test]
    fn filetime_before_unix_epoch_yields_none() {
        let ticks = (EPOCH_1601_SECS - 1) * 10_000_000;
        assert!(filetime_to_system(filetime(ticks as u32, (ticks >> 32) as u32)).is_none());
    }

    #[test]
    fn filetime_carries_subsecond_nanoseconds() {
        // 1970-01-01 + 0.25s = epoch + 2_500_000 hundred-ns ticks.
        let ticks = EPOCH_1601_SECS * 10_000_000 + 2_500_000;
        let got = filetime_to_system(filetime(ticks as u32, (ticks >> 32) as u32)).unwrap();
        let since = got.duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(since.as_secs(), 0);
        assert_eq!(since.subsec_nanos(), 250_000_000);
    }

    #[test]
    fn real_tree_matches_expected_projection() {
        let root = tmp_root("tree");
        fs::write(root.join("摩托车.txt"), b"x").unwrap();
        fs::write(root.join(".hidden.txt"), b"x").unwrap();
        fs::create_dir_all(root.join("a").join("中文")).unwrap();
        fs::write(root.join("a").join("中文").join("data.bin"), b"data").unwrap();
        fs::write(root.join("a").join("emoji🎉.log"), b"x").unwrap();

        let (summary, collector) = collect(&root);
        assert_eq!(summary.files_visited, 3);
        assert_eq!(summary.dirs_visited, 3);
        assert!(!summary.truncated);
        assert_eq!(collector.files.len(), 3);
        assert!(collector.files.contains(&"摩托车.txt".to_string()));
        assert!(collector.files.contains(&"data.bin".to_string()));
        assert!(collector.files.contains(&"emoji🎉.log".to_string()));
        // Storage paths are verbatim-free and match the real tree.
        for path in &collector.paths {
            assert!(!path.to_string_lossy().starts_with(r"\\?\"));
            // tmp_root embeds `..\..` parent hops; compare canonical forms.
            let root_canon = root.canonicalize().unwrap();
            let path_canon = path.canonicalize().unwrap();
            assert!(
                path_canon.starts_with(&root_canon),
                "{} not under {}",
                path.display(),
                root.display()
            );
        }
        // (§74). NTFS caps a single component at 255 units, so length comes
        // from nesting depth — never a single over-long name.
        let base = tmp_root("longpath");
        let mut deep = base.clone();
        for level in 0..10 {
            deep.push(format!("level{level}_{}", "x".repeat(30)));
        }
        fs::create_dir_all(&deep).unwrap();
        assert!(
            deep.to_string_lossy().len() > 260,
            "test tree must exceed MAX_PATH: {}",
            deep.to_string_lossy()
        );
        fs::write(deep.join("leaf.txt"), b"deep").unwrap();

        let (summary, collector) = collect(&base);
        assert_eq!(summary.files_visited, 1);
        assert_eq!(collector.files[0], "leaf.txt");
        assert!(!collector.paths[0].to_string_lossy().starts_with(r"\\?\"));
        assert!(collector.paths[0].to_string_lossy().len() > 260);
    }

    #[test]
    fn real_junction_reparse_dirs_are_not_followed() {
        let root = tmp_root("junction");
        fs::create_dir_all(root.join("real")).unwrap();
        fs::write(root.join("real").join("real.txt"), b"x").unwrap();
        let link = root.join("link");
        let made = std::os::windows::fs::symlink_dir(root.join("real"), &link).is_ok();
        if !made {
            eprintln!("skip: cannot create a directory symlink on this host");
            return;
        }
        // The link is a reparse point: it must be skipped wholesale, so the
        // real file is seen exactly once and no cycle explodes.
        let (summary, collector) = collect(&root);
        assert_eq!(summary.files_visited, 1);
        assert_eq!(collector.files, vec!["real.txt".to_string()]);
    }

    #[test]
    fn file_cap_truncates_and_stops_feed() {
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
        let mut collector = Collector::default();
        let summary = scan_walk(&root, &limits, &mut collector).unwrap();
        assert!(summary.truncated);
        assert_eq!(summary.files_visited, 10);
        assert_eq!(collector.files.len(), 10);
    }

    #[test]
    fn excluded_subtree_is_pruned_before_enumeration() {
        let root = tmp_root("exclude");
        fs::create_dir_all(root.join("skip")).unwrap();
        fs::write(root.join("skip").join("hidden.txt"), b"x").unwrap();
        fs::write(root.join("keep.txt"), b"x").unwrap();
        let limits = ScanLimits {
            exclusions: Arc::new(crate::Exclusions::new(
                [root.join("skip").display().to_string()],
                cfg!(windows),
            )),
            ..ScanLimits::default()
        };
        let mut collector = Collector::default();
        let summary = scan_walk(&root, &limits, &mut collector).unwrap();
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.files_skipped, 1);
        assert_eq!(summary.files_excluded, 1);
        assert_eq!(collector.files, vec!["keep.txt".to_owned()]);
    }

    #[test]
    fn depth_cap_marks_truncation_at_boundary() {
        let root = tmp_root("depth");
        fs::create_dir_all(root.join("one").join("two")).unwrap();
        fs::write(root.join("one").join("two").join("leaf.txt"), b"x").unwrap();
        for (max_depth, expected, truncated) in [(0, 0, true), (1, 0, true), (2, 1, false)] {
            let mut collector = Collector::default();
            let summary = scan_walk(
                &root,
                &ScanLimits {
                    max_files: 10,
                    max_depth,
                    include_hidden: false,
                    ..ScanLimits::default()
                },
                &mut collector,
            )
            .unwrap();
            assert_eq!(
                (summary.files_visited, summary.truncated),
                (expected, truncated),
                "max_depth={max_depth}"
            );
        }
    }

    #[test]
    fn dir_cap_bounds_the_stack_at_boundary() {
        // Same boundary matrix as the crate-level test, but pinned to the
        // Windows FindFirstFile walker: 1/2/3 refuse pushes, 4 completes.
        let root = tmp_root("dircap");
        fs::write(root.join("root.txt"), b"x").unwrap();
        for name in ["one", "two", "three"] {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join("leaf.txt"), b"x").unwrap();
        }
        for (max_dirs, dirs, truncated) in [(1, 1, true), (2, 2, true), (3, 3, true), (4, 4, false)]
        {
            let limits = ScanLimits {
                max_files: 10,
                max_depth: 8,
                max_dirs,
                include_hidden: false,
                ..ScanLimits::default()
            };
            let mut collector = Collector::default();
            let summary = scan_walk(&root, &limits, &mut collector).unwrap();
            assert_eq!(
                (summary.dirs_visited, summary.truncated),
                (dirs, truncated),
                "max_dirs={max_dirs}"
            );
        }
    }

    #[test]
    fn missing_directory_is_io_error() {
        let missing = tmp_root("missing").join("never-created");
        let mut collector = Collector::default();
        let result = scan_walk(&missing, &ScanLimits::default(), &mut collector);
        assert!(matches!(result, Err(FsError::Io(_))));
    }

    #[test]
    fn file_root_is_rejected_as_not_a_directory() {
        let root = tmp_root("badroot");
        let file_path = root.join("plain.txt");
        fs::write(&file_path, b"x").unwrap();
        let mut collector = Collector::default();
        let result = scan_walk(&file_path, &ScanLimits::default(), &mut collector);
        assert!(matches!(result, Err(FsError::NotADirectory(_))));
    }

    #[test]
    fn empty_directory_visits_zero_files() {
        let root = tmp_root("empty");
        let mut collector = Collector::default();
        let summary = scan_walk(&root, &ScanLimits::default(), &mut collector).unwrap();
        assert_eq!(summary.files_visited, 0);
        assert_eq!(collector.files.len(), 0);
        assert!(!summary.truncated);
    }

    #[cfg(windows)]
    #[test]
    fn denied_subtree_is_counted_without_killing_scan_where_acl_enforced() {
        use std::process::Command;

        let root = tmp_root("acl");
        fs::write(root.join("visible.txt"), b"x").unwrap();
        let locked = root.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("inside.txt"), b"x").unwrap();

        // Deny Everyone traverse/read on the subtree; undo it on every exit.
        let icacls = |args: &[&str]| {
            let mut cmd = Command::new("icacls");
            cmd.arg(&locked);
            for a in args {
                cmd.arg(a);
            }
            cmd.status().is_ok_and(|s| s.success())
        };
        let denied = icacls(&["/inheritance:r", "/deny", "*S-1-1-0:(OI)(CI)F"]);
        let is_denied_now = fs::read_dir(&locked).is_err();
        if !(denied && is_denied_now) {
            // No ACL enforcement for this principal (e.g. row admin): the
            // branch is exercised by the OS elsewhere; skip rather than flake.
            let _ = icacls(&["/reset"]);
            eprintln!("skip: icacls could not actually deny this subtree");
            return;
        }

        let mut collector = Collector::default();
        let summary = scan_walk(&root, &ScanLimits::default(), &mut collector);

        // Restore the ACL so `_tmp` stays deletable; /reset is the canonical
        // "re-inherit" form, with explicit ACE removal as a fallback.
        if !icacls(&["/reset"]) {
            let _ = icacls(&["/remove:d", "*S-1-1-0", "/inherit:r"]);
        }
        let _ = fs::remove_dir_all(&root);

        let summary = summary.expect("denied subtree must not fail the scan");
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.permission_denied, 1);
        assert_eq!(collector.files, vec!["visible.txt".to_string()]);
    }
}
