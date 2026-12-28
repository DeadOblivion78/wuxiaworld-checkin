//! Unlocking chapters with keys, as the chapter grid shows it.
//!
//! Locked chapters are wrapped in chains with a padlock. For each one a blade
//! flies through from the left and the chains break and fall; the lock swings
//! but stays shut. Then the key slides in and waits for the site. Once that
//! has said yes the key turns, the lock drops and green spreads from it. If
//! it says no, the chains come back: the chapter is still locked.
//!
//! The app tells what happened (`Step`); `Unlocks` turns that into times and
//! draws any moment of it from those alone, as show.rs does for the header.

use crate::paint::*;
use crate::show::Pulse;
use serde::Deserialize;

/// What the unlocking just did (src-tauri/src/direct/spend.rs).
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Step {
    /// The user clicked Unlock for these chapters, in this order.
    Begin { slug: String, paths: Vec<String> },
    Keys { keys: u64 },
    /// The site is being asked to unlock this one.
    Try { path: String },
    /// It's open, and `keys` are left.
    Open { path: String, keys: u64 },
    /// It already was, so it took no key.
    Had { path: String },
    /// All done, or stopped by the user, or because of `why`.
    End { stopped: bool, why: Option<String> },
}

#[derive(Debug, Clone, Default)]
struct One {
    path: String,
    /// When the blade sets off, and when the key turns.
    begun: Option<f64>,
    hit: Option<f64>,
    keys: Option<u64>,
}

#[derive(Debug, Clone)]
struct End {
    at: f64,
    stopped: bool,
    why: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Unlocks {
    pub slug: String,
    list: Vec<One>,
    keys: Option<u64>,
    end: Option<End>,
}

/// The key is in the lock this long after the blade set off.
const COME: f64 = 0.52;
/// The next blade sets off this long after a key turned.
const GAP: f64 = 0.36;
/// How long a chapter's own animation goes on after its key turned.
const LIVE: f64 = 0.65;
/// How long the chains take to come back.
const SHAKE: f64 = 0.75;
/// The green wave over all of them: each chapter's part, and all together.
const WAVE: f64 = 0.36;
/// The key count shines this long after a key was used.
const HOT: f64 = 0.3;

/// The most chapters drawn on their own at once.
pub const LIFTS: usize = 2;

/// How it's going, for the line under the grid.
#[derive(Debug, Clone, PartialEq)]
pub enum Now {
    Begun,
    /// This chapter, the nth.
    At(String, usize),
    Done,
    Stopped,
    /// This chapter didn't open, if it was one.
    Failed(Option<String>, String),
}

impl Unlocks {
    pub fn step(&mut self, step: Step, at: f64) {
        let last = self.list.iter().filter_map(|o| o.hit).fold(f64::NEG_INFINITY, f64::max);
        match step {
            Step::Begin { slug, paths } => {
                let list = paths.into_iter().map(|path| One { path, ..One::default() }).collect();
                *self = Unlocks { slug, list, keys: None, end: None };
            }
            Step::Keys { keys } => {
                self.keys.get_or_insert(keys);
            }
            Step::Try { path } => {
                if let Some(o) = self.one(&path) {
                    o.begun = Some(at.max(last + GAP));
                }
            }
            Step::Open { path, keys } => {
                if let Some(o) = self.one(&path) {
                    let begun = *o.begun.get_or_insert(at);
                    o.hit = Some(at.max(begun + COME));
                    o.keys = Some(keys);
                }
            }
            Step::Had { path } => {
                if let Some(o) = self.one(&path) {
                    o.hit = Some(at.max(last));
                }
            }
            Step::End { stopped, why } if self.on() => {
                let tried = self.list.iter().filter(|o| o.hit.is_none()).filter_map(|o| o.begun).fold(f64::NEG_INFINITY, f64::max);
                self.end = Some(End { at: at.max(last + LIVE).max(tried + COME), stopped, why });
            }
            Step::End { .. } => {}
        }
    }

    fn one(&mut self, path: &str) -> Option<&mut One> {
        self.list.iter_mut().find(|o| o.path == path)
    }

    pub fn on(&self) -> bool {
        !self.list.is_empty()
    }

    pub fn over(&self, at: f64) -> bool {
        self.end.as_ref().is_some_and(|e| e.at <= at)
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|o| o.path.as_str())
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The chapters that are open by now.
    pub fn open(&self, at: f64) -> impl Iterator<Item = &str> {
        self.list.iter().filter(move |o| o.hit.is_some_and(|h| h <= at)).map(|o| o.path.as_str())
    }

    /// Those still to go.
    pub fn left(&self, at: f64) -> Vec<String> {
        self.list.iter().filter(|o| o.hit.is_none_or(|h| h > at)).map(|o| o.path.clone()).collect()
    }

    /// Keys used by now, and how many the user has.
    pub fn keys(&self, at: f64) -> (usize, Option<u64>) {
        let used: Vec<u64> = self.list.iter().filter(|o| o.hit.is_some_and(|h| h <= at)).filter_map(|o| o.keys).collect();
        (used.len(), used.last().copied().or(self.keys))
    }

    /// A key was used just now.
    pub fn hot(&self, at: f64) -> bool {
        self.list.iter().any(|o| o.keys.is_some() && o.hit.is_some_and(|h| (0.0..HOT).contains(&(at - h))))
    }

    /// The chapter that didn't open.
    fn failed(&self) -> Option<&One> {
        self.end.as_ref()?.why.as_ref()?;
        self.list.iter().find(|o| o.begun.is_some() && o.hit.is_none())
    }

    /// The same, once its chains are back.
    pub fn bad(&self, at: f64) -> Option<&str> {
        let e = self.end.as_ref()?;
        self.failed().filter(|_| at >= e.at + SHAKE).map(|o| o.path.as_str())
    }

    /// It's being drawn on its own, shaking: its place is empty.
    pub fn shaking(&self, at: f64) -> Option<&str> {
        let e = self.end.as_ref()?;
        self.failed().filter(|_| (e.at..e.at + SHAKE).contains(&at)).map(|o| o.path.as_str())
    }

    pub fn now(&self, at: f64) -> Now {
        match &self.end {
            Some(e) if e.at <= at => match &e.why {
                Some(w) => Now::Failed(self.failed().map(|o| o.path.clone()), w.clone()),
                None if e.stopped => Now::Stopped,
                None => Now::Done,
            },
            _ => {
                let i = self.list.iter().rposition(|o| o.begun.or(o.hit).is_some_and(|b| b <= at));
                i.map_or(Now::Begun, |i| Now::At(self.list[i].path.clone(), i + 1))
            }
        }
    }

    /// The green wave has begun: when each open chapter's part of it comes, in ms.
    pub fn wave(&self, at: f64) -> Vec<(&str, i32)> {
        if self.now(at) != Now::Done {
            return vec![];
        }
        let each = (0.7 / self.len() as f64).min(0.045);
        self.list.iter().enumerate().map(|(i, o)| (o.path.as_str(), (i as f64 * each * 1000.0) as i32)).collect()
    }

    pub fn pulse(&self, at: f64) -> Pulse {
        if !self.on() {
            return Pulse::Gone;
        }
        let mut next = f64::INFINITY;
        for o in &self.list {
            let (Some(b), h) = (o.begun, o.hit) else { continue };
            let still = h.map_or(b + COME, |h| h + LIVE);
            if at < b {
                next = next.min(b - at);
            } else if at < still {
                return Pulse::Full;
            } else if h.is_none() && self.end.is_none() {
                return Pulse::Slow;
            }
        }
        if let Some(e) = &self.end {
            let still = e.at + if e.why.is_some() { SHAKE } else { WAVE + 0.7 };
            if at < e.at {
                next = next.min(e.at - at);
            } else if at < still {
                return Pulse::Full;
            } else {
                return Pulse::Gone;
            }
        }
        Pulse::Rest(next)
    }

    /// The chapters drawn on their own now, the newest last: the paths and how
    /// far each is.
    pub fn lifts(&self, at: f64) -> Vec<(&str, Lift)> {
        let end = self.end.as_ref();
        let bad = self.failed().map(|o| o.path.as_str());
        let mut all: Vec<_> = self
            .list
            .iter()
            .filter_map(|o| {
                let b = o.begun?;
                let l = match (o.hit, end) {
                    (Some(h), _) if at >= h => ((at - h) < LIVE).then_some(Lift::Open((at - h) as f32)),
                    (_, Some(e)) if at >= e.at && bad == Some(&o.path) => ((at - e.at) < SHAKE).then_some(Lift::Bad((at - e.at) as f32)),
                    _ => (at > b).then_some(Lift::Try((at - b) as f32)),
                };
                l.map(|l| (o.path.as_str(), l))
            })
            .collect();
        let extra = all.len().saturating_sub(LIFTS);
        all.drain(..extra);
        all
    }
}

/// Where a chapter's own animation is, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lift {
    /// Since the blade set off.
    Try(f32),
    /// Since the key turned.
    Open(f32),
    /// Since the site said no.
    Bad(f32),
}

/// A held tile's colors: its face, edge and words, and the chains' and lock's.
struct Look {
    face: Rgb,
    edge: Rgb,
    ink: Rgb,
    dark: Rgb,
    lit: Rgb,
    lock: Rgb,
}

const LOCKED: Look = Look { face: [0x32, 0x2b, 0x34], edge: [0x63, 0x44, 0x3f], ink: [0xff, 0xb0, 0x8f], dark: [0x6f, 0x5c, 0x5c], lit: [0xa0, 0x82, 0x7a], lock: [0xd9, 0x8a, 0x66] };
const CHOSEN: Look = Look { face: [0x45, 0x3b, 0x22], edge: GOLD, ink: [0xff, 0xe9, 0xa8], dark: [0xb9, 0x8f, 0x2c], lit: GOLD, lock: GOLD };
const REFUSED: Look = Look { face: [0x4a, 0x2a, 0x33], edge: BAD, ink: [0xff, 0xc2, 0xc2], dark: [0xb0, 0x5a, 0x62], lit: BAD, lock: BAD };
const OWNED: (Rgb, Rgb) = ([0x1f, 0x3a, 0x3b], [0x2f, 0x6a, 0x5c]);
const TEXT: Rgb = [0xee, 0xf1, 0xf7];
const PALE: Rgb = [0xff, 0xf3, 0xc4];

/// A tile's height, and where its lock is.
pub const TILE: f32 = 38.0;
const AT: (f32, f32) = (15.0, 19.0);
/// How much bigger it gets while it's worked on.
const GROW: f32 = 0.2;
/// The room its drawing needs beside and above it.
pub const SIDE: f32 = 130.0;
pub const OVER: f32 = 34.0;

fn look(kind: char) -> &'static Look {
    match kind {
        'g' => &CHOSEN,
        'b' => &REFUSED,
        _ => &LOCKED,
    }
}

/// A chapter still locked, with its chains and lock but no words: 'l' locked,
/// 'g' chosen, 'b' the site said no. From (0, 0), `w` wide.
pub fn face(p: &mut Pen, w: f32, kind: char) {
    let l = look(kind);
    plate(p, w, l.face, l.edge, if kind == 'l' { 1.0 } else { 1.6 });
    p.faded(if kind == 'l' { 0.8 } else { 0.95 }, |p| chains(p, w, l));
    padlock(p, AT.0, AT.1 - 0.5, 0.0, l.lock);
}

fn plate(p: &mut Pen, w: f32, face: Rgb, edge: Rgb, line: f32) {
    p.card(0.0, 0.0, w, TILE, 8.0, face, 1.0);
    p.frame(line / 2.0, line / 2.0, w - line, TILE - line, 8.0 - line / 2.0, edge, 1.0, line, None);
}

/// From the lock to the tile's corners.
fn chains(p: &mut Pen, w: f32, l: &Look) {
    for (x, y) in [(1.5, 4.0), (1.5, TILE - 4.0), (w - 3.0, 4.0), (w - 3.0, TILE - 4.0)] {
        links(p, AT, (x, y), l);
    }
}

fn links(p: &mut Pen, a: (f32, f32), b: (f32, f32), l: &Look) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let n = (dx.hypot(dy) / 5.4).round().max(1.0) as usize;
    let turn = dy.atan2(dx);
    for i in 0..=n {
        let q = i as f32 / n as f32;
        p.at(a.0 + dx * q, a.1 + dy * q, turn, 1.0, 1.0, |p| {
            if i % 2 == 1 {
                p.line(&[(-3.0, 0.0), (3.0, 0.0)], l.lit, 1.0, 1.8, None);
            } else {
                p.frame(-4.2, -2.4, 8.4, 4.8, 2.4, DARK, 1.0, 3.0, None);
                p.frame(-4.2, -2.4, 8.4, 4.8, 2.4, l.dark, 1.0, 1.5, None);
            }
        });
    }
}

fn padlock(p: &mut Pen, x: f32, y: f32, open: f32, c: Rgb) {
    p.at(x, y, 0.0, 1.0, 1.0, |p| {
        p.at(4.0, -2.5 - open * 2.0, open * 0.75, 1.0, 1.0, |p| {
            let mut bow = vec![(0.0, 1.0)];
            bow.extend((0..=8).map(|i| {
                let a = std::f32::consts::PI * i as f32 / 8.0;
                (-4.0 + 4.0 * a.cos(), -2.4 - 4.0 * a.sin())
            }));
            bow.push((-8.0, if open > 0.1 { -1.0 } else { 1.0 }));
            p.line(&bow, DARK, 1.0, 4.4, None);
            p.line(&bow, [0xd5, 0xda, 0xe4], 1.0, 2.2, None);
        });
        p.card(-8.0, -3.8, 16.0, 13.6, 3.4, DARK, 1.0);
        p.card(-7.0, -2.8, 14.0, 11.6, 2.6, c, 1.0);
        p.card(-7.0, -2.8, 14.0, 3.4, 1.7, WHITE, 0.25);
        p.dot(0.0, 2.4, 1.7, [0x1b, 0x14, 0x08], 1.0);
        p.rect(-0.8, 2.6, 1.6, 3.6, [0x1b, 0x14, 0x08], 1.0);
    });
}

/// A key lying flat, its tip at (x, y), turned around its own length.
fn key(p: &mut Pen, x: f32, y: f32, turn: f32) {
    let v = (turn * std::f32::consts::PI).cos();
    p.at(x, y, 0.0, 1.15, 1.15, |p| {
        p.at(-15.0, 0.0, 0.0, 1.0, v.abs().max(0.3), |p| p.ring(0.0, 0.0, 4.4, PALE, 1.0, 2.4));
        p.line(&[(-10.6, 0.0), (0.0, 0.0)], PALE, 1.0, 2.4, None);
        p.line(&[(-4.0, 0.0), (-4.0, 3.6 * v)], PALE, 1.0, 2.4, None);
        p.line(&[(-0.6, 0.0), (-0.6, 3.2 * v)], PALE, 1.0, 2.4, None);
    });
}

/// How big the tile is now, and how far to the side its words are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The tile's middle in its drawing.
    pub x: f32,
    pub y: f32,
    pub size: f32,
    /// The first word's color.
    pub ink: Rgb,
}

/// Where the tile of width `w` is in its drawing. `room` is how far its middle
/// must stay from the list's edges: (to the left, to the right) it has now.
pub fn place(l: Lift, w: f32, room: (f32, f32)) -> Place {
    let up = match l {
        Lift::Try(a) => out(a / 0.15),
        Lift::Open(u) => 1.0 - io((u - 0.42) / 0.2),
        Lift::Bad(b) => 1.0 - io(b / 0.3),
    };
    let half = w / 2.0 * (1.0 + GROW) + 2.0;
    let aside = (half - room.0).max(0.0) - (half - room.1).max(0.0);
    let shake = match l {
        Lift::Bad(b) if b < 0.4 => (b * 45.0).sin() * 5.0 * (1.0 - b / 0.4),
        _ => 0.0,
    };
    let ink = match l {
        Lift::Try(_) => CHOSEN.ink,
        Lift::Open(u) => tint(CHOSEN.ink, TEXT, io((u - 0.14) / 0.12)),
        Lift::Bad(_) => REFUSED.ink,
    };
    Place { x: SIDE + w / 2.0 + aside * up + shake, y: OVER + TILE / 2.0 - 3.0 * up, size: 1.0 + GROW * up, ink }
}

fn tint(a: Rgb, b: Rgb, p: f32) -> Rgb {
    std::array::from_fn(|i| mix(a[i] as f32, b[i] as f32, p) as u8)
}

/// Draws a tile `w` wide being unlocked, without its words, which are
/// `words` wide.
pub fn draw(p: &mut Pen, l: Lift, w: f32, at: Place, words: (f32, f32), seed: usize) {
    let up = (at.size - 1.0) / GROW;
    let wide = w * at.size;
    p.card(at.x - wide / 2.0 + 2.0, at.y - TILE / 2.0 + 12.0 * up, wide - 4.0, TILE * 1.12, 10.0, [0, 0, 0], 0.5 * up);
    p.at(at.x, at.y, 0.0, at.size, at.size, |p| p.at(-w / 2.0, -TILE / 2.0, 0.0, 1.0, 1.0, |p| tile(p, l, w, words, seed)));
}

/// A bit of the tile's own color behind its words, over the chains.
fn clear(p: &mut Pen, (name, sub): (f32, f32), face: Rgb) {
    p.card(26.0, if sub > 0.0 { 4.0 } else { 11.0 }, name + 6.0, 16.0, 5.0, face, 1.0);
    if sub > 0.0 {
        p.card(26.0, 19.0, sub + 6.0, 15.0, 5.0, face, 1.0);
    }
}

fn tile(p: &mut Pen, l: Lift, w: f32, words: (f32, f32), seed: usize) {
    let (lx, ly) = AT;
    match l {
        Lift::Bad(b) => {
            plate(p, w, REFUSED.face, REFUSED.edge, 1.6);
            p.faded(0.95 * io((b - 0.35) / 0.35), |p| chains(p, w, &REFUSED));
            clear(p, words, REFUSED.face);
            padlock(p, lx, ly - 0.5, 0.0, REFUSED.lock);
        }
        Lift::Try(a) => {
            plate(p, w, CHOSEN.face, CHOSEN.edge, 1.6);
            // Each length of chain hangs until the blade gets there, then drops.
            const PARTS: usize = 7;
            let cut = (a - 0.12) / 0.24;
            let part = w / PARTS as f32;
            if a < 0.8 {
                p.keep("chains", w, TILE, |p| chains(p, w, &CHOSEN));
                for i in 0..PARTS {
                    let x = (i as f32 + 0.5) * part;
                    let f = cl((a - 0.12 - 0.24 * (x + 8.0) / (w + 68.0)) / 0.34);
                    let turn = if i % 2 == 1 { 0.7 } else { -0.7 };
                    if f < 1.0 {
                        p.faded(1.0 - f * f, |p| {
                            p.at(x + f * 10.0, TILE / 2.0 + f * f * 44.0 - bump(f) * 5.0, turn * f, 1.0, 1.0, |p| p.kept("chains", i as f32 * part, part, TILE))
                        });
                    }
                }
            }
            clear(p, words, CHOSEN.face);
            // The lock swings as they come off it, but it stays shut.
            let s = cl((a - 0.14) / 0.36);
            p.at(lx, ly - 8.0, (s * 9.42).sin() * 0.22 * (1.0 - s), 1.0, 1.0, |p| padlock(p, 0.0, 7.5, 0.0, CHOSEN.lock));
            if a < 0.12 {
                let q = a / 0.12;
                // It draws out as it comes, so its tail stays in the drawing.
                sword(p, mix(-60.0, -8.0, q * q), ly, mix(0.3, 0.9, q * q), cl(a / 0.05));
            } else if cut < 1.0 {
                sword(p, mix(-8.0, w + 60.0, cut), ly, 1.1, 1.0 - cl((cut - 0.75) / 0.25));
            }
            for (i, (x, from)) in [(lx + 14.0, 0.15), (w * 0.66, 0.26)].into_iter().enumerate() {
                let (b, k) = (a - from, 1.0 - cl((a - from - 0.04) / 0.2));
                if b >= 0.0 && k > 0.0 {
                    let m = out(b / 0.07);
                    p.glow(SKY, x, ly, 34.0, 28.0, k);
                    p.line(&[(x - 12.0, ly - 21.0), (x - 12.0 + 24.0 * m, ly - 21.0 + 42.0 * m)], WHITE, k, 2.6 * k + 0.4, None);
                }
                p.sparks(x, ly, b / 0.36, if i == 0 { GOLD } else { SKY }, 9, 24.0, seed + i);
            }
            if a > 0.32 {
                let e = out((a - 0.32) / 0.2);
                let still = if a > COME as f32 { (a * 30.0).sin() * 0.5 } else { 0.0 };
                p.glow(GOLD, lx, ly, 34.0, 28.0, 0.5 * e);
                p.faded(cl((a - 0.32) / 0.08), |p| key(p, mix(lx - 52.0, lx - 1.0, e) + still, ly + 2.0, 0.0));
            }
        }
        Lift::Open(u) => {
            plate(p, w, CHOSEN.face, CHOSEN.edge, 1.6);
            let r = io((u - 0.12) / 0.26) * w;
            p.spread(w, TILE, 8.0, AT, r, OWNED);
            if r > 0.0 && r < w - lx {
                p.dot(lx + r, ly, 2.0, PALE, 1.0 - r / w);
                p.glow(GOLD, lx + r, ly, 9.0, 20.0, 1.0 - r / w);
            }
            p.glow(GOLD, lx, ly, 38.0, 32.0, bump(u / 0.34));
            let f = cl((u - 0.17) / 0.28);
            if f < 1.0 {
                p.faded(1.0 - f * f, |p| {
                    p.at(lx - f * 5.0, ly + f * f * 46.0, -f * 0.9, 1.0, 1.0, |p| {
                        padlock(p, 0.0, -0.5, out((u - 0.05) / 0.1), CHOSEN.lock);
                        key(p, -1.0, 2.0, io(u / 0.11));
                    })
                });
            }
            p.sparks(lx, ly, (u - 0.1) / 0.4, GOLD, 10, 26.0, seed);
            // As the tick the tile has afterward.
            let s = back((u - 0.28) / 0.2) * f32::from(u > 0.28);
            if s > 0.0 {
                p.tick(lx, ly, 7.5 * s);
                p.faded(io((u - 0.5) / 0.15), |p| mark(p, lx, ly));
            }
        }
    }
}

/// The mark of a chapter the user owns, as widgets.slint has it.
fn mark(p: &mut Pen, x: f32, y: f32) {
    p.dot(x, y, 7.6, OWNED.0, 1.0);
    p.dot(x, y, 7.5, GOOD, 0.18);
    let k = 7.5 * 0.68 / 12.0;
    p.line(&[(x - 7.0 * k, y + 0.6 * k), (x - 2.4 * k, y + 5.0 * k), (x + 7.0 * k, y - 5.0 * k)], GOOD, 1.0, 1.6, None);
}

fn sword(p: &mut Pen, x: f32, y: f32, long: f32, a: f32) {
    p.at(0.0, y - MID, 0.0, 1.0, 1.0, |p| p.blade(x, long, a, BLUE));
}

/// The room a small square's drawing needs around it.
pub const AROUND: f32 = 26.0;

/// The same for a chapter in a closed group, a small square `n` wide.
pub fn draw_small(p: &mut Pen, l: Lift, n: f32) {
    let m = AROUND + n / 2.0;
    let (c, light, size, a) = match l {
        Lift::Try(a) => (GOLD, SKY, 1.0 + 0.4 * out(a / 0.15), out(a / 0.15) * 0.9),
        Lift::Open(u) => (GOOD, GOLD, 1.0 + 0.4 * (1.0 - io(u / 0.4)), 1.0 - cl(u / 0.4)),
        Lift::Bad(b) => (BAD, BAD, 1.0 + 0.4 * (1.0 - io(b / 0.6)), 1.0 - cl(b / 0.6)),
    };
    p.glow(light, m, m, 20.0, 20.0, a);
    p.at(m, m, 0.0, size, size, |p| {
        p.card(-n / 2.0, -n / 2.0, n, n, 2.0, c, 1.0);
        if let Lift::Try(_) = l {
            p.frame(-n / 2.0, -n / 2.0, n, n, 2.0, WHITE, 1.0, 1.4, None);
        }
    });
    if let Lift::Try(a) = l {
        if a < 0.36 {
            p.at(mix(-14.0, 2.0 * m + 14.0, a / 0.36), m, 0.0, 0.4, 0.7, |p| sword(p, 0.0, 0.0, 0.7, 1.0 - cl((a - 0.24) / 0.12)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begun(n: usize) -> Unlocks {
        let mut u = Unlocks::default();
        u.step(Step::Begin { slug: "a".into(), paths: (1..=n).map(|i| format!("/{i}")).collect() }, 10.0);
        u.step(Step::Keys { keys: 50 }, 10.1);
        u
    }
    fn tried(path: &str) -> Step {
        Step::Try { path: path.into() }
    }
    fn opened(path: &str, keys: u64) -> Step {
        Step::Open { path: path.into(), keys }
    }

    #[test]
    fn a_chapter_opens_only_once_the_site_said_so() {
        let mut u = begun(2);
        assert_eq!((u.now(10.2), u.keys(10.2)), (Now::Begun, (0, Some(50))));
        u.step(tried("/1"), 11.0);
        // The key waits, however long it takes.
        assert_eq!(u.lifts(15.0), [("/1", Lift::Try(4.0))]);
        assert_eq!((u.open(15.0).count(), u.pulse(15.0)), (0, Pulse::Slow));
        u.step(opened("/1", 49), 15.0);
        assert_eq!((u.open(15.0).collect::<Vec<_>>(), u.keys(15.0)), (vec!["/1"], (1, Some(49))));
        assert!(u.hot(15.1) && !u.hot(15.4));
        assert_eq!(u.now(15.1), Now::At("/1".into(), 1));
        assert_eq!(u.left(15.1), ["/2"]);
    }

    #[test]
    fn a_quick_answer_waits_for_the_key_and_the_next_blade_for_the_lock() {
        let mut u = begun(2);
        u.step(tried("/1"), 11.0);
        u.step(opened("/1", 49), 11.1);
        u.step(tried("/2"), 11.2);
        assert_eq!(u.open(11.5).count(), 0);
        assert_eq!(u.keys(11.5), (0, Some(50)), "the count goes down as the key turns");
        assert_eq!(u.open(11.53).count(), 1);
        assert_eq!(u.lifts(11.8).len(), 1);
        assert_eq!(u.lifts(12.0).iter().map(|l| l.0).collect::<Vec<_>>(), ["/1", "/2"]);
    }

    #[test]
    fn ends_with_a_wave_or_with_the_chains_back() {
        let mut u = begun(2);
        for (i, t) in [(1, 11.0), (2, 12.0)] {
            u.step(tried(&format!("/{i}")), t);
            u.step(opened(&format!("/{i}"), 50 - i), t + 0.7);
        }
        let mut good = u.clone();
        good.step(Step::End { stopped: false, why: None }, 12.8);
        assert!(!good.over(13.0) && good.over(13.4));
        assert_eq!(good.now(13.4), Now::Done);
        assert_eq!(good.wave(13.4), [("/1", 0), ("/2", 45)]);
        assert_eq!(good.pulse(20.0), Pulse::Gone);

        let mut bad = begun(2);
        bad.step(tried("/1"), 11.0);
        bad.step(Step::End { stopped: false, why: Some("no".into()) }, 12.0);
        assert_eq!(bad.now(12.0), Now::Failed(Some("/1".into()), "no".into()));
        assert_eq!((bad.shaking(12.2), bad.bad(12.2)), (Some("/1"), None));
        assert_eq!((bad.shaking(12.8), bad.bad(12.8)), (None, Some("/1")));
        assert_eq!(bad.left(13.0).len(), 2);
        assert!(bad.wave(13.0).is_empty() && bad.lifts(13.0).is_empty());
    }

    #[test]
    fn steps_out_of_order_are_no_trouble() {
        let mut u = Unlocks::default();
        u.step(tried("/9"), 1.0);
        u.step(Step::End { stopped: true, why: None }, 1.0);
        assert!(!u.on() && u.pulse(1.0) == Pulse::Gone);
        let mut u = begun(1);
        u.step(opened("/9", 3), 11.0);
        u.step(Step::Had { path: "/1".into() }, 11.0);
        assert_eq!((u.open(11.0).count(), u.keys(11.0)), (1, (0, Some(50))));
        u.step(Step::End { stopped: false, why: None }, 11.0);
        assert_eq!(u.now(12.0), Now::Done);
    }

    #[test]
    fn stays_inside_the_list() {
        let p = place(Lift::Try(0.3), 200.0, (100.0, 900.0));
        assert!((p.x - SIDE - 100.0 - 22.0).abs() < 0.01, "{p:?}");
        assert_eq!(place(Lift::Open(0.65), 200.0, (100.0, 900.0)).size, 1.0);
    }
}
