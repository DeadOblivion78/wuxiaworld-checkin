//! A small drawing kit over tiny-skia for the header's animation: covers,
//! soft lights, blades and cards, in logical pixels.

// Drawing calls take a place, a size and a color.
#![allow(clippy::too_many_arguments)]

use std::collections::HashMap;
use tiny_skia::*;

pub type Rgb = [u8; 3];
pub const WHITE: Rgb = [255, 255, 255];
pub const BLUE: Rgb = [0x4f, 0x8c, 0xff];
pub const SKY: Rgb = [0x7f, 0xb0, 0xff];
pub const GOOD: Rgb = [0x3e, 0xe0, 0xa1];
pub const GOLD: Rgb = [0xfc, 0xd3, 0x4d];
pub const BAD: Rgb = [0xff, 0x80, 0x80];
pub const LOCK: Rgb = [0xff, 0x9a, 0x6b];
pub const DARK: Rgb = [0x0b, 0x0e, 0x15];

/// The strip's height.
pub const H: f32 = 46.0;
/// Its middle.
pub const MID: f32 = 23.0;

pub fn cl(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}
pub fn mix(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}
/// Slows down toward the end.
pub fn out(x: f32) -> f32 {
    1.0 - (1.0 - cl(x)).powi(3)
}
/// Slow at both ends.
pub fn io(x: f32) -> f32 {
    let x = cl(x);
    x * x * (3.0 - 2.0 * x)
}
/// Goes a little past 1 and comes back.
pub fn back(x: f32) -> f32 {
    let x = cl(x) - 1.0;
    1.0 + 2.2 * x.powi(3) + 1.2 * x * x
}
/// Up to 1 and down again.
pub fn bump(x: f32) -> f32 {
    if x <= 0.0 || x >= 1.0 { 0.0 } else { (std::f32::consts::PI * x).sin() }
}

fn color(c: Rgb, a: f32) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], (cl(a) * 255.0).round() as u8)
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let (k, mut p) = (r * 0.5523, PathBuilder::new());
    let (x1, y1) = (x + w, y + h);
    p.move_to(x + r, y);
    p.line_to(x1 - r, y);
    p.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    p.line_to(x1, y1 - r);
    p.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    p.line_to(x + r, y1);
    p.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}

/// Pictures made once and used in many frames.
#[derive(Default)]
pub struct Art {
    covers: HashMap<String, (u32, Pixmap)>,
    lights: HashMap<Rgb, Pixmap>,
    /// Drawings kept by name, with the size and scale they were made for.
    kept: HashMap<&'static str, ([u32; 3], Pixmap)>,
}

impl Art {
    /// A novel's picture changed.
    pub fn forget(&mut self, slug: &str) {
        self.covers.remove(slug);
    }

    /// Makes the cover `w` pixels wide with round corners, unless it's there.
    /// It gets an empty pixel around it, which makes its edges smooth however
    /// it's turned. `img` gives its picture, or two colors for one that has none.
    pub fn cover(&mut self, slug: &str, w: u32, img: impl FnOnce() -> (Option<image::RgbaImage>, [Rgb; 2])) {
        if w == 0 || self.covers.get(slug).is_some_and(|c| c.0 == w) {
            return;
        }
        let h = (w as f32 * 1.4).round() as u32;
        let (img, [c1, c2]) = img();
        let (Some(mut card), Some(shape)) = (Pixmap::new(w + 2, h + 2), rounded(0.0, 0.0, w as f32, h as f32, w as f32 * 0.11)) else { return };
        let picture = img.and_then(|i| {
            let i = image::imageops::resize(&i, w, h, image::imageops::FilterType::Triangle);
            let mut px = Pixmap::new(w, h)?;
            for (to, p) in px.pixels_mut().iter_mut().zip(i.pixels()) {
                *to = ColorU8::from_rgba(p[0], p[1], p[2], p[3]).premultiply();
            }
            Some(px)
        });
        let shader = match &picture {
            Some(p) => Pattern::new(p.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, 1.0, Transform::identity()),
            None => {
                let stops = vec![GradientStop::new(0.0, color(c1, 1.0)), GradientStop::new(1.0, color(c2, 1.0))];
                LinearGradient::new(Point::zero(), Point::from_xy(w as f32, h as f32), stops, SpreadMode::Pad, Transform::identity()).unwrap_or(Shader::SolidColor(color(c1, 1.0)))
            }
        };
        card.fill_path(&shape, &Paint { shader, ..Paint::default() }, FillRule::Winding, Transform::from_translate(1.0, 1.0), None);
        self.covers.insert(slug.into(), (w, card));
    }

    /// A round soft light.
    fn light(&mut self, c: Rgb) -> &Pixmap {
        self.lights.entry(c).or_insert_with(|| {
            let (n, mut px) = (64u32, Pixmap::new(64, 64).unwrap());
            for (i, p) in px.pixels_mut().iter_mut().enumerate() {
                let at = |v: u32| (v as f32 + 0.5) / (n as f32 / 2.0) - 1.0;
                let r = at(i as u32 % n).hypot(at(i as u32 / n));
                let stops = [(0.0, 1.0), (0.25, 0.533), (0.6, 0.133), (1.0, 0.0f32)];
                let a = stops.windows(2).find(|s| r <= s[1].0).map_or(0.0, |s| mix(s[0].1, s[1].1, (r - s[0].0) / (s[1].0 - s[0].0)));
                *p = ColorU8::from_rgba(c[0], c[1], c[2], (a * 255.0) as u8).premultiply();
            }
            px
        })
    }
}

/// Draws one frame. Everything goes through `t`, the current place, turn and
/// size, and gets `a`, the current opacity.
pub struct Pen<'a> {
    px: PixmapMut<'a>,
    art: &'a mut Art,
    pub t: Transform,
    pub a: f32,
}

impl<'a> Pen<'a> {
    /// `px` is RGBA with the color already multiplied by the opacity.
    pub fn new(px: &'a mut [u8], w: u32, h: u32, scale: f32, art: &'a mut Art) -> Option<Self> {
        let mut px = PixmapMut::from_bytes(px, w, h)?;
        px.fill(Color::TRANSPARENT);
        Some(Pen { px, art, t: Transform::from_scale(scale, scale), a: 1.0 })
    }

    /// Draws `f` with the middle at (x, y), turned by `r` and sized by `sx`, `sy`.
    pub fn at(&mut self, x: f32, y: f32, r: f32, sx: f32, sy: f32, f: impl FnOnce(&mut Self)) {
        let was = self.t;
        self.t = was.pre_translate(x, y).pre_rotate(r.to_degrees()).pre_scale(sx, sy);
        f(self);
        self.t = was;
    }

    /// Draws `f` with this opacity on top of the current one.
    pub fn faded(&mut self, a: f32, f: impl FnOnce(&mut Self)) {
        let was = self.a;
        self.a *= cl(a);
        if self.a > 0.01 {
            f(self);
        }
        self.a = was;
    }

    fn fill_path(&mut self, p: Option<Path>, c: Rgb, a: f32) {
        let a = self.a * cl(a);
        if let Some(p) = p.filter(|_| a > 0.004) {
            let paint = Paint { shader: Shader::SolidColor(color(c, a)), ..Paint::default() };
            self.px.fill_path(&p, &paint, FillRule::Winding, self.t, None);
        }
    }

    fn stroke_path(&mut self, p: Option<Path>, c: Rgb, a: f32, width: f32, dash: Option<[f32; 2]>) {
        let a = self.a * cl(a);
        if let Some(p) = p.filter(|_| a > 0.004) {
            let paint = Paint { shader: Shader::SolidColor(color(c, a)), ..Paint::default() };
            let round = dash.is_none();
            let stroke = Stroke {
                width,
                line_cap: if round { LineCap::Round } else { LineCap::Butt },
                line_join: if round { LineJoin::Round } else { LineJoin::Miter },
                dash: dash.and_then(|d| StrokeDash::new(d.to_vec(), 0.0)),
                ..Stroke::default()
            };
            self.px.stroke_path(&p, &paint, &stroke, self.t, None);
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgb, a: f32) {
        let a = self.a * cl(a);
        if let Some(r) = Rect::from_xywh(x, y, w, h).filter(|_| a > 0.004) {
            self.px.fill_rect(r, &Paint { shader: Shader::SolidColor(color(c, a)), ..Paint::default() }, self.t, None);
        }
    }

    pub fn card(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: f32) {
        self.fill_path(rounded(x, y, w, h, r), c, a);
    }

    pub fn frame(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: f32, width: f32, dash: Option<[f32; 2]>) {
        self.stroke_path(rounded(x, y, w, h, r), c, a, width, dash);
    }

    /// The gold front of an opened mission.
    pub fn gold(&mut self, w: f32, h: f32, r: f32) {
        let stops = [(0.0, [0xff, 0xf0, 0xb3]), (0.5, GOLD), (1.0, [0xd9, 0x9a, 0x1c])];
        let stops = stops.map(|(at, c)| GradientStop::new(at, color(c, self.a))).to_vec();
        let shader = LinearGradient::new(Point::from_xy(-w / 2.0, -h / 2.0), Point::from_xy(w / 2.0, h / 2.0), stops, SpreadMode::Pad, Transform::identity());
        if let (Some(p), Some(shader)) = (rounded(-w / 2.0, -h / 2.0, w, h, r), shader) {
            self.px.fill_path(&p, &Paint { shader, ..Paint::default() }, FillRule::Winding, self.t, None);
        }
    }

    pub fn dot(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        if r > 0.2 {
            self.fill_path(PathBuilder::from_circle(x, y, r), c, a);
        }
    }

    pub fn ring(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32, width: f32) {
        self.stroke_path(PathBuilder::from_circle(x, y, r), c, a, width, None);
    }

    /// Lines through the points, one after another.
    pub fn line(&mut self, pts: &[(f32, f32)], c: Rgb, a: f32, width: f32, dash: Option<[f32; 2]>) {
        self.stroke_path(points(pts, false), c, a, width, dash);
    }

    pub fn shape(&mut self, pts: &[(f32, f32)], c: Rgb, a: f32) {
        self.fill_path(points(pts, true), c, a);
    }

    pub fn glow(&mut self, c: Rgb, x: f32, y: f32, rx: f32, ry: f32, a: f32) {
        let a = self.a * cl(a);
        let Some(r) = Rect::from_xywh(x - rx, y - ry, rx * 2.0, ry * 2.0).filter(|_| a > 0.01) else { return };
        let light = self.art.light(c);
        let fit = Transform::from_translate(r.x(), r.y()).pre_scale(r.width() / light.width() as f32, r.height() / light.height() as f32);
        let shader = Pattern::new(light.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, a, fit);
        self.px.fill_rect(r, &Paint { shader, anti_alias: false, ..Paint::default() }, self.t, None);
    }

    /// A novel's cover, `w` wide with its middle at (x, y).
    pub fn cover(&mut self, slug: &str, x: f32, y: f32, w: f32, a: f32) {
        self.picture(slug, x, y, w, a, None);
    }

    /// Only the part of the cover inside `part`, which is around its middle.
    pub fn cover_part(&mut self, slug: &str, x: f32, y: f32, w: f32, a: f32, part: &[(f32, f32)]) {
        self.picture(slug, x, y, w, a, Some(part));
    }

    fn picture(&mut self, slug: &str, x: f32, y: f32, w: f32, a: f32, part: Option<&[(f32, f32)]>) {
        let a = self.a * cl(a);
        let Some((_, img)) = self.art.covers.get(slug).filter(|_| a > 0.01) else { return };
        let h = w * 1.4;
        let mut t = self.t.pre_translate(x - w / 2.0, y - h / 2.0);
        let s = w / (img.width() - 2) as f32;
        // At its own size and straight, it's copied pixel by pixel.
        let exact = part.is_none() && t.kx == 0.0 && t.ky == 0.0 && (t.sx * s - 1.0).abs() < 0.02 && (t.sy * s - 1.0).abs() < 0.02;
        if exact {
            self.px.draw_pixmap(t.tx.round() as i32 - 1, t.ty.round() as i32 - 1, img.as_ref(), &PixmapPaint { opacity: a, ..PixmapPaint::default() }, Transform::identity(), None);
            return;
        }
        t = t.pre_scale(s, s).pre_translate(-1.0, -1.0);
        let shader = Pattern::new(img.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, a, Transform::identity());
        let paint = Paint { shader, ..Paint::default() };
        match part {
            None => {
                let r = Rect::from_xywh(0.0, 0.0, img.width() as f32, img.height() as f32).unwrap();
                self.px.fill_rect(r, &Paint { anti_alias: false, ..paint }, t, None);
            }
            Some(pts) => {
                let pts: Vec<_> = pts.iter().map(|p| ((p.0 + w / 2.0) / s + 1.0, (p.1 + h / 2.0) / s + 1.0)).collect();
                if let Some(p) = points(&pts, true) {
                    self.px.fill_path(&p, &paint, FillRule::Winding, t, None);
                }
            }
        }
    }

    /// Draws `f`, `w` by `h`, once for this size and keeps it for `kept`.
    pub fn keep(&mut self, name: &'static str, w: f32, h: f32, f: impl FnOnce(&mut Pen)) {
        // A little finer than the screen's, for when it's shown bigger.
        let scale = self.t.sx.hypot(self.t.ky).clamp(0.5, 6.0).ceil();
        let made = [w.to_bits(), h.to_bits(), scale.to_bits()];
        if self.art.kept.get(name).is_some_and(|k| k.0 == made) {
            return;
        }
        let Some(mut px) = Pixmap::new((w * scale).ceil() as u32, (h * scale).ceil() as u32) else { return };
        let mut art = Art::default();
        f(&mut Pen { px: px.as_mut(), art: &mut art, t: Transform::from_scale(scale, scale), a: 1.0 });
        self.art.kept.insert(name, (made, px));
    }

    /// The part of a kept drawing from `x` on, `w` wide, its middle at (0, 0).
    pub fn kept(&mut self, name: &'static str, x: f32, w: f32, h: f32) {
        let (Some((made, img)), Some(r)) = (self.art.kept.get(name), Rect::from_xywh(-w / 2.0, -h / 2.0, w, h)) else { return };
        let k = 1.0 / f32::from_bits(made[2]);
        let fit = Transform::from_translate(-w / 2.0 - x, -h / 2.0).pre_scale(k, k);
        let shader = Pattern::new(img.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, self.a, fit);
        self.px.fill_rect(r, &Paint { shader, anti_alias: false, ..Paint::default() }, self.t, None);
    }

    /// A tile's face and edge, as far as `far` from `from`.
    pub fn spread(&mut self, w: f32, h: f32, r: f32, from: (f32, f32), far: f32, (face, edge): (Rgb, Rgb)) {
        if far <= 0.5 {
            return;
        }
        let end = (w + h) * 1.5;
        let q = cl(far / end);
        let shader = |c: Rgb| {
            let stops = vec![GradientStop::new(0.0, color(c, self.a)), GradientStop::new(q, color(c, self.a)), GradientStop::new((q + 0.004).min(1.0), color(c, 0.0))];
            RadialGradient::new(Point::from_xy(from.0, from.1), 0.0, Point::from_xy(from.0, from.1), end, stops, SpreadMode::Pad, Transform::identity())
        };
        if far >= w {
            self.card(0.0, 0.0, w, h, r, face, 1.0);
            return self.frame(0.5, 0.5, w - 1.0, h - 1.0, r - 0.5, edge, 1.0, 1.0, None);
        }
        if let (Some(p), Some(shader)) = (rounded(0.0, 0.0, w, h, r), shader(face)) {
            self.px.fill_path(&p, &Paint { shader, ..Paint::default() }, FillRule::Winding, self.t, None);
        }
        if let (Some(p), Some(shader)) = (rounded(0.5, 0.5, w - 1.0, h - 1.0, r - 0.5), shader(edge)) {
            self.px.stroke_path(&p, &Paint { shader, ..Paint::default() }, &Stroke { width: 1.6, ..Stroke::default() }, self.t, None);
        }
    }

    // ------------------------------------------------------------ pieces --

    /// A blade of light flying right, its point at x.
    pub fn blade(&mut self, x: f32, long: f32, a: f32, c: Rgb) {
        if a <= 0.01 {
            return;
        }
        self.glow(c, x - 60.0 * long, MID, 95.0 * long, 16.0, 0.8 * a);
        self.glow(SKY, x - 14.0, MID, 40.0, 13.0, a);
        self.shape(&[(x + 12.0, MID), (x - 6.0, MID - 2.4), (x - 74.0 * long, MID), (x - 6.0, MID + 2.4)], WHITE, a);
    }

    /// The mark of a cut from the top left to the bottom right, `h` after it.
    pub fn slash(&mut self, x: f32, y: f32, dx: f32, dy: f32, h: f32, long: f32, c: Rgb) {
        if h < 0.0 || h > long {
            return;
        }
        let (q, f) = (out(h / 0.07), 1.0 - cl((h - 0.08) / (long - 0.08)));
        self.glow(c, x, y, 34.0, 27.0, f * 0.8);
        self.line(&[(x - dx, y - dy), (x - dx + 2.0 * dx * q, y - dy + 2.0 * dy * q)], WHITE, f, 2.8 * f + 0.3, None);
    }

    pub fn sparks(&mut self, x: f32, y: f32, p: f32, c: Rgb, n: usize, far: f32, seed: usize) {
        if p <= 0.0 || p >= 1.0 {
            return;
        }
        for k in 0..n {
            let (an, m) = (seed as f32 + k as f32 * 2.4, out(p) * far * (0.55 + (k % 4) as f32 * 0.18));
            self.rect(x + an.cos() * m * 1.5, y + an.sin() * m * 0.7, 2.2, 2.2, c, 1.0 - p);
        }
    }

    /// A ring that grows and fades.
    pub fn wave(&mut self, x: f32, y: f32, p: f32, c: Rgb, far: f32) {
        if p > 0.0 && p < 1.0 {
            self.ring(x, y, 6.0 + out(p) * far, c, 1.0 - p, 2.4 * (1.0 - p) + 0.4);
        }
    }

    pub fn tick(&mut self, x: f32, y: f32, r: f32) {
        if r > 0.3 {
            self.dot(x, y, r, GOOD, 1.0);
            self.line(&[(x - r * 0.42, y + r * 0.02), (x - r * 0.1, y + r * 0.35), (x + r * 0.45, y - r * 0.32)], [6, 0x28, 0x1b], 1.0, r * 0.32, None);
        }
    }

    /// A chain across a card with its lock. From the cut on (`h` from 0) it falls off.
    pub fn chain(&mut self, w: f32, ht: f32, h: f32, c: Rgb) {
        let (f, m) = if h >= 0.0 { (1.0 - cl(h / 0.35), out(h / 0.35) * 13.0) } else { (1.0, 0.0) };
        if f <= 0.0 {
            return;
        }
        let (x, y) = (w / 2.0, ht / 2.0);
        self.line(&[(-x - m, -y + 5.0), (x - m, y - 5.0 + m * 0.4)], c, f, 1.7, Some([3.2, 2.0]));
        self.line(&[(x + m, -y + 5.0), (-x + m, y - 5.0 + m * 0.4)], c, f, 1.7, Some([3.2, 2.0]));
        self.dot(0.0, m * 0.8, 8.0, DARK, f);
        self.at(0.0, m * 0.8 - 0.6, 0.0, 0.78, 0.78, |p| {
            p.card(-5.5, -1.0, 11.0, 8.0, 2.0, c, f);
            let bow = |p: &mut Self| p.line(&[(3.4, -1.0), (3.4, -3.6), (2.4, -6.0), (0.0, -7.0), (-2.4, -6.0), (-3.4, -3.6), (-3.4, if h >= 0.0 { -2.6 } else { -1.0 })], c, f, 1.9, None);
            if h >= 0.0 { p.at(2.0, -2.0, 0.5, 1.0, 1.0, bow) } else { bow(p) }
        });
    }

    /// The reading light around a card: it starts at the left edge and runs
    /// right along the top and the bottom at once.
    pub fn edge(&mut self, cw: f32, ch: f32, p: f32) {
        let (x, y) = (cw / 2.0 + 2.5, ch / 2.0 + 2.5);
        let (len, q) = (2.0 * (x + y), cl(p) * 2.0 * (x + y));
        self.line(&[(-x, -y), (x, -y), (x, y), (-x, y), (-x, -y)], WHITE, 0.17, 3.0, None);
        for d in [-1.0, 1.0] {
            let mut pts = vec![(-x, 0.0)];
            let head = if q < y { (-x, d * q) } else if q < y + 2.0 * x { (q - y - x, d * y) } else { (x, d * (len - q)) };
            if q >= y {
                pts.push((-x, d * y));
            }
            if q >= y + 2.0 * x {
                pts.push((x, d * y));
            }
            pts.push(head);
            self.line(&pts, SKY, 1.0, 3.0, None);
            self.glow(WHITE, head.0, head.1, 9.0, 9.0, 1.0);
        }
    }

    pub fn key(&mut self, x: f32, y: f32, s: f32, c: Rgb, a: f32) {
        self.at(x, y, 0.0, s, s, |p| {
            p.ring(-4.0, 0.0, 3.4, c, a, 2.4);
            p.line(&[(-0.6, 0.0), (8.0, 0.0)], c, a, 2.4, None);
            p.line(&[(4.5, 0.0), (4.5, 3.0)], c, a, 2.4, None);
            p.line(&[(7.7, 0.0), (7.7, 2.6)], c, a, 2.4, None);
        });
    }

    /// A short number, drawn as lines, with its middle at (x, y). `size` is
    /// as for a font.
    pub fn number(&mut self, text: &str, x: f32, y: f32, size: f32, c: Rgb, a: f32) {
        let (u, thick) = (size * 0.46, size * 0.125);
        let step = u + thick * 1.75;
        let left = x - (text.chars().count() as f32 * step - thick * 1.75) / 2.0;
        for (i, ch) in text.chars().enumerate() {
            let mut p = PathBuilder::new();
            glyph(&mut p, ch, left + i as f32 * step, y - u * 0.75, u);
            self.stroke_path(p.finish(), c, a, thick, None);
        }
    }
}

fn points(pts: &[(f32, f32)], close: bool) -> Option<Path> {
    let mut p = PathBuilder::new();
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) }
    }
    if close {
        p.close();
    }
    p.finish()
}

/// A digit or "+", one `u` wide and one and a half high.
fn glyph(p: &mut PathBuilder, ch: char, x: f32, y: f32, u: f32) {
    // m: move, l: line, q: curve
    let lines: &[(char, &[f32])] = match ch {
        '1' => &[('m', &[0.18, 0.34]), ('l', &[0.6, 0.0]), ('l', &[0.6, 1.5])],
        '2' => &[('m', &[0.04, 0.42]), ('q', &[0.06, 0.0, 0.5, 0.0]), ('q', &[0.95, 0.0, 0.95, 0.42]), ('q', &[0.95, 0.74, 0.04, 1.5]), ('l', &[0.98, 1.5])],
        '3' => &[('m', &[0.06, 0.2]), ('q', &[0.22, 0.0, 0.5, 0.0]), ('q', &[0.92, 0.0, 0.92, 0.36]), ('q', &[0.92, 0.7, 0.42, 0.7]), ('q', &[0.98, 0.7, 0.98, 1.1]), ('q', &[0.98, 1.5, 0.48, 1.5]), ('q', &[0.18, 1.5, 0.0, 1.28])],
        '4' => &[('m', &[0.74, 1.5]), ('l', &[0.74, 0.0]), ('l', &[0.0, 1.06]), ('l', &[1.0, 1.06])],
        '5' => &[('m', &[0.9, 0.0]), ('l', &[0.18, 0.0]), ('l', &[0.1, 0.68]), ('q', &[0.28, 0.54, 0.5, 0.54]), ('q', &[0.98, 0.54, 0.98, 1.02]), ('q', &[0.98, 1.5, 0.48, 1.5]), ('q', &[0.18, 1.5, 0.0, 1.3])],
        '6' => &[('m', &[0.84, 0.05]), ('q', &[0.04, 0.3, 0.03, 1.02]), ('q', &[0.03, 1.5, 0.5, 1.5]), ('q', &[0.97, 1.5, 0.97, 1.04]), ('q', &[0.97, 0.6, 0.5, 0.6]), ('q', &[0.1, 0.6, 0.04, 0.98])],
        '7' => &[('m', &[0.02, 0.0]), ('l', &[0.98, 0.0]), ('l', &[0.36, 1.5])],
        '8' => &[('m', &[0.5, 0.7]), ('q', &[0.1, 0.7, 0.1, 0.35]), ('q', &[0.1, 0.0, 0.5, 0.0]), ('q', &[0.9, 0.0, 0.9, 0.35]), ('q', &[0.9, 0.7, 0.5, 0.7]), ('q', &[0.0, 0.7, 0.0, 1.1]), ('q', &[0.0, 1.5, 0.5, 1.5]), ('q', &[1.0, 1.5, 1.0, 1.1]), ('q', &[1.0, 0.7, 0.5, 0.7])],
        '9' => &[('m', &[0.16, 1.45]), ('q', &[0.96, 1.2, 0.97, 0.48]), ('q', &[0.97, 0.0, 0.5, 0.0]), ('q', &[0.03, 0.0, 0.03, 0.46]), ('q', &[0.03, 0.9, 0.5, 0.9]), ('q', &[0.9, 0.9, 0.96, 0.52])],
        '0' => &[('m', &[0.5, 0.0]), ('q', &[1.0, 0.0, 1.0, 0.75]), ('q', &[1.0, 1.5, 0.5, 1.5]), ('q', &[0.0, 1.5, 0.0, 0.75]), ('q', &[0.0, 0.0, 0.5, 0.0])],
        '+' => &[('m', &[0.05, 0.8]), ('l', &[0.95, 0.8]), ('m', &[0.5, 0.35]), ('l', &[0.5, 1.25])],
        _ => &[('m', &[0.15, 0.8]), ('l', &[0.85, 0.8])],
    };
    for (kind, v) in lines {
        let at = |i: usize| (x + v[i] * u, y + v[i + 1] * u);
        match kind {
            'm' => p.move_to(at(0).0, at(0).1),
            'l' => p.line_to(at(0).0, at(0).1),
            _ => p.quad_to(at(0).0, at(0).1, at(2).0, at(2).1),
        }
    }
}
