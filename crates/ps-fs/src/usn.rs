//! NTFS MFT fast enumeration via FSCTL_ENUM_USN_DATA (doc §12.1,
//! Batch 1A). Windows-only FFI; all OS API contracts are wrapped behind
//! safe functions here. Incremental FSCTL_READ_USN_JOURNAL catch-up is a
//! watcher-batch concern and is intentionally out of scope.
//!
//! Memory model: pass 1 keeps only directories (bounded by volume dir
//! count); pass 2 streams file records through the visitor without
//! collecting them. The 64 KiB MFT page buffer is fixed-size.
//!
//! Failure model: anything detected before the visitor is first fed
//! (non-NTFS volume, missing privileges, corrupt journal, missing root
//! FRN) returns `None` and the caller falls back to the portable walk.
//! Once emission has started, an enumeration error is surfaced as `Err`
//! — silently re-walking would feed the visitor twice.

use crate::usn_record::{
    DirNode, FileMeta, MFT_FRN_MASK, UsnRecord, build_dir_map, emit_under_root,
    enumeration_is_plausible, parse_usn_record,
};
use crate::{FsError, FsResult, ScanLimits, ScanSummary, ScanVisitor, WinPath};
use std::collections::HashMap;
use std::io;
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, Prefix};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_HANDLE_EOF, GENERIC_READ, GetLastError, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    GetVolumeInformationW, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// CTL_CODE(FILE_DEVICE_FILE_SYSTEM, 44, METHOD_NEITHER, FILE_ANY_ACCESS).
const FSCTL_ENUM_USN_DATA: u32 = 0x0009_00B3;
/// Fixed MFT page buffer — 64 KiB keeps syscall count bounded while
/// typical pages hold hundreds of records.
const MFT_PAGE_BYTES: usize = 64 * 1024;
/// `MFT_ENUM_DATA_V0` request (24 bytes): `StartFileReferenceNumber`
/// followed by the `LowUsn`/`HighUsn` filter (both `USN` = `LONGLONG`).
/// The FSCTL returns only records whose last USN falls in
/// `[low_usn, high_usn]`, so a full-MFT scan MUST use `low_usn = 0` and
/// `high_usn = i64::MAX` (`MAXLONGLONG`). Leaving `high_usn` at 0 silently
/// restricts the result to never-journaled records (last USN 0) — a
/// handful on any live volume, i.e. a data-loss-grade under-report. V0
/// answers USN_RECORD_V2 only; the classic layout avoids header-version
/// ambiguity across SDKs.
#[repr(C)]
struct MftEnumDataV0 {
    start_file_reference_number: u64,
    low_usn: i64,
    high_usn: i64,
}
const _: () = assert!(std::mem::size_of::<MftEnumDataV0>() == 24);

/// Build the whole-MFT enumeration request. `high_usn` is pinned to
/// `i64::MAX` so every record is returned regardless of journal state (see
/// [`MftEnumDataV0`]). A dedicated constructor keeps that invariant in one
/// place and lets the unit tests assert it — the regression guard against
/// the `high_usn = 0` truncation defect.
fn enum_input(start: u64) -> MftEnumDataV0 {
    MftEnumDataV0 {
        start_file_reference_number: start,
        low_usn: 0,
        high_usn: i64::MAX,
    }
}

/// RAII for Win32 handles; never cloned, never shared across threads.
pub(crate) struct RawHandle(pub(crate) windows_sys::Win32::Foundation::HANDLE);
impl Drop for RawHandle {
    fn drop(&mut self) {
        // SAFETY: self.0 is a live handle owned exclusively by this value;
        // CloseHandle is called exactly once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    // Filesystem/Win32 boundary (doc §74): open long paths (>MAX_PATH) via
    // the verbatim form. Idempotent for already-verbatim and relative input;
    // `.`/`..` are lexically resolved because the verbatim namespace never
    // processes them.
    WinPath::new(path)
        .for_filesystem()
        .as_os_str()
        .encode_wide()
        .chain(once(0))
        .collect()
}

/// The local drive letter behind `root`, if it is a fixed-disk-style path
/// (`D:\...` or the verbatim `\\?\D:\...` a canonicalized path yields).
/// UNC/network paths have no volume object here and take the portable path.
pub(crate) fn disk_letter(root: &Path) -> Option<u8> {
    match root.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn is_ntfs(letter: u8) -> bool {
    let root = wide_str(&format!("{}:\\", letter as char));
    let mut fs_name = [0u16; 16];
    // SAFETY: all pointers are either null (unused outputs) or point at
    // live buffers sized exactly as their count parameters declare; the
    // call only reads the root path string and writes fs_name.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    if ok == 0 {
        return false;
    }
    let len = fs_name
        .iter()
        .position(|&u| u == 0)
        .unwrap_or(fs_name.len());
    String::from_utf16_lossy(&fs_name[..len]).eq_ignore_ascii_case("NTFS")
}

fn open_volume(letter: u8) -> Option<RawHandle> {
    let path = wide_str(&format!("\\\\.\\{}:", letter as char));
    // SAFETY: path is a null-terminated wide string; the handle is stored
    // in RawHandle on success. GENERIC_READ volume access without
    // FILE_FLAG_WRITE_THROUGH cannot corrupt anything; failure returns
    // INVALID_HANDLE_VALUE which we map to None (portable fallback).
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    (handle != INVALID_HANDLE_VALUE).then_some(RawHandle(handle))
}

/// FRN of `root` via BY_HANDLE_FILE_INFORMATION.nFileIndex (NTFS: the MFT
/// reference number, sequence number included — same 64-bit value the USN
/// records carry in FileReferenceNumber). Cross-source comparisons must
/// apply `MFT_FRN_MASK`.
#[doc(hidden)]
pub fn root_frn(root: &Path) -> Option<u64> {
    let wide = wide_path(root);
    // SAFETY: wide is a null-terminated wide string; the returned handle
    // is closed via RawHandle before returning.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let _guard = RawHandle(handle);
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: info is a live, fully initialized (zeroed) buffer owned by
    // this frame; the API writes at most size_of::<>() bytes into it.
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    if ok == 0 {
        return None;
    }
    Some(((u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)) & MFT_FRN_MASK)
}

/// Diagnostic hooks for the elevated `usn_diag` / `usn_perf` test
/// binaries. doc(hidden): not a supported public API — integration tests
/// only.
#[doc(hidden)]
#[cfg(windows)]
pub mod usn_debug {
    pub use super::{MftStream, root_frn as debug_root_frn, volume_stream as debug_stream};
}

/// Stable NTFS file identity of `path`: `(volume serial number, file
/// index)` via `BY_HANDLE_FILE_INFORMATION` (doc §12.4 VolumeSerialNumber
/// + FILE_ID).
///
/// On NTFS the file index is the MFT record plus its sequence number. It
/// stays stable across renames, is shared by hardlinks, and differs across
/// a delete-and-recreate at the same record — the Windows analogue of unix
/// `(st_dev, st_ino)`.
///
/// Returns `None` when the file cannot be opened (permission, transient)
/// or the filesystem supplies no file id (FAT/exFAT report index 0), so
/// callers fall back to size+mtime identity exactly as before.
#[must_use]
pub fn physical_file_identity(path: &Path) -> Option<(u64, u64)> {
    let wide = wide_path(path);
    // SAFETY: wide is a null-terminated wide string; the returned handle is
    // owned by RawHandle and closed before returning.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let _guard = RawHandle(handle);
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: info is a live, fully zeroed buffer owned by this frame; the
    // API writes at most size_of::<BY_HANDLE_FILE_INFORMATION>() bytes.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return None;
    }
    let serial = u64::from(info.dwVolumeSerialNumber);
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if serial == 0 || index == 0 {
        // Filesystem without a stable file id: keep size+mtime identity.
        return None;
    }
    Some((serial, index))
}

/// Open a streaming MFT enumeration for `letter` (1 = A). Returns `None`
/// when the volume handle cannot be opened (e.g. missing privileges).
#[doc(hidden)]
#[cfg(windows)]
pub fn volume_stream(letter: u8) -> Option<MftStream> {
    open_volume(letter).map(MftStream::new)
}

/// One DeviceIoControl page request. Returns bytes written into `out`.
fn enum_page(
    handle: windows_sys::Win32::Foundation::HANDLE,
    start: u64,
    out: &mut [u8],
) -> io::Result<u32> {
    let input = enum_input(start);
    let mut returned: u32 = 0;
    // SAFETY: input is a fully initialized 24-byte #[repr(C)] struct whose
    // layout matches MFT_ENUM_DATA_V0; out is a live buffer with its true
    // length passed; returned receives the byte count on success. No
    // overlapped I/O, so the call blocks until the page is ready.
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_ENUM_USN_DATA,
            &input as *const MftEnumDataV0 as *const core::ffi::c_void,
            std::mem::size_of::<MftEnumDataV0>() as u32,
            out.as_mut_ptr() as *mut core::ffi::c_void,
            out.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        // SAFETY: GetLastError reads the calling thread's last-error slot;
        // no intervening Win32 call may run before it or the code is lost.
        let code = unsafe { GetLastError() };
        Err(io::Error::from_raw_os_error(code as i32))
    } else {
        Ok(returned)
    }
}

fn eof(err: &io::Error) -> bool {
    // ERROR_HANDLE_EOF: the documented end-of-enumeration signal.
    err.raw_os_error() == Some(ERROR_HANDLE_EOF as i32)
}

/// Streaming pass over the MFT. Records are parsed, bounds-checked pages
/// at a time; non-matching records are dropped immediately. Enumeration
/// errors stop the stream and are kept for the caller to inspect —
/// dropping them here would silently truncate a scan.
pub struct MftStream {
    volume: RawHandle,
    buf: Box<[u8]>,
    start: u64,
    /// Read cursor inside `buf` (bytes consumed, page header included).
    off: usize,
    returned: usize,
    done: bool,
    /// First enumeration error; the stream yields nothing afterwards.
    error: Option<io::Error>,
}

impl MftStream {
    fn new(volume: RawHandle) -> Self {
        Self {
            volume,
            buf: vec![0u8; MFT_PAGE_BYTES].into_boxed_slice(),
            start: 0,
            off: 0,
            returned: 0,
            done: false,
            error: None,
        }
    }

    pub fn take_error(&mut self) -> Option<io::Error> {
        self.error.take()
    }

    fn fill_page(&mut self) -> bool {
        debug_assert_eq!(self.off, self.returned);
        match enum_page(self.volume.0, self.start, &mut self.buf) {
            Ok(returned) => {
                let returned = returned as usize;
                if returned < 8 {
                    self.done = true;
                    return false;
                }
                self.returned = returned;
                self.off = 8; // skip NextFileReferenceNumber
                false
            }
            Err(err) => {
                if eof(&err) {
                    self.done = true;
                } else {
                    self.error = Some(err);
                    self.done = true;
                }
                true
            }
        }
    }
}

impl Iterator for MftStream {
    type Item = UsnRecord;

    fn next(&mut self) -> Option<UsnRecord> {
        loop {
            if self.off + 4 <= self.returned {
                let len = u32::from_le_bytes([
                    self.buf[self.off],
                    self.buf[self.off + 1],
                    self.buf[self.off + 2],
                    self.buf[self.off + 3],
                ]) as usize;
                if len == 0 || self.off + len > self.returned {
                    // Corrupt page tail: treat as end of stream (the caller
                    // sees partial data only if an error is also present).
                    self.done = true;
                    return None;
                }
                let record = parse_usn_record(&self.buf[self.off..self.off + len]);
                self.off += len;
                if let Some(rec) = record {
                    return Some(rec);
                }
                continue;
            }
            if self.done {
                return None;
            }
            // Page exhausted: read the next one from the recorded resume
            // point (NextFileReferenceNumber of the previous page).
            if self.returned >= 8 {
                let next = u64::from_le_bytes(self.buf[0..8].try_into().expect("8 bytes"));
                if next <= self.start {
                    self.done = true; // no forward progress: never loop
                    return None;
                }
                self.start = next;
            }
            if self.fill_page() && self.error.is_some() {
                return None;
            }
        }
    }
}

/// Cap on immediate-child probing so a directory with an enormous number
/// of entries cannot make the under-report guard unbounded (AGENTS §5).
const PLAUSIBILITY_PROBE_LIMIT: usize = 65_536;

/// True when `root` is a disk volume root (`D:\` or the verbatim
/// `\\?\D:\`). Two uses: (1) `scan_tree` only dispatches to the whole-volume
/// fast path for a volume root (doc §12.1); (2) the under-report guard
/// exempts the volume root from the "root must appear in the map" check,
/// since NTFS keeps it at the well-known FRN 5 and never emits it as an
/// ordinary MFT record. A non-disk prefix (UNC share root, etc.) is not a
/// volume root.
pub(crate) fn is_volume_root(root: &Path) -> bool {
    let mut comps = root.components();
    let disk_prefix = matches!(
        comps.next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    );
    disk_prefix && matches!(comps.next(), Some(Component::RootDir)) && comps.next().is_none()
}

/// Bounded probe: does `root` hold at least one real immediate
/// subdirectory? Reparse points report `is_dir() == false` and are
/// excluded (their on-disk identity differs from the MFT record), and at
/// most `PLAUSIBILITY_PROBE_LIMIT` entries are inspected. An unreadable
/// root (or one whose entries error) yields `false`, which makes the
/// coverage check vacuous rather than a false alarm.
fn root_has_immediate_subdir(root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    entries
        .take(PLAUSIBILITY_PROBE_LIMIT)
        .flatten()
        .any(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
}

/// Decide whether pass 1's directory map may be trusted for emission.
/// Returns `false` (after logging) when the enumeration looks truncated,
/// asking the caller to fall back to the portable walk. Extracted so the
/// decision and its warning are unit-testable without a live volume.
fn pass1_trustworthy(dirs: &HashMap<u64, DirNode>, root: &Path, root_frn: u64) -> bool {
    let plausible = enumeration_is_plausible(
        dirs,
        root_frn,
        is_volume_root(root),
        root_has_immediate_subdir(root),
    );
    if !plausible {
        tracing::warn!(
            target: "ps_fs::usn",
            root = %root.display(),
            dirs = dirs.len(),
            "MFT fast-path enumeration failed the under-report guard; \
             falling back to the portable walk"
        );
    }
    plausible
}

/// Fast-path scan. `Ok(None)` = "unsupported here, fall back"; `Ok(Some)`
/// = fast path completed; `Err` = visitor already fed, must not re-walk.
pub fn try_fast_scan(
    root: &Path,
    limits: &ScanLimits,
    visitor: &mut dyn ScanVisitor,
) -> FsResult<Option<ScanSummary>> {
    let Some(letter) = disk_letter(root) else {
        return Ok(None);
    };
    if !is_ntfs(letter) {
        return Ok(None);
    }
    // Root must be a real directory, same contract as scan_tree.
    match std::fs::metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(FsError::NotADirectory(root.to_path_buf())),
        Err(err) => return Err(err.into()),
    }
    let Some(frn) = root_frn(root) else {
        return Ok(None); // no permission / transient open failure
    };
    if frn == 0 {
        return Ok(None);
    }
    let Some(volume) = open_volume(letter) else {
        return Ok(None); // typically admin-required: portable walk covers it
    };

    // Pass 1: directories only. Any error here is pre-emission, so it is
    // safe (and preferred) to fall back instead of failing the scan.
    let mut stream = MftStream::new(volume);
    let max_dirs = usize::try_from(limits.max_dirs).unwrap_or(usize::MAX);
    let Some(dirs) = build_dir_map(&mut stream, max_dirs) else {
        // Volume holds more directories than the configured budget: nothing
        // has been emitted yet, so the bounded portable walk stays
        // authoritative and memory stays inside the configured cap.
        return Ok(None);
    };
    if stream.take_error().is_some() {
        return Ok(None); // pre-emission: portable walk stays authoritative
    }
    drop(stream);

    // Under-report guard (doc §12.1): before feeding the visitor, refuse to
    // trust a whole-volume enumeration that cannot even place the scanned
    // root or any of the root's own children. A silently truncated
    // FSCTL_ENUM_USN_DATA would otherwise report zero files as success.
    // Still pre-emission, so the authoritative portable walk takes over.
    if !pass1_trustworthy(&dirs, root, frn) {
        return Ok(None);
    }

    // Pass 2: stream file records through the emitter/visitor. Metadata
    // is fetched per surviving file (one syscall each) — USN records carry
    // names and attributes only.
    let volume = open_volume(letter).ok_or_else(|| {
        // Volume handle vanished between passes: extremely rare; treat as
        // pre-emission unsupported (nothing has been fed yet).
        io::Error::other("volume handle unavailable")
    })?;
    let mut stream = MftStream::new(volume);
    let mut fetch = |path: &Path| -> io::Result<FileMeta> {
        let meta = std::fs::metadata(path)?;
        Ok(FileMeta {
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    };
    let summary = emit_under_root(
        &dirs,
        (&mut stream).filter(|rec| !rec.is_directory()),
        frn,
        root,
        limits,
        &mut fetch,
        visitor,
    );
    if let Some(err) = stream.take_error() {
        return Err(err.into()); // post-emission: never re-walk silently
    }
    Ok(Some(summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScanVisitor;
    use std::fs;
    use std::path::PathBuf;

    fn tmp_root(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-fs/usn")
            .join(name)
            .join(std::process::id().to_string());
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir).expect("tmp dir");
        dir
    }

    struct Collector {
        files: Vec<String>,
    }
    impl ScanVisitor for Collector {
        fn visit(&mut self, file: &crate::ScannedFile) -> bool {
            self.files.push(file.path.to_string_lossy().into_owned());
            true
        }
    }

    #[test]
    fn disk_letter_recognizes_drive_paths() {
        assert_eq!(disk_letter(Path::new(r"D:\")), Some(b'D'));
        assert_eq!(disk_letter(Path::new(r"D:\a\b")), Some(b'D'));
        // canonicalized paths carry the verbatim `\\?\` prefix.
        assert_eq!(disk_letter(Path::new(r"\\?\D:\a\b")), Some(b'D'));
        assert_eq!(disk_letter(Path::new(r"\\server\share")), None);
        assert_eq!(disk_letter(Path::new("relative/path")), None);
    }

    #[test]
    fn wide_helpers_terminate_with_nul() {
        assert_eq!(wide_str("D:"), vec![b'D' as u16, b':' as u16, 0]);
        let w = wide_path(Path::new(r"D:\x"));
        assert_eq!(w.last(), Some(&0));
    }

    /// The Windows stable file-id analogue of unix `(st_dev, st_ino)`.
    /// On NTFS the pair must be non-zero, stable across two calls, and
    /// shared by hardlinks (same MFT record). Filesystems without a file id
    /// (FAT/exFAT report index 0) and missing files must yield `None`.
    #[test]
    fn physical_file_identity_stable_and_nonzero_on_real_volume() {
        let root = tmp_root("identity");
        let path = root.join("id.txt");
        fs::write(&path, b"identity payload").unwrap();

        let Some((dev_a, ino_a)) = physical_file_identity(&path) else {
            // Volume without stable file ids (FAT/exFAT): fallback contract.
            assert_eq!(physical_file_identity(&path), None);
            return;
        };
        // NTFS supplies a non-zero volume serial and file index.
        assert!(dev_a != 0, "volume serial must be non-zero on NTFS");
        assert!(ino_a != 0, "file index must be non-zero on NTFS");
        // Deterministic: two reads of the same file agree.
        assert_eq!(physical_file_identity(&path), Some((dev_a, ino_a)));

        // Missing file: no identity, never a panic.
        assert_eq!(physical_file_identity(&root.join("missing.txt")), None);

        // Rename keeps the file identity (MFT record is unchanged).
        let renamed = root.join("renamed.txt");
        fs::rename(&path, &renamed).unwrap();
        assert_eq!(
            physical_file_identity(&renamed),
            Some((dev_a, ino_a)),
            "rename must not change file identity"
        );
    }

    #[test]
    fn physical_file_identity_missing_path_returns_none() {
        let root = tmp_root("identity-missing");
        assert_eq!(physical_file_identity(&root.join("nope.txt")), None);
    }

    #[test]
    fn is_ntfs_rejects_bogus_drive_without_panicking() {
        // A letter that cannot exist as a volume must yield false.
        assert!(!is_ntfs(b'!'));
    }

    #[test]
    fn eof_detection_matches_win32_constant() {
        let e = io::Error::from_raw_os_error(38);
        assert!(eof(&e));
        assert!(!eof(&io::Error::from_raw_os_error(5)));
    }

    /// Real-volume integration. Unprivileged runs hit ERROR_ACCESS_DENIED
    /// on the volume handle and exercise the Ok(None) fallback contract;
    /// elevated runs compare the fast path against the portable walk for
    /// parity (doc §12.1 gate).
    #[test]
    fn fast_scan_falls_back_or_matches_portable_parity() {
        let root = tmp_root("parity");
        fs::create_dir(root.join("中文目录")).unwrap();
        fs::write(root.join("斑马.JPG"), b"photo").unwrap();
        fs::write(root.join("中文目录/note.txt"), b"hello").unwrap();
        fs::write(root.join(".hidden"), b"x").unwrap();

        let mut fast = Collector { files: Vec::new() };
        let fast_summary = scan_fast(&root, &mut fast);
        match fast_summary {
            None => {
                // Fallback contract: portable walk must still succeed.
                let mut portable = Collector { files: Vec::new() };
                let summary = crate::scan_tree(&root, &crate::ScanLimits::default(), &mut portable)
                    .expect("portable scan");
                assert_eq!(summary.files_visited, 2);
                assert_eq!(portable.files.len(), 2);
            }
            Some(summary) => {
                // Elevated: full parity with the portable walk.
                let mut portable = Collector { files: Vec::new() };
                let portable_summary =
                    crate::scan_tree(&root, &crate::ScanLimits::default(), &mut portable)
                        .expect("portable scan");
                assert_eq!(summary.files_visited, portable_summary.files_visited);
                assert_eq!(summary.dirs_visited, portable_summary.dirs_visited);
                let mut fast_sorted = fast.files.clone();
                fast_sorted.sort();
                let mut portable_sorted = portable.files;
                portable_sorted.sort();
                assert_eq!(fast_sorted, portable_sorted);
            }
        }
    }

    fn scan_fast(root: &Path, visitor: &mut Collector) -> Option<crate::ScanSummary> {
        // Direct call, bypassing scan_tree dispatch, so both branches are
        // observable even when the fast path is unsupported on this host.
        try_fast_scan(root, &crate::ScanLimits::default(), visitor).expect("fast scan")
    }

    #[test]
    fn fast_scan_rejects_non_directory_root() {
        let file = tmp_root("notdir").join("file.txt");
        fs::write(&file, b"x").unwrap();
        let mut visitor = Collector { files: Vec::new() };
        let err = try_fast_scan(&file, &crate::ScanLimits::default(), &mut visitor)
            .expect_err("not a directory");
        assert!(matches!(err, FsError::NotADirectory(_)));
    }

    #[test]
    fn mft_stream_terminates_on_corrupt_page_tail() {
        // Drive the pure state machine without a real volume: a page whose
        // declared record length overruns `returned` must end the stream.
        // fill_page needs a handle, so exercise next() over a synthetic
        // buffer by calling the parser-path logic directly instead — the
        // stream struct's buffer walk is covered via try_fast_scan on
        // privileged hosts; here we pin the corrupt-tail decision path.
        let mut stream = MftStream::new(RawHandle(std::ptr::null_mut()));
        stream.returned = 12;
        stream.off = 8;
        // Declared length 8 at offset 8: off+len == 12 is the exact end,
        // then next loop turn hits off + 4 > returned and stops cleanly.
        stream.buf[8..12].copy_from_slice(&8u32.to_le_bytes());
        assert!(stream.next().is_none()); // len==0 payload -> parse None
        assert!(stream.done);
    }

    #[test]
    fn mft_stream_zero_record_length_terminates() {
        let mut stream = MftStream::new(RawHandle(std::ptr::null_mut()));
        stream.returned = 16;
        stream.off = 8;
        stream.buf[8..12].copy_from_slice(&0u32.to_le_bytes());
        assert!(stream.next().is_none());
        assert!(stream.done);
    }

    // ---- ENUM under-report fix + guard (Batch: usn-enum-fix) ----

    #[test]
    fn enum_input_requests_full_usn_range() {
        // Regression guard for the silent-truncation defect: HighUsn must
        // be MAXLONGLONG, never 0 (which returns only never-journaled
        // records). LowUsn stays 0 and StartFileReferenceNumber is kept.
        let input = enum_input(0x1234_5678_9abc);
        assert_eq!(input.start_file_reference_number, 0x1234_5678_9abc);
        assert_eq!(input.low_usn, 0);
        assert_eq!(input.high_usn, i64::MAX);
    }

    #[test]
    fn mft_enum_data_v0_is_24_bytes() {
        assert_eq!(std::mem::size_of::<MftEnumDataV0>(), 24);
    }

    #[test]
    fn is_volume_root_detects_roots_and_rejects_subpaths() {
        assert!(is_volume_root(Path::new(r"D:\")));
        assert!(is_volume_root(Path::new(r"C:\")));
        assert!(is_volume_root(Path::new(r"\\?\D:\")));
        assert!(!is_volume_root(Path::new(r"D:\foo")));
        assert!(!is_volume_root(Path::new(r"D:\foo\bar")));
        assert!(!is_volume_root(Path::new(r"D:relative"))); // drive-relative, no RootDir
        assert!(!is_volume_root(Path::new(r"\\?\D:\foo")));
        assert!(!is_volume_root(Path::new(r"\\server\share")));
        assert!(!is_volume_root(Path::new("relative")));
    }

    #[test]
    fn root_has_immediate_subdir_true_for_dir_with_subfolder() {
        let root = tmp_root("probe_has");
        fs::create_dir(root.join("child")).unwrap();
        fs::write(root.join("file.txt"), b"x").unwrap();
        assert!(root_has_immediate_subdir(&root));
    }

    #[test]
    fn root_has_immediate_subdir_false_for_files_only() {
        let root = tmp_root("probe_files");
        fs::write(root.join("a.txt"), b"x").unwrap();
        fs::write(root.join("b.txt"), b"y").unwrap();
        assert!(!root_has_immediate_subdir(&root));
    }

    #[test]
    fn root_has_immediate_subdir_false_for_empty_dir() {
        let root = tmp_root("probe_empty");
        assert!(!root_has_immediate_subdir(&root));
    }

    #[test]
    fn root_has_immediate_subdir_false_for_unreadable_path() {
        let missing = tmp_root("probe_missing").join("does-not-exist");
        assert!(!root_has_immediate_subdir(&missing));
    }

    #[test]
    fn pass1_trustworthy_false_when_root_absent_triggers_fallback() {
        // Real dir with a subfolder + empty map: guard (a) rejects (root
        // FRN absent) and the warn/return-false path runs.
        let root = tmp_root("trust_absent");
        fs::create_dir(root.join("child")).unwrap();
        let dirs: HashMap<u64, DirNode> = HashMap::new();
        assert!(!pass1_trustworthy(&dirs, &root, 4242));
    }

    #[test]
    fn pass1_trustworthy_true_when_root_and_child_present() {
        let root = tmp_root("trust_ok");
        fs::create_dir(root.join("child")).unwrap();
        let mut dirs: HashMap<u64, DirNode> = HashMap::new();
        dirs.insert(
            4242,
            DirNode {
                parent: 5,
                name: "root".into(),
                hidden: false,
            },
        );
        dirs.insert(
            9999,
            DirNode {
                parent: 4242,
                name: "child".into(),
                hidden: false,
            },
        );
        assert!(pass1_trustworthy(&dirs, &root, 4242));
    }

    #[test]
    fn pass1_trustworthy_false_when_children_missing_from_map() {
        // Root present, disk has a child dir, but the map has no child of
        // the root: coverage guard (b) rejects.
        let root = tmp_root("trust_no_child");
        fs::create_dir(root.join("child")).unwrap();
        let mut dirs: HashMap<u64, DirNode> = HashMap::new();
        dirs.insert(
            4242,
            DirNode {
                parent: 5,
                name: "root".into(),
                hidden: false,
            },
        );
        assert!(!pass1_trustworthy(&dirs, &root, 4242));
    }
}
