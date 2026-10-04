//! autostart - OS login launch for the GUI process (v1.3 S29 General).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoStartError {
    #[cfg_attr(windows, expect(dead_code))]
    Unsupported,
    Executable,
    Registry(u32),
    #[cfg_attr(windows, expect(dead_code))]
    Io(String),
}

impl fmt::Display for AutoStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => write!(f, "当前平台暂不支持开机启动"),
            Self::Executable => write!(f, "无法确定 GUI 程序路径"),
            Self::Registry(status) => write!(f, "注册表操作失败 ({status})"),
            Self::Io(message) => write!(f, "开机启动文件操作失败 ({message})"),
        }
    }
}

#[cfg(not(windows))]
const MACOS_LAUNCH_AGENT: &str = "com.personalsearch.gui.plist";
#[cfg(not(windows))]
const LINUX_DESKTOP_ENTRY: &str = "personal-search-gui.desktop";
#[cfg(not(windows))]
const MAX_REGISTRATION_BYTES: u64 = 4096;

impl std::error::Error for AutoStartError {}

/// Reports whether the GUI is registered to launch at user login.
pub fn status() -> Result<bool, AutoStartError> {
    #[cfg(windows)]
    return windows_status();
    #[cfg(not(windows))]
    return unix_status();
}

/// Installs or removes the login-launch registration.
pub fn set_enabled(enabled: bool) -> Result<(), AutoStartError> {
    #[cfg(windows)]
    return windows_set_enabled(enabled);
    #[cfg(not(windows))]
    return unix_set_enabled(enabled);
}

/// The presenter only offers the control where the OS registration is real.
pub fn supported() -> bool {
    cfg!(any(windows, target_os = "macos", target_os = "linux"))
}

#[cfg(not(windows))]
fn io_error(error: std::io::Error) -> AutoStartError {
    AutoStartError::Io(error.to_string())
}

#[cfg(not(windows))]
fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
}

#[cfg(not(windows))]
fn registration_path() -> Result<std::path::PathBuf, AutoStartError> {
    let home = home_dir().ok_or(AutoStartError::Executable)?;
    if cfg!(target_os = "macos") {
        Ok(home
            .join("Library")
            .join("LaunchAgents")
            .join(MACOS_LAUNCH_AGENT))
    } else {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Ok(config_home.join("autostart").join(LINUX_DESKTOP_ENTRY))
    }
}

#[cfg(not(windows))]
fn exe_path_string(exe: &std::path::Path) -> Result<String, AutoStartError> {
    exe.to_str()
        .map(str::to_owned)
        .ok_or(AutoStartError::Executable)
}

#[cfg(not(windows))]
fn registration_contents(path: &str) -> String {
    if cfg!(target_os = "macos") {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>Label</key><string>com.personalsearch.gui</string>
    <key>ProgramArguments</key><array><string>{}</string></array>
    <key>RunAtLoad</key><true/>
  </dict>
</plist>
"#,
            xml_escape(path)
        )
    } else {
        format!(
            "[Desktop Entry]\nType=Application\nName=Personal Search\nExec=\"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            desktop_exec_escape(path)
        )
    }
}

#[cfg(not(windows))]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(not(windows))]
fn desktop_exec_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(not(windows))]
fn unix_status() -> Result<bool, AutoStartError> {
    let path = registration_path()?;
    if !path.exists() {
        return Ok(false);
    }
    let metadata = std::fs::metadata(&path).map_err(io_error)?;
    if !metadata.is_file() {
        return Ok(false);
    }
    if metadata.len() > MAX_REGISTRATION_BYTES {
        return Err(AutoStartError::Io(
            "开机启动注册文件超过大小限制".to_owned(),
        ));
    }
    let contents = std::fs::read_to_string(&path).map_err(io_error)?;
    let exe = std::env::current_exe().map_err(|_| AutoStartError::Executable)?;
    let expected = registration_contents(&exe_path_string(&exe)?);
    Ok(contents.contains(&expected))
}

#[cfg(not(windows))]
fn unix_set_enabled(enabled: bool) -> Result<(), AutoStartError> {
    let path = registration_path()?;
    if !enabled {
        if path.exists() {
            std::fs::remove_file(&path).map_err(io_error)?;
        }
        return Ok(());
    }

    let exe = std::env::current_exe().map_err(|_| AutoStartError::Executable)?;
    let contents = registration_contents(&exe_path_string(&exe)?);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io_error)?;
    }
    let temporary = path
        .file_name()
        .map(|name| path.with_file_name(format!("{}.tmp", name.to_string_lossy())))
        .ok_or(AutoStartError::Executable)?;
    std::fs::write(&temporary, contents).map_err(io_error)?;
    std::fs::rename(&temporary, &path).map_err(io_error)?;
    Ok(())
}

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const VALUE_NAME: &str = "PersonalSearch";
#[cfg(windows)]
const ERROR_SUCCESS: u32 = 0;
#[cfg(windows)]
const ERROR_FILE_NOT_FOUND: u32 = 2;
#[cfg(windows)]
const MAX_VALUE_BYTES: u32 = 4096;

#[cfg(windows)]
fn windows_status() -> Result<bool, AutoStartError> {
    use windows_sys::Win32::System::Registry as Reg;

    let subkey = wide_nul(RUN_KEY);
    let name = wide_nul(VALUE_NAME);
    let mut key: Reg::HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` is a NUL-terminated wide string; KEY_READ only reads;
    // the opened handle is always closed below.
    let open_status = unsafe {
        Reg::RegOpenKeyExW(
            Reg::HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            Reg::KEY_READ,
            &mut key,
        )
    };
    if open_status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if open_status != ERROR_SUCCESS {
        return Err(AutoStartError::Registry(open_status));
    }

    let mut kind = 0u32;
    let mut byte_len = 0u32;
    // SAFETY: `key` is live and `name` is NUL-terminated; the first call only
    // queries the required REG_SZ byte length.
    let query_status = unsafe {
        Reg::RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            &mut byte_len,
        )
    };
    let result = if query_status == ERROR_FILE_NOT_FOUND {
        Ok(false)
    } else if query_status != ERROR_SUCCESS
        || kind != Reg::REG_SZ
        || byte_len == 0
        || byte_len > MAX_VALUE_BYTES
    {
        Err(AutoStartError::Registry(query_status))
    } else {
        let mut bytes = vec![0u16; usize::try_from(byte_len).unwrap_or(0).div_ceil(2)];
        let mut value_len = byte_len;
        // SAFETY: `bytes` owns the mutable buffer declared by `value_len`;
        // `key` remains live until closed below.
        let read_status = unsafe {
            Reg::RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                bytes.as_mut_ptr().cast(),
                &mut value_len,
            )
        };
        if read_status != ERROR_SUCCESS {
            Err(AutoStartError::Registry(read_status))
        } else {
            let chars = usize::try_from(value_len / 2).unwrap_or(0);
            let path = String::from_utf16_lossy(&bytes[..chars.min(bytes.len() / 2)])
                .trim_end_matches('\0')
                .to_owned();
            Ok(std::env::current_exe().is_ok_and(|exe| path == exe_path_string(&exe)))
        }
    };
    // SAFETY: `key` was opened above and is still live.
    unsafe { Reg::RegCloseKey(key) };
    result
}

#[cfg(windows)]
fn windows_set_enabled(enabled: bool) -> Result<(), AutoStartError> {
    if enabled {
        let exe = std::env::current_exe().map_err(|_| AutoStartError::Executable)?;
        windows_write_value(&exe_path_string(&exe))
    } else {
        windows_delete_value()
    }
}

#[cfg(windows)]
fn exe_path_string(exe: &std::path::Path) -> String {
    exe.to_string_lossy().to_string()
}

#[cfg(windows)]
fn wide_nul(value: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(Some(0))
        .collect()
}

#[cfg(windows)]
fn windows_write_value(path: &str) -> Result<(), AutoStartError> {
    use windows_sys::Win32::System::Registry as Reg;

    let subkey = wide_nul(RUN_KEY);
    let name = wide_nul(VALUE_NAME);
    let mut value = wide_nul(path);
    let mut key: Reg::HKEY = std::ptr::null_mut();
    // SAFETY: all wide strings are NUL-terminated; the key handle is closed
    // below. KEY_SET_VALUE is the minimum access needed to add one value.
    let status = unsafe {
        Reg::RegCreateKeyExW(
            Reg::HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            Reg::REG_OPTION_NON_VOLATILE,
            Reg::KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(AutoStartError::Registry(status));
    }
    let byte_len = u32::try_from(value.len() * 2).unwrap_or(0);
    // SAFETY: `key` is live, `name` is NUL-terminated, and `value` owns the
    // NUL-terminated wide bytes whose length is passed explicitly.
    let set_status = unsafe {
        Reg::RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            Reg::REG_SZ,
            value.as_mut_ptr().cast(),
            byte_len,
        )
    };
    // SAFETY: `key` was opened above and is still live.
    unsafe { Reg::RegCloseKey(key) };
    if set_status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(AutoStartError::Registry(set_status))
    }
}

#[cfg(windows)]
fn windows_delete_value() -> Result<(), AutoStartError> {
    use windows_sys::Win32::System::Registry as Reg;

    let subkey = wide_nul(RUN_KEY);
    let name = wide_nul(VALUE_NAME);
    let mut key: Reg::HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` is NUL-terminated; KEY_SET_VALUE permits deleting a
    // value and the handle is closed below.
    let status = unsafe {
        Reg::RegOpenKeyExW(
            Reg::HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            Reg::KEY_SET_VALUE,
            &mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if status != ERROR_SUCCESS {
        return Err(AutoStartError::Registry(status));
    }
    // SAFETY: `key` is live and `name` is NUL-terminated.
    let delete_status = unsafe { Reg::RegDeleteValueW(key, name.as_ptr()) };
    // SAFETY: `key` was opened above and is still live.
    unsafe { Reg::RegCloseKey(key) };
    if delete_status == ERROR_SUCCESS || delete_status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(AutoStartError::Registry(delete_status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(windows))]
    fn unix_registration_uses_the_platform_entry_format() {
        let path = "/tmp/Personal Search";
        let contents = registration_contents(path);
        if cfg!(target_os = "macos") {
            assert!(contents.contains("<string>/tmp/Personal Search</string>"));
        } else {
            assert!(contents.contains(r#"Exec="/tmp/Personal Search""#));
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn unix_registration_escapes_executable_paths() {
        assert_eq!(xml_escape(r#"a<>&"'b"#), "a&lt;&gt;&amp;&quot;&apos;b");
        assert_eq!(desktop_exec_escape(r#"a\"b"#), r#"a\\"b"#);
    }

    #[test]
    fn platform_adapter_reports_a_bounded_status() {
        #[cfg(windows)]
        {
            let before = status().expect("registry status");
            set_enabled(false).expect("remove registration");
            assert_eq!(status(), Ok(false), "remove must leave no registration");
            if before {
                set_enabled(true).expect("restore registration");
            }
        }
        #[cfg(not(windows))]
        {
            assert!(status().is_ok());
            assert!(supported());
        }
    }

    #[cfg(windows)]
    #[test]
    fn exe_path_uses_the_operating_system_form() {
        let exe = std::env::current_exe().expect("current exe");
        assert!(!exe_path_string(&exe).is_empty());
    }
}
