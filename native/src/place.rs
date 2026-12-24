//! Where the popup and the right-click menu go: beside the tray icon, on its
//! screen, never over an edge. In physical pixels, except sizes, which are
//! what the design is drawn in.

use serde::Deserialize;

/// The tray icon.
#[derive(Deserialize, Clone, Copy, Debug)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Screen {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub scale: f64,
}

impl Screen {
    fn has(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

#[derive(Debug, PartialEq)]
pub struct Spot {
    pub at: Option<(i32, i32)>,
    pub size: (f64, f64),
}

const MENU_W: f64 = 400.0;
const MENU_H: f64 = 960.0;
const MENU_MIN_H: f64 = 420.0;

/// The window's size the first time: smaller on a small screen, with room for
/// its title bar and the taskbar.
pub fn first_size(s: Option<&Screen>) -> (f64, f64) {
    let room = |len: f64, scale: f64, keep: f64| len / scale - keep;
    s.map_or((1280.0, 820.0), |s| {
        (room(s.w, s.scale, 20.0).clamp(380.0, 1280.0), room(s.h, s.scale, 100.0).clamp(520.0, 820.0))
    })
}

pub fn center(s: &Screen, size: (f64, f64)) -> (i32, i32) {
    let at = |start: f64, room: f64, len: f64| (start + ((room - len * s.scale) / 2.0).max(0.0)) as i32;
    (at(s.x, s.w, size.0), at(s.y, s.h, size.1))
}

/// The screen the icon is on, or else the window's own.
fn screen(anchor: Option<Rect>, all: &[Screen], here: Option<(f64, f64)>) -> Option<Screen> {
    let icon = anchor.and_then(|a| all.iter().find(|s| s.has(a.x + a.w / 2.0, a.y + a.h / 2.0)));
    icon.or_else(|| here.and_then(|(x, y)| all.iter().find(|s| s.has(x, y)))).or(all.first()).copied()
}

/// Icon at the top of the screen: open below it; otherwise above.
fn beside(a: Rect, s: Screen, size: (f64, f64)) -> Spot {
    let (w, h) = (size.0 * s.scale, size.1 * s.scale);
    let y = if a.y < s.y + s.h / 2.0 { a.y + a.h + 6.0 } else { a.y - h - 6.0 };
    let keep = |v: f64, start: f64, room: f64, len: f64| v.min(start + room - len - 8.0).max(start + 8.0);
    let x = keep(a.x + a.w / 2.0 - w / 2.0, s.x, s.w, w);
    Spot { at: Some((x as i32, keep(y, s.y, s.h, h) as i32)), size }
}

pub fn popup(anchor: Option<Rect>, all: &[Screen], here: Option<(f64, f64)>, size: (f64, f64)) -> Spot {
    match (anchor, screen(anchor, all, here)) {
        (Some(a), Some(s)) => beside(a, s, size),
        (None, Some(s)) => Spot { at: Some(center(&s, size)), size },
        _ => Spot { at: None, size },
    }
}

/// As tall as the design, or as much as fits beside the icon.
pub fn menu(anchor: Option<Rect>, all: &[Screen], here: Option<(f64, f64)>) -> Spot {
    let Some(s) = screen(anchor, all, here) else { return Spot { at: None, size: (MENU_W, MENU_H) } };
    let room = match anchor {
        Some(a) if a.y < s.y + s.h / 2.0 => s.y + s.h - a.y - a.h,
        Some(a) => a.y - s.y,
        None => s.h,
    };
    let h = ((room - 14.0) / s.scale).clamp(MENU_MIN_H, MENU_H);
    popup(anchor, all, here, (MENU_W, h))
}

/// Whether a saved window's title bar would land on one of the screens now
/// connected (one may have been unplugged since).
pub fn on_screen(all: &[Screen], x: i32, y: i32) -> bool {
    all.iter().any(|s| s.has(x as f64 + 60.0, y as f64 + 15.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Screen = Screen { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, scale: 1.0 };
    const TWO: Screen = Screen { x: 1920.0, y: 0.0, w: 3840.0, h: 2160.0, scale: 2.0 };

    #[test]
    fn popup_sits_above_a_bottom_taskbar() {
        let icon = Rect { x: 1800.0, y: 1040.0, w: 24.0, h: 40.0 };
        let p = popup(Some(icon), &[ONE, TWO], None, (380.0, 600.0));
        assert_eq!(p.at, Some((1920 - 380 - 8, 1040 - 600 - 6)));
        // At the top (macOS), below the icon.
        let p = popup(Some(Rect { y: 0.0, x: 900.0, ..icon }), &[ONE], None, (380.0, 600.0));
        assert_eq!(p.at, Some((722, 46)));
    }

    #[test]
    fn the_first_window_fits_the_screen() {
        assert_eq!(first_size(Some(&ONE)), (1280.0, 820.0));
        assert_eq!(first_size(Some(&TWO)), (1280.0, 820.0));
        assert_eq!(first_size(Some(&Screen { w: 1024.0, h: 768.0, ..ONE })), (1004.0, 668.0));
        assert_eq!(first_size(None), (1280.0, 820.0));
    }

    #[test]
    fn uses_the_scale_of_the_icons_screen() {
        let icon = Rect { x: 5000.0, y: 2080.0, w: 48.0, h: 80.0 };
        let p = popup(Some(icon), &[ONE, TWO], Some((0.0, 0.0)), (380.0, 600.0));
        assert_eq!(p.at, Some((5024 - 380, 2080 - 1200 - 6)));
        let m = menu(Some(icon), &[ONE, TWO], None);
        assert_eq!(m.size, (400.0, 960.0));
    }

    #[test]
    fn menu_fits_the_room() {
        let icon = Rect { x: 1800.0, y: 720.0, w: 24.0, h: 48.0 };
        let laptop = Screen { w: 1366.0, h: 768.0, ..ONE };
        assert_eq!(menu(Some(Rect { x: 1200.0, ..icon }), &[laptop], None).size.1, 706.0);
        assert_eq!(menu(Some(Rect { x: 1200.0, y: 390.0, ..icon }), &[laptop], None).size.1, MENU_MIN_H);
        assert_eq!(menu(None, &[ONE], None).size, (400.0, 960.0));
        assert_eq!(menu(None, &[], None).at, None);
    }

    #[test]
    fn a_window_from_an_unplugged_screen_is_centered() {
        assert!(on_screen(&[ONE], 100, 100) && !on_screen(&[ONE], 2500, 100));
        assert_eq!(center(&ONE, (1280.0, 820.0)), (320, 130));
        // Bigger than the screen: the title bar stays reachable.
        assert_eq!(center(&ONE, (2200.0, 1300.0)), (0, 0));
    }
}
