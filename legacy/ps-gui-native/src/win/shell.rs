use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
    OFN_HIDEREADONLY, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows_sys::Win32::UI::Shell::{
    FO_COPY, FO_DELETE, FO_MOVE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR,
    FOF_NOERRORUI, FOF_SILENT, ILCreateFromPathW, SHFILEOPSTRUCTW, SHFileOperationW,
    SHOpenFolderAndSelectItems, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, SW_SHOWNORMAL};

use super::{ShellAction, TerminalPreference};

const TERMINAL_COMMAND_MAX_CHARS: usize = 512;
const TERMINAL_COMMAND_MAX_TOKENS: usize = 64;
const TERMINAL_COMMANDLINE_MAX_UTF16: usize = 32_767;

pub(super) fn normalize_terminal_command(raw: &str) -> Result<String, &'static str> {
    let command = raw.trim();
    if command.is_empty() {
        return Err("终端命令不能为空");
    }
    if command.chars().count() > TERMINAL_COMMAND_MAX_CHARS {
        return Err("终端命令过长");
    }
    if command.contains(['\0', '\r', '\n']) {
        return Err("终端命令包含非法换行或空字符");
    }
    Ok(command.to_owned())
}

pub(super) fn bounded_terminal_command(raw: &str) -> String {
    normalize_terminal_command(raw).unwrap_or_else(|_| String::new())
}

fn quoted_terminal_directory(directory: &Path) -> Result<String, &'static str> {
    let text = directory.as_os_str().to_string_lossy();
    if text.contains('"') {
        return Err("目录名包含非法引号");
    }
    Ok(format!("\"{text}\""))
}

fn custom_terminal_commandline(command: &str, directory: &Path) -> Result<String, &'static str> {
    let command = normalize_terminal_command(command)?;
    if !command.contains("{dir}") {
        return Ok(command);
    }
    let expanded = command.replace("{dir}", &quoted_terminal_directory(directory)?);
    if expanded.encode_utf16().count() > TERMINAL_COMMANDLINE_MAX_UTF16 {
        return Err("展开后的终端命令过长");
    }
    Ok(expanded)
}

fn parse_terminal_commandline(commandline: &str) -> Result<Vec<String>, &'static str> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut has_token = false;
    for character in commandline.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                has_token = true;
            }
            ' ' | '\t' if !quoted => {
                if has_token {
                    if tokens.len() >= TERMINAL_COMMAND_MAX_TOKENS {
                        return Err("终端命令参数过多");
                    }
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            _ => {
                current.push(character);
                has_token = true;
            }
        }
    }
    if quoted {
        return Err("终端命令引号未闭合");
    }
    if has_token {
        if tokens.len() >= TERMINAL_COMMAND_MAX_TOKENS {
            return Err("终端命令参数过多");
        }
        tokens.push(current);
    }
    if tokens.is_empty() {
        return Err("终端命令不能为空");
    }
    Ok(tokens)
}

pub(super) fn custom_terminal_launch(command: &str, directory: &Path) -> Result<(), String> {
    if !directory.is_dir() {
        return Err(format!("终端目录不存在：{}", directory.display()));
    }
    let commandline =
        custom_terminal_commandline(command, directory).map_err(|error| error.to_string())?;
    let tokens = parse_terminal_commandline(&commandline).map_err(|error| error.to_string())?;
    let Some((program, arguments)) = tokens.split_first() else {
        return Err("终端命令为空".to_owned());
    };
    std::process::Command::new(program)
        .args(arguments)
        .current_dir(directory)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("自定义终端启动失败：{error}"))
}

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
        ShellAction::OpenWith => format!("已打开 {} 个打开方式窗口", outcome.succeeded),
        ShellAction::Properties => format!("已打开 {} 个属性窗口", outcome.succeeded),
        ShellAction::Reveal => format!("已在文件管理器中定位 {} 项", outcome.succeeded),
        ShellAction::NativeMenu => format!("已显示 {} 个系统右键菜单", outcome.succeeded),
        ShellAction::Terminal(_) | ShellAction::CustomTerminal(_) => {
            format!("已打开 {} 个终端", outcome.succeeded)
        }
        ShellAction::CopyTo(_) => format!("已复制 {} 项", outcome.succeeded),
        ShellAction::MoveTo(_) => format!("已移动 {} 项", outcome.succeeded),
        ShellAction::MoveToTrash => format!("已将 {} 项移到回收站", outcome.succeeded),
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
        ShellAction::OpenWith => "打开方式…",
        ShellAction::Properties => "属性",
        ShellAction::Reveal => "在文件管理器中显示",
        ShellAction::NativeMenu => "系统右键菜单",
        ShellAction::Terminal(_) => "在此处打开终端",
        ShellAction::CustomTerminal(_) => "打开自定义终端",
        ShellAction::CopyTo(_) => "复制到…",
        ShellAction::MoveTo(_) => "移动到…",
        ShellAction::MoveToTrash => "移到回收站…",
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

pub(super) fn save_text_file_dialog(
    owner: HWND,
    title: &str,
    default_file_name: &str,
) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    let default_file: Vec<u16> = default_file_name
        .encode_utf16()
        .take(255)
        .chain(std::iter::once(0))
        .collect();
    buffer
        .iter_mut()
        .zip(default_file)
        .for_each(|(destination, source)| *destination = source);
    let filter: Vec<u16> = "文本文件\0*.txt\0所有文件\0*.*\0\0"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let extension: Vec<u16> = "txt".encode_utf16().chain(std::iter::once(0)).collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        hInstance: std::ptr::null_mut(),
        lpstrFilter: filter.as_ptr(),
        lpstrCustomFilter: std::ptr::null_mut(),
        nMaxCustFilter: 0,
        nFilterIndex: 1,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrFileTitle: std::ptr::null_mut(),
        nMaxFileTitle: 0,
        lpstrInitialDir: std::ptr::null(),
        lpstrTitle: title.as_ptr(),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_DONTADDTORECENT,
        nFileOffset: 0,
        nFileExtension: 0,
        lpstrDefExt: extension.as_ptr(),
        lCustData: 0,
        lpfnHook: None,
        lpTemplateName: std::ptr::null(),
        pvReserved: std::ptr::null_mut(),
        dwReserved: 0,
        FlagsEx: 0,
    };
    let accepted = unsafe { GetSaveFileNameW(&mut dialog) };
    if accepted == 0 {
        return None;
    }
    let length = buffer.iter().position(|character| *character == 0)?;
    if length == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..length])))
}

pub(super) fn open_file_dialog(owner: HWND, title: &str, filter: &str) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    let filter: Vec<u16> = filter.encode_utf16().chain(std::iter::once(0)).collect();
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        hInstance: std::ptr::null_mut(),
        lpstrFilter: filter.as_ptr(),
        lpstrCustomFilter: std::ptr::null_mut(),
        nMaxCustFilter: 0,
        nFilterIndex: 1,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrFileTitle: std::ptr::null_mut(),
        nMaxFileTitle: 0,
        lpstrInitialDir: std::ptr::null(),
        lpstrTitle: title.as_ptr(),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_DONTADDTORECENT,
        nFileOffset: 0,
        nFileExtension: 0,
        lpstrDefExt: std::ptr::null(),
        lCustData: 0,
        lpfnHook: None,
        lpTemplateName: std::ptr::null(),
        pvReserved: std::ptr::null_mut(),
        dwReserved: 0,
        FlagsEx: 0,
    };
    let accepted = unsafe { GetOpenFileNameW(&mut dialog) };
    if accepted == 0 {
        return None;
    }
    let length = buffer.iter().position(|character| *character == 0)?;
    if length == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..length])))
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

pub(super) fn shell_open_with(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    let wide = wide_path(path);
    let verb = wide_utf16("openas");
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(format!("打开方式失败（{}）", result as isize))
    } else {
        Ok(())
    }
}

pub(super) fn shell_properties(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    let wide = wide_path(path);
    let verb = wide_utf16("properties");
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(format!("属性窗口失败（{}）", result as isize))
    } else {
        Ok(())
    }
}

pub(super) fn move_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("路径不存在：{}", path.display()));
    }
    let mut from = wide_path(path);
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result != 0 || operation.fAnyOperationsAborted != 0 {
        return Err(format!("移到回收站失败（{result}）"));
    }
    Ok(())
}

fn shell_file_transfer(
    operation: u32,
    source_path: &Path,
    destination_path: &Path,
    error_label: &str,
) -> Result<(), String> {
    if !source_path.exists() {
        return Err(format!("源文件不存在：{}", source_path.display()));
    }
    if !source_path.is_file() {
        return Err(format!("仅支持复制/移动文件：{}", source_path.display()));
    }
    if !destination_path.exists() {
        return Err(format!("目标目录不存在：{}", destination_path.display()));
    }
    if !destination_path.is_dir() {
        return Err(format!("目标必须是目录：{}", destination_path.display()));
    }
    let source = source_path
        .canonicalize()
        .map_err(|error| format!("源路径解析失败：{error}"))?;
    let destination = destination_path
        .canonicalize()
        .map_err(|error| format!("目标路径解析失败：{error}"))?;
    if source.parent() == Some(destination.as_path()) {
        return Err("目标目录不能是源文件所在目录".to_owned());
    }
    let mut from = wide_path(&explorer_shell_path(&source));
    from.push(0);
    let mut to = wide_path(&explorer_shell_path(&destination));
    to.push(0);
    let mut shell_operation = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: operation,
        pFrom: from.as_ptr(),
        pTo: to.as_ptr(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let result = unsafe { SHFileOperationW(&mut shell_operation) };
    if result != 0 || shell_operation.fAnyOperationsAborted != 0 {
        return Err(format!("{error_label}失败（{result}）"));
    }
    Ok(())
}

pub(super) fn copy_to_folder(source_path: &Path, destination_path: &Path) -> Result<(), String> {
    shell_file_transfer(FO_COPY, source_path, destination_path, "复制文件")
}

pub(super) fn move_to_folder(source_path: &Path, destination_path: &Path) -> Result<(), String> {
    shell_file_transfer(FO_MOVE, source_path, destination_path, "移动文件")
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

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct NativeContextMenuProbe {
    item_count: usize,
    default_verb: Option<String>,
}

#[cfg(test)]
fn native_context_menu_probe(path: &Path) -> Result<NativeContextMenuProbe, String> {
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    let _guard = win_context_menu::init_com().map_err(|error| error.to_string())?;
    let items = win_context_menu::ShellItems::from_path(path).map_err(|error| error.to_string())?;
    let menu = win_context_menu::ContextMenu::new(items).map_err(|error| error.to_string())?;
    let entries = menu
        .enumerate()
        .map_err(|error| format!("枚举系统右键菜单失败：{error}"))?;
    let default_verb = entries
        .iter()
        .find(|item| item.is_default && !item.is_disabled)
        .and_then(|item| item.command_string.clone());
    Ok(NativeContextMenuProbe {
        item_count: entries.iter().filter(|item| !item.is_separator).count(),
        default_verb,
    })
}

pub(super) fn find_windows_terminal() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join("wt.exe"))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn file_transfer_test_root(test_name: &str) -> PathBuf {
        let run_id = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock is after Unix epoch")
                .as_nanos()
        );
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-gui-native")
            .join(test_name)
            .join(run_id)
    }

    #[test]
    fn native_context_menu_probe_builds_real_shell_menu() {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("manifest has repository root")
            .to_path_buf();
        let run_id = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock is after Unix epoch")
                .as_nanos()
        );
        let directory = repo_root
            .join("_tmp")
            .join("tests")
            .join("ps-gui-native")
            .join("native-context-menu-probe")
            .join(run_id);
        std::fs::create_dir_all(&directory).expect("create repository test directory");
        let path = directory.join("probe.txt");
        std::fs::write(&path, b"probe").expect("create probe file");

        let probe = native_context_menu_probe(&path).expect("probe native context menu");
        assert!(probe.item_count > 0);

        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn terminal_custom_command_is_normalized_and_bounded() {
        assert_eq!(
            normalize_terminal_command("  wt.exe -d {dir}  ").unwrap(),
            "wt.exe -d {dir}"
        );
        assert!(normalize_terminal_command("   ").is_err());
        assert!(normalize_terminal_command("cmd\0.exe").is_err());
        assert!(normalize_terminal_command("cmd\r\n.exe").is_err());
        assert!(normalize_terminal_command(&"a".repeat(TERMINAL_COMMAND_MAX_CHARS)).is_ok());
        assert!(normalize_terminal_command(&"a".repeat(TERMINAL_COMMAND_MAX_CHARS + 1)).is_err());
        assert_eq!(bounded_terminal_command("bad\ncommand"), String::new());
    }

    #[test]
    fn copy_and_move_transfer_real_files_between_folders() {
        let root = file_transfer_test_root("shell-copy-move");
        let source_directory = root.join("source");
        let destination_directory = root.join("destination");
        std::fs::create_dir_all(&source_directory).expect("create source directory");
        std::fs::create_dir_all(&destination_directory).expect("create destination directory");

        let source = source_directory.join("copy.txt");
        std::fs::write(&source, b"copy").expect("create source file");
        copy_to_folder(&source, &destination_directory).expect("copy file");
        assert!(source.is_file());
        assert_eq!(
            std::fs::read(destination_directory.join("copy.txt")).expect("read copied file"),
            b"copy"
        );

        let second_source = source_directory.join("move.txt");
        std::fs::write(&second_source, b"move").expect("create second source file");
        move_to_folder(&second_source, &destination_directory).expect("move file");
        assert!(!second_source.exists());
        assert_eq!(
            std::fs::read(destination_directory.join("move.txt")).expect("read moved file"),
            b"move"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn file_transfer_rejects_invalid_sources_and_destinations() {
        let root = file_transfer_test_root("shell-transfer-validation");
        let source_directory = root.join("source");
        std::fs::create_dir_all(&source_directory).expect("create source directory");
        let source = source_directory.join("file.txt");
        std::fs::write(&source, b"file").expect("create source file");
        let missing = root.join("missing");

        assert!(copy_to_folder(&root.join("missing.txt"), &source_directory).is_err());
        assert!(move_to_folder(&source, &missing).is_err());
        assert!(copy_to_folder(&source_directory, &source_directory).is_err());
        assert!(move_to_folder(&source, &source_directory).is_err());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn terminal_custom_commandline_expands_and_parses_bounded_tokens() {
        let directory = PathBuf::from("D:/Projects/Test Dir");
        let commandline = custom_terminal_commandline("cmd /k cd /d {dir}", &directory).unwrap();
        assert_eq!(commandline, r#"cmd /k cd /d "D:/Projects/Test Dir""#);
        assert_eq!(
            parse_terminal_commandline(commandline.as_str()).unwrap(),
            ["cmd", "/k", "cd", "/d", "D:/Projects/Test Dir"]
        );
        assert!(custom_terminal_commandline("cmd {dir}", &PathBuf::from("bad\"quote")).is_err());
        let long_directory = PathBuf::from("x".repeat(TERMINAL_COMMANDLINE_MAX_UTF16 + 1));
        assert!(custom_terminal_commandline("cmd {dir}", &long_directory).is_err());
        assert!(parse_terminal_commandline("cmd \"unclosed").is_err());
        assert!(parse_terminal_commandline("").is_err());
        let oversized_tokens = ["cmd".to_owned()]
            .into_iter()
            .chain((0..TERMINAL_COMMAND_MAX_TOKENS - 1).map(|index| format!("arg{index}")))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            parse_terminal_commandline(oversized_tokens.as_str())
                .unwrap()
                .len(),
            TERMINAL_COMMAND_MAX_TOKENS
        );
        assert!(
            parse_terminal_commandline(format!("{oversized_tokens} overflow").as_str()).is_err()
        );
    }
}
