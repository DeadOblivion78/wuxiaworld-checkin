//! How far a notch of the mouse wheel scrolls, and whether things may move.

use slint::winit_030::winit::event::MouseScrollDelta;
use std::sync::atomic::{AtomicBool, Ordering};

/// What Slint makes of one notch.
const SLINT: f32 = 60.0;

/// Windows' mouse settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouse {
    /// "Lines to scroll at a time". None is "one screen at a time".
    lines: Option<u32>,
    /// A notch glides: "Animation effects" are on.
    pub glide: bool,
}

impl Default for Mouse {
    fn default() -> Self {
        Mouse { lines: Some(3), glide: true }
    }
}

/// The distance for a wheel event in a list that shows `view` of itself, in
/// logical pixels. At Windows' usual 3 lines a notch is what browsers make of
/// it, 100, or 15% of a tall list: about one and a half novels, as 10 fit.
pub fn distance(delta: f32, view: f32, mouse: Mouse) -> f32 {
    if cfg!(target_os = "macos") {
        return delta;
    }
    let notches = delta / SLINT;
    let Some(lines) = mouse.lines else { return notches * view * 0.9 };
    // A touchpad sends small parts of a notch and is as fast as anywhere else.
    let whole = (notches - notches.round()).abs() < 0.01;
    let notch = if whole { (view * 0.15).clamp(100.0, 180.0) } else { 100.0 };
    let far = notch * lines as f32 / 3.0;
    // Never past something unseen.
    notches * far.min(view * 0.9)
}

#[cfg(windows)]
pub fn mouse() -> Mouse {
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, to: *mut u32, save: u32) -> i32;
    }
    let get = |action| {
        let mut v = 0u32;
        // SAFETY: both settings asked for below are one 32-bit number.
        (unsafe { SystemParametersInfoW(action, 0, &mut v, 0) } != 0).then_some(v)
    };
    const WHEEL_LINES: u32 = 0x68;
    const ANIMATIONS: u32 = 0x1042;
    let lines = get(WHEEL_LINES).unwrap_or(3);
    Mouse { lines: (lines != u32::MAX).then_some(lines), glide: get(ANIMATIONS) != Some(0) }
}

#[cfg(not(windows))]
pub fn mouse() -> Mouse {
    // On a Mac a trackpad's own events already glide, momentum and all. Those
    // of a mouse with a wheel come in notches, as on Windows.
    let glide = cfg!(not(target_os = "macos")) || NOTCHES.load(Ordering::Relaxed) && motion();
    Mouse { glide, ..Mouse::default() }
}

/// The last turn came from a wheel with notches, not from a trackpad.
static NOTCHES: AtomicBool = AtomicBool::new(false);

/// The wheel or trackpad was used. Called before the lists hear of it.
pub fn turned(by: &MouseScrollDelta) {
    NOTCHES.store(matches!(by, MouseScrollDelta::LineDelta(..)), Ordering::Relaxed);
}

/// Whether the user lets apps animate: "Animation effects" on Windows,
/// "Reduce motion" off on a Mac. Not the same as `glide`, which a Mac never
/// needs from us.
#[cfg(not(target_os = "macos"))]
pub fn motion() -> bool {
    mouse().glide
}

#[cfg(target_os = "macos")]
pub fn motion() -> bool {
    !objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn a_notch_passes_more_than_a_novel() {
        let far = |view| distance(-60.0, view, Mouse::default());
        // The popup, 1080p and 1440p; a tenth of a list is a novel.
        assert_eq!([far(400.0), far(780.0), far(1150.0)].map(f32::round), [-100.0, -117.0, -173.0]);
        assert_eq!(far(3000.0), -180.0);
        // Three notches in one event.
        assert_eq!(distance(180.0, 400.0, Mouse::default()), 300.0);
    }

    #[test]
    fn follows_the_windows_settings() {
        let with = |lines| Mouse { lines, glide: true };
        assert_eq!(distance(60.0, 400.0, with(Some(6))), 200.0);
        assert_eq!(distance(60.0, 400.0, with(Some(0))), 0.0);
        assert_eq!(distance(60.0, 400.0, with(None)), 360.0);
        // More lines than fit: nothing is skipped.
        assert_eq!(distance(60.0, 400.0, with(Some(100))), 360.0);
    }

    #[test]
    fn a_touchpad_isnt_sped_up() {
        assert_eq!(distance(6.0, 1150.0, Mouse::default()).round(), 10.0);
    }
}
