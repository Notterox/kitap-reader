//! Builds the app icon (and name) into kitap-reader.exe.

fn main() {
    embed_windows_icon();
}

/// Puts the app icon (and name) into the .exe, so Explorer, the taskbar and
/// "Open with" show the Kitap logo. Regenerate the .ico with scripts/make_icon.py.
fn embed_windows_icon() {
    println!("cargo:rerun-if-changed=assets/icon/kitap.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/kitap.ico")
            .set("ProductName", "Kitap Reader")
            .set("FileDescription", "Kitap Reader");
        if let Err(e) = res.compile() {
            println!("cargo:warning=cannot embed the app icon: {e}");
        }
    }
}
