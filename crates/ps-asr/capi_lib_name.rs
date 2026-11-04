// Single source of truth for the sherpa-onnx c-api shared-library file
// name, included by build.rs (crate root) and src/platform.rs alike so
// the build-time gate and the runtime dlopen can never drift apart.
//
// The host->name mapping is pure data so all three OS names stay
// executable (and test-covered) on every host.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    MacOs,
    Other,
}

pub const fn c_api_lib_name_for(os: HostOs) -> &'static str {
    match os {
        HostOs::Windows => "sherpa-onnx-c-api.dll",
        HostOs::MacOs => "libsherpa-onnx-c-api.dylib",
        HostOs::Other => "libsherpa-onnx-c-api.so",
    }
}

/// Maps `std::env::consts::OS` (compile-time target identity) to the
/// loader family. Unknown targets fall back to the Unix `.so` name.
pub fn host_os_from(os: &str) -> HostOs {
    if os == "windows" {
        HostOs::Windows
    } else if os == "macos" {
        HostOs::MacOs
    } else {
        HostOs::Other
    }
}

pub fn host_os() -> HostOs {
    host_os_from(std::env::consts::OS)
}

pub fn c_api_lib_name() -> &'static str {
    c_api_lib_name_for(host_os())
}
