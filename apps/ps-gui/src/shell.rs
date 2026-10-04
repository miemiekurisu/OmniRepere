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
    /// `Open Terminal Here` could not be launched (all platforms, doc S83).
    Terminal(String),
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
            ShellError::Terminal(message) => write!(f, "无法启动终端: {message}"),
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

/// macOS reveal: `open -R` is the public CLI equivalent of
/// `NSWorkspace.activateFileViewerSelectingURLs` (S81.2) and selects the
/// target in Finder. No Objective-C runtime dependency is introduced.
#[cfg(target_os = "macos")]
fn reveal_impl(spec: &RevealSpec) -> Result<(), ShellError> {
    match std::process::Command::new("open")
        .arg("-R")
        .arg(&spec.select)
        .spawn()
    {
        Ok(_) => Ok(()),
        Err(err) => Err(ShellError::OpenCommand(err.to_string())),
    }
}

/// Linux reveal (S81.3): prefer D-Bus `FileManager1.ShowItems`; on any
/// failure degrade to "open the parent folder" with the desktop default,
/// which is explicitly allowed to lose the selection.
#[cfg(target_os = "linux")]
fn reveal_impl(spec: &RevealSpec) -> Result<(), ShellError> {
    if show_items_dbus(&spec.select).is_ok() {
        return Ok(());
    }
    open_via("xdg-open", &spec.folder)
}

/// Best-effort D-Bus ShowItems through an existing bus client binary; the
/// first available client wins and any failure means "degrade".
#[cfg(target_os = "linux")]
fn show_items_dbus(target: &Path) -> Result<(), ShellError> {
    let uri = format!("file://{}", target.display());
    let payload = format!("[\"{uri}\"]");
    for (program, mut args) in [
        (
            "gdbus",
            vec![
                "call".to_owned(),
                "--session".to_owned(),
                "--dest".to_owned(),
                "org.freedesktop.FileManager1".to_owned(),
                "--object-path".to_owned(),
                "/org/freedesktop/FileManager1".to_owned(),
                "--method".to_owned(),
                "org.freedesktop.FileManager1.ShowItems".to_owned(),
                payload.clone(),
                String::new(),
            ],
        ),
        (
            "dbus-send",
            vec![
                "--session".to_owned(),
                "--print-reply".to_owned(),
                "--dest=org.freedesktop.FileManager1".to_owned(),
                "/org/freedesktop/FileManager1".to_owned(),
                "org.freedesktop.FileManager1.ShowItems".to_owned(),
                format!("array:string:{uri}"),
                "string:".to_owned(),
            ],
        ),
    ] {
        let status = std::process::Command::new(program)
            .args(&mut args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if let Ok(status) = status {
            if status.success() {
                return Ok(());
            }
        }
    }
    Err(ShellError::OpenCommand(
        "FileManager1.ShowItems unavailable".to_owned(),
    ))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn reveal_impl(_spec: &RevealSpec) -> Result<(), ShellError> {
    Err(ShellError::UnsupportedPlatform)
}

// ---------------------------------------------------------------- S80/S83 --

/// Which abstract shell verbs this platform really implements (doc S80: the
/// UI must only offer capabilities that exist; no fake menus, no simulated
/// keystrokes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// OS default handler for a file/directory.
    pub open_target: bool,
    /// Reveal in the file manager *and* select the target (S81).
    pub reveal_and_select: bool,
    /// Native `IContextMenu` host (Windows only, S82).
    pub native_context_menu: bool,
    /// Launch a terminal with the target directory as CWD (S83).
    pub open_terminal_here: bool,
    /// Tray / menu-bar resident entry (S84).
    pub tray: bool,
    /// Global summon hotkey (S85).
    pub global_hotkey: bool,
}

/// The capability table for the current platform.
pub fn capabilities() -> Capabilities {
    #[cfg(windows)]
    {
        Capabilities {
            open_target: true,
            reveal_and_select: true,
            native_context_menu: true,
            open_terminal_here: true,
            tray: true,
            global_hotkey: true,
        }
    }
    #[cfg(target_os = "macos")]
    {
        Capabilities {
            open_target: true,
            reveal_and_select: true,
            native_context_menu: false,
            open_terminal_here: true,
            tray: true,
            global_hotkey: true,
        }
    }
    #[cfg(target_os = "linux")]
    {
        Capabilities {
            open_target: true,
            // ShowItems selects; the documented fallback only opens the
            // parent, so selection is best-effort, hence `false` here only
            // when no provider exists (the UI keeps the item visible because
            // the degrade is part of the contract, S81.3).
            reveal_and_select: true,
            native_context_menu: false,
            open_terminal_here: true,
            tray: true,
            global_hotkey: true,
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        Capabilities {
            open_target: false,
            reveal_and_select: false,
            native_context_menu: false,
            open_terminal_here: false,
            tray: false,
            global_hotkey: false,
        }
    }
}

/// One-line user-facing reason string for the Advanced/diagnostics panel.
pub fn capability_notes() -> [(&'static str, bool, &'static str); 6] {
    let caps = capabilities();
    [
        ("OpenTarget", caps.open_target, "系统默认程序打开"),
        (
            "RevealAndSelect",
            caps.reveal_and_select,
            "文件管理器中显示并选中",
        ),
        (
            "NativeFileContextMenu",
            caps.native_context_menu,
            "系统右键菜单（仅 Windows 原生）",
        ),
        (
            "OpenTerminalHere",
            caps.open_terminal_here,
            "在此处打开终端",
        ),
        ("Tray", caps.tray, "系统托盘常驻"),
        ("GlobalHotkey", caps.global_hotkey, "全局呼出快捷键"),
    ]
}

/// S83 target-directory rule: a directory is its own CWD, a file uses its
/// parent; a path without a parent falls back to itself.
pub fn terminal_cwd(path: &Path) -> PathBuf {
    if path.is_dir() {
        return path.to_path_buf();
    }
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => path.to_owned(),
    }
}

/// Splits a custom terminal command line into program + fixed arguments.
/// Double quotes group a token; at most [`MAX_TERMINAL_ARGS`] arguments after
/// the program (extra tokens are ignored, never queued); `None` when nothing
/// usable remains. The target path is NEVER part of this
/// string (it is passed as the child process CWD instead, S83 safety).
pub const MAX_TERMINAL_ARGS: usize = 16;

/// Parses a custom command line into (program, args).
pub fn split_command_line(raw: &str) -> Option<(String, Vec<String>)> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    // The cap counts arguments, so the slot budget is program + arguments.
    // The previous `> MAX` check inside the loop plus the trailing `pushed`
    // rule made the bound non-monotonic: exactly MAX arguments lost one.
    let limit = MAX_TERMINAL_ARGS.saturating_add(1);
    for ch in raw.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                    if tokens.len() >= limit {
                        break;
                    }
                }
            }
            c => current.push(c),
        }
    }
    // A trailing token outside quotes still fits while a slot is free.
    if !current.is_empty() && tokens.len() < limit {
        tokens.push(current);
    }
    if tokens.is_empty() {
        return None;
    }
    let program = tokens.remove(0);
    if program.is_empty() {
        return None;
    }
    Some((program, tokens))
}

/// Launches a terminal whose working directory is `terminal_cwd(target)`.
pub fn open_terminal_here(
    target: &Path,
    pref: &crate::settings::TerminalPref,
) -> Result<(), ShellError> {
    // A vanished hit (stale index) must not launch a terminal in whatever
    // folder happens to be left; report it instead (SS31, SS83).
    if !target.exists() {
        return Err(ShellError::NotFound(target.to_path_buf()));
    }
    let cwd = terminal_cwd(target);
    if !cwd.exists() {
        return Err(ShellError::NotFound(cwd));
    }
    open_terminal_impl(&cwd, pref)
}

/// Whether a configured terminal can be launched without running it first.
pub fn terminal_available(pref: &crate::settings::TerminalPref) -> bool {
    use crate::settings::TerminalPref;

    match pref {
        TerminalPref::SystemDefault => true,
        TerminalPref::WindowsTerminal => cfg!(windows) && executable_on_path("wt.exe"),
        TerminalPref::Custom(raw) => {
            let Some((program, _args)) = split_command_line(raw) else {
                return false;
            };
            let path = std::path::Path::new(&program);
            if path.components().count() > 1 {
                path.is_file()
            } else {
                executable_on_path(&program)
            }
        }
    }
}

#[must_use]
pub fn terminal_command_suggestions() -> Vec<String> {
    #[cfg(windows)]
    {
        vec![
            "pwsh.exe".to_owned(),
            "powershell.exe".to_owned(),
            "cmd.exe".to_owned(),
        ]
    }
    #[cfg(not(windows))]
    {
        known_terminals()
            .into_iter()
            .map(|candidate| {
                let mut parts = vec![candidate.program.to_owned()];
                parts.extend(candidate.before_dir.iter().map(|part| (*part).to_owned()));
                parts.join(" ")
            })
            .collect()
    }
}

fn executable_on_path(program: &str) -> bool {
    #[cfg(windows)]
    {
        if !program.ends_with(".exe") {
            return false;
        }
    }
    let Some(search_path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&search_path)
        .map(|directory| directory.join(program))
        .any(|candidate| candidate.is_file())
}

#[cfg(windows)]
fn open_terminal_impl(cwd: &Path, pref: &crate::settings::TerminalPref) -> Result<(), ShellError> {
    use std::process::Command;

    use crate::settings::TerminalPref;

    match pref {
        TerminalPref::WindowsTerminal => spawn_logged(
            Command::new("wt.exe").arg("-d").arg(cwd).current_dir(cwd),
            "wt.exe",
        ),
        TerminalPref::Custom(raw) => {
            let Some((program, args)) = split_command_line(raw) else {
                return Err(ShellError::Terminal("自定义终端命令为空".to_owned()));
            };
            spawn_logged(
                Command::new(program).args(&args).current_dir(cwd),
                "自定义终端",
            )
        }
        TerminalPref::SystemDefault => {
            // S83: the system shell with an explicit CWD; conhost/the default
            // terminal host takes over presentation.
            let shell =
                std::env::var_os("COMSPEC").unwrap_or_else(|| std::ffi::OsString::from("cmd.exe"));
            spawn_logged(
                Command::new(shell).arg("/K").current_dir(cwd),
                "系统默认终端",
            )
        }
    }
}

#[cfg(not(windows))]
fn open_terminal_impl(cwd: &Path, pref: &crate::settings::TerminalPref) -> Result<(), ShellError> {
    use std::process::Command;

    use crate::settings::TerminalPref;

    if let TerminalPref::Custom(raw) = pref {
        let Some((program, args)) = split_command_line(raw) else {
            return Err(ShellError::Terminal("自定义终端命令为空".to_owned()));
        };
        return spawn_logged(
            Command::new(program).args(&args).current_dir(cwd),
            "自定义终端",
        );
    }
    if let TerminalPref::WindowsTerminal = pref {
        return Err(ShellError::UnsupportedAction("Windows Terminal"));
    }
    // S83 ordered fallback list; first success wins, nothing is guessed.
    let mut last = String::from("没有可用的终端程序");
    for candidate in known_terminals() {
        let mut command = Command::new(candidate.program);
        command.args(candidate.before_dir);
        if candidate.passes_dir() {
            command.arg(cwd);
        }
        // Every candidate also inherits the process CWD, so even a terminal
        // without a directory flag starts in the target folder (S83).
        command.current_dir(cwd);
        match command.spawn() {
            Ok(_) => return Ok(()),
            Err(err) => last = format!("{}: {err}", candidate.program),
        }
    }
    Err(ShellError::Terminal(last))
}

/// One candidate terminal and how it receives a working directory.
#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCandidate {
    /// Executable name.
    pub program: &'static str,
    /// Arguments emitted before the directory (may be empty).
    pub before_dir: &'static [&'static str],
    /// True when the directory is a plain positional argument.
    pub dir_positional: bool,
}

#[cfg(not(windows))]
impl TerminalCandidate {
    /// Whether the working directory is passed explicitly (otherwise the
    /// child inherits it from `current_dir`).
    pub fn passes_dir(&self) -> bool {
        self.dir_positional || !self.before_dir.is_empty()
    }
}

/// Ordered candidate terminals per platform (doc S83 fallback chains).
#[cfg(not(windows))]
pub fn known_terminals() -> Vec<TerminalCandidate> {
    #[cfg(target_os = "linux")]
    {
        vec![
            TerminalCandidate {
                program: "xdg-terminal-exec",
                before_dir: &["--dir"],
                dir_positional: false,
            },
            TerminalCandidate {
                program: "gnome-terminal",
                before_dir: &["--working-directory"],
                dir_positional: false,
            },
            TerminalCandidate {
                program: "konsole",
                before_dir: &["--workdir"],
                dir_positional: false,
            },
            TerminalCandidate {
                program: "xfce4-terminal",
                before_dir: &["--working-directory"],
                dir_positional: false,
            },
            TerminalCandidate {
                program: "x-terminal-emulator",
                before_dir: &[],
                dir_positional: false,
            },
        ]
    }
    #[cfg(target_os = "macos")]
    {
        vec![TerminalCandidate {
            program: "open",
            before_dir: &["-a", "Terminal"],
            dir_positional: true,
        }]
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Vec::new()
    }
}

/// Spawns and maps the failure into `ShellError::Terminal` with the program
/// name so the Settings "test" button can show something actionable.
fn spawn_logged(command: &mut std::process::Command, label: &str) -> Result<(), ShellError> {
    match command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => Ok(()),
        Err(err) => Err(ShellError::Terminal(format!("{label}: {err}"))),
    }
}

/// Opens a hit with the OS default handler (doc §20 Primary Action).
/// Windows uses `ShellExecuteW`; macOS/Linux spawn `open`/`xdg-open`.
pub fn open(path: &Path) -> Result<(), ShellError> {
    if !path.exists() {
        return Err(ShellError::NotFound(path.to_owned()));
    }
    open_impl(path)
}

/// Opens a hit with the OS default handler, optionally seeking to a media
/// timestamp (doc §40.3 "Segment Jump"). When `secs` is `Some`, the file is
/// handed to the default player with a seek argument when the player is a
/// known seek-capable one (VLC / MPC-HC / MPC-BE / PotPlayer / mpv /
/// mplayer / ffplay); any resolution failure or unknown player degrades to
/// a plain open — the jump is best-effort by design ("平台播放器支持时").
pub fn open_at(path: &Path, secs: Option<u32>) -> Result<(), ShellError> {
    match secs {
        None => open(path),
        Some(secs) => {
            if !path.exists() {
                return Err(ShellError::NotFound(path.to_owned()));
            }
            open_at_impl(path, secs)
        }
    }
}

/// The seek arguments for one known player; `None` for unknown handlers so
/// the caller falls back to a plain open. Researched against VLC
/// `--start-time=` (VideoLAN wiki), MPC-HC/BE `/startpos hh:mm:ss`
/// (SuperUser #1121625), PotPlayer `/seek=` (FreeTube issue #2005), mpv
/// `--start=+` (mpv manual). Argument placement follows each player's
/// documented order (options before the file for VLC/mpv, after for
/// MPC/PotPlayer).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SeekCommand {
    /// Arguments placed BEFORE the file path.
    before: Vec<String>,
    /// Arguments placed AFTER the file path.
    after: Vec<String>,
}

fn player_seek_args(exe: &Path, secs: u32) -> Option<SeekCommand> {
    let name = exe.file_stem()?.to_str()?.to_ascii_lowercase();
    if name == "vlc" {
        return Some(SeekCommand {
            before: vec![format!("--start-time={secs}")],
            after: Vec::new(),
        });
    }
    if name.starts_with("mpc-hc") || name.starts_with("mpc-be") {
        return Some(SeekCommand {
            before: Vec::new(),
            after: vec!["/startpos".to_owned(), hms(secs)],
        });
    }
    if name.starts_with("potplayermini") {
        return Some(SeekCommand {
            before: Vec::new(),
            after: vec![format!("/seek={secs}")],
        });
    }
    if name == "mpv" {
        return Some(SeekCommand {
            before: vec![format!("--start=+{secs}")],
            after: Vec::new(),
        });
    }
    if name == "mplayer" || name == "ffplay" {
        return Some(SeekCommand {
            before: vec!["-ss".to_owned(), secs.to_string()],
            after: Vec::new(),
        });
    }
    None
}

/// Seconds → "HH:MM:SS" (the /startpos argument shape for MPC-HC/BE).
fn hms(secs: u32) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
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

/// Windows Segment Jump: resolve the default handler for the file and, when
/// it is a known seek-capable player, spawn it with the timestamp; unknown
/// or unresolvable handlers degrade to the plain open. The registry tail is
/// read-only best-effort: any failure just means "no jump".
#[cfg(windows)]
fn open_at_impl(path: &Path, secs: u32) -> Result<(), ShellError> {
    if let Some(exe) = default_handler_exe(path)
        && let Some(seek) = player_seek_args(&exe, secs)
    {
        let mut command = std::process::Command::new(&exe);
        command.args(&seek.before);
        command.arg(path);
        command.args(&seek.after);
        if command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
        // The registered exe may be stale; degrade to the plain open.
    }
    open_impl(path)
}

/// Best-effort default-handler executable for `path` from the registry:
/// HKCU `FileExts\.<ext>\UserChoice` ProgId (the user's pinned choice),
/// falling back to the HKCR class association, then the open command's
/// first token. `None` on any miss — the caller then plain-opens.
#[cfg(windows)]
fn default_handler_exe(path: &Path) -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry as Reg;

    let ext = path.extension()?.to_str()?;
    let user_choice =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}\UserChoice");
    let prog_id = reg_read_string(Reg::HKEY_CURRENT_USER, &user_choice, "ProgId")
        .or_else(|| reg_read_string(Reg::HKEY_CLASSES_ROOT, &format!(".{ext}"), ""))?;
    let command = reg_read_string(
        Reg::HKEY_CLASSES_ROOT,
        &format!(r"{prog_id}\shell\open\command"),
        "",
    )?;
    parse_command_exe(&command)
}

/// Reads one REG_SZ value ("" reads the key's default value); `None` on any
/// registry miss. Read-only, bounded to a 1 KiB buffer (the open command
/// strings are short; a longer value is truncated, still usable).
#[cfg(windows)]
fn reg_read_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
    value: &str,
) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Registry as Reg;

    let subkey_wide: Vec<u16> = std::ffi::OsStr::new(subkey)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let value_wide: Vec<u16> = std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut key: Reg::HKEY = std::ptr::null_mut();
    // SAFETY: subkey_wide is a NUL-terminated wide string owned here;
    // KEY_READ only reads; the handle (when opened) is closed below.
    let status =
        unsafe { Reg::RegOpenKeyExW(root, subkey_wide.as_ptr(), 0, Reg::KEY_READ, &mut key) };
    if status != 0 {
        return None;
    }
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: `key` is a live open key from RegOpenKeyExW; value_wide is
    // NUL-terminated; `buf` is owned mutable storage of the declared size;
    // a null value name reads the key's default value.
    let status = unsafe {
        Reg::RegQueryValueExW(
            key,
            if value.is_empty() {
                std::ptr::null()
            } else {
                value_wide.as_ptr()
            },
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    // SAFETY: `key` is still the live handle from RegOpenKeyExW.
    unsafe { Reg::RegCloseKey(key) };
    if status != 0 {
        return None;
    }
    let count = usize::try_from(len / 2).unwrap_or(buf.len());
    Some(
        String::from_utf16_lossy(&buf[..count.min(buf.len())])
            .trim_end_matches('\0')
            .to_owned(),
    )
}

/// First token of a shell open-command string, honoring double quotes
/// (`"C:\Program Files\App\app.exe" "%1"` → `C:\Program Files\App\app.exe`).
#[cfg(windows)]
fn parse_command_exe(command: &str) -> Option<PathBuf> {
    let trimmed = command.trim();
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return Some(PathBuf::from(&after_quote[..end]));
    }
    let first = trimmed.split_whitespace().next()?;
    if first.is_empty() {
        return None;
    }
    Some(PathBuf::from(first))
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

/// Non-Windows Segment Jump: search PATH for a known seek-capable player and
/// spawn it with the timestamp; none found degrades to the plain open.
#[cfg(not(windows))]
fn open_at_impl(path: &Path, secs: u32) -> Result<(), ShellError> {
    for program in ["vlc", "mpv", "mplayer", "ffplay"] {
        if let Some(exe) = find_on_path(program)
            && let Some(seek) = player_seek_args(&exe, secs)
        {
            let mut command = std::process::Command::new(&exe);
            command.args(&seek.before);
            command.arg(path);
            command.args(&seek.after);
            if command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    open_impl(path)
}

#[cfg(not(windows))]
fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| {
            std::fs::metadata(candidate)
                .map(|meta| meta.is_file())
                .unwrap_or(false)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use crate::settings::TerminalPref;

    /// Repo-internal tmp for tests (doc §15): `<repo>/_tmp/tests/ps-gui/`.
    fn tmp_path(leaf: &str) -> PathBuf {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir.ancestors().nth(2).expect("workspace root");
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
    fn open_rejects_missing_file_before_shell() {
        let missing = tmp_path("open-missing.txt");
        let _ = fs::remove_file(&missing);
        assert!(matches!(open(&missing), Err(ShellError::NotFound(_))));
        assert!(matches!(
            open_at(&missing, Some(0)),
            Err(ShellError::NotFound(_))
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

    #[test]
    fn player_seek_args_cover_known_players() {
        let vlc = player_seek_args(Path::new("vlc.exe"), 90).expect("vlc");
        assert_eq!(vlc.before, vec!["--start-time=90"]);
        assert!(vlc.after.is_empty());

        let mpc = player_seek_args(Path::new("mpc-hc64.exe"), 5_102).expect("mpc-hc");
        assert!(mpc.before.is_empty());
        assert_eq!(mpc.after, vec!["/startpos", "01:25:02"]);

        let be = player_seek_args(Path::new("mpc-be.exe"), 5_102).expect("mpc-be");
        assert_eq!(be.after, vec!["/startpos", "01:25:02"]);

        let pot = player_seek_args(Path::new("PotPlayerMini64.exe"), 5_102).expect("pot");
        assert!(pot.before.is_empty());
        assert_eq!(pot.after, vec!["/seek=5102"]);

        let mpv = player_seek_args(Path::new("mpv"), 90).expect("mpv");
        assert_eq!(mpv.before, vec!["--start=+90"]);
        assert!(mpv.after.is_empty());

        let mplayer = player_seek_args(Path::new("mplayer"), 90).expect("mplayer");
        assert_eq!(mplayer.before, vec!["-ss", "90"]);

        // Unknown handler: the caller must degrade to a plain open.
        assert!(player_seek_args(Path::new("wmplayer.exe"), 90).is_none());
        assert!(player_seek_args(Path::new("notepad.exe"), 90).is_none());
    }

    #[test]
    fn hms_formats_media_clock() {
        assert_eq!(hms(0), "00:00:00");
        assert_eq!(hms(59), "00:00:59");
        assert_eq!(hms(60), "00:01:00");
        assert_eq!(hms(3_599), "00:59:59");
        assert_eq!(hms(3_600), "01:00:00");
        assert_eq!(hms(5_102), "01:25:02");
        // u32 covers ~49 days of media; hours grow unbounded.
        assert_eq!(hms(86_400 * 9), "216:00:00");
    }

    #[cfg(windows)]
    #[test]
    fn parse_command_exe_extracts_the_first_token() {
        assert_eq!(
            parse_command_exe(r#""C:\Program Files\VideoLAN\VLC\vlc.exe" "%1""#),
            Some(PathBuf::from(r"C:\Program Files\VideoLAN\VLC\vlc.exe"))
        );
        assert_eq!(
            parse_command_exe(r#"C:\Tools\mpc-hc.exe "file" /startpos 00:01:00"#),
            Some(PathBuf::from(r"C:\Tools\mpc-hc.exe"))
        );
        assert_eq!(parse_command_exe(""), None);
        assert_eq!(parse_command_exe("   "), None);
    }

    /// open_at(None) must be exactly the plain open: no seek machinery.
    #[test]
    fn open_at_without_timestamp_opens_plainly() {
        // A plain-open on a nonexistent path surfaces the same error shape
        // as open() would on this platform (Windows: ShellExecuteW error
        // code; others: OpenCommand/UnsupportedPlatform).
        let ghost = tmp_path("ghost-open-at.txt");
        let plain = open(&ghost);
        let via_at = open_at(&ghost, None);
        assert_eq!(plain.is_ok(), via_at.is_ok(), "{plain:?} vs {via_at:?}");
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

    // ---- SS83 "Open Terminal Here" ---------------------------------------

    #[test]
    fn terminal_cwd_is_the_directory_itself_or_the_parent() {
        let dir = tmp_path("term-cwd");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        fs::write(&file, b"x").unwrap();
        assert_eq!(terminal_cwd(&dir), dir, "a directory is its own CWD");
        assert_eq!(terminal_cwd(&file), dir, "a file uses its parent");
        // No usable parent: the path itself, so the caller still reports the
        // target instead of launching inside an arbitrary directory.
        assert_eq!(
            terminal_cwd(Path::new("loose.txt")),
            PathBuf::from("loose.txt")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn split_command_line_groups_quoted_tokens() {
        assert_eq!(
            split_command_line("wt.exe -d tab"),
            Some(("wt.exe".to_owned(), vec!["-d".to_owned(), "tab".to_owned()]))
        );
        let quoted = split_command_line("\"C:\\Program Files\\tm.exe\" -w 0").unwrap();
        assert_eq!(quoted.0, r"C:\Program Files\tm.exe");
        assert_eq!(quoted.1, vec!["-w".to_owned(), "0".to_owned()]);
        assert_eq!(
            split_command_line("only.exe").unwrap(),
            ("only.exe".to_owned(), Vec::new())
        );
    }

    #[test]
    fn split_command_line_rejects_usable_free_input() {
        assert_eq!(split_command_line(""), None);
        assert_eq!(split_command_line("   \t \n "), None);
    }

    #[test]
    fn split_command_line_bounds_arguments_at_the_maximum() {
        // Boundary -1 / boundary / boundary + N of MAX_TERMINAL_ARGS arguments
        // (the program token does not count towards the bound).
        let build = |count: usize| {
            let mut parts: Vec<String> = vec!["tm.exe".to_owned()];
            parts.extend((0..count).map(|index| format!("-a{index}")));
            parts.join(" ")
        };
        let below = split_command_line(&build(MAX_TERMINAL_ARGS - 1)).unwrap();
        assert_eq!(below.1.len(), MAX_TERMINAL_ARGS - 1);
        let exact = split_command_line(&build(MAX_TERMINAL_ARGS)).unwrap();
        assert_eq!(exact.1.len(), MAX_TERMINAL_ARGS);
        let above = split_command_line(&build(MAX_TERMINAL_ARGS + 4)).unwrap();
        assert!(
            above.1.len() <= MAX_TERMINAL_ARGS,
            "expected the cap, got {}",
            above.1.len()
        );
    }

    #[test]
    fn open_terminal_here_requires_an_existing_directory() {
        let missing = tmp_path("term-missing");
        let _ = fs::remove_dir_all(&missing);
        let err = open_terminal_here(&missing, &TerminalPref::SystemDefault)
            .expect_err("a vanished target must not launch anything");
        assert!(matches!(err, ShellError::NotFound(_)), "{err:?}");
        // The parent still exists, so only the target check can stop a
        // terminal from opening inside an unrelated folder.
        let vanished = missing.join("gone.txt");
        assert!(matches!(
            open_terminal_here(&vanished, &TerminalPref::SystemDefault),
            Err(ShellError::NotFound(_))
        ));
    }

    #[test]
    fn custom_terminal_needs_a_usable_command() {
        let dir = tmp_path("term-empty-cmd");
        fs::create_dir_all(&dir).unwrap();
        let blank = TerminalPref::Custom("   ".to_owned());
        let err =
            open_terminal_here(&dir, &blank).expect_err("an empty custom command must not spawn");
        assert!(matches!(err, ShellError::Terminal(_)), "{err:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn capability_notes_cover_the_six_documented_rows() {
        let notes = capability_notes();
        assert_eq!(notes.len(), 6);
        for (tag, _, note) in &notes {
            assert!(!tag.is_empty() && !note.is_empty(), "blank row {tag}");
        }
        assert!(notes.iter().any(|(tag, _, _)| *tag == "OpenTerminalHere"));
        assert!(
            notes
                .iter()
                .any(|(tag, _, _)| *tag == "NativeFileContextMenu")
        );
        // Only Windows has the native Shell menu; the terminal works anywhere.
        assert_eq!(
            notes
                .iter()
                .find(|(tag, _, _)| *tag == "NativeFileContextMenu")
                .map(|(_, ok, _)| *ok),
            Some(cfg!(windows))
        );
    }

    #[test]
    fn terminal_available_detects_system_and_valid_custom_executables() {
        assert!(terminal_available(&TerminalPref::SystemDefault));
        assert!(!terminal_available(&TerminalPref::Custom("   ".to_owned())));
        let path = tmp_path("terminal-available");
        #[cfg(windows)]
        let path = path.with_extension("exe");
        std::fs::write(&path, b"").unwrap();
        let custom = TerminalPref::Custom(path.to_string_lossy().into_owned());
        assert!(terminal_available(&custom));
    }

    #[test]
    fn terminal_suggestions_are_bounded_platform_commands() {
        let suggestions = terminal_command_suggestions();
        assert!(!suggestions.is_empty());
        assert!(suggestions.len() <= 5);
        assert!(
            suggestions
                .iter()
                .all(|command| { !command.trim().is_empty() && command.trim() == command })
        );
    }

    #[test]
    fn windows_terminal_is_windows_only() {
        assert_eq!(
            terminal_available(&TerminalPref::WindowsTerminal),
            cfg!(windows) && executable_on_path("wt.exe")
        );
    }
}
