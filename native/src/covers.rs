//! Cover images: decoded and made small on a background thread, so opening the
//! window never waits for them and full-size covers never stay in memory.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::path::{Path, PathBuf};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Tall enough for the biggest row (104 px) at this screen scale.
fn load(path: &Path, scale: f32) -> Option<Pixels> {
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let h = (104.0 * scale).round() as u32;
    let small = if img.height() > h { img.resize(u32::MAX, h, image::imageops::FilterType::Triangle) } else { img };
    let rgba = small.to_rgba8();
    Some(Pixels::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}

/// Loads each (key, file) and hands it over on the window's thread.
pub fn load_all(dir: PathBuf, files: Vec<(String, String)>, scale: f32, done: impl Fn(String, String, Image) + Send + Clone + 'static) {
    if files.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for (key, file) in files {
            // Only files the app saved there itself.
            if file.contains(['/', '\\']) || file.contains("..") {
                continue;
            }
            let Some(px) = load(&dir.join(&file), scale) else { continue };
            let done = done.clone();
            let _ = slint::invoke_from_event_loop(move || done(key, file, Image::from_rgba8(px)));
        }
    });
}
