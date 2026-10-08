use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, SHOpenFolderAndSelectItems, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, SW_SHOWNORMAL};

use super::{ShellAction, TerminalPreference};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ShellBatchOutcome {
    pub(super) succeeded: usize,
    pub(super) failed: usize,
    pub(super) last_error: Option<String>,
}

pub(super) fn shell_batch_outcome<I>(results: I) -> ShellBatchOutcome
where
    I: IntoIterator<Item = Result<(), String>>,
{
    let mut outcome = ShellBatchOutcome {
        succeeded: 0,
        failed: 0,
        last_error: None,
    };
    for result in results {
        match result {
            Ok(()) => outcome.succeeded = outcome.succeeded.saturating_add(1),
            Err(error) => {
                outcome.failed = outcome.failed.saturating_add(1);
                outcome.last_error = Some(error);
            }
        }
    }
    outcome
}

pub(super) fn shell_batch_status(action: &ShellAction, outcome: &ShellBatchOutcome) -> String {
    let total = outcome.succeeded.saturating_add(outcome.failed);
    let success_text = match action {
        ShellAction::Open => format!("已打开 {} 项", outcome.succeeded),
        ShellAction::Reveal => format!("已在文件管理器中定位 {} 项", outcome.succeeded),
        ShellAction::NativeMenu => format!("已显示 {} 个系统右键菜单", outcome.succeeded),
        ShellAction::Terminal(_) | ShellAction::CustomTerminal(_) => {
            format!("已打开 {} 个终端", outcome.succeeded)
        }
    };
    if outcome.failed == 0 {
        return success_text;
    }
    if outcome.succeeded == 0 {
        return format!(
            "0/{total} 项处理成功：{}",
            outcome.last_error.as_deref().unwrap_or("未知错误")
        );
    }
    format!(
        "{}/{} 项处理成功：{}",
        outcome.succeeded,
        total,
        outcome.last_error.as_deref().unwrap_or("未知错误")
    )
}

pub(super) fn display_shell_action(action: &ShellAction) -> &'static str {
    match action {
        ShellAction::Open => "打开文件",
        ShellAction::Reveal => "在文件管理器中显示",
        ShellAction::NativeMenu => "系统右键菜单",
        ShellAction::Terminal(_) => "在此处打开终端",
        ShellAction::CustomTerminal(_) => "打开自定义终端",
    }
}

pub(super) fn explorer_shell_path(path: &Path) -> PathBuf {
    let text = path.as_os_str().to_string_lossy();
    let stripped = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let stripped = if let Some(unc) = stripped.strip_prefix(r"UNC\") {
        format!(r"\\{unc}")
    } else {
        stripped.to_owned()
    };
    PathBuf::from(stripped)
}

pub(super) fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn shell_open(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    let wide = wide_path(path);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(format!("ShellExecute 失败（{}）", result as isize))
    } else {
        Ok(())
    }
}

pub(super) fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("路径不存在：{}", path.display()));
    }
    let _com = win_context_menu::init_com().map_err(|error| error.to_string())?;
    let absolute = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let wide = wide_path(&absolute);
    let pidl = unsafe { ILCreateFromPathW(wide.as_ptr()) };
    if pidl.is_null() {
        return Err(format!("无法解析路径：{}", absolute.display()));
    }
    let result = unsafe { SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0) };
    unsafe { CoTaskMemFree(pidl.cast()) };
    if result == 0 {
        return Ok(());
    }
    let shell_path = explorer_shell_path(&absolute);
    let params = wide_utf16(&format!("/select,\"{}\"", shell_path.display()));
    let explorer = wide_utf16("explorer.exe");
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            explorer.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(format!("Explorer 定位失败（{}）", result as isize))
    } else {
        Ok(())
    }
}

pub(super) fn open_terminal_here(
    path: &Path,
    preference: TerminalPreference,
) -> Result<(), String> {
    let cwd = if path.is_dir() {
        path
    } else {
        path.parent().ok_or("路径没有父目录")?
    };
    if !cwd.is_dir() {
        return Err(format!("目录不存在：{}", cwd.display()));
    }
    if preference == TerminalPreference::WindowsTerminal {
        if let Some(terminal) = find_windows_terminal() {
            return std::process::Command::new(terminal)
                .arg("-d")
                .arg(cwd)
                .spawn()
                .map(|_| ())
                .map_err(|error| format!("Windows Terminal 启动失败：{error}"));
        }
        return Err("找不到 Windows Terminal".to_owned());
    }
    let shell = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
    std::process::Command::new(shell)
        .arg("/K")
        .current_dir(cwd)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("终端启动失败：{error}"))
}

pub(super) fn native_context_menu(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    let guard = win_context_menu::init_com().map_err(|error| error.to_string())?;
    let items = win_context_menu::ShellItems::from_path(path).map_err(|error| error.to_string())?;
    let menu = win_context_menu::ContextMenu::new(items)
        .map_err(|error| error.to_string())?
        .extended(unsafe { (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0 });
    let mut cursor = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut cursor) } == 0 {
        return Err("获取光标位置失败".to_owned());
    }
    if let Some(selected) = menu
        .show_at(cursor.x, cursor.y)
        .map_err(|error| error.to_string())?
    {
        selected.execute().map_err(|error| error.to_string())?;
    }
    drop(guard);
    Ok(())
}

pub(super) fn find_windows_terminal() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join("wt.exe"))
        .find(|candidate| candidate.is_file())
}
