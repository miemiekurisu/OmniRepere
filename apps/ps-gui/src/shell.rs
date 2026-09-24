//! Win32 shell reveal (authority doc §74 后置: Shell open/reveal via
//! `SHOpenFolderAndSelectItems`) — "Reveal in Explorer" for a search hit.
//!
//! The substantive logic (path resolution → which folder to open and which
//! child to select) is pure and tested cross-platform; the Win32 tail is
//! thin. Other platforms are an explicit `UnsupportedPlatform` stub so
//! `ps-gui` keeps building everywhere; macOS Finder-reveal / Linux
//! open/reveal are roadmap (doc §75/§76).

use std::fmt;
use std::path::{Path, PathBuf};

/// Opt-in live test lever: `PS_GUI_TEST_REVEAL=1` makes the reveal test
/// actually open an Explorer window (brief). Off by default so `cargo test`
/// is non-intrusive on a working desktop.
#[cfg(all(test, windows))]
pub const ENV_TEST_REVEAL: &str = "PS_GUI_TEST_REVEAL";

/// What to open in Explorer for a revealed target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevealSpec {
    /// Absolute folder Explorer should show.
    pub folder: PathBuf,
    /// Child of `folder` Explorer should select (=== `folder` when revealing
    /// a directory by selecting it inside its own parent).
    pub select: PathBuf,
}

/// Resolution/registration failures (doc §31: structured errors).
#[derive(Debug)]
pub enum ShellError {
    /// The hit path is not absolute (daemon should never produce this).
    NotAbsolute(PathBuf),
    /// The hit path no longer exists (stale index / removed file).
    NotFound(PathBuf),
    /// The path has no parent folder to reveal (e.g. a filesystem root).
    NoParent(PathBuf),
    /// The Win32 reveal call failed.
    #[cfg(windows)]
    Show { hr: i32 },
    /// No reveal adapter on this platform yet.
    #[cfg(not(windows))]
    UnsupportedPlatform,
    /// The OS default open handler rejected the path (Windows).
    #[cfg(windows)]
    Open { code: i32 },
    /// The platform open command could not be launched (non-Windows).
    #[cfg(not(windows))]
    OpenCommand(String),
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShellError::NotAbsolute(p) => write!(f, "not an absolute path: {}", p.display()),
            ShellError::NotFound(p) => write!(f, "no longer exists: {}", p.display()),
            ShellError::NoParent(p) => write!(f, "no parent folder to reveal: {}", p.display()),
            #[cfg(windows)]
            ShellError::Show { hr } => {
                write!(f, "SHOpenFolderAndSelectItems failed: hresult {hr:#x}")
            }
            #[cfg(not(windows))]
            ShellError::UnsupportedPlatform => {
                write!(f, "shell reveal unsupported on this platform")
            }
            #[cfg(windows)]
            ShellError::Open { code } => {
                write!(f, "ShellExecuteW open failed: code {code}")
            }
            #[cfg(not(windows))]
            ShellError::OpenCommand(message) => write!(f, "open failed: {message}"),
        }
    }
}

impl std::error::Error for ShellError {}

/// Resolves a hit path into an Explorer reveal command. A file reveals its
/// parent selecting the file; a directory reveals the directory by selecting
/// it inside its own parent.
pub fn resolve(path: &Path) -> Result<RevealSpec, ShellError> {
    if !path.is_absolute() {
        return Err(ShellError::NotAbsolute(path.to_owned()));
    }
    if !path.exists() {
        return Err(ShellError::NotFound(path.to_owned()));
    }
    let folder = path
        .parent()
        .ok_or_else(|| ShellError::NoParent(path.to_owned()))?;
    Ok(RevealSpec {
        folder: folder.to_owned(),
        select: path.to_owned(),
    })
}

/// Opens the folder and selects the item. Windows uses
/// `SHOpenFolderAndSelectItems`; other platforms reject.
pub fn reveal(spec: &RevealSpec) -> Result<(), ShellError> {
    reveal_impl(spec)
}

#[cfg(windows)]
fn reveal_impl(spec: &RevealSpec) -> Result<(), ShellError> {
    use windows_sys::Win32::System::Com;

    // The shell needs COM initialized on this thread to build the inner
    // IShellFolder/IShellItem objects behind SHOpenFolderAndSelectItems.
    // SAFETY: null reserved pointer; S_OK(0) means we performed the init and
    // MUST pair it with CoUninitialize; S_FALSE(1) means the thread already
    // initialized (leave it alone); anything else (thread already MTA) —
    // the shell still works on an MTA thread, so proceed regardless.
    let co_init =
        unsafe { Com::CoInitializeEx(std::ptr::null(), Com::COINIT_APARTMENTTHREADED as u32) };
    let owned_com = co_init == 0;
    let result = reveal_pidls(spec);
    if owned_com {
        // SAFETY: CoUninitialize only when CoInitializeEx performed the init.
        unsafe { Com::CoUninitialize() };
    }
    result
}

/// PIDL-level reveal body; requires COM initialized on the calling thread.
#[cfg(windows)]
fn reveal_pidls(spec: &RevealSpec) -> Result<(), ShellError> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Com;
    use windows_sys::Win32::UI::Shell;

    // SAFETY: both paths are NUL-terminated wide strings owned by the
    // enclosing scope; SHParseDisplayNameW only reads them to build PIDLs we
    // free before returning. Failing midway leaks nothing (PIDLs freed via
    // CoTaskMemFree).
    unsafe fn parse_pidl(path: &Path) -> Result<*mut Shell::Common::ITEMIDLIST, ShellError> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut pidl: *mut Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        let hr = unsafe {
            Shell::SHParseDisplayName(
                wide.as_ptr(),
                std::ptr::null_mut(),
                &mut pidl,
                0,
                std::ptr::null_mut(),
            )
        };
        if hr < 0 {
            return Err(ShellError::Show { hr });
        }
        Ok(pidl)
    }

    let pidl_folder = unsafe { parse_pidl(&spec.folder) }?;
    let pidl_select = match unsafe { parse_pidl(&spec.select) } {
        Ok(pidl) => pidl,
        Err(err) => {
            // SAFETY: pidl_folder is a live PIDL from parse_pidl.
            unsafe { Com::CoTaskMemFree(pidl_folder.cast()) };
            return Err(err);
        }
    };
    let apidl: [*const Shell::Common::ITEMIDLIST; 1] = [pidl_select];
    let hr = unsafe { Shell::SHOpenFolderAndSelectItems(pidl_folder, 1, apidl.as_ptr(), 0) };
    // SAFETY: both PIDLs are no longer needed after the call.
    unsafe {
        Com::CoTaskMemFree(pidl_folder.cast());
        Com::CoTaskMemFree(pidl_select.cast());
    }
    if hr < 0 {
        return Err(ShellError::Show { hr });
    }
    Ok(())
}

#[cfg(not(windows))]
fn reveal_impl(_spec: &RevealSpec) -> Result<(), ShellError> {
    Err(ShellError::UnsupportedPlatform)
}

/// Opens a hit with the OS default handler (doc §20 Primary Action).
/// Windows uses `ShellExecuteW`; macOS/Linux spawn `open`/`xdg-open`.
pub fn open(path: &Path) -> Result<(), ShellError> {
    open_impl(path)
}

#[cfg(windows)]
fn open_impl(path: &Path) -> Result<(), ShellError> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::UI::Shell;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated wide string owned by this scope;
    // the other shell params are null meaning "default open verb, no
    // parameters, no working directory, no owner window". ShellExecuteW
    // only reads the buffers during the call.
    let hinst = unsafe {
        Shell::ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    let code = hinst as isize;
    if code <= 32 {
        return Err(ShellError::Open { code: code as i32 });
    }
    Ok(())
}

/// Spawns `program` with `path` as the single argument for macOS/Linux.
#[cfg(not(windows))]
fn open_via(program: &str, path: &Path) -> Result<(), ShellError> {
    match std::process::Command::new(program).arg(path).spawn() {
        Ok(_) => Ok(()),
        Err(e) => Err(ShellError::OpenCommand(e.to_string())),
    }
}

#[cfg(target_os = "macos")]
fn open_impl(path: &Path) -> Result<(), ShellError> {
    open_via("open", path)
}

#[cfg(target_os = "linux")]
fn open_impl(path: &Path) -> Result<(), ShellError> {
    open_via("xdg-open", path)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn open_impl(_path: &Path) -> Result<(), ShellError> {
    Err(ShellError::UnsupportedPlatform)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Repo-internal tmp for tests (doc §15): `<repo>/_tmp/tests/ps-gui/`.
    fn tmp_path(leaf: &str) -> PathBuf {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir.ancestors().nth(1).expect("workspace root");
        root.join("_tmp").join("tests").join("ps-gui").join(leaf)
    }

    #[test]
    fn resolve_file_selects_its_parent() {
        let dir = tmp_path("resolve-file");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        fs::write(&file, b"x").unwrap();
        let spec = resolve(&file).unwrap();
        assert_eq!(spec.folder, dir);
        assert_eq!(spec.select, file);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resolve_directory_selects_it_inside_its_parent() {
        let parent = tmp_path("resolve-parent");
        let dir = parent.join("sub");
        fs::create_dir_all(&dir).unwrap();
        let spec = resolve(&dir).unwrap();
        assert_eq!(spec.folder, parent);
        assert_eq!(spec.select, dir);
        fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn resolve_rejects_relative_missing_and_root() {
        assert!(matches!(
            resolve(Path::new("relative.txt")),
            Err(ShellError::NotAbsolute(_))
        ));
        let missing = tmp_path("missing-file.txt");
        assert!(matches!(resolve(&missing), Err(ShellError::NotFound(_))));
        // Filesystem root: exists, absolute, but every root on every OS has
        // `parent() == None` (Path semantics), so NoParent.
        #[cfg(windows)]
        assert!(matches!(
            resolve(Path::new("C:\\")),
            Err(ShellError::NoParent(_))
        ));
        #[cfg(not(windows))]
        assert!(matches!(
            resolve(Path::new("/")),
            Err(ShellError::NoParent(_))
        ));
    }

    #[test]
    fn error_display_is_explicit() {
        let not_abs = ShellError::NotAbsolute(PathBuf::from("rel"));
        assert!(not_abs.to_string().contains("absolute"));
        let missing = ShellError::NotFound(PathBuf::from("x.txt"));
        assert!(missing.to_string().contains("exists"));
        assert!(
            ShellError::NoParent(PathBuf::from("/"))
                .to_string()
                .contains("parent")
        );
        #[cfg(windows)]
        {
            assert!(
                ShellError::Show {
                    hr: 0x8007_0002u32 as i32
                }
                .to_string()
                .contains("80070002")
            );
        }
        #[cfg(not(windows))]
        {
            assert!(
                ShellError::UnsupportedPlatform
                    .to_string()
                    .contains("unsupported")
            );
        }
    }

    /// Real reveal (opt-in, may briefly open an Explorer window). Only the
    /// resolution + FFI tail is exercised with a genuine shell32 call.
    #[cfg(windows)]
    #[test]
    fn live_reveal_opens_explorer_when_opted_in() {
        if std::env::var(ENV_TEST_REVEAL).unwrap_or_default() != "1" {
            eprintln!("skip: set {ENV_TEST_REVEAL}=1 to exercise a real Explorer reveal");
            return;
        }
        let dir = tmp_path("live-reveal");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hit.txt");
        fs::write(&file, b"x").unwrap();
        let spec = resolve(&file).expect("resolves a real file");
        let result = reveal(&spec);
        fs::remove_dir_all(&dir).unwrap();
        result.expect("SHOpenFolderAndSelectItems must succeed for an existing file");
    }

    #[test]
    fn open_error_display_is_explicit() {
        #[cfg(windows)]
        assert!(
            ShellError::Open { code: 5 }
                .to_string()
                .contains("open failed")
        );
        #[cfg(not(windows))]
        assert!(
            ShellError::OpenCommand("boom".into())
                .to_string()
                .contains("open failed")
        );
    }

    /// Real default-open (opt-in, may open an app window). Mirrors the
    /// reveal live-test gate so `cargo test` stays non-intrusive.
    #[cfg(windows)]
    #[test]
    fn live_open_spawns_default_handler_when_opted_in() {
        if std::env::var(ENV_TEST_REVEAL).unwrap_or_default() != "1" {
            eprintln!("skip: set {ENV_TEST_REVEAL}=1 to exercise a real open");
            return;
        }
        let dir = tmp_path("live-open");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("open.txt");
        fs::write(&file, b"x").unwrap();
        let result = open(&file);
        fs::remove_dir_all(&dir).unwrap();
        result.expect("ShellExecuteW must accept an existing file");
    }
}
