fn main() {
    // The sherpa-onnx runtime is optional: only link/compile the FFI
    // face when SHERPA_ONNX_DLL_DIR points at a dir that actually
    // contains the c-api shared library. Everything else builds as the
    // stub (ADR-MODEL-004 / Batch 3E).
    let enabled = std::env::var("SHERPA_ONNX_DLL_DIR")
        .ok()
        .is_some_and(|dir| {
            let dir = std::path::PathBuf::from(dir);
            let d = if cfg!(windows) {
                dir.join("sherpa-onnx-c-api.dll")
            } else {
                dir.join("libsherpa-onnx-c-api.so")
            };
            d.is_file()
        });
    if enabled {
        println!("cargo:rustc-cfg=with_sherpa");
    }
    println!("cargo::rustc-check-cfg=cfg(with_sherpa)");
    println!("cargo:rerun-if-env-changed=SHERPA_ONNX_DLL_DIR");
}
