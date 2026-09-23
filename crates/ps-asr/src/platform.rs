// sherpa-onnx shared-library loader — the ONLY OS-dependent surface in
// ps-asr. Facade: load_platform_lib + LibHandle; each OS keeps its
// implementation module so the business layer (dolphin.rs / ffi.rs)
// never names a platform type. SAFETY notes live at every load/sym site.

// Shared with build.rs so the build gate and the runtime loader agree
// on the library file name (dll / dylib / so).
include!("../capi_lib_name.rs");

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
            // The macro supplies the name with a trailing NUL byte, so
            // GetProcAddress reads it as a C string as-is. A name with an
            // interior NUL or a missing trailing NUL collapses to a null
            // pointer (caller reports a miss), never an out-of-bounds read.
            // Mirrors the Unix `sym` guard for cross-platform parity.
            if name.is_empty()
                || name[..name.len() - 1].contains(&0)
                || name[name.len() - 1] != 0
            {
                return std::ptr::null_mut();
            }
            // SAFETY: GetProcAddress reads the NUL-terminated byte string
            // (guaranteed single-NUL-terminated above) and the handle is a
            // live library from a successful LoadLibraryExW in `load`.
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
                Some(d) => d.join(super::c_api_lib_name()),
                None => std::path::PathBuf::from(super::c_api_lib_name()),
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
                return Err(format!("dlopen failed for {}", super::c_api_lib_name()));
            }
            Ok(UnixLib { handle })
        }

        fn sym(&self, name: &[u8]) -> *mut core::ffi::c_void {
            // The macro supplies the name with a trailing NUL byte, so
            // dlsym takes the bytes as-is. A name with an interior NUL or
            // a missing trailing NUL collapses to a null pointer, which
            // the caller's null-check reports as a miss, never a panic.
            if name.is_empty()
                || name[..name.len() - 1].contains(&0)
                || name[name.len() - 1] != 0
            {
                return std::ptr::null_mut();
            }
            // SAFETY: dlsym only reads the byte string (guaranteed
            // single-NUL-terminated above) and the handle is a live
            // library from a successful dlopen in `load`.
            unsafe { libc::dlsym(self.handle, name.as_ptr() as *const libc::c_char) }
        }
    }
}

#[cfg(all(test, not(windows), with_sherpa))]
mod tests {
    use super::{c_api_lib_name, loader::UnixLib, LibHandle};
    use std::path::PathBuf;

    #[test]
    fn unix_sym_interior_nul_collapses_to_null() {
        let dir = std::env::var_os("SHERPA_ONNX_DLL_DIR").map(PathBuf::from);
        let Some(dir) = dir.filter(|dir| dir.join(c_api_lib_name()).is_file()) else {
            eprintln!("skip: SHERPA_ONNX_DLL_DIR not set with a live shared lib");
            return;
        };
        let lib = UnixLib::load(Some(&dir)).expect("load real c-api shared lib");
        assert!(
            lib.sym(b"impossible\0symbol").is_null(),
            "interior-NUL name must collapse to a null pointer"
        );
        assert!(
            lib.sym(b"no-trailing-nul").is_null(),
            "unterminated name must collapse to a null pointer"
        );
        assert!(
            lib.sym(b"__no_such_sherpa_symbol_xyz__\0").is_null(),
            "unknown symbol must miss as null"
        );
        assert!(
            !lib.sym(b"SherpaOnnxCreateOfflineRecognizer\0").is_null(),
            "a real export must resolve through the macro byte contract"
        );
    }

    #[test]
    fn unix_load_missing_dir_is_structured_error() {
        // Repo-local scratch (AGENTS §15 + owner rule: no project-external
        // writes; the directory is intentionally absent).
        let bogus = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-asr/no-such-sherpa-dir-xyz");
        assert!(UnixLib::load(Some(&bogus)).is_err());
    }

    #[test]
    fn unix_load_none_falls_back_to_system_lookup() {
        // dir=None means plain dlopen(c_api_lib_name()) against
        // the system loader path; healthy outcome is only Ok when the
        // runtime is really on the system path, so both outcomes are
        // structured and non-panicking — load errors stay mapped.
        let _ = UnixLib::load(None);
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
