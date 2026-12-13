fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let directory = std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory");
        let manifest = std::path::PathBuf::from(directory).join("app.manifest");
        winresource::WindowsResource::new()
            .set_icon_with_id("assets/app-icon.ico", "1")
            .set("ProductName", "WSLDesktop")
            .set("FileDescription", "WSLDesktop")
            .set("CompanyName", "huanghanye0")
            .set("InternalName", "WSLDesktop")
            .set("OriginalFilename", "wsldesktop.exe")
            .set("LegalCopyright", "Copyright (c) 2026 huanghanye0")
            .compile()
            .expect("compile Windows application resources");
        println!("cargo:rustc-link-arg-bin=wsldesktop=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=wsldesktop=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
