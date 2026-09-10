// sherpa-onnx shared-library loader — the ONLY OS-dependent surface in
// ps-asr. Facade: load_platform_lib + LibHandle; each OS keeps its
// implementation module so the business layer (dolphin.rs / ffi.rs)
// never names a platform type. SAFETY notes live at every load/sym site.
// ---- platform loader（each OS keeps one path）---------------------------

// Facade trait: one handle per OS module; the business layer only sees
// load/sym (any string error is mapped by the caller).
pub trait LibHandle {
    fn load(dir: Option<&std::path::Path>) -> Result<Self, String>
    where
        Self: Sized;
    fn sym(&self, name: &[u8]) -> *mut core::ffi::c_void;
}

#[cfg(all(windows, with_sherpa))]
mod loader {
    use super::LibHandle;

    const DLL_NAME: &[u8] = b"sherpa-onnx-c-api.dll\0";

    pub struct WinLib {
        handle: windows_sys::Win32::Foundation::HMODULE,
    }

    impl LibHandle for WinLib {
        fn load(dir: Option<&std::path::Path>) -> Result<Self, String> {
            use windows_sys::Win32::System::LibraryLoader::LoadLibraryExW;
            const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;
            let wide: Vec<u16> = match dir {
                Some(d) => d
                    .join("sherpa-onnx-c-api.dll")
                    .to_str()
                    .ok_or_else(|| "lib dir not utf-8".to_string())?
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect(),
                None => DLL_NAME.iter().map(|&c| c as u16).collect(),
            };
            // SAFETY: valid null-terminated wide path; a failed load
            // returns null and the caller maps the os error. The ALTERED
            // flag co-loads dependent DLLs (onnxruntime.dll) from the
            // target dir first.
            let handle = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
            if handle.is_null() {
                let err = std::io::Error::last_os_error();
                return Err(format!("LoadLibraryExW failed: {err}"));
            }
            Ok(WinLib { handle })
        }

        fn sym(&self, name: &[u8]) -> *mut core::ffi::c_void {
            use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
            unsafe {
                GetProcAddress(self.handle, name.as_ptr()).map_or(std::ptr::null_mut(), |f| f as *mut core::ffi::c_void)
            }
        }
    }
}

#[cfg(all(windows, with_sherpa))]
use loader::WinLib as PlatformLib;

#[cfg(all(not(windows), with_sherpa))]
mod loader {
    use super::LibHandle;

    pub struct UnixLib {
        handle: *mut libc::c_void,
    }

    impl LibHandle for UnixLib {
        fn load(dir: Option<&std::path::Path>) -> Result<Self, String> {
            let path = match dir {
                Some(d) => d.join("libsherpa-onnx-c-api.so"),
                None => std::path::PathBuf::from("libsherpa-onnx-c-api.so"),
            };
            let cpath = std::ffi::CString::new(
                path.to_str().ok_or("lib dir not utf-8")?.as_bytes(),
            )
            .map_err(|_| "path not CString-able")?;
            // SAFETY: dlopen with a valid c-string path; failure returns
            // null and the caller maps the error. RTLD_NOW surfaces
            // missing symbols up front instead of mid-query.
            let handle =
                unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                return Err("dlopen failed for libsherpa-onnx-c-api".into());
            }
            Ok(UnixLib { handle })
        }

        fn sym(&self, name: &[u8]) -> *mut core::ffi::c_void {
            use std::ffi::CString;
            let cs = CString::new(name).ok()?;
            unsafe { libc::dlsym(self.handle, cs.as_ptr()) }
        }
    }
}

#[cfg(all(not(windows), with_sherpa))]
use loader::UnixLib as PlatformLib;


/// Facade entry: resolves the platform library handle or a structured
/// error string; no platform type ever leaves this module.
pub fn load_platform_lib(
    dir: Option<&std::path::Path>,
) -> Result<Box<dyn LibHandle>, String> {
    Ok(Box::new(<PlatformLib as LibHandle>::load(dir)?))
}
