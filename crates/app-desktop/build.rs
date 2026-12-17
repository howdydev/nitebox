fn main() {
    slint_build::compile("ui/app.slint").expect("compile slint UI");
    println!("cargo:rerun-if-changed=assets/nitebox.ico");

    // Windows file properties (Details tab, Task Manager name).
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/nitebox.ico")
            .set("ProductName", "Nitebox")
            .set("FileDescription", "Nitebox")
            .set("InternalName", "nitebox")
            .set("OriginalFilename", "nitebox.exe")
            .set("LegalCopyright", "GPL-3.0-or-later");
        // Missing resource compiler: build anyway, just without the metadata.
        if let Err(e) = res.compile() {
            println!("cargo:warning=no Windows version info: {e}");
        }
    }
}
