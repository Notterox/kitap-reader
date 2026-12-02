//! Copies vendor/pdfium/pdfium.dll next to the built executable so PDFs work
//! with `cargo run`. Fetch the DLL with `scripts/fetch-pdfium.ps1`.

use std::path::PathBuf;

fn main() {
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
