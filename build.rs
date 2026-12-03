//! Makes kitap-reader.exe self-contained: builds PDFium and the app icon into it.
//! Fetch the DLL first with `scripts/fetch-pdfium.ps1`.

use std::path::PathBuf;

fn main() {
    embed_windows_icon();
    embed_pdfium();
}

/// Builds vendor/pdfium/pdfium.dll into the executable (src/pdf.rs writes it
/// out on first use), so the app ships as a single file.
fn embed_pdfium() {
    println!("cargo:rerun-if-changed=vendor/pdfium/pdfium.dll");
    println!("cargo::rustc-check-cfg=cfg(embedded_pdfium)");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dll = manifest.join("vendor").join("pdfium").join("pdfium.dll");
    if !dll.exists() {
        println!("cargo:warning=vendor/pdfium/pdfium.dll is missing; run scripts/fetch-pdfium.ps1 to enable PDF support");
        return;
    }
    println!("cargo:rustc-cfg=embedded_pdfium");
    println!("cargo:rustc-env=KITAP_PDFIUM_DLL={}", dll.display());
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
