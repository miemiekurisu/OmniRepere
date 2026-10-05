//! Windows native Shell context-menu host (authority doc SS82).
//!
//! The Quick Search four-slot menu has one slot (系统右键菜单…) that MUST
//! delegate to the real Shell object menu rather than imitate its look:
//!
//! ```text
//! target path -> PIDL / parent IShellFolder -> GetUIObjectOf(IContextMenu)
//!             -> QueryContextMenu -> TrackPopupMenuEx -> InvokeCommand
//! ```
//!
//! Design constraints taken from the doc and AGENTS.md:
//! - COM/Shell needs an STA with a message pump, and a third-party shell
//!   extension must never be waited on from the search hot path, so all of
//!   this lives on ONE dedicated STA thread with its own hidden host window.
//!   The GUI thread only ever posts a request and polls for the outcome
//!   (it never blocks).
//! - Bounded everything: at most MAX_PENDING queued jobs, at most MAX_VERBS
//!   enumerated verbs, bounded waits, exactly one thread, joined on Drop.
//! - Preference order IContextMenu3 -> IContextMenu2 -> IContextMenu, with
//!   menu messages forwarded from our own WndProc so owner-draw items and
//!   dynamic submenus of third-party extensions work.
//! - On non-Windows there is no equivalent general-purpose public interface,
//!   so the adapter is Unsupported and the UI hides the slot (SS82).
//!
//! The decision-making parts (id arithmetic, HRESULT verb decoding, buffer
//! trimming, path validation) are pure and unit-tested on every platform.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// First command id we hand to `QueryContextMenu`. The Shell reports the
/// chosen command as `ID_FIRST + verb_offset`.
pub const ID_FIRST: u32 = 1;
/// Upper command id we hand out (the classic 0x7FFF window).
pub const ID_LAST: u32 = 0x7FFF;
/// Hard cap on verbs enumerated for diagnostics (bounds allocation).
pub const MAX_VERBS: usize = 128;
/// Characters fetched per menu title (bounds the stack buffer).
pub const MAX_TITLE_CHARS: usize = 256;
/// Characters fetched per canonical verb name.
pub const MAX_VERB_CHARS: usize = 64;
/// Queued jobs allowed before `show()` reports `Busy` (backpressure).
pub const MAX_PENDING: usize = 1;
/// Upper bound on waiting for the STA thread to come up or answer a probe.
pub const THREAD_WAIT_MS: u64 = 10_000;

/// Upper bound on waiting for the shell-menu thread to exit at shutdown.
pub const SHUTDOWN_WAIT_MS: u64 = 2_000;

/// `CMINVOKECOMMANDINFO.fMask`: suppress error UI from the verb. Declared
/// locally because the `windows` metadata does not surface this bit.
pub const CMIC_MASK_FLAG_NO_UI: u32 = 0x0000_0009;

/// Custom message that runs a queued menu on the STA thread.
pub const WM_APP_MENU: u32 = 0x8001;
/// Custom message that runs a verb-enumeration probe.
pub const WM_APP_PROBE: u32 = 0x8002;

/// Decodes the verb count that `QueryContextMenu` reports in the low word of
/// a success HRESULT (`MAKE_HRESULT(0, 0, verbCount)`).
pub const fn verb_count_from_hr(code: i32) -> usize {
    (code as u32 & 0xFFFF) as usize
}

/// True when `TrackPopupMenuEx` returned "no item chosen" (dismissed).
pub const fn is_dismissed(command: i32) -> bool {
    command == 0
}

/// Maps a returned command id back to the zero-based shell verb offset.
/// `None` for ids outside the range we handed out (defensive: a badly
/// behaved extension must not make us index out of bounds).
pub const fn verb_offset(command: u32) -> Option<usize> {
    if command < ID_FIRST || command > ID_LAST {
        None
    } else {
        Some((command - ID_FIRST) as usize)
    }
}

/// Truncates a NUL-terminated UTF-16 buffer read to at most `max` units.
pub fn wide_from_nul(buf: &[u16], max: usize) -> String {
    let end = buf
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buf.len())
        .min(max);
    String::from_utf16_lossy(&buf[..end])
}

/// Same for an ANSI verb name; the Shell uses ASCII verb verbs, so anything
/// else is dropped rather than guessed at.
pub fn ascii_from_nul(buf: &[u8], max: usize) -> String {
    let end = buf
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buf.len())
        .min(max);
    String::from_utf8_lossy(&buf[..end])
        .chars()
        .filter(|ch| ch.is_ascii())
        .collect()
}

/// A request to show the native menu at a screen position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuRequest {
    /// Target file or directory.
    pub path: PathBuf,
    /// Screen x in physical px.
    pub x: i32,
    /// Screen y in physical px.
    pub y: i32,
    /// HWND to restore as foreground once the menu closes (0 = none). Keeps
    /// keyboard focus going back to the Launcher after dismissal (SS21.2).
    pub restore_foreground: isize,
}

/// What happened after the menu closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuOutcome {
    /// The user picked a verb and the Shell accepted it; OmniRepere does not
    /// reinterpret the verb (SS82).
    Invoked {
        /// Zero-based verb offset.
        offset: usize,
    },
    /// Menu closed without a choice.
    Dismissed,
    /// Menu could not be built, or the verb failed; text is for diagnostics.
    Failed(String),
}

/// One verb as enumerated for diagnostics / opt-in live tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerbInfo {
    /// Zero-based verb offset (the value passed as `lpVerb`).
    pub offset: usize,
    /// Canonical verb string (`open`, `copy`, …); empty when the extension
    /// does not implement `GetCommandString`.
    pub verb: String,
    /// Menu title as the Shell rendered it.
    pub title: String,
}

/// Adapter failures (structured, never a panic — AGENTS.md SS30/SS31).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuError {
    /// A menu/probe is already in flight (bounded queue, backpressure).
    Busy,
    /// Path is not absolute.
    NotAbsolute(PathBuf),
    /// Path no longer exists (stale index entry).
    NotFound(PathBuf),
    /// The Shell returned a failure HRESULT.
    Com {
        /// Raw HRESULT.
        hr: i32,
    },
    /// The Shell has no context menu for this object.
    NoContextMenu,
    /// The STA thread is gone (shutting down).
    ThreadGone,
    /// The STA thread did not answer in time.
    Timeout,
    /// No native shell menu concept on this platform (SS82).
    Unsupported,
}

impl std::fmt::Display for MenuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MenuError::Busy => write!(f, "系统右键菜单正忙"),
            MenuError::NotAbsolute(path) => write!(f, "不是绝对路径: {}", path.display()),
            MenuError::NotFound(path) => write!(f, "目标已不存在: {}", path.display()),
            MenuError::Com { hr } => write!(f, "Shell 调用失败: hresult {hr:#x}"),
            MenuError::NoContextMenu => write!(f, "该系统对象没有扩展菜单"),
            MenuError::ThreadGone => write!(f, "Shell 菜单线程已结束"),
            MenuError::Timeout => write!(f, "Shell 扩展响应超时"),
            MenuError::Unsupported => write!(f, "本平台不支持系统右键菜单"),
        }
    }
}

impl std::error::Error for MenuError {}

/// Cheap pre-flight validation shared by every platform.
pub fn validate(path: &Path) -> Result<(), MenuError> {
    if !path.is_absolute() {
        return Err(MenuError::NotAbsolute(path.to_owned()));
    }
    match path.try_exists() {
        Ok(true) => Ok(()),
        Ok(false) => Err(MenuError::NotFound(path.to_owned())),
        // Access-denied on a parent is not our call to make: let the Shell
        // try and report its own HRESULT.
        Err(_) => Ok(()),
    }
}
// ---------------------------------------------------------------------------
// Windows adapter: dedicated STA thread + hidden host window + message pump.
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

    use super::SHUTDOWN_WAIT_MS;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::Duration;

    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::AttachThreadInput;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
    use windows::Win32::UI::Shell::{
        CMF_EXPLORE, CMF_NORMAL, CMINVOKECOMMANDINFO, Common, GCS_VERBW, IContextMenu,
        IContextMenu2, IContextMenu3, ILCreateFromPathW, ILFree, IShellFolder, SHBindToParent,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetForegroundWindow, GetMenuItemID, GetMenuStringW, GetMessageW,
        GetWindowThreadProcessId, HICON, HMENU, MF_BYPOSITION, MSG, PostMessageW, PostQuitMessage,
        RegisterClassExW, SW_SHOW, SW_SHOWNOACTIVATE, SetForegroundWindow, ShowWindow,
        TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
        TrackPopupMenuEx, TranslateMessage, WM_CLOSE, WM_COMPAREITEM, WM_DELETEITEM, WM_DESTROY,
        WM_DRAWITEM, WM_ENTERMENULOOP, WM_EXITMENULOOP, WM_INITMENUPOPUP, WM_MEASUREITEM,
        WM_NEXTMENU, WM_NULL, WNDCLASS_STYLES, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::{PCSTR, PCWSTR, PSTR};

    use super::{
        CMIC_MASK_FLAG_NO_UI, ID_FIRST, ID_LAST, MAX_PENDING, MAX_TITLE_CHARS, MAX_VERB_CHARS,
        MAX_VERBS, MenuError, MenuOutcome, MenuRequest, THREAD_WAIT_MS, VerbInfo, WM_APP_MENU,
        WM_APP_PROBE, ascii_from_nul, is_dismissed, verb_count_from_hr, verb_offset, wide_from_nul,
    };

    /// Screen coordinate of the 1x1 host window: far outside every monitor,
    /// so the user never sees it (SS43.2 multi-monitor safe).
    const HOST_X: i32 = -32_000;
    /// See HOST_X.
    const HOST_Y: i32 = -32_000;
    /// Width/height of the host window in physical px.
    const HOST_SIDE: i32 = 1;

    /// The context-menu flavour we managed to obtain (SS82 preference order).
    enum Ctx {
        V3(IContextMenu3),
        V2(IContextMenu2),
        V1(IContextMenu),
    }

    /// One queued unit of work for the STA thread.
    enum Job {
        Menu {
            request: MenuRequest,
        },
        Probe {
            path: PathBuf,
            reply: mpsc::Sender<Result<Vec<VerbInfo>, MenuError>>,
        },
    }

    /// Cross-thread handoff. `Mutex`/atomics only; no blocking on the GUI side.
    struct Shared {
        job: Mutex<Option<Job>>,
        outcome: Mutex<Option<MenuOutcome>>,
        /// Set while the STA thread is inside a Shell call.
        running: AtomicBool,
        /// Host HWND as isize (HWND is not Send).
        hwnd: AtomicIsize,
    }

    impl Default for Shared {
        fn default() -> Self {
            Self {
                job: Mutex::new(None),
                outcome: Mutex::new(None),
                running: AtomicBool::new(false),
                hwnd: AtomicIsize::new(0),
            }
        }
    }

    /// Poison is impossible here (no panics while holding), but never panic in
    /// a UI process: recover the inner value instead.
    fn lock<T>(cell: &Mutex<T>) -> MutexGuard<'_, T> {
        cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    thread_local! {
        static SHARED: std::cell::RefCell<Option<Arc<Shared>>> =
            const { std::cell::RefCell::new(None) };
        static ACTIVE_CTX: std::cell::RefCell<Option<Ctx>> = const {
            std::cell::RefCell::new(None)
        };
    }

    /// The handle the facade owns.
    pub(super) struct Inner {
        shared: Arc<Shared>,
        thread: Option<std::thread::JoinHandle<()>>,
        bye: Option<mpsc::Receiver<()>>,
    }

    fn host_class() -> Vec<u16> {
        "OmniRepereShellMenuHost\0".encode_utf16().collect()
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// Registers the host window class. Failing because another instance of
    /// this process-wide class already exists is fine: the class name is
    /// stable, so `CreateWindowExW` still resolves it.
    unsafe fn register_class() {
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| unsafe {
            let class = host_class();
            let mut instance = HINSTANCE::default();
            if let Ok(module) = GetModuleHandleW(None) {
                instance = HINSTANCE(module.0);
            }
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: WNDCLASS_STYLES::default(),
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: HICON::default(),
                hCursor: Default::default(),
                hbrBackground: Default::default(),
                lpszMenuName: PCWSTR::null(),
                lpszClassName: PCWSTR(class.as_ptr()),
                hIconSm: HICON::default(),
            };
            let _ = RegisterClassExW(&wc);
        });
    }

    /// Creates the hidden 1x1 host window owned by this STA thread.
    unsafe fn create_host() -> Result<HWND, i32> {
        // SAFETY: `class`/`title` are NUL-terminated wide literals that
        // outlive the call; the class was registered with a valid WNDPROC and
        // HINSTANCE; CreateWindowExW returns either a valid HWND or an error.
        unsafe {
            register_class();
            let class = host_class();
            let title = "OmniRepere Shell Menu Host\0"
                .encode_utf16()
                .collect::<Vec<u16>>();
            let mut instance = HINSTANCE::default();
            if let Ok(module) = GetModuleHandleW(None) {
                instance = HINSTANCE(module.0);
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                HOST_X,
                HOST_Y,
                HOST_SIDE,
                HOST_SIDE,
                None,
                None,
                Some(instance),
                None,
            );
            match hwnd {
                Ok(hwnd) => {
                    // Shown (so SetForegroundWindow works while a menu is up)
                    // but never activated: the Launcher keeps focus.
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    Ok(hwnd)
                }
                Err(err) => Err(err.code().0),
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: the OS invokes this only for a window of our own registered
        // class on this STA thread; every callee is a plain DefWindowProc /
        // PostQuitMessage / our own handler over the supplied valid handles.
        unsafe {
            match msg {
                WM_APP_MENU | WM_APP_PROBE => {
                    handle_job(hwnd, msg);
                    LRESULT(0)
                }
                // SS82: forward menu messages so owner-draw items and dynamic
                // submenus inside third-party shell extensions work.
                WM_INITMENUPOPUP | WM_ENTERMENULOOP | WM_EXITMENULOOP | WM_NEXTMENU
                | WM_MEASUREITEM | WM_DRAWITEM | WM_COMPAREITEM | WM_DELETEITEM => {
                    forward_menu_message(msg, wparam, lparam);
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }

    fn forward_menu_message(msg: u32, wparam: WPARAM, lparam: LPARAM) {
        ACTIVE_CTX.with(|slot| {
            let held = slot.borrow();
            if let Some(ctx) = held.as_ref() {
                unsafe {
                    match ctx {
                        Ctx::V3(ctx) => {
                            let _ = ctx.HandleMenuMsg2(msg, wparam, lparam, None);
                        }
                        Ctx::V2(ctx) => {
                            let _ = ctx.HandleMenuMsg(msg, wparam, lparam);
                        }
                        Ctx::V1(_) => {}
                    }
                }
            }
        });
    }

    unsafe fn handle_job(host: HWND, which: u32) {
        let Some(shared) = SHARED.with(|slot| slot.borrow().clone()) else {
            return;
        };
        let Some(job) = lock(&shared.job).take() else {
            return;
        };
        shared.running.store(true, Ordering::SeqCst);
        match job {
            Job::Menu { request } => {
                let outcome = unsafe { run_menu(host, &request) };
                *lock(&shared.outcome) = Some(outcome);
            }
            Job::Probe { path, reply } => {
                let outcome = if which == WM_APP_PROBE {
                    unsafe { probe_host(host, &path) }
                } else {
                    Err(MenuError::ThreadGone)
                };
                let _ = reply.send(outcome);
            }
        }
        shared.running.store(false, Ordering::SeqCst);
    }
    /// Owns the two shell allocations made while building a menu so no path can
    /// leak: the popup menu and the full PIDL. Released in that order, menu
    /// first, because extensions may still hold a reference to the PIDLs.
    ///
    /// The *child* PIDL has no home here on purpose: `SHBindToParent` hands back
    /// a pointer **into** the full PIDL instead of a fresh allocation, so the
    /// child is borrowed from `pidl` and must never be freed on its own. `ILFree`
    /// on that interior pointer is what the heap manager calls corruption
    /// (`STATUS_HEAP_CORRUPTION`), which showed up as ps-gui dying silently with
    /// no panic and no Windows Error Reporting entry.
    struct ShellTemp {
        menu: Option<HMENU>,
        pidl: Option<*mut Common::ITEMIDLIST>,
    }

    impl ShellTemp {
        fn from_pidl(pidl: *mut Common::ITEMIDLIST) -> Self {
            Self {
                menu: None,
                pidl: Some(pidl),
            }
        }

        unsafe fn release(&mut self) {
            // SAFETY: both handles are the ones returned by CreatePopupMenu and
            // ILCreateFromPathW and each is taken exactly once, so a double
            // release is impossible. The menu goes first because extensions may
            // hold PIDL references; the child PIDL belongs to `pidl` and is
            // therefore freed with it, exactly once.
            unsafe {
                if let Some(menu) = self.menu.take() {
                    let _ = DestroyMenu(menu);
                }
                if let Some(pidl) = self.pidl.take() {
                    ILFree(Some(pidl as *const _));
                }
            }
        }
    }

    impl Drop for ShellTemp {
        fn drop(&mut self) {
            // Backstop for early returns; `release` is idempotent.
            unsafe { self.release() }
        }
    }

    impl Ctx {
        unsafe fn query(&self, menu: HMENU, count_out: &mut usize) -> Result<(), MenuError> {
            // SAFETY: `menu` is a live empty popup owned by ShellTemp; the id
            // range and CMF flags are the documented arguments; the interface
            // pointer comes from GetUIObjectOf for this same object.
            let hr = unsafe {
                match self {
                    Self::V3(ctx) => ctx.QueryContextMenu(menu, 0, ID_FIRST, ID_LAST, menu_flags()),
                    Self::V2(ctx) => ctx.QueryContextMenu(menu, 0, ID_FIRST, ID_LAST, menu_flags()),
                    Self::V1(ctx) => ctx.QueryContextMenu(menu, 0, ID_FIRST, ID_LAST, menu_flags()),
                }
            };
            if hr.is_err() {
                return Err(MenuError::Com { hr: hr.0 });
            }
            *count_out = verb_count_from_hr(hr.0);
            Ok(())
        }

        unsafe fn invoke(&self, host: HWND, offset: usize) -> Result<(), MenuError> {
            let info = CMINVOKECOMMANDINFO {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                // Verb-by-offset + no error UI (SS82: behaviour belongs to
                // the Shell, we only hand over the command).
                fMask: CMIC_MASK_FLAG_NO_UI,
                hwnd: host,
                // IS_INTRESOURCE: a value in the low word IS the verb offset.
                lpVerb: PCSTR(offset as *const u8),
                lpParameters: PCSTR::null(),
                lpDirectory: PCSTR::null(),
                nShow: SW_SHOW.0,
                dwHotKey: 0,
                hIcon: Default::default(),
            };
            // SAFETY: `info` is fully initialised with cbSize set, `hwnd` is
            // our own window and `lpVerb` carries the verb offset as
            // IS_INTRESOURCE (only reached for ids inside ID_FIRST..ID_LAST
            // that QueryContextMenu itself handed out).
            unsafe {
                match self {
                    Self::V3(ctx) => ctx
                        .InvokeCommand(&info)
                        .map_err(|e| MenuError::Com { hr: e.code().0 }),
                    Self::V2(ctx) => ctx
                        .InvokeCommand(&info)
                        .map_err(|e| MenuError::Com { hr: e.code().0 }),
                    Self::V1(ctx) => ctx
                        .InvokeCommand(&info)
                        .map_err(|e| MenuError::Com { hr: e.code().0 }),
                }
            }
        }

        /// Asks the handler for the canonical ASCII verb name of `command`,
        /// which is a command **identifier** in the range handed to
        /// `QueryContextMenu` - not a verb offset.
        unsafe fn verb_name(&self, command: usize, buf: &mut [u8; MAX_VERB_CHARS]) -> bool {
            // SAFETY: `buf` is a live, correctly sized buffer and `cchmax`
            // equals its length; GCS_VERBW is documented to write a
            // NUL-terminated ASCII verb name. An extension that ignores
            // `cchmax` is the accepted residual risk of hosting third-party
            // shell code in-process (SS82), not something the caller can police.
            unsafe {
                match self {
                    Self::V3(ctx) => ctx
                        .GetCommandString(
                            command,
                            GCS_VERBW,
                            None,
                            PSTR(buf.as_mut_ptr()),
                            buf.len() as u32,
                        )
                        .is_ok(),
                    Self::V2(ctx) => ctx
                        .GetCommandString(
                            command,
                            GCS_VERBW,
                            None,
                            PSTR(buf.as_mut_ptr()),
                            buf.len() as u32,
                        )
                        .is_ok(),
                    Self::V1(ctx) => ctx
                        .GetCommandString(
                            command,
                            GCS_VERBW,
                            None,
                            PSTR(buf.as_mut_ptr()),
                            buf.len() as u32,
                        )
                        .is_ok(),
                }
            }
        }
    }

    /// Flags for `QueryContextMenu`.
    const fn menu_flags() -> u32 {
        CMF_NORMAL | CMF_EXPLORE
    }

    /// Flags for `TrackPopupMenuEx`.
    const fn track_flags() -> u32 {
        TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0 | TPM_NONOTIFY.0 | TPM_RETURNCMD.0
    }

    /// path -> PIDL -> parent IShellFolder -> GetUIObjectOf(IContextMenu3|2|1)
    /// -> CreatePopupMenu -> QueryContextMenu.
    unsafe fn build_context(host: HWND, path: &Path) -> Result<(Ctx, ShellTemp, usize), MenuError> {
        let buffer = wide(path);
        // SAFETY: `buffer` is a NUL-terminated wide path that outlives the call.
        let pidl = unsafe { ILCreateFromPathW(PCWSTR(buffer.as_ptr())) };
        if pidl.is_null() {
            return Err(MenuError::NoContextMenu);
        }
        let mut temp = ShellTemp::from_pidl(pidl);
        let mut child: *mut Common::ITEMIDLIST = ptr::null_mut();
        // SAFETY: `pidl` is a valid full PIDL from ILCreateFromPathW, so its
        // parent folder can be bound. `child` receives a pointer *into* `pidl`
        // (documented behaviour, not a new allocation): it is owned by `temp`,
        // is only read while `temp` is still alive, and is never freed alone.
        let folder: IShellFolder =
            match unsafe { SHBindToParent::<IShellFolder>(pidl as *const _, Some(&mut child)) } {
                Ok(folder) => folder,
                Err(err) => return Err(MenuError::Com { hr: err.code().0 }),
            };
        if child.is_null() {
            return Err(MenuError::NoContextMenu);
        }
        let relative: [*const Common::ITEMIDLIST; 1] = [child as *const _];
        // Preference order IContextMenu3 -> 2 -> 1 (SS82).
        let ctx = if let Ok(ctx) =
            unsafe { folder.GetUIObjectOf::<IContextMenu3>(host, &relative, None) }
        {
            Ctx::V3(ctx)
        } else if let Ok(ctx) =
            unsafe { folder.GetUIObjectOf::<IContextMenu2>(host, &relative, None) }
        {
            Ctx::V2(ctx)
        } else {
            match unsafe { folder.GetUIObjectOf::<IContextMenu>(host, &relative, None) } {
                Ok(ctx) => Ctx::V1(ctx),
                Err(err) => return Err(MenuError::Com { hr: err.code().0 }),
            }
        };
        let menu = match unsafe { CreatePopupMenu() } {
            Ok(menu) => menu,
            Err(err) => return Err(MenuError::Com { hr: err.code().0 }),
        };
        temp.menu = Some(menu);
        let mut count = 0usize;
        unsafe { ctx.query(menu, &mut count) }?;
        if count == 0 {
            return Err(MenuError::NoContextMenu);
        }
        Ok((ctx, temp, count))
    }

    unsafe fn run_menu(host: HWND, request: &MenuRequest) -> MenuOutcome {
        let (ctx, mut temp, _count) = match unsafe { build_context(host, &request.path) } {
            Ok(built) => built,
            Err(err) => return MenuOutcome::Failed(err.to_string()),
        };
        let outcome = unsafe { track_and_invoke(host, &ctx, &mut temp, request) };
        ACTIVE_CTX.with(|slot| *slot.borrow_mut() = None);
        unsafe { temp.release() }
        outcome
    }

    unsafe fn track_and_invoke(
        host: HWND,
        ctx: &Ctx,
        temp: &mut ShellTemp,
        request: &MenuRequest,
    ) -> MenuOutcome {
        let Some(menu) = temp.menu else {
            return MenuOutcome::Failed("弹出菜单未创建".to_owned());
        };
        ACTIVE_CTX.with(|slot| {
            *slot.borrow_mut() = Some(match ctx {
                Ctx::V3(inner) => Ctx::V3(inner.clone()),
                Ctx::V2(inner) => Ctx::V2(inner.clone()),
                Ctx::V1(inner) => Ctx::V1(inner.clone()),
            })
        });
        let previous = unsafe { GetForegroundWindow() };
        unsafe { activate_menu_host(host) };
        let tracked =
            unsafe { TrackPopupMenuEx(menu, track_flags(), request.x, request.y, host, None) };
        // TrackPopupMenu owners created for tray/notification-style menus need
        // this nudge: without WM_NULL, Windows can leave the foreground state
        // attached to the hidden host after dismissal.
        let _ = unsafe { PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0)) };
        let restore = if request.restore_foreground != 0 {
            HWND(request.restore_foreground as *mut c_void)
        } else {
            previous
        };
        let _ = unsafe { SetForegroundWindow(restore) };
        if is_dismissed(tracked.0) {
            return MenuOutcome::Dismissed;
        }
        let Some(offset) = verb_offset(tracked.0 as u32) else {
            return MenuOutcome::Failed(format!("菜单命令 {} 超出范围", tracked.0));
        };
        match unsafe { ctx.invoke(host, offset) } {
            Ok(()) => MenuOutcome::Invoked { offset },
            Err(err) => MenuOutcome::Failed(err.to_string()),
        }
    }

    unsafe fn probe_host(host: HWND, path: &Path) -> Result<Vec<VerbInfo>, MenuError> {
        let (ctx, mut temp, count) = unsafe { build_context(host, path)? };
        let result = unsafe { read_verbs(&ctx, &temp, count) };
        unsafe { temp.release() }
        result
    }

    /// Promotes the menu owner to foreground even when the request came from
    /// a different GUI thread or after a background hotkey. TrackPopupMenu is
    /// documented to require a foreground owner; the thread-input bridge is
    /// the standard workaround for cross-thread windows in one process.
    unsafe fn activate_menu_host(host: HWND) {
        let foreground = unsafe { GetForegroundWindow() };
        let foreground_thread = if foreground.0.is_null() {
            0
        } else {
            unsafe { GetWindowThreadProcessId(foreground, None) }
        };
        let host_thread = unsafe { GetWindowThreadProcessId(host, None) };
        let mut attached = false;
        if foreground_thread != 0 && foreground_thread != host_thread {
            attached = unsafe { AttachThreadInput(host_thread, foreground_thread, true) }.as_bool();
        }
        if !unsafe { SetForegroundWindow(host) }.as_bool() {
            let _ = unsafe { ShowWindow(host, SW_SHOW) };
            let _ = unsafe { SetActiveWindow(host) };
            let _ = unsafe { SetForegroundWindow(host) };
        }
        if attached {
            let _ = unsafe { AttachThreadInput(host_thread, foreground_thread, false) };
        }
    }

    /// Enumerates titles + canonical verbs. `MAX_VERBS` bounds the vector.
    unsafe fn read_verbs(
        ctx: &Ctx,
        temp: &ShellTemp,
        count: usize,
    ) -> Result<Vec<VerbInfo>, MenuError> {
        let Some(menu) = temp.menu else {
            return Err(MenuError::NoContextMenu);
        };
        let limit = count.min(MAX_VERBS);
        // Worst case one entry per menu position, and `limit` is bounded, so the
        // allocation cannot be steered by a misbehaving extension (AGENTS.md 25).
        let mut verbs = Vec::with_capacity(limit);
        for index in 0..limit {
            // The command id the Shell handed out for this position is the only
            // honest source of the verb offset: menu positions and command ids
            // drift apart as soon as an extension inserts its own separator, and
            // `InvokeCommand` is documented in offsets, not positions. A standard
            // separator reports (u32)-1 and anything outside our id range is not
            // ours to invoke, so neither is a verb.
            // `limit <= MAX_VERBS`, so the position always fits both signatures;
            // the checked conversions keep that reasoning lint-clean instead of
            // leaning on the bound.
            let Ok(position) = i32::try_from(index) else {
                continue;
            };
            let id = unsafe { GetMenuItemID(menu, position) };
            let Some(offset) = verb_offset(id) else {
                continue;
            };
            let mut title_buf = [0u16; MAX_TITLE_CHARS];
            let copied = unsafe {
                GetMenuStringW(
                    menu,
                    position.unsigned_abs(),
                    Some(&mut title_buf),
                    MF_BYPOSITION,
                )
            };
            let title = if copied <= 0 {
                String::new()
            } else {
                wide_from_nul(&title_buf, MAX_TITLE_CHARS)
            };
            let mut name_buf = [0u8; MAX_VERB_CHARS];
            // `GetCommandString` is documented in terms of the command
            // identifier (not the verb offset), and a handler that does not
            // implement it simply leaves the name empty (SS82 tolerance).
            let verb = match usize::try_from(id) {
                Ok(command) if unsafe { ctx.verb_name(command, &mut name_buf) } => {
                    ascii_from_nul(&name_buf, MAX_VERB_CHARS - 1)
                }
                _ => String::new(),
            };
            verbs.push(VerbInfo {
                offset,
                verb,
                title,
            });
        }
        Ok(verbs)
    }
    unsafe fn thread_main(
        shared: Arc<Shared>,
        ready: mpsc::SyncSender<Result<isize, i32>>,
        bye: mpsc::Sender<()>,
    ) {
        // STA is required by shell extensions (SS82).
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // S_OK means WE initialized COM and must unwind it; S_FALSE means the
        // thread already had COM (impossible on a fresh thread, handled for
        // correctness) and any other code means STA is unavailable.
        let owns_com = init.0 == 0;
        if init.is_err() {
            let _ = ready.send(Err(init.0));
            let _ = bye.send(());
            return;
        }
        SHARED.with(|slot| *slot.borrow_mut() = Some(Arc::clone(&shared)));
        match unsafe { create_host() } {
            Ok(hwnd) => {
                let _ = ready.send(Ok(hwnd.0 as isize));
                let mut message = MSG::default();
                loop {
                    // SAFETY: `message` is a live MSG; None = all thread
                    // windows. GetMessageW returns 0 on WM_QUIT, -1 on error.
                    let got = unsafe { GetMessageW(&mut message, None, 0, 0) };
                    if got.0 <= 0 {
                        break;
                    }
                    let _ = unsafe { TranslateMessage(&message) };
                    unsafe { DispatchMessageW(&message) };
                }
                // SAFETY: `hwnd` is this thread's still-live host window;
                // the pump ended, so no re-entrant DestroyWindow is possible.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            Err(hr) => {
                let _ = ready.send(Err(hr));
            }
        }
        SHARED.with(|slot| *slot.borrow_mut() = None);
        ACTIVE_CTX.with(|slot| *slot.borrow_mut() = None);
        if owns_com {
            unsafe { CoUninitialize() };
        }
        let _ = bye.send(());
    }

    pub(super) fn new() -> Result<Inner, MenuError> {
        let shared = Arc::new(Shared::default());
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<isize, i32>>(1);
        let (bye_tx, bye_rx) = mpsc::channel::<()>();
        let thread_shared = Arc::clone(&shared);
        let ready_tx2 = ready_tx;
        let bye_tx2 = bye_tx;
        let thread = std::thread::Builder::new()
            .name("ps-gui-shell-menu".to_owned())
            .spawn(move || unsafe { thread_main(thread_shared, ready_tx2, bye_tx2) })
            .map_err(|_| MenuError::ThreadGone)?;
        match ready_rx.recv_timeout(Duration::from_millis(THREAD_WAIT_MS)) {
            Ok(Ok(hwnd)) => {
                shared.hwnd.store(hwnd, Ordering::SeqCst);
                Ok(Inner {
                    shared,
                    thread: Some(thread),
                    bye: Some(bye_rx),
                })
            }

            Ok(Err(hr)) => {
                let _ = thread.join();
                Err(MenuError::Com { hr })
            }
            Err(_) => {
                // The thread never published a window: ask it to stop and let
                // Drop detach it rather than blocking forever on join().
                shared.hwnd.store(0, Ordering::SeqCst);
                Err(MenuError::Timeout)
            }
        }
    }

    impl Inner {
        /// Queues one menu job on the STA thread.
        pub(super) fn show(&self, request: &MenuRequest) -> Result<(), MenuError> {
            *lock(&self.shared.outcome) = None;
            self.post(
                Job::Menu {
                    request: request.clone(),
                },
                WM_APP_MENU,
            )
        }

        /// Queues one verb enumeration and hands back the reply channel, so the
        /// GUI can poll `try_recv` instead of blocking on a third-party Shell
        /// extension (SS29 diagnostics, SS82 "never wait on extensions").
        pub(super) fn probe(
            &self,
            path: &Path,
        ) -> Result<mpsc::Receiver<Result<Vec<VerbInfo>, MenuError>>, MenuError> {
            let (tx, rx) = mpsc::channel();
            let job = Job::Probe {
                path: path.to_owned(),
                reply: tx,
            };
            self.post(job, WM_APP_PROBE)?;
            Ok(rx)
        }

        /// The single handoff point. At most [`MAX_PENDING`] job may be queued
        /// or already tracking; a second request is refused with `Busy` rather
        /// than stacking up (AGENTS.md SS36 backpressure).
        fn post(&self, job: Job, message: u32) -> Result<(), MenuError> {
            let hwnd = self.shared.hwnd.load(Ordering::SeqCst);
            if hwnd == 0 {
                return Err(MenuError::ThreadGone);
            }
            {
                let mut slot = lock(&self.shared.job);
                let pending = usize::from(slot.is_some())
                    + usize::from(self.shared.running.load(Ordering::SeqCst));
                if pending >= MAX_PENDING {
                    return Err(MenuError::Busy);
                }
                *slot = Some(job);
            }
            if unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut c_void)),
                    message,
                    WPARAM(0),
                    LPARAM(0),
                )
            }
            .is_err()
            {
                *lock(&self.shared.job) = None;
                return Err(MenuError::ThreadGone);
            }
            Ok(())
        }

        /// Takes the outcome once the STA thread has finished; `None` while a
        /// job is queued or being tracked, so the UI never sees a torn state.
        pub(super) fn poll(&self) -> Option<MenuOutcome> {
            if self.shared.running.load(Ordering::SeqCst) || lock(&self.shared.job).is_some() {
                return None;
            }
            lock(&self.shared.outcome).take()
        }

        pub(super) fn is_busy(&self) -> bool {
            self.shared.running.load(Ordering::SeqCst) || lock(&self.shared.job).is_some()
        }

        pub(super) fn shutdown(&mut self) {
            let hwnd = self.shared.hwnd.swap(0, Ordering::SeqCst);
            if hwnd != 0 {
                // WM_CLOSE -> DestroyWindow -> WM_DESTROY -> PostQuitMessage
                // ends the pump on the STA thread.
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(hwnd as *mut c_void)),
                        WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
            if let (Some(thread), Some(bye)) = (self.thread.take(), self.bye.take()) {
                // Bounded join: a wedged third-party extension must not be
                // able to hang process exit, so we detach after the timeout.
                if bye
                    .recv_timeout(Duration::from_millis(SHUTDOWN_WAIT_MS))
                    .is_err()
                {
                    eprintln!("ps-gui: shell-menu thread still busy at shutdown; detaching");
                }
                let _ = thread;
            }
        }
    }
}
// ---------------------------------------------------------------------------
// Non-Windows: there is no equivalent general-purpose public interface, so the
// slot is hidden in the UI and every call is an explicit refusal (SS82).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
mod platform {
    use std::path::Path;
    use std::sync::mpsc;

    use super::{MenuError, MenuOutcome, MenuRequest, VerbInfo};

    /// Zero-sized placeholder so the facade has one shape on every platform.
    #[derive(Default)]
    pub(super) struct Inner;

    pub(super) fn new() -> Result<Inner, MenuError> {
        Err(MenuError::Unsupported)
    }

    impl Inner {
        pub(super) fn show(&self, _request: &MenuRequest) -> Result<(), MenuError> {
            Err(MenuError::Unsupported)
        }

        pub(super) fn probe(
            &self,
            _path: &Path,
        ) -> Result<mpsc::Receiver<Result<Vec<VerbInfo>, MenuError>>, MenuError> {
            Err(MenuError::Unsupported)
        }

        pub(super) fn poll(&self) -> Option<MenuOutcome> {
            None
        }

        pub(super) fn is_busy(&self) -> bool {
            false
        }

        pub(super) fn shutdown(&mut self) {}
    }
}

/// Handle on the dedicated STA shell-menu thread.
pub struct ShellMenu(platform::Inner);

impl ShellMenu {
    /// Starts the shell-menu thread. Call once at startup — never from a
    /// query path (SS82 forbids waiting on third-party extensions there).
    pub fn new() -> Result<Self, MenuError> {
        if !native_menu_supported() {
            // SS82: no equivalent public interface exists here, so the caller
            // hides the slot instead of us faking a menu.
            return Err(MenuError::Unsupported);
        }
        platform::new().map(Self)
    }

    /// Queues a menu and returns immediately (bounded queue: one menu at a
    /// time; a second request reports `Busy` instead of queuing up).
    pub fn show(&self, request: &MenuRequest) -> Result<(), MenuError> {
        validate(&request.path)?;
        self.0.show(request)
    }

    /// Queues a verb enumeration on the Shell thread and returns the reply
    /// channel. Never blocks: the caller polls `try_recv`, because a Shell
    /// extension may take arbitrarily long (SS82).
    pub fn probe(
        &self,
        path: &Path,
    ) -> Result<mpsc::Receiver<Result<Vec<VerbInfo>, MenuError>>, MenuError> {
        validate(path)?;
        self.0.probe(path)
    }

    /// Takes the finished outcome, if any. Never blocks.
    pub fn poll(&self) -> Option<MenuOutcome> {
        self.0.poll()
    }

    /// True while a menu is queued or being tracked.
    pub fn is_busy(&self) -> bool {
        self.0.is_busy()
    }
}

impl Drop for ShellMenu {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

/// True when this platform can show a real Shell object menu (SS80 capability
/// `NativeFileContextMenu`).
pub const fn native_menu_supported() -> bool {
    cfg!(windows)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        MenuError, ShellMenu, ascii_from_nul, is_dismissed, native_menu_supported, validate,
        verb_count_from_hr, verb_offset, wide_from_nul,
    };

    #[test]
    fn validate_rejects_relative_path() {
        assert_eq!(
            validate(Path::new("relative.txt")),
            Err(MenuError::NotAbsolute(std::path::PathBuf::from(
                "relative.txt"
            )))
        );
    }

    #[test]
    fn validate_rejects_missing_absolute_path_with_not_found() {
        let missing = std::env::current_dir()
            .unwrap()
            .join("no-such-shell-menu-target-ps-gui-test");
        assert_eq!(validate(&missing), Err(MenuError::NotFound(missing)));
    }

    #[test]
    fn verb_count_is_low_word_of_hresult() {
        assert_eq!(verb_count_from_hr(0x00000000), 0);
        assert_eq!(verb_count_from_hr(0x00000003), 3);
        assert_eq!(verb_count_from_hr(0x0001_0003), 3);
        assert_eq!(verb_count_from_hr(-1), 0xFFFF);
    }

    #[test]
    fn is_dismissed_is_zero_only() {
        assert!(is_dismissed(0));
        assert!(!is_dismissed(1));
        assert!(!is_dismissed(-1));
    }

    #[test]
    fn verb_offset_maps_within_handed_range_only() {
        assert_eq!(verb_offset(0), None);
        assert_eq!(verb_offset(1), Some(0));
        assert_eq!(verb_offset(2), Some(1));
        assert_eq!(verb_offset(0x7FFF), Some(0x7FFF - 1));
        assert_eq!(verb_offset(0x8000), None);
        assert_eq!(verb_offset(u32::MAX), None);
    }

    #[test]
    fn wide_from_nul_truncates_at_nul_and_max() {
        assert_eq!(wide_from_nul(&[b'c' as u16, 0, b'x' as u16], 8), "c");
        assert_eq!(wide_from_nul(&[b'a' as u16, b'b' as u16], 8), "ab");
        assert_eq!(wide_from_nul(&[b'a' as u16, b'b' as u16, 0], 1), "a");
    }

    #[test]
    fn ascii_from_nul_drops_non_ascii() {
        assert_eq!(ascii_from_nul(b"open\0rest", 16), "open");
        assert_eq!(ascii_from_nul(b"a\xffb", 16), "ab");
        assert_eq!(ascii_from_nul(b"abcdef", 3), "abc");
    }

    #[test]
    fn probe_rejects_relative_path_before_touching_the_shell_thread() {
        let gate = ShellMenu::new();
        if !native_menu_supported() {
            assert!(matches!(gate, Err(MenuError::Unsupported)));
            return;
        }
        let menu = gate.expect("STA shell-menu thread");
        let err = menu.probe(Path::new("relative.txt")).unwrap_err();
        assert!(matches!(err, MenuError::NotAbsolute(_)));
    }

    #[test]
    fn menu_error_messages_are_user_facing() {
        assert_eq!(MenuError::Busy.to_string(), "系统右键菜单正忙");
        assert!(
            MenuError::Unsupported
                .to_string()
                .contains("本平台不支持系统右键菜单")
        );
        assert!(MenuError::NoContextMenu.to_string().contains("扩展菜单"));
        assert!(MenuError::ThreadGone.to_string().contains("线程已结束"));
        assert!(MenuError::Timeout.to_string().contains("超时"));
        assert!(
            MenuError::Com { hr: -2_147_024_893 }
                .to_string()
                .contains("hresult")
        );
        let path = Path::new("C:\\missing.txt");
        assert!(
            MenuError::NotAbsolute(path.to_path_buf())
                .to_string()
                .contains("missing.txt")
        );
        assert!(
            MenuError::NotFound(path.to_path_buf())
                .to_string()
                .contains("已不存在")
        );
    }

    #[test]
    fn native_menu_supported_matches_platform() {
        assert_eq!(native_menu_supported(), cfg!(windows));
    }

    /// Scratch for the real-shell probe (repo `_tmp`, AGENTS.md 15).
    fn probe_scratch() -> std::path::PathBuf {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir.ancestors().nth(2).expect("workspace root");
        root.join("_tmp")
            .join("tests")
            .join("ps-gui")
            .join("shell-probe")
    }

    /// Real-component probe (AGENTS.md 11): the whole `QueryContextMenu` chain
    /// against a file that certainly exists, so a broken PIDL / context-menu
    /// handoff fails here instead of inside a right-click. Ignored by default
    /// because it executes third-party shell extension code in-process and needs
    /// a desktop session; run it with `cargo test -p ps-gui -- --ignored`.
    #[test]
    #[ignore = "runs third-party shell extensions; --ignored on a desktop session"]
    fn probe_enumerates_verbs_of_a_real_file() {
        let dir = probe_scratch();
        std::fs::create_dir_all(&dir).expect("create probe scratch");
        let file = dir.join("probe-target.txt");
        std::fs::write(&file, b"ps-gui real shell probe target\n").expect("write probe target");
        let menu = ShellMenu::new().expect("STA shell-menu thread");
        let receiver = menu.probe(&file).expect("probe accepted");
        let reply = receiver
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("probe reply within 20s");
        let verbs = match reply {
            Ok(verbs) => verbs,
            Err(err) => panic!("shell probe of {} failed: {err}", file.display()),
        };
        for verb in verbs.iter().take(12) {
            println!(
                "probe verb offset={} verb={} title={}",
                verb.offset, verb.verb, verb.title
            );
        }
        assert!(
            !verbs.is_empty(),
            "the Shell returned no verbs for {}",
            file.display()
        );
    }
}
