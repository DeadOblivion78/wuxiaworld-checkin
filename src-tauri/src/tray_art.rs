//! The tray icon's drawing: a key with the check-in diamond inside its ring,
//! the red reset diamond (top right) and the three mission dots (bottom).
//!
//! It's drawn at the exact size it will be shown at. The design is laid out
//! on a 24-unit square, then its edges are moved to whole pixels, because at
//! 16 px a shape that straddles two pixels turns into a blur.

use crate::tray::Look;

pub const BLUE: [u8; 3] = [0x3b, 0x82, 0xf6];
pub const RED: [u8; 3] = [0xef, 0x44, 0x44];
pub const GREEN: [u8; 3] = [0x3d, 0xdc, 0x97];
pub const GREY: [u8; 3] = [0x8b, 0x93, 0xa7];

/// Where everything goes, in pixels, for an icon `n` pixels wide.
struct Layout {
    /// Line width of the key.
    line: f32,
    /// The ring's center and outer radius.
    ring: (f32, f32, f32),
    /// Half the width of the check-in diamond.
    check: f32,
    /// The key's teeth: left edge and bottom of each.
    teeth: [(f32, f32); 2],
    /// The red diamond's center and half width.
    red: (f32, f32, f32),
    /// The mission dots' centers, their shared height and radius.
    dots: ([f32; 3], f32, f32),
}

impl Layout {
    fn new(n: f32) -> Self {
        let u = n / 24.0;
        let line = (2.0 * u).round().max(2.0);
        // The ring's width and the line are both odd or both even, so the
        // key's shaft sits exactly halfway up the ring, on whole pixels.
        let mut width = (13.2 * u).ceil();
        if (width - line) % 2.0 != 0.0 {
            width += 1.0;
        }
        let r = width / 2.0;
        let top = (2.2 * u).round();
        let cy = top + r;
        let shaft_bottom = cy + line / 2.0;
        let last = n - line;
        let gap = (2.0 * u).round().max(1.0);
        let red = (4.2 * u).round();
        let dot = ((4.0 * u).round() / 2.0).max(1.5);
        let first_dot = (3.1 * u).round() + dot;
        // An even step between the dots keeps all three equally sharp.
        let step = ((n - 2.0 * first_dot) / 2.0).round();
        Layout {
            line,
            ring: (r, cy, r),
            check: (r - line) * 0.8,
            teeth: [
                (last - gap - line, shaft_bottom + (2.5 * u).round()),
                (last, shaft_bottom + (2.0 * u).round()),
            ],
            red: (n - red, red, red),
            dots: ([first_dot, first_dot + step, first_dot + 2.0 * step], n - dot, dot),
        }
    }
}

/// Paint a shape over the icon with soft edges. With `cut`, clear it instead.
fn fill(px: &mut [u8], n: u32, rgb: Option<[u8; 3]>, inside: impl Fn(f32, f32) -> bool) {
    const S: u32 = 8;
    for y in 0..n {
        for x in 0..n {
            let mut hits = 0;
            for k in 0..S * S {
                let sx = x as f32 + ((k % S) as f32 + 0.5) / S as f32;
                let sy = y as f32 + ((k / S) as f32 + 0.5) / S as f32;
                hits += inside(sx, sy) as u32;
            }
            if hits == 0 {
                continue;
            }
            let a = hits as f32 / (S * S) as f32;
            let p = &mut px[((y * n + x) * 4) as usize..][..4];
            let under = p[3] as f32 / 255.0;
            let Some(rgb) = rgb else {
                p[3] = (under * (1.0 - a) * 255.0).round() as u8;
                continue;
            };
            let out = a + under * (1.0 - a);
            for c in 0..3 {
                p[c] = ((rgb[c] as f32 * a + p[c] as f32 * under * (1.0 - a)) / out).round() as u8;
            }
            p[3] = (out * 255.0).round() as u8;
        }
    }
}

fn circle(cx: f32, cy: f32, r: f32) -> impl Fn(f32, f32) -> bool {
    move |x, y| (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

fn diamond(cx: f32, cy: f32, r: f32) -> impl Fn(f32, f32) -> bool {
    move |x, y| (x - cx).abs() + (y - cy).abs() <= r
}

/// The icon as `n` x `n` RGBA pixels.
pub fn draw(n: u32, look: Look) -> Vec<u8> {
    let mut px = vec![0u8; (n * n * 4) as usize];
    let l = Layout::new(n as f32);
    let (cx, cy, r) = l.ring;
    let half = l.line / 2.0;
    fill(&mut px, n, Some(BLUE), |x, y| {
        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        let ring = d <= r && d >= r - l.line;
        let shaft = x >= cx + r - l.line && (y - cy).abs() <= half;
        let tooth = l.teeth.iter().any(|&(left, bottom)| x >= left && x <= left + l.line && y >= cy && y <= bottom);
        ring || (shaft && d >= r - l.line) || tooth
    });
    let mark = |on: bool| Some(if on { GREEN } else { GREY });
    fill(&mut px, n, mark(look.checked_in), diamond(cx, cy, l.check));
    if let Some(done) = look.dots {
        let (xs, y, r) = l.dots;
        for (x, on) in xs.into_iter().zip(done) {
            fill(&mut px, n, mark(on), circle(x, y, r));
        }
    }
    if look.badge {
        let (x, y, r) = l.red;
        // A clear edge around it, so it stands apart from the key.
        fill(&mut px, n, None, diamond(x, y, r + n as f32 / 24.0));
        fill(&mut px, n, Some(RED), diamond(x, y, r));
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every tray size Windows uses, from 100% to 400% scaling.
    #[test]
    fn every_mark_is_solid_and_apart_at_every_size() {
        for n in [16, 20, 24, 28, 32, 40, 48, 56, 64] {
            let l = Layout::new(n as f32);
            let at = |px: &[u8], x: f32, y: f32| {
                let i = ((y as u32 * n + x as u32) * 4) as usize;
                [px[i], px[i + 1], px[i + 2], px[i + 3]]
            };
            let solid = |c: [u8; 3]| [c[0], c[1], c[2], 255];
            let (cx, cy, r) = l.ring;
            let (xs, dy, _) = l.dots;

            let px = draw(n, Look { badge: true, checked_in: false, dots: Some([true, false, false]) });
            assert_eq!(at(&px, cx, cy), solid(GREY), "check-in grey at {n}px");
            assert_eq!(at(&px, l.red.0, l.red.1), solid(RED), "reset mark at {n}px");
            assert_eq!(at(&px, xs[0], dy), solid(GREEN), "first mission at {n}px");
            assert_eq!(at(&px, xs[2], dy), solid(GREY), "last mission at {n}px");
            assert_eq!(at(&px, cx, cy + r + 0.5)[3], 0, "clear space under the ring at {n}px");

            let px = draw(n, Look { badge: false, checked_in: true, dots: None });
            assert_eq!(at(&px, cx, cy), solid(GREEN), "check-in green at {n}px");
            assert_eq!(at(&px, l.red.0, 0.0)[3], 0, "no reset mark at {n}px");
            assert_eq!(at(&px, xs[1], dy)[3], 0, "no mission dots at {n}px");
        }
    }
}
