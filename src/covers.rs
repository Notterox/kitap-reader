//! Library cover thumbnails, cached as small PNGs in the config folder.

use std::path::{Path, PathBuf};

use crate::config::config_dir;

/// Thumbnail size (pixels); shelf covers are drawn at most ~150 points wide.
pub const WIDTH: u32 = 360;
pub const HEIGHT: u32 = 540;

/// Stable 64-bit FNV-1a, so cover file names survive Rust upgrades.
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// Where the cover thumbnail of `book` is (or will be) stored.
pub fn cover_path(book: &Path) -> Option<PathBuf> {
    let key = book.to_string_lossy();
    let key = if cfg!(windows) { key.to_lowercase() } else { key.into_owned() };
    Some(config_dir()?.join("covers").join(format!("{:016x}.png", fnv1a(&key))))
}

/// Decodes `data` (any supported image format), shrinks it and saves it as the
/// cover thumbnail, on a background thread.
pub fn save_from_bytes(data: Vec<u8>, out: PathBuf) {
    std::thread::spawn(move || {
        let result = image::load_from_memory(&data).map_err(|e| e.to_string()).and_then(|img| {
            let thumb = img.thumbnail(WIDTH, HEIGHT).to_rgba8();
            save_rgba(&thumb, thumb.width(), thumb.height(), &out)
        });
        if let Err(e) = result {
            log::warn!("cannot make cover thumbnail: {e}");
        }
    });
}

pub fn save_rgba(rgba: &[u8], w: u32, h: u32, out: &Path) -> Result<(), String> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = out.with_extension("tmp.png");
    image::save_buffer(&tmp, rgba, w, h, image::ColorType::Rgba8).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())
}

/// Loads a saved thumbnail as an egui texture.
pub fn load_texture(ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
    let img = image::open(path).ok()?.to_rgba8();
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    Some(ctx.load_texture(format!("cover-{}", path.display()), ci, egui::TextureOptions::LINEAR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_stable() {
        assert_eq!(fnv1a(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a("a"), 0xaf63_dc4c_8601_ec8c);
    }
}
