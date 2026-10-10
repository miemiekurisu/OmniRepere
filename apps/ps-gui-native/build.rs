fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon_with_id("assets/app.ico", "APPICON");
        resource.compile().expect("compile Windows resources");
    }
    println!("cargo:rerun-if-changed=assets/app.ico");
}
