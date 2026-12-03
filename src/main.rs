#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result {
    kitap_reader::run_desktop()
}

/// On Android the app is the library (`android_main`); this binary is unused.
#[cfg(target_os = "android")]
fn main() {}
