//! Windows-only: builds a security descriptor that restricts the named pipe
//! DACL to the current user (authority-doc §8.4 requirement).

use std::io;

pub fn current_user_sid_string() -> io::Result<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: all FFI calls below follow the Win32 contracts: OpenProcessToken
    // returns the current process pseudo-token, GetTokenInformation is called
    // twice (query size, then fill our own buffer), the SID lives inside that
    // buffer while ConvertSidToStringSidW runs, the returned string is freed
    // with LocalFree, and the token handle with CloseHandle.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let query_len = || {
            let mut len: u32 = 0;
            let _ = GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            len
        };
        let mut len = query_len();
        if len == 0 {
            CloseHandle(token);
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; len as usize];
        if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
            CloseHandle(token);
            return Err(io::Error::last_os_error());
        }
        let user: &TOKEN_USER = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_string: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid_string) == 0 {
            CloseHandle(token);
            return Err(io::Error::last_os_error());
        }
        let mut chars = 0usize;
        while *sid_string.add(chars) != 0 {
            chars += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(sid_string, chars));
        LocalFree(sid_string.cast());
        CloseHandle(token);
        if text.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "empty current-user SID",
            ));
        }
        Ok(text)
    }
}

/// Builds `D:P(A;;GA;;;<current user SID>)`: protected DACL, generic-all for
/// the current user only. No group ACEs, no inherited broad grants.
pub fn current_user_dacl_sddl() -> io::Result<String> {
    let sid = current_user_sid_string()?;
    Ok(format!("D:P(A;;GA;;;{sid})"))
}
/// Applies the current-user DACL to listener options.
pub fn apply_current_user_dacl(
    options: interprocess::local_socket::ListenerOptions<'_>,
) -> std::result::Result<
    interprocess::local_socket::ListenerOptions<'_>,
    (interprocess::local_socket::ListenerOptions<'_>, io::Error),
> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    let sddl = match current_user_dacl_sddl() {
        Ok(s) => s,
        Err(e) => return Err((options, e)),
    };
    let wide = match widestring::U16CString::from_str(&sddl) {
        Ok(w) => w,
        Err(e) => {
            return Err((
                options,
                io::Error::new(io::ErrorKind::InvalidData, e.to_string()),
            ));
        }
    };
    let sd = match SecurityDescriptor::deserialize(&wide) {
        Ok(sd) => sd,
        Err(e) => return Err((options, e)),
    };
    Ok(options.security_descriptor(sd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_user_sid_resolves_non_empty() {
        let sid = current_user_sid_string().expect("sid query");
        assert!(sid.starts_with('S'), "not an SID string: {sid}");
        assert!(sid.len() >= 6, "suspiciously short SID: {sid}");
    }

    #[test]
    fn dacl_sddl_contains_sid_and_is_protected() {
        let sddl = current_user_dacl_sddl().expect("sddl");
        assert!(sddl.starts_with("D:P(A;;GA;;;"));
        assert!(sddl.ends_with(')'));
    }
}
