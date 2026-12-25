fn main() {
    println!("cargo:rerun-if-changed=assets/snapzones.manifest");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    if std::path::Path::new("assets/icon.ico").exists() {
        res.set_icon("assets/icon.ico");
    }
    res.set_manifest_file("assets/snapzones.manifest");
    res.set("CompanyName", "SnapZones Open Source");
    res.set("ProductName", "SnapZones");
    res.set("FileDescription", "SnapZones Window Snapping Utility");
    res.set("OriginalFilename", "snapzones.exe");
    res.set("InternalName", "snapzones");
    res.set("LegalCopyright", "MIT OR Apache-2.0");
    res.set("FileVersion", "0.2.1.0");
    res.set("ProductVersion", "0.2.1.0");

    // On Linux hosts cross-compiling to x86_64-pc-windows-gnu, point winresource at mingw windres.
    if cfg!(not(windows)) && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
        if arch == "x86_64" {
            res.set_windres_path("x86_64-w64-mingw32-windres");
            res.set_ar_path("x86_64-w64-mingw32-ar");
        }
    }

    if let Err(err) = res.compile() {
        println!("cargo:warning=Skipping Windows resource embedding: {err}");
    }
}
