// Single source of truth for the sherpa-onnx c-api shared-library file
// name, included by build.rs (crate root) and src/platform.rs alike so
// the build-time gate and the runtime dlopen can never drift apart.
pub const fn c_api_lib_name() -> &'static str {
    if cfg!(windows) {
        "sherpa-onnx-c-api.dll"
    } else if cfg!(target_os = "macos") {
        "libsherpa-onnx-c-api.dylib"
    } else {
        "libsherpa-onnx-c-api.so"
    }
}
