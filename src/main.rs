#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(windows)]
mod assoc;
mod book;
mod config;
mod covers;
mod curl;
mod filters;
mod fonts;
mod icons;
mod input;
mod keys;
mod library;
mod paint;
mod pdf;
mod textview;
mod theme;
mod window;

use std::path::PathBuf;
use std::sync::Arc;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    // A file passed on the command line (e.g. by double-clicking it in Explorer).
    let initial: Option<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).find(|p| !p.to_string_lossy().starts_with("--"));

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Book Reader")
        .with_app_id("book-reader")
        .with_inner_size([1180.0, 820.0])
        .with_min_inner_size([420.0, 320.0])
        .with_drag_and_drop(true)
        .with_decorations(!config::Settings::load().app.custom_title_bar)
        .with_icon(Arc::new(app_icon()));
    if let Some(state) = window::WindowState::load() {
        viewport = state.apply(viewport);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("Book Reader", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, initial)))))
}

/// A simple generated icon: a dark rounded square with a light open book.
fn app_icon() -> egui::IconData {
    let n = 64usize;
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Rounded square.
            let r = 12.0;
            let cx = fx.clamp(r, n as f32 - r);
            let cy = fy.clamp(r, n as f32 - r);
            let inside = (fx - cx).powi(2) + (fy - cy).powi(2) <= r * r;
            let mut c = if inside { [0x1C, 0x1C, 0x1C, 0xFF] } else { [0, 0, 0, 0] };
            // Two pages.
            let page = (14.0..=50.0).contains(&fy) && ((12.0..=30.5).contains(&fx) || (33.5..=52.0).contains(&fx));
            if inside && page {
                c = [0xE8, 0xE6, 0xE3, 0xFF];
                // Text lines.
                let line = ((fy - 20.0) % 6.0) < 1.6 && fy > 19.0 && fy < 46.0;
                let margin = (16.0..=27.0).contains(&fx) || (37.0..=48.0).contains(&fx);
                if line && margin {
                    c = [0x85, 0x82, 0x7E, 0xFF];
                }
            }
            rgba[(y * n + x) * 4..(y * n + x) * 4 + 4].copy_from_slice(&c);
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}
