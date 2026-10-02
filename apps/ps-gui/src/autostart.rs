//! autostart - OS login launch for the GUI process (v1.3 S29 General).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoStartError {
    #[cfg_attr(windows, expect(dead_code))]
    Unsupported,
    Executable,
    Registry(u32),
}

impl fmt::Display for AutoStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => write!(f, "当前平台暂不支持开机启动"),
            Self::Executable => write!(f, "无法确定 GUI 程序路径"),
            Self::Registry(status) => write!(f, "注册表操作失败 ({status})"),
        }
    }
}

impl std::error::Error for AutoStartError {}

/// Reports whether the GUI is registered to launch at user login.
pub fn status() -> Result<bool, AutoStartError> {
    #[cfg(windows)]
    return windows_status();
    #[cfg(not(windows))]
    Err(AutoStartError::Unsupported)
}

/// Installs or removes the login-launch registration.
pub fn set_enabled(enabled: bool) -> Result<(), AutoStartError> {
    #[cfg(windows)]
    return windows_set_enabled(enabled);
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err(AutoStartError::Unsupported)
    }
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
            assert_eq!(status(), Err(AutoStartError::Unsupported));
            assert_eq!(set_enabled(true), Err(AutoStartError::Unsupported));
        }
    }

    #[cfg(windows)]
    #[test]
    fn exe_path_uses_the_operating_system_form() {
        let exe = std::env::current_exe().expect("current exe");
        assert!(!exe_path_string(&exe).is_empty());
    }
}
