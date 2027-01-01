//! Cover images: made small on a background thread, so opening the window never
//! waits for them and full-size covers never stay in memory. The small ones are
//! saved too: reading a full-size cover takes the processor a hundred times as long.

use image::RgbaImage;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::path::{Path, PathBuf};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Where the small ones are, in the covers' folder.
pub const SMALL: &str = "small";

/// The small copy of a cover, made now if it isn't there or the cover is newer.
fn small(dir: &Path, file: &str, h: u32) -> Option<RgbaImage> {
    let from = dir.join(file);
    let saved = dir.join(SMALL).join(format!("{file}.{h}.png"));
    let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    if time(&saved).zip(time(&from)).is_some_and(|(s, f)| s >= f) {
        if let Ok(img) = image::open(&saved) {
            return Some(img.to_rgba8());
        }
    }
    let img = shrink(&from, h)?;
    // Written under another name first: two windows may be at it at once.
    let part = saved.with_extension(format!("{}.part", std::process::id()));
    let _ = std::fs::create_dir_all(dir.join(SMALL));
    let done = img.save_with_format(&part, image::ImageFormat::Png).is_ok() && std::fs::rename(&part, &saved).is_ok();
    if !done {
        let _ = std::fs::remove_file(&part);
    }
    Some(img)
}

/// The picture at most `h` high.
fn shrink(path: &Path, h: u32) -> Option<RgbaImage> {
    #[cfg(target_os = "macos")]
    if let Some(img) = apple::shrink(path, h) {
        return Some(img);
    }
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let small = if img.height() > h { img.resize(u32::MAX, h, image::imageops::FilterType::Triangle) } else { img };
    Some(small.to_rgba8())
}

/// The same with macOS's own image reader.
#[cfg(target_os = "macos")]
mod apple {
    use image::RgbaImage;
    use objc2_core_foundation::{kCFBooleanFalse, kCFBooleanTrue, CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize, CFURL};
    use objc2_core_graphics::{kCGColorSpaceSRGB, CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGInterpolationQuality};
    use objc2_image_io::{kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceShouldCache, kCGImageSourceThumbnailMaxPixelSize, CGImageSource};
    use std::path::Path;

    pub fn shrink(path: &Path, h: u32) -> Option<RgbaImage> {
        let url = CFURL::from_file_path(path)?;
        // Twice as big as needed, then drawn at the exact size: smoother.
        let most = CFNumber::new_i64(h as i64 * 2);
        // SAFETY: Apple's own constants, each with a value of the type it takes.
        let small = unsafe {
            let keys: [&CFString; 3] = [kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceShouldCache, kCGImageSourceThumbnailMaxPixelSize];
            let values: [&CFType; 3] = [kCFBooleanTrue?, kCFBooleanFalse?, &most];
            let how = CFDictionary::from_slices(&keys, &values);
            CGImageSource::with_url(&url, None)?.thumbnail_at_index(0, Some(how.as_opaque()))?
        };
        let (iw, ih) = (CGImage::width(Some(&small)) as f64, CGImage::height(Some(&small)) as f64);
        if iw < 1.0 || ih < 1.0 {
            return None;
        }
        let by = (h as f64 / ih).min(1.0);
        let (w, h) = ((iw * by).round().max(1.0), (ih * by).round().max(1.0));
        let mut px = vec![0u8; w as usize * h as usize * 4];
        // SAFETY: `px` is as big as said and outlives the context.
        unsafe {
            let colors = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
            let to = CGBitmapContextCreate(px.as_mut_ptr().cast(), w as usize, h as usize, 8, w as usize * 4, Some(&colors), CGImageAlphaInfo::PremultipliedLast.0)?;
            CGContext::set_interpolation_quality(Some(&to), CGInterpolationQuality::High);
            CGContext::draw_image(Some(&to), CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h)), Some(&small));
        }
        // See-through parts come with their colors already darkened.
        for p in px.chunks_exact_mut(4).filter(|p| p[3] != 0 && p[3] != 255) {
            let a = p[3] as u32;
            p[..3].iter_mut().for_each(|c| *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8);
        }
        RgbaImage::from_raw(w as u32, h as u32, px)
    }
}

/// Loads each (key, file) and hands it over on the window's thread.
pub fn load_all(dir: PathBuf, files: Vec<(String, String)>, scale: f32, done: impl Fn(String, String, Image) + Send + Clone + 'static) {
    if files.is_empty() {
        return;
    }
    // Tall enough for the biggest row (104 px) at this screen scale.
    let h = (104.0 * scale).round() as u32;
    std::thread::spawn(move || {
        for (key, file) in files {
            // Only files the app saved there itself.
            if file.contains(['/', '\\']) || file.contains("..") {
                continue;
            }
            let Some(img) = small(&dir, &file, h) else { continue };
            let px = Pixels::clone_from_slice(img.as_raw(), img.width(), img.height());
            let done = done.clone();
            let _ = slint::invoke_from_event_loop(move || done(key, file, Image::from_rgba8(px)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cover_is_made_small_once() {
        let dir = std::env::temp_dir().join(format!("ww-covers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cover = |r: u8| image::RgbImage::from_pixel(300, 600, image::Rgb([r, 40, 90])).save(dir.join("a.png")).unwrap();
        let red = |i: &RgbaImage| i.get_pixel(50, 100).0[0];
        cover(200);
        let first = small(&dir, "a.png", 208).unwrap();
        assert_eq!(first.dimensions(), (104, 208));
        assert!(red(&first).abs_diff(200) < 4, "{}", red(&first));
        let saved = dir.join(SMALL).join("a.png.208.png");
        // What's saved is what's used, until the cover changes.
        RgbaImage::from_pixel(104, 208, image::Rgba([1, 2, 3, 255])).save(&saved).unwrap();
        assert_eq!(red(&small(&dir, "a.png", 208).unwrap()), 1);
        std::thread::sleep(std::time::Duration::from_millis(30));
        cover(100);
        assert!(red(&small(&dir, "a.png", 208).unwrap()).abs_diff(100) < 4);
        // A broken copy is made again.
        std::fs::write(&saved, "no picture").unwrap();
        assert!(red(&small(&dir, "a.png", 208).unwrap()).abs_diff(100) < 4);
        // One that's small already stays as it is.
        image::RgbImage::from_pixel(40, 60, image::Rgb([9, 9, 9])).save(dir.join("b.png")).unwrap();
        assert_eq!(small(&dir, "b.png", 208).unwrap().dimensions(), (40, 60));
        assert!(small(&dir, "missing.png", 208).is_none());
        assert_eq!(std::fs::read_dir(dir.join(SMALL)).unwrap().count(), 2, "no half-written ones left");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
