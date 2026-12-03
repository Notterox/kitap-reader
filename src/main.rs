#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(windows)]
mod assoc;
mod book;
mod config;
mod covers;
mod djvu;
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
mod update;
mod theme;
mod window;

use std::path::PathBuf;
use std::sync::Arc;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    // The installer runs `--register` / `--unregister` to add or remove the
    // "Open with" entries, then the app exits without opening a window.
    #[cfg(windows)]
    for (flag, action) in [("--register", assoc::register as fn() -> std::io::Result<()>), ("--unregister", assoc::unregister)] {
        if std::env::args().skip(1).any(|a| a == flag) {
            if let Err(e) = action() {
                log::error!("{flag} failed: {e}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }

    // A file passed on the command line (e.g. by double-clicking it in Explorer).
    let initial: Option<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).find(|p| !p.to_string_lossy().starts_with("--"));

    // The app used to be called "Book Reader": bring its data and Explorer
    // registration along, once.
    config::migrate_old_config();
    #[cfg(windows)]
    assoc::migrate();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(config::APP_NAME)
        .with_app_id("kitap-reader")
        .with_inner_size([1180.0, 820.0])
        .with_min_inner_size([420.0, 320.0])
        .with_drag_and_drop(true)
        .with_decorations(!config::Settings::load().app.custom_title_bar)
        .with_icon(Arc::new(app_icon()));
    if let Some(state) = window::WindowState::load() {
        viewport = state.apply(viewport);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(config::APP_NAME, options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, initial)))))
}

/// The Kitap logo (assets/icon/kitap-256.png, rendered from kitap.svg by
/// scripts/make_icon.py) for the window and taskbar.
fn app_icon() -> egui::IconData {
    const PNG: &[u8] = include_bytes!("../assets/icon/kitap-256.png");
    match image::load_from_memory(PNG) {
        Ok(img) => {
            let img = img.to_rgba8();
            egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() }
        }
        Err(e) => {
            log::warn!("cannot decode the app icon: {e}");
            egui::IconData::default()
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn app_icon_decodes() {
        let icon = super::app_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
