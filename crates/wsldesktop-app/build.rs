fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // gpui-fast-windows embeds RT_MANIFEST #1 (asInvoker, Common-Controls v6, PerMonitorV2 DPI);
        // passing /MANIFEST:EMBED here causes CVTRES CVT1100 duplicate manifest failure.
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
    }
}
