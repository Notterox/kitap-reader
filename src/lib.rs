//! Kitap Reader. The desktop executable (`main.rs`) calls [`run_desktop`];
//! on Android the app is this library, loaded by a NativeActivity, which
//! calls `android_main`.

#[cfg(target_os = "android")]
mod android;
mod app;
#[cfg(windows)]
mod assoc;
mod book;
mod config;
mod covers;
mod curl;
mod djvu;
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
mod update;
mod window;

#[cfg(not(target_os = "android"))]
pub fn run_desktop() -> eframe::Result {
    use std::path::PathBuf;
    use std::sync::Arc;

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    // The installer runs these, and the app exits without opening a window:
    // `--register` lists Kitap in "Open with" and Default apps,
    // `--default=epub,fb2,...` also makes it the default app for those types,
    // `--unregister` removes all of it.
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let defaults = args.iter().find_map(|a| a.strip_prefix("--default="));
        let result = if args.iter().any(|a| a == "--unregister") {
            Some(assoc::unregister())
        } else if args.iter().any(|a| a == "--register") || defaults.is_some() {
            Some(assoc::register().and_then(|()| defaults.map_or(Ok(()), assoc::set_defaults)))
        } else {
            None
        };
        if let Some(result) = result {
            if let Err(e) = result {
                log::error!("file association change failed: {e}");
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

    // After an update: remove what it left behind and reopen the book that was open.
    update::clean_up();
    let initial = initial.or_else(update::take_resume);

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

/// Android entry point, called by the NativeActivity on its own thread.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(android_app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("kitap"));
    android::set_app(&android_app);
    // Settings and the library live in the app's private storage; books are
    // read from its external folder (Android/data/<package>/files/Books),
    // which needs no storage permission.
    // SAFETY: set before any other thread is started.
    unsafe {
        if let Some(dir) = android_app.internal_data_path() {
            std::env::set_var("KITAP_CONFIG_DIR", dir);
        }
        if let Some(dir) = android_app.external_data_path() {
            let books = dir.join("Books");
            let _ = std::fs::create_dir_all(&books);
            std::env::set_var("KITAP_BOOKS_DIR", books);
        }
    }
    let options = eframe::NativeOptions { android_app: Some(android_app), ..Default::default() };
    if let Err(e) = eframe::run_native(config::APP_NAME, options, Box::new(|cc| Ok(Box::new(app::App::new(cc, None))))) {
        log::error!("eframe stopped: {e}");
    }
}

/// The Kitap logo (assets/icon/kitap-256.png, rendered from kitap.svg by
/// scripts/make_icon.py) for the window and taskbar.
#[cfg(not(target_os = "android"))]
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
