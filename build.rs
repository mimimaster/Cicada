fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    #[cfg(target_os = "macos")]
    if target_os == "macos" {
        println!("cargo:rerun-if-changed=src/platform/macos_bridge.m");
        cc::Build::new()
            .file("src/platform/macos_bridge.m")
            .flag("-fobjc-arc")
            .flag("-fmodules")
            .compile("cicada_macos_bridge");
        println!("cargo:rustc-link-lib=sqlite3");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=SystemConfiguration");
    }

    #[cfg(target_os = "windows")]
    if target_os == "windows" {
        println!("cargo:rerun-if-changed=assets/cicada.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/cicada.ico");
        res.set("ProductName", "Cicada");
        res.set("FileDescription", "Cicada Proxy Client");
        if let Err(err) = res.compile() {
            println!("cargo:warning=winresource compile skipped: {err}");
        }
    }

    let _ = target_os;
}
