//! The window's background: the dark color with a soft blue light in the top
//! left corner and a green one bottom right. While the chapter grid is open,
//! it's a dimmed picture of the page with the grid's panel floating on it.

use slint::{Image, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer};

const BASE: [f32; 3] = [11.0, 14.0, 21.0];

/// A light: its color, how strong it is in the middle, where that is and how
/// far it reaches, as shares of the window.
struct Light {
    color: [f32; 3],
    alpha: f32,
    at: (f32, f32),
    reach: (f32, f32),
}

const LIGHTS: [Light; 2] = [
    Light { color: [79.0, 140.0, 255.0], alpha: 0x2e as f32 / 255.0, at: (0.0, 0.0), reach: (1.2 * 0.6, 0.6 * 0.6) },
    Light { color: [62.0, 224.0, 161.0], alpha: 0x14 as f32 / 255.0, at: (1.0, 1.0), reach: (0.9 * 0.6, 0.5 * 0.6) },
];

/// The background's color at a place given as shares of the window.
fn color(x: f32, y: f32) -> [f32; 3] {
    LIGHTS.iter().fold(BASE, |under, l| {
        let (dx, dy) = ((x - l.at.0) / l.reach.0, (y - l.at.1) / l.reach.1);
        if dx.abs() >= 1.0 || dy.abs() >= 1.0 {
            return under;
        }
        let far = (dx * dx + dy * dy).sqrt();
        let a = l.alpha * (1.0 - far).max(0.0);
        mix(under, l.color, a)
    })
}

/// A color and how much it covers.
type Paint = ([f32; 3], f32);
const WHITE: [f32; 3] = [255.0; 3];
const EDGE: f32 = 0x17 as f32 / 255.0;

/// A card on the background, in physical pixels: a gradient, a thin white
/// edge and round corners, like the cards the .slint files draw themselves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    scale: f32,
    radius: f32,
    from: Paint,
    to: Paint,
}

impl Card {
    /// The novel list's (T.card).
    pub fn list(x: f32, y: f32, w: f32, h: f32, scale: f32) -> Self {
        let (from, to) = ((WHITE, 0x17 as f32 / 255.0), (WHITE, 0x0e as f32 / 255.0));
        Self { x, y, w, h, scale, radius: 14.0 * scale, from, to }
    }

    /// The chapter grid's, in the middle of a window of `w` by `h`. The same
    /// place as in grid.slint.
    pub fn grid(w: f32, h: f32, scale: f32) -> Self {
        let gap = if w < 1000.0 * scale { 14.0 * scale } else { (h * 0.05).clamp(24.0 * scale, 72.0 * scale) };
        let cw = (1480.0 * scale).min(w - 2.0 * gap);
        let (from, to) = (([30.0, 36.0, 50.0], 1.0), ([16.0, 20.0, 30.0], 1.0));
        Self { x: ((w - cw) / 2.0).round(), y: gap.round(), w: cw.round(), h: (h - 2.0 * gap).round(), scale, radius: 16.0 * scale, from, to }
    }

    /// How far a place is from the card's edge, negative inside.
    fn out(&self, x: f32, y: f32) -> f32 {
        let (cx, cy) = (x - self.x - self.w / 2.0, y - self.y - self.h / 2.0);
        let (qx, qy) = (cx.abs() - self.w / 2.0 + self.radius, cy.abs() - self.h / 2.0 + self.radius);
        let round = if qx > 0.0 && qy > 0.0 { (qx * qx + qy * qy).sqrt() } else { qx.max(qy) };
        round - self.radius
    }

    /// The color at a pixel's middle, over `under`.
    fn over(&self, under: [f32; 3], x: f32, y: f32) -> [f32; 3] {
        let (cx, cy) = (x - self.x - self.w / 2.0, y - self.y - self.h / 2.0);
        let out = self.out(x, y);
        let inside = (0.5 - out).clamp(0.0, 1.0);
        if inside == 0.0 {
            return under;
        }
        // The same as @linear-gradient(160deg, ..).
        let (sin, cos) = (0.342_020_14, -0.939_692_6);
        let len = self.w * sin - self.h * cos;
        let t = ((cx * sin - cy * cos) / len + 0.5).clamp(0.0, 1.0);
        let fill = mix(under, mix(self.from.0, self.to.0, t), self.from.1 + (self.to.1 - self.from.1) * t);
        let edged = mix(fill, WHITE, EDGE * (out + self.scale + 0.5).clamp(0.0, 1.0));
        mix(under, edged, inside)
    }

    /// How dark the page is at a place outside the card: dimmed all over, and
    /// more in the card's shadow, which falls a little down.
    fn shade(&self, x: f32, y: f32) -> f32 {
        let far = self.out(x, y - 14.0 * self.scale) / (SHADOW * self.scale);
        let near = (1.0 - far).clamp(0.0, 1.0);
        DIM + (0.92 - DIM) * near * near
    }
}

/// How much the page behind the grid is dimmed, and how far the shadow goes.
const DIM: f32 = 0.5;
const SHADOW: f32 = 56.0;
const DARK: [f32; 3] = [5.0, 7.0, 12.0];

/// The page, dimmed, with `card` floating on it. `last` is the picture made
/// before for the same size and card: only the page's part is made again.
pub fn floating(page: &SharedPixelBuffer<Rgba8Pixel>, card: &Card, last: Option<SharedPixelBuffer<Rgb8Pixel>>) -> SharedPixelBuffer<Rgb8Pixel> {
    let w = page.width() as usize;
    let last = last.filter(|l| (l.width(), l.height()) == (page.width(), page.height()));
    let again = last.is_some();
    let mut px = last.unwrap_or_else(|| SharedPixelBuffer::new(page.width(), page.height()));
    // Where nothing but the card shows, and where the shadow ends.
    let (r, reach) = (card.radius, (SHADOW + 14.0) * card.scale);
    let row = |y: f32, edge: f32| y > card.y + edge && y < card.y + card.h - edge;
    let solid = (card.x + 2.0).ceil() as usize..((card.x + card.w - 2.0).max(0.0) as usize).min(w);
    let near = (card.x - reach).max(0.0) as usize..((card.x + card.w + reach) as usize).min(w);
    let keep = ((1.0 - DIM) * 256.0) as u32;
    let dark = DARK.map(|c| (c * DIM * 256.0) as u32);
    let plain = |p: &Rgba8Pixel| Rgb8Pixel {
        r: ((p.r as u32 * keep + dark[0]) >> 8) as u8,
        g: ((p.g as u32 * keep + dark[1]) >> 8) as u8,
        b: ((p.b as u32 * keep + dark[2]) >> 8) as u8,
    };
    for (y, (to, from)) in px.make_mut_slice().chunks_exact_mut(w).zip(page.as_slice().chunks_exact(w)).enumerate() {
        let fy = y as f32 + 0.5;
        let shaded = if row(fy, -reach) { near.clone() } else { 0..0 };
        let done = if again && row(fy, r) { solid.clone() } else { 0..0 };
        for x in 0..w {
            if done.contains(&x) {
                continue;
            }
            to[x] = if shaded.contains(&x) {
                let (p, fx) = (from[x], x as f32 + 0.5);
                let under = if solid.contains(&x) && row(fy, r) { DARK } else { mix([p.r as f32, p.g as f32, p.b as f32], DARK, card.shade(fx, fy)) };
                dithered(card.over(under, fx, fy), x, y)
            } else {
                plain(&from[x])
            };
        }
    }
    px
}

fn mix(a: [f32; 3], b: [f32; 3], share: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * share)
}

/// The picture for a window of `w` by `h` physical pixels.
pub fn image(w: u32, h: u32, card: Option<Card>) -> Image {
    let (w, h) = (w.max(1), h.max(1));
    let mut px = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
    for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let mut c = color(fx / w as f32, fy / h as f32);
        if let Some(card) = &card {
            c = card.over(c, fx, fy);
        }
        *p = dithered(c, x as usize, y as usize);
    }
    Image::from_rgb8(px)
}

/// A fixed pattern of tiny differences hides the bands between colors this
/// close.
fn dithered(c: [f32; 3], x: usize, y: usize) -> Rgb8Pixel {
    let step = ORDER[y % 4][x % 4] as f32 / 16.0;
    let [r, g, b] = c.map(|c| (c + step) as u8);
    Rgb8Pixel { r, g, b }
}

const ORDER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lights_are_in_their_corners() {
        let [_, _, blue] = color(0.0, 0.0);
        let [_, green, _] = color(1.0, 1.0);
        assert!(blue > 60.0 && green > 28.0);
        assert_eq!(color(0.9, 0.1), BASE);
        assert_eq!(color(0.1, 0.9), BASE);
    }

    #[test]
    fn the_card_is_where_it_should_be() {
        let c = Card::list(100.0, 50.0, 400.0, 300.0, 1.0);
        let at = |x, y| c.over([0.0; 3], x, y)[0];
        assert_eq!(at(99.5, 200.5), 0.0);
        assert!(at(100.5, 200.5) > at(110.5, 200.5) + 15.0, "the edge is brighter");
        assert_eq!(at(101.0, 51.0), 0.0, "round corners");
        assert!(at(120.5, 60.5) > at(480.5, 340.5), "stronger at the top");
        assert!((at(300.0, 200.0) - (0x17 + 0x0e) as f32 / 2.0).abs() < 0.1);
    }

    #[test]
    fn the_grid_covers_all_but_a_margin() {
        let c = Card::grid(1000.0, 800.0, 1.0);
        assert_eq!((c.x, c.y, c.w, c.h), (40.0, 40.0, 920.0, 720.0));
        assert_eq!(Card::grid(3000.0, 800.0, 1.5).w, 2220.0);
        let small = Card::grid(380.0, 600.0, 1.0);
        assert_eq!((small.x, small.y, small.w, small.h), (14.0, 14.0, 352.0, 572.0));
    }

    #[test]
    fn the_grid_floats_on_the_page() {
        let page = |c: u8| {
            let mut p = SharedPixelBuffer::<Rgba8Pixel>::new(1200, 800);
            p.make_mut_slice().fill(Rgba8Pixel { r: c, g: c, b: c, a: 255 });
            p
        };
        let c = Card::grid(1200.0, 800.0, 1.0);
        let px = floating(&page(200), &c, None);
        let at = |px: &SharedPixelBuffer<Rgb8Pixel>, x: usize, y: usize| px.as_slice()[y * 1200 + x].r;
        assert!((95..110).contains(&at(&px, 2, 2)), "the page shows, dimmed");
        assert!(at(&px, 36, 400) < 60, "a shadow at the edge");
        assert!(at(&px, 600, 400) < 31, "nothing shows through the panel");
        // The page changed: the same as made from nothing.
        let again = floating(&page(90), &c, Some(px));
        assert!(again.as_slice() == floating(&page(90), &c, None).as_slice());
    }

    #[test]
    fn covers_the_window() {
        let size = image(1280, 820, None).size();
        assert_eq!((size.width, size.height), (1280, 820));
        assert_eq!(image(0, 0, None).size().width, 1, "a minimized window has no size");
    }
}
