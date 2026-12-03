//! Copies vendor/pdfium/pdfium.dll next to the built executable so PDFs work
//! with `cargo run`. Fetch the DLL with `scripts/fetch-pdfium.ps1`.

use std::path::PathBuf;

fn main() {
    embed_windows_icon();
    copy_pdfium();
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

fn copy_pdfium() {
    println!("cargo:rerun-if-changed=vendor/pdfium/pdfium.dll");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dll = manifest.join("vendor").join("pdfium").join("pdfium.dll");
    if !dll.exists() {
        println!("cargo:warning=vendor/pdfium/pdfium.dll is missing; run scripts/fetch-pdfium.ps1 to enable PDF support");
        return;
    }
    // OUT_DIR = target/<profile>/build/<pkg>/out → target/<profile>
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if let Some(profile_dir) = out.ancestors().nth(3) {
        let dest = profile_dir.join("pdfium.dll");
        let stale = std::fs::metadata(&dest).and_then(|m| m.modified()).ok() < std::fs::metadata(&dll).and_then(|m| m.modified()).ok();
        if !dest.exists() || stale {
            if let Err(e) = std::fs::copy(&dll, &dest) {
                println!("cargo:warning=cannot copy pdfium.dll: {e}");
            }
        }
        // Test binaries live in target/<profile>/deps.
        let _ = std::fs::copy(&dll, profile_dir.join("deps").join("pdfium.dll"));
    }
}
