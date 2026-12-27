//! The animation in the wide window's header while the app scans or reads.
//!
//! A scan ("sword parade"): a blade of light flies along the covers and cuts
//! each one free as its novel is read; a second pass cuts away the novels
//! with nothing ready. A run ("chase"): each chapter is a chained card thrown
//! from the deck; the blade catches it over its place, and a light runs
//! around it while the chapter is read. Missions are gold cards that fill up
//! and are cut open. Everything flies from left to right.
//!
//! The app tells what happened as it happens (`Step`). `Show` turns that into
//! times, and draws any moment of it from those alone.

// Drawing calls take a place, a size and a color.
#![allow(clippy::too_many_arguments)]

use crate::paint::*;
pub use crate::paint::H;
use serde::Deserialize;

/// What a scan or run just did (src-tauri/src/ui.rs, `step`).
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Step {
    /// A scan of these novels begins.
    Scan { novels: Vec<String> },
    /// One is being read, perhaps for the second time.
    Start { slug: String },
    /// It was read, or not. `free` chapters of it wait.
    Done { slug: String, ok: bool, free: u32 },
    /// A run begins, for `goal` chapters today with `read` of them read and
    /// the missions in `paid` redeemed. It first asks these novels' timers.
    /// `keys` the user has, and got today and on each of the last seven days.
    Run {
        goal: usize,
        read: usize,
        paid: Vec<usize>,
        novels: Vec<String>,
        #[serde(default)]
        keys: Option<u64>,
        #[serde(default)]
        today: Option<u64>,
        #[serde(default)]
        week: Vec<u64>,
    },
    Asked { slug: String, free: u32 },
    /// The chapters still to unlock, as their novels, in order.
    Plan { cards: Vec<String> },
    Unlock { slug: String },
    /// The chapter opened, or not. Reading it takes `ms`.
    Opened { ok: bool, ms: u64 },
    Read,
    Paid { goal: usize, keys: u32 },
    End { ok: bool },
}

/// How the window should draw now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pulse {
    /// Every frame: something flies.
    Full,
    /// Now and then: only the reading light creeps on.
    Slow,
    /// Nothing changes for this many seconds.
    Rest(f64),
    /// It's over.
    Gone,
}

/// A piece of text over the drawing. `y` and `h` cut off what's outside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Word {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Where the text's own box starts in this one, and how high it is.
    pub ty: f32,
    pub th: f32,
    pub size: f32,
    pub weight: i32,
    pub color: Rgb,
    pub a: f32,
}

/// What a run has reached at some moment of its animation, so that the rest of
/// the window changes together with the cards.
#[derive(Debug, Clone, PartialEq)]
pub struct Tally {
    pub read: usize,
    /// With the part of the chapter being read.
    pub sum: f32,
    /// A chapter was finished just now.
    pub fresh: bool,
    pub keys: Option<u64>,
    pub today: Option<u64>,
    pub week: Option<u64>,
}

/// A mission's tile while its card in the header is cut open.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    /// How much of the tile the blade has passed.
    pub passed: f32,
    /// The size of the tick.
    pub tick: f32,
}

/// The most words there are at once.
pub const WORDS: usize = 8;
/// And keys in the air.
pub const KEYS: usize = 6;

/// A mission's card gets its tick this long after the cut, and its tile too.
const TICKED: f32 = 0.45;
/// The tile is drawn as being cut this long before and after.
const CUTTING: [f32; 2] = [0.12, 1.2];
/// How long a key flies to the key count.
const FLIGHT: f32 = 0.55;
/// The window follows the animation until this long after its end.
const SETTLED: f64 = 1.8;

/// The result stays this long, then the header is as always.
const STAY: f64 = 60.0;
const FADE: f64 = 0.4;
const NEVER: f64 = f64::INFINITY;

const MUTED: Rgb = [0x9a, 0xa3, 0xb5];
const TEXT: Rgb = [0xf2, 0xf5, 0xfa];

/// How far `t` is past `at`, in seconds.
fn since(t: f64, at: f64) -> f32 {
    if at == NEVER { -1e6 } else { (t - at) as f32 }
}

/// Text in one line around `mid`.
fn word(text: impl Into<String>, x: f32, mid: f32, w: f32, size: f32, weight: i32, color: Rgb, a: f32) -> Word {
    let h = size * 1.5;
    Word { text: text.into(), x, y: mid - h / 2.0, w, h, ty: 0.0, th: h, size, weight, color, a: cl(a) }
}

#[derive(Clone, Debug)]
struct Item {
    slug: String,
    /// The reader it's with, of up to three.
    lane: usize,
    start: f64,
    /// When it was cut, and again if it had to be read twice.
    cut: f64,
    again: f64,
    recut: f64,
    ok: bool,
    reok: bool,
    free: u32,
}

impl Item {
    /// Seconds since its last result, and whether that was a good one.
    fn result(&self, t: f64) -> Option<(f32, bool)> {
        match () {
            _ if t >= self.recut => Some((since(t, self.recut), self.reok)),
            _ if t >= self.cut => Some((since(t, self.cut), self.ok)),
            _ => None,
        }
    }
    fn good(&self) -> bool {
        if self.recut < NEVER { self.reok } else { self.ok && self.cut < NEVER }
    }
}

#[derive(Clone, Debug, Default)]
struct Scan {
    items: Vec<Item>,
}

#[derive(Clone, Debug)]
struct Card {
    slug: String,
    slot: usize,
    /// Which of its novel's chapters in this run, of how many.
    k: usize,
    of: usize,
    /// Thrown, cut, and the chapter read (or the card gone).
    s: f64,
    hit: f64,
    e: f64,
    /// When the reading should be done.
    due: f64,
    bad: bool,
}

/// Seconds a card flies, hangs in the air for the cut, and flies on.
const OUT: f64 = 0.34;
const HOLD: f64 = 0.2;
const HOME: f64 = 0.28;

impl Card {
    /// It lies in its place from here on.
    fn landed(&self) -> f64 {
        self.hit + HOLD + HOME
    }
    fn share(&self, t: f64) -> f32 {
        let from = self.landed();
        let going = |t: f64| cl(((t - from) / (self.due - from).max(0.1)) as f32).min(0.97);
        if t < self.e - 0.15 { going(t) } else { mix(going(self.e - 0.15), 1.0, cl(since(t, self.e - 0.15) / 0.15)) }
    }
}

#[derive(Clone, Debug)]
struct Gate {
    at: usize,
    open: f64,
    keys: u32,
}

#[derive(Clone, Debug, Default)]
struct Run {
    goal: usize,
    /// Chapters read before this run.
    base: usize,
    slots: usize,
    novels: Vec<(String, f64, u32)>,
    /// The novels chosen stand out from here on.
    pick: f64,
    chosen: Vec<String>,
    deck: Vec<String>,
    cards: Vec<Card>,
    gates: Vec<Gate>,
    keys: Option<u64>,
    today: Option<u64>,
    week: Option<u64>,
}

impl Run {
    fn good(&self) -> usize {
        self.cards.iter().filter(|c| !c.bad).count()
    }
    /// The first card may fly.
    fn ready(&self) -> f64 {
        self.pick + 0.62
    }
    fn card(&self, t: f64) -> Option<&Card> {
        self.cards.iter().rev().find(|c| t >= c.s)
    }
    /// Chapters read by now, with the part of the one being read.
    fn read(&self, t: f64) -> f32 {
        self.base as f32 + self.cards.iter().filter(|c| !c.bad && t >= c.s).map(|c| c.share(t)).sum::<f32>()
    }
}

#[derive(Clone, Debug)]
enum Kind {
    Scan(Scan),
    Run(Run),
}

#[derive(Clone, Debug, Default)]
pub struct Show {
    kind: Option<Kind>,
    begun: f64,
    /// When the result comes, and when it all fades away.
    end: f64,
    gone: f64,
}

struct Seat {
    x: f32,
    cx: f32,
    /// How far it's open for the name.
    open: f32,
    /// Being read, or read again.
    on: f32,
    again: f32,
    /// Seconds since the second pass cut it away, if it does.
    cut: Option<f32>,
}

struct Row {
    cw: f32,
    ch: f32,
    seats: Vec<Seat>,
    end: f32,
}

/// The second pass of a scan starts after this, and takes so long.
const PASS: f32 = 0.12;
const PASSING: f32 = 0.36;
/// The last stroke, which opens the result.
const LAST: f32 = 0.85;

impl Scan {
    fn row(&self, w: f32, u: f32, t: f64) -> Row {
        let n = self.items.len().max(1) as f32;
        let pitch = ((w - 8.0) / n).min(38.0);
        let cw = (pitch - 3.0).clamp(10.0, 26.0);
        let room = w - n * pitch;
        // Little room: one name at a time, next to the last one closing.
        let tight = room / 4.0 < 110.0;
        let wide = (room / if tight { 2.1 } else { 4.0 }).clamp(0.0, 190.0);
        let wide = if wide > 90.0 { wide } else { 0.0 };
        let mut x = 4.0;
        let seats = self.items.iter().enumerate().map(|(i, it)| {
            let again = io(since(t, it.again) / 0.12) * (1.0 - io(since(t, it.recut) / 0.2));
            let on = (io(since(t, it.start) / 0.13) * (1.0 - io(since(t, it.cut + 0.06) / 0.17))).max(again);
            let cut = (it.good() && it.free == 0).then(|| u - PASS - PASSING * (4.0 + (i as f32 + 0.5) * pitch) / w);
            let stay = cut.map_or(1.0, |c| 1.0 - io((c - 0.2) / 0.35));
            let open = if tight && it.lane > 0 && again == 0.0 { 0.0 } else { wide * on };
            let seat = Seat { x, cx: x + cw / 2.0, open, on, again, cut };
            x += pitch * stay + open;
            seat
        });
        let seats = seats.collect();
        Row { cw, ch: cw * 1.4, seats, end: x + 8.0 }
    }

    fn draw(&self, p: &mut Pen, w: f32, u: f32, t: f64, begun: f64) {
        let r = self.row(w, u, t);
        let (cw, ch) = (r.cw, r.ch);
        // The blade's light, behind the covers: as far as novels are read.
        if u < PASS && !r.seats.is_empty() {
            let by: f32 = self.items.iter().map(|it| io((since(t, it.cut) + 0.14) / 0.24)).sum::<f32>() - 0.5;
            let rest = if by <= 0.0 {
                mix(-30.0, r.seats[0].cx, cl(by * 2.0 + 1.0))
            } else {
                let k = (by as usize).min(r.seats.len().saturating_sub(2));
                mix(r.seats[k].cx, r.seats[(k + 1).min(r.seats.len() - 1)].cx, (by - k as f32).min(1.0))
            };
            let x = if u > 0.0 { mix(rest, w + 40.0, io(u / PASS)) } else { rest };
            let again = r.seats.iter().zip(&self.items).find(|s| s.0.again > 0.02);
            p.blade(x, 1.0, io(since(t, begun) / 0.15) * (1.0 - again.as_ref().map_or(0.0, |s| s.0.again)), BLUE);
            if let Some((s, it)) = again {
                p.blade(s.cx - 140.0 * (1.0 - io(since(t, it.again) / 0.2)), 1.0, s.again, BLUE);
            }
        }
        for (s, it) in r.seats.iter().zip(&self.items) {
            let res = it.result(t);
            let (a, bad) = res.map_or((0.0, false), |(a, ok)| (a, !ok));
            let size = mix(0.84, 1.0, if res.is_some() { 1.0 } else { s.on });
            let (cw, ch) = (cw * size, ch * size);
            let shake = if bad { (a * 60.0).sin() * 3.0 * (1.0 - cl(a / 0.35)) } else { 0.0 };
            let (x, y) = (s.cx + shake, 24.0 - s.on * 2.0);
            if let Some(gone) = s.cut.filter(|c| *c > 0.0) {
                halves(p, &it.slug, x, y, cw, out(gone / 0.4) * 11.0, 1.0 - io((gone - 0.08) / 0.32));
                continue;
            }
            // Unread, it's dark; the cut takes the dark off it.
            p.cover(&it.slug, x, y, cw, if bad { 0.45 } else if res.is_some() { 1.0 } else { mix(0.3, 0.6, s.on) });
            if res.is_none() {
                continue;
            }
            if bad {
                p.frame(x - cw / 2.0, y - ch / 2.0, cw, ch, 3.0, BAD, 0.95, 1.6, None);
                continue;
            }
            if a < 0.4 {
                p.card(x - cw / 2.0, y - ch / 2.0, cw, ch, 3.0, WHITE, 0.75 * (1.0 - cl(a / 0.22)));
                halves(p, &it.slug, x, y, cw, out(a / 0.4) * 10.0, (1.0 - io(a / 0.38)) * 0.6);
            }
            if a > 0.08 {
                mark(p, it.free, true, x + cw / 2.0 - 3.0, y + ch / 2.0 - 3.0, back((a - 0.08) / 0.25), 1.0);
            }
        }
        // The cuts, in front of the covers.
        let cut = |p: &mut Pen, x: f32, a: f32, c: Rgb, big: f32| {
            p.slash(x, MID, cw * 0.4 + 9.0 * big, 23.0 + 3.0 * big, a, 0.42, c);
            p.sparks(x, MID, a / 0.42, c, 6, 30.0, x as usize);
        };
        for (s, it) in r.seats.iter().zip(&self.items) {
            let color = |ok: bool| if !ok { BAD } else if it.free > 0 { SKY } else { GOOD };
            cut(p, s.cx, since(t, it.cut) + 0.03, color(it.ok), 1.0);
            cut(p, s.cx, since(t, it.recut) + 0.03, color(it.reok), 1.0);
            if let Some(c) = s.cut {
                cut(p, s.cx, c + 0.02, SKY, 0.6);
            }
        }
        let q = (u - PASS) / PASSING;
        if q > 0.0 && q < 1.25 {
            p.blade(mix(-40.0, w + 20.0, q), 1.8, 1.0 - cl((q - 1.0) / 0.25), BLUE);
        }
        let v = u - LAST;
        if v > 0.0 && v < 0.5 {
            let x = mix(r.end - 20.0, w + 160.0, io(v / 0.24));
            p.rect(r.end, 22.2, (x.min(w) - r.end).max(0.1), 1.6, WHITE, 1.0 - io((v - 0.14) / 0.3));
            p.blade(x, 1.4, if v < 0.3 { 1.0 } else { 0.0 }, BLUE);
        }
    }

    fn words(&self, w: f32, u: f32, t: f64, name: &dyn Fn(&str) -> String) -> Vec<Word> {
        let r = self.row(w, u, t);
        let mut all = vec![];
        for (s, it) in r.seats.iter().zip(&self.items).filter(|s| s.0.open > 30.0).take(3) {
            let (x, w) = (s.x + r.cw + 9.0, s.open - 14.0);
            all.push(word(name(&it.slug), x, 14.0, w, 13.0, 600, TEXT, s.on));
            all.push(word(if s.again > 0.3 { "Trying again" } else { "Checking" }, x, 33.0, w, 11.5, 400, SKY, s.on));
        }
        let v = u - LAST;
        if v > 0.0 {
            let free: u32 = self.items.iter().filter(|i| i.good()).map(|i| i.free).sum();
            let text = match free {
                0 => "Nothing free yet".to_string(),
                n if w - r.end > 200.0 => format!("{} ready", crate::fmt::plural(n, "free chapter")),
                n => format!("{n} free ready"),
            };
            let (o, size) = (io((v - 0.14) / 0.3), if w - r.end > 230.0 { 19.0 } else { 14.0 });
            let (m, x) = ((1.0 - o) * 8.0, mix(r.end - 20.0, w + 160.0, io(v / 0.24)));
            // Cut in two along the middle, the halves come together.
            for (y, m) in [(0.0, -m), (MID, m)] {
                let wide = (x - r.end).min(w - r.end - 6.0).max(0.0);
                all.push(Word { text: text.clone(), x: r.end + 6.0, y: y + m, w: wide, h: MID, ty: -y, th: H, size, weight: 650, color: SKY, a: 1.0 });
            }
        }
        all.truncate(WORDS);
        all
    }
}

/// A cover cut from the top left to the bottom right, its halves `m` apart.
fn halves(p: &mut Pen, slug: &str, x: f32, y: f32, w: f32, m: f32, a: f32) {
    if a <= 0.01 {
        return;
    }
    let (r, b) = (w / 2.0, w * 0.7);
    for side in [-1.0, 1.0f32] {
        let part = [(-r * 0.8, -b), (r * 0.8, b), (side * r, b), (side * r, -b)];
        p.cover_part(slug, x + side * m, y - side * m * 0.55, w, a, &part);
    }
}

/// How many free chapters wait, on the corner of a cover. A dash or a tick for none.
fn mark(p: &mut Pen, free: u32, tick: bool, x: f32, y: f32, grown: f32, a: f32) {
    p.faded(a, |p| match free {
        0 if tick => p.tick(x, y, 5.5 * grown),
        0 => {
            p.dot(x, y, 6.0 * grown, [0x4a, 0x51, 0x63], 1.0);
            p.rect(x - 2.5, y - 0.6, 5.0, 1.3, WHITE, cl(grown));
        }
        n => {
            p.dot(x, y, 6.5 * grown, [0x2f, 0x6f, 0xe8], 1.0);
            p.number(&n.to_string(), x, y, 10.0, WHITE, cl(grown));
        }
    });
}

struct Track {
    /// The caption's width.
    text: f32,
    unit: f32,
    slots: Vec<f32>,
    gates: Vec<f32>,
}

/// The deck's middle.
const DECK: f32 = 26.0;

struct Pose {
    x: f32,
    y: f32,
    r: f32,
    z: f32,
    /// 0 to 1 over its flight.
    p: f32,
}

impl Run {
    fn track(&self, w: f32) -> Track {
        let text = if w > 640.0 { ((w - 50.0) * 0.22).clamp(165.0, 250.0) } else { 0.0 };
        let mut x = 48.0 + text;
        let units = self.slots as f32 + 1.13 * self.gates.len() as f32;
        let unit = ((w - x - 14.0) / (units + 0.01)).clamp(4.0, 76.0);
        let mut tr = Track { text, unit, slots: vec![], gates: vec![] };
        for i in 0..self.slots {
            tr.slots.push(x + unit / 2.0);
            x += unit;
            if self.gates.iter().any(|g| g.at == i + 1) {
                tr.gates.push(x + unit * 0.55);
                x += unit * 1.13;
            }
        }
        tr
    }

    /// The blade asks every novel's timer, then the ones chosen step forward.
    fn opening(&self, p: &mut Pen, w: f32, t: f64, begun: f64) {
        let picked = since(t, self.pick);
        let a = io(since(t, begun) / 0.2) * (1.0 - io((picked - 0.38) / 0.22));
        if a <= 0.0 || self.novels.is_empty() {
            return;
        }
        let n = self.novels.len();
        let pitch = ((w - 8.0) / n as f32).min(38.0);
        let cw = (pitch - 3.0).clamp(10.0, 26.0);
        let ch = cw * 1.4;
        let at = |i: f32| 4.0 + i * pitch + cw / 2.0;
        // As far as answers came, in the novels' order.
        let by: f32 = self.novels.iter().map(|v| io((since(t, v.1) + 0.14) / 0.24)).sum();
        let x = if self.pick < NEVER { mix(at(by - 0.5), w + 160.0, io((picked + 0.1) / 0.35)) } else { at(by - 0.5) };
        p.faded(a, |p| p.blade(x, 1.2, 1.0, BLUE));
        let pick = io(picked / 0.3);
        for (i, (slug, asked, free)) in self.novels.iter().enumerate() {
            let (x, chosen) = (at(i as f32), self.chosen.contains(slug));
            let lit = io(since(t, *asked) / 0.12);
            let y = MID - if chosen { pick * 4.0 } else { 0.0 };
            p.faded(a, |p| {
                if chosen {
                    p.glow(SKY, x, MID, 28.0, 26.0, pick * 0.6);
                }
                p.cover(slug, x, y, cw, mix(0.28, mix(0.85, if chosen { 1.0 } else { 0.18 }, pick), lit));
                if lit > 0.0 {
                    mark(p, *free, false, x + cw / 2.0 - 3.0, y + ch / 2.0 - 3.0, back(since(t, *asked) / 0.25), if chosen { 1.0 } else { 1.0 - pick * 0.8 });
                }
            });
        }
    }

    /// Where a thrown card is.
    fn pose(&self, c: &Card, slot: f32, t: f64) -> Pose {
        let (a, h) = (since(t, c.s), since(t, c.hit));
        if c.bad && h > 0.0 {
            // It won't open: it shakes and drops out of the header.
            let b = cl((h - 0.12) / 0.4);
            let shake = if h < 0.12 { (h * 90.0).sin() * 0.12 } else { 0.0 };
            return Pose { x: slot + b * 14.0, y: MID + b * b * 70.0, r: b * 1.3 + shake, z: 1.18, p: if b >= 1.0 { 2.0 } else { 0.5 } };
        }
        if h < HOLD as f32 {
            // Flying up to its place, then waiting over it for the blade.
            let q = cl(a / OUT as f32);
            let go = 1.0 - (1.0 - q) * (1.0 - q);
            let hang = (a - OUT as f32).max(0.0);
            let calm = 1.0 - cl((h + 0.15) / 0.12);
            let y = MID - (q * std::f32::consts::PI).sin() * 6.0 - (hang * 5.0).sin() * 1.6 * calm;
            return Pose { x: mix(DECK, slot, go), y, r: (go - 1.0) * 4.0 * std::f32::consts::PI, z: 1.0 + 0.18 * go, p: q / 2.0 };
        }
        let q = cl((h - HOLD as f32) / HOME as f32);
        let home = io(q);
        Pose { x: slot, y: MID, r: home * 2.0 * std::f32::consts::PI, z: 1.0 + 0.18 * (1.0 - home), p: 0.5 + q / 2.0 }
    }

    fn draw(&self, p: &mut Pen, w: f32, u: f32, t: f64, begun: f64) {
        self.opening(p, w, t, begun);
        let a0 = io((since(t, self.pick) - 0.36) / 0.3);
        if a0 <= 0.0 {
            return;
        }
        let tr = self.track(w);
        let cw = (tr.unit - 4.0).clamp(4.0, 28.0);
        let ch = cw * 1.4;
        for (g, &x) in self.gates.iter().zip(&tr.gates) {
            self.gate(p, g, x, (tr.unit / 60.0).clamp(0.55, 1.0), a0, t);
        }
        for (i, &x) in tr.slots.iter().enumerate() {
            if i < self.base {
                // Read before this run.
                p.card(x - cw / 2.0, MID - ch / 2.0, cw, ch, 3.0, [0x24, 0x31, 0x4d], a0);
                p.faded(a0, |p| p.tick(x, MID, 6.0));
            } else if !self.cards.iter().any(|c| c.slot == i && !c.bad && t >= c.landed()) {
                p.frame(x - cw / 2.0, MID - ch / 2.0, cw, ch, 3.0, WHITE, a0 * 0.12, 1.0, Some([3.0, 3.0]));
            }
        }
        // The deck, the next card on top. Cards told of but not thrown yet are still in it.
        let waiting = self.cards.iter().filter(|c| t < c.s).map(|c| &c.slug).chain(&self.deck);
        let waiting: Vec<_> = waiting.take(5).collect();
        for (q, slug) in waiting.iter().enumerate().rev() {
            let (x, y, q) = (DECK - q as f32 * 2.4, MID - q as f32 + (1.0 - a0) * 34.0, q as f32);
            p.cover(slug, x, y, cw, a0);
            p.card(x - cw / 2.0, y - ch / 2.0, cw, ch, 3.0, DARK, a0 * (q * 0.16).min(0.6));
        }
        let now = self.card(t);
        for c in self.cards.iter().filter(|c| t >= c.s && now.is_none_or(|n| n.slot != c.slot || n.s != c.s)).chain(now) {
            self.thrown(p, c, tr.slots.get(c.slot).copied().unwrap_or(w), cw, t, u, now.is_some_and(|n| n.s == c.s));
        }
        if let Some(c) = now {
            // The blade reaches the card exactly at the cut and goes through it.
            let (x, b) = (tr.slots.get(c.slot).copied().unwrap_or(w), since(t, c.hit));
            if b > -0.15 && b < 0.0 {
                let q = 1.0 + b / 0.15;
                p.blade(mix(x - 230.0, x - 14.0, q * q), 1.2, (q * 3.0).min(1.0), BLUE);
            } else if (0.0..0.16).contains(&b) {
                p.blade(if c.bad { x - 14.0 } else { x + b / 0.16 * 95.0 }, 1.2, 1.0 - b / 0.16, BLUE);
            }
        }
        for (g, &x) in self.gates.iter().zip(&tr.gates) {
            let b = since(t, g.open);
            if b > -0.15 && b < 0.0 {
                let q = 1.0 + b / 0.15;
                p.blade(mix(x - 170.0, x - 12.0, q * q), 1.1, (q * 3.0).min(1.0), GOLD);
            } else if (0.0..0.16).contains(&b) {
                p.blade(x + b / 0.16 * 80.0, 1.1, 1.0 - b / 0.16, GOLD);
            }
            p.slash(x, MID, 19.0, 25.0, b, 0.34, GOLD);
        }
        if u > 0.05 && u < 0.6 && self.base + self.good() >= self.goal {
            p.blade(mix(tr.text, w + 160.0, io((u - 0.05) / 0.55)), 2.0, 1.0, GOOD);
        }
    }

    fn thrown(&self, p: &mut Pen, c: &Card, slot: f32, cw: f32, t: f64, u: f32, top: bool) {
        let ch = cw * 1.4;
        let (h, d, o) = (since(t, c.hit), since(t, c.e), self.pose(c, slot, t));
        if o.p > 1.0 {
            return;
        }
        let (land, flying) = (if c.bad { -1.0 } else { since(t, c.landed()) }, o.p < 1.0);
        let red = c.bad && h > 0.0;
        if flying {
            let o2 = self.pose(c, slot, (t - 0.07).max(c.s));
            p.glow(if red { BAD } else if h > 0.0 { SKY } else { LOCK }, (o.x + o2.x) / 2.0, o.y, 30.0 + (o.x - o2.x).abs() * 0.7, 24.0, 0.6);
            // Where it just was, while it moves.
            if (o.x - o2.x).abs() + (o.r - o2.r).abs() > 0.3 {
                for k in [3.0, 2.0, 1.0] {
                    let at = t - k * 0.028;
                    if at > c.s {
                        let q = self.pose(c, slot, at);
                        p.at(q.x, q.y, q.r, q.z, q.z, |p| p.cover(&c.slug, 0.0, 0.0, cw, 0.4 - k as f32 * 0.1));
                    }
                }
            }
        } else if top && d < 0.6 {
            p.glow(BLUE, o.x, MID, 38.0, 28.0, 0.6 * (1.0 - io(d / 0.6)));
        }
        // When a mission pays, the finished cards jump one after another.
        let hop = |at: f64, by: f32| bump((since(t, at) - 0.12 - by * c.slot as f32) / 0.4);
        let last = if u > 0.0 { bump((u - 0.1 - 0.035 * c.slot as f32) / 0.4) } else { 0.0 };
        let wave = if d > 0.0 { self.gates.iter().filter(|g| g.open > c.e).map(|g| hop(g.open, 0.035)).fold(last, f32::max) } else { 0.0 };
        let quiver = if land > 0.0 && land < 0.45 { (land * 55.0).sin() * 0.09 * (1.0 - land / 0.45) } else { 0.0 };
        let z = o.z * (1.0 + bump(land / 0.2) * 0.12);
        p.at(o.x, o.y - wave * 7.0, o.r + quiver + wave * 0.12, z, z, |p| {
            let slip = if c.bad { 0.0 } else { bump(h / 0.24) * 3.2 };
            if slip > 0.0 {
                let (x, y) = (cw / 2.0, ch / 2.0);
                for s in [-1.0, 1.0f32] {
                    p.cover_part(&c.slug, s * slip * 0.7, s * slip, cw, 1.0, &[(-x, -y), (x, y), (s * x, -s * y)]);
                }
            } else {
                p.cover(&c.slug, 0.0, 0.0, cw, 1.0);
            }
            p.chain(cw, ch, if c.bad || h < 0.0 { -1.0 } else { h * 1.7 }, if red { BAD } else { LOCK });
            // The mark stays on the card.
            p.slash(0.0, 0.0, cw * 0.72, ch * 0.72, h, 0.26, if c.bad { BAD } else { SKY });
            if !flying && d < 0.0 {
                let sh = (land / 0.9).fract();
                let x = mix(-cw / 2.0, cw / 2.0 - 5.0, sh);
                p.rect(x, -ch / 2.0 + 1.0, 5.0, ch - 2.0, WHITE, 0.24 * bump(sh));
                p.edge(cw, ch, c.share(t));
            }
        });
        if land > 0.0 {
            p.wave(slot, MID, land / 0.4, WHITE, 30.0);
            p.sparks(slot, 34.0, land / 0.4, SKY, 8, 26.0, c.slot);
        }
        p.sparks(o.x, o.y, h / 0.24, if c.bad { BAD } else { SKY }, 10, 30.0, c.slot);
        if !c.bad && d >= 0.0 {
            p.wave(slot, MID, d / 0.4, GOOD, 18.0);
            p.tick(o.x + cw / 2.0 - 2.0, o.y - wave * 7.0 + ch / 2.0 - 3.0, 5.8 * back(d / 0.25));
        }
    }

    /// A mission: a chained gold card that fills as chapters are read. Cut
    /// open, it turns over and shows its keys.
    fn gate(&self, p: &mut Pen, g: &Gate, x: f32, s: f32, a0: f32, t: f64) {
        let b = since(t, g.open);
        let (open, fill) = (b > 0.0, cl(self.read(t) / g.at as f32));
        let ready = fill >= 1.0 && !open;
        let (w, h) = (30.0, 41.0);
        let glow = if open { mix(0.4, 1.0, 1.0 - cl(b / 0.8)) } else if ready { 0.7 } else { 0.12 };
        p.glow(GOLD, x, MID, 38.0, 28.0, a0 * glow);
        let z = s * (1.0 + bump(b / 0.5) * 0.16);
        let turn = cl((b - 0.1) / 0.26);
        let flat = (turn * std::f32::consts::PI).cos().abs().max(0.05);
        p.faded(a0, |p| {
            p.at(x, MID, 0.0, z * flat, z, |p| {
                if turn > 0.5 {
                    p.gold(w, h, 4.0);
                    p.frame(-w / 2.0, -h / 2.0, w, h, 4.0, [0xff, 0xf3, 0xc4], 1.0, 1.2, None);
                    let ink = [0x4a, 0x30, 0x00];
                    if g.keys == 0 {
                        // Redeemed before this run.
                        return p.key(-1.0, 0.0, 1.0, ink, 1.0);
                    }
                    p.key(-1.0, -9.0, 0.86, ink, 1.0);
                    return p.number(&format!("+{}", g.keys), 0.0, 6.0, 14.0, ink, 1.0);
                }
                p.card(-w / 2.0, -h / 2.0, w, h, 4.0, [0x1d, 0x20, 0x30], 1.0);
                if fill > 0.0 {
                    p.card(-w / 2.0, -h / 2.0, (w * fill).max(8.0), h, 4.0, [0x8a, 0x64, 0x14], cl(fill * 8.0));
                    if fill < 1.0 {
                        p.rect(-w / 2.0 + (w * fill).max(8.0) - 0.8, -h / 2.0 + 1.0, 1.6, h - 2.0, [0xff, 0xe2, 0x8a], cl(fill * 8.0));
                    }
                }
                p.frame(-w / 2.0, -h / 2.0, w, h, 4.0, GOLD, if ready || open { 1.0 } else { 0.6 }, 1.5, None);
                if !open {
                    let (x, y, c) = (w / 2.0, h / 2.0 - 5.0, if ready { GOLD } else { [0xc9, 0x97, 0x3a] });
                    p.line(&[(-x, -y), (x, y)], c, 1.0, 1.8, Some([3.4, 2.0]));
                    p.line(&[(x, -y), (-x, y)], c, 1.0, 1.8, Some([3.4, 2.0]));
                }
                p.dot(0.0, 0.0, 10.5, DARK, 1.0);
                p.ring(0.0, 0.0, 10.5, GOLD, 1.0, 1.3);
                p.number(&g.at.to_string(), 0.0, 0.0, 14.0, [0xff, 0xe9, 0xa8], 1.0);
            });
            if b > TICKED {
                p.tick(x + z * (w / 2.0 - 2.0), MID + z * (h / 2.0 - 3.0), 5.8 * back((b - TICKED) / 0.25));
            }
        });
        p.wave(x, MID, b / 0.6, GOLD, 34.0);
        p.sparks(x, MID, b / 0.6, GOLD, 12, 34.0, g.at);
    }

    fn words(&self, w: f32, u: f32, t: f64, name: &dyn Fn(&str) -> String) -> Vec<Word> {
        let tr = self.track(w);
        if tr.text == 0.0 || self.pick == NEVER {
            return vec![];
        }
        let a = io((since(t, self.pick) - 0.4) / 0.25);
        // The deck is gone at the end, and the words take its place.
        let (off, fin) = (1.0 - io(u / 0.2), io((u - 0.2) / 0.3));
        let (x, max) = (54.0, tr.text - 14.0);
        let mut all = vec![];
        if let Some(c) = self.card(t).filter(|_| off > 0.0) {
            let fresh = if c.k == 1 { out(since(t, c.s) / 0.3) } else { 1.0 };
            let a = a * fresh * off;
            all.push(word(name(&c.slug), x, 15.0 + (1.0 - fresh) * 10.0, max, 14.0, 600, TEXT, a));
            let (text, color) = match () {
                _ if c.bad && t > c.hit => ("Didn't open, moving on".to_string(), BAD),
                _ if t >= c.e + 0.1 => ("Checking missions".to_string(), SKY),
                _ => (format!("{} chapter {} of {}", if t < c.hit { "Unlocking" } else { "Reading" }, c.k, c.of), SKY),
            };
            all.push(word(text, x, 33.0, max, 12.0, 400, color, a));
        } else if off > 0.0 {
            all.push(word("Dealing the cards", x, MID, max, 13.0, 600, TEXT, a * off));
        }
        if fin > 0.0 {
            let done = self.base + self.good();
            let (x, big) = (10.0, done.to_string());
            let side = x + 18.0 * big.len() as f32 + 7.0;
            all.push(word(big, x, 23.0 + (1.0 - back((u - 0.2) / 0.4)) * 40.0, side - x, 28.0, 700, TEXT, fin));
            all.push(word(format!("of {} chapters", self.goal.max(done)), side, 15.0, max, 12.5, 400, MUTED, fin));
            let keys: u32 = self.gates.iter().filter(|g| g.open < NEVER).map(|g| g.keys).sum();
            if keys > 0 {
                all.push(word(format!("+{keys} keys"), side, 32.0, max, 13.0, 650, GOLD, fin));
            } else {
                all.push(word("read today", side, 32.0, max, 12.5, 400, MUTED, fin));
            }
        }
        all
    }
}

impl Show {
    pub fn on(&self) -> bool {
        self.kind.is_some()
    }

    /// The novels in it, for their covers.
    pub fn slugs(&self) -> Vec<&str> {
        match &self.kind {
            Some(Kind::Scan(s)) => s.items.iter().map(|i| i.slug.as_str()).collect(),
            Some(Kind::Run(r)) => r.novels.iter().map(|n| &n.0).chain(&r.deck).chain(r.cards.iter().map(|c| &c.slug)).map(String::as_str).collect(),
            None => vec![],
        }
    }

    /// Something happened at `now`.
    pub fn step(&mut self, step: Step, now: f64) {
        match step {
            Step::Scan { novels } if !novels.is_empty() => {
                let new = |slug| Item { slug, lane: 0, start: NEVER, cut: NEVER, again: NEVER, recut: NEVER, ok: false, reok: false, free: 0 };
                *self = Show { kind: Some(Kind::Scan(Scan { items: novels.into_iter().map(new).collect() })), begun: now, end: NEVER, gone: NEVER };
                return;
            }
            Step::Run { goal, read, paid, novels, keys, today, week } => {
                let gate = |at: usize| Gate { at, open: if paid.contains(&at) { f64::NEG_INFINITY } else { NEVER }, keys: 0 };
                let gates = [2, 5, 10].into_iter().filter(|&g| g <= goal.max(read)).map(gate).collect();
                let novels = novels.into_iter().map(|s| (s, NEVER, 0)).collect();
                let run = Run { goal, base: read, slots: goal.max(read), novels, pick: NEVER, gates, keys, today, week: (!week.is_empty()).then(|| week.iter().sum()), ..Run::default() };
                *self = Show { kind: Some(Kind::Run(run)), begun: now, end: NEVER, gone: NEVER };
                return;
            }
            _ if self.end < NEVER || self.gone < NEVER => return,
            _ => {}
        }
        match &mut self.kind {
            Some(Kind::Scan(s)) => match step {
                Step::Start { slug } => {
                    let busy: Vec<usize> = s.items.iter().filter(|i| i.start < NEVER && i.cut == NEVER).map(|i| i.lane).collect();
                    let lane = (0..).find(|l| !busy.contains(l)).unwrap_or(0);
                    let Some(it) = s.items.iter_mut().find(|i| i.slug == slug) else { return };
                    if it.start == NEVER {
                        (it.start, it.lane) = (now, lane);
                    } else {
                        (it.again, it.recut) = (now, NEVER);
                    }
                }
                Step::Done { slug, ok, free } => {
                    let cuts = s.items.iter().map(|i| i.cut).filter(|c| *c < NEVER);
                    let next = cuts.fold(0.0, f64::max) + (1.2 / s.items.len() as f64).min(0.045);
                    let Some(it) = s.items.iter_mut().find(|i| i.slug == slug) else { return };
                    it.free = free;
                    it.start = it.start.min(now);
                    // The blade needs a moment to get there, and cuts one
                    // after another, however fast the site answers.
                    if it.cut == NEVER {
                        (it.cut, it.ok) = ((now + 0.14).max(next), ok);
                    } else {
                        (it.recut, it.reok) = ((now + 0.14).max(it.again + 0.3), ok);
                    }
                }
                Step::End { ok } => {
                    let last = |i: &Item| if i.recut < NEVER { i.recut } else if i.cut < NEVER { i.cut } else { now };
                    self.end = s.items.iter().map(|i| last(i) + 0.15).fold(now, f64::max);
                    if !ok {
                        self.gone = now + FADE;
                    }
                }
                _ => {}
            },
            Some(Kind::Run(r)) => match step {
                Step::Asked { slug, free } => {
                    let last = r.novels.iter().map(|n| n.1).filter(|a| *a < NEVER).fold(0.0, f64::max);
                    let next = last + (0.6 / r.novels.len().max(1) as f64).min(0.03);
                    if let Some(n) = r.novels.iter_mut().find(|n| n.0 == slug) {
                        (n.1, n.2) = ((now + 0.14).max(next), free);
                    }
                }
                Step::Plan { cards } => {
                    r.slots = r.slots.max(r.base + r.good() + cards.len());
                    if r.pick == NEVER && !cards.is_empty() {
                        r.chosen = cards.clone();
                        r.pick = r.novels.iter().filter(|n| n.1 < NEVER).map(|n| n.1 + 0.2).fold(now.max(self.begun + 0.4), f64::max);
                    }
                    r.deck = cards;
                }
                Step::Unlock { slug } => {
                    if r.pick == NEVER {
                        r.pick = now;
                    }
                    let free = r.cards.last().map_or(0.0, |c| if c.e < NEVER { c.e + 0.1 } else { now });
                    if let Some(i) = r.deck.iter().position(|d| *d == slug) {
                        r.deck.remove(i);
                    }
                    let k = r.cards.iter().filter(|c| c.slug == slug && !c.bad).count() + 1;
                    let of = k + r.deck.iter().filter(|d| **d == slug).count();
                    let slot = r.base + r.good();
                    r.slots = r.slots.max(slot + 1);
                    r.cards.push(Card { slug, slot, k, of, s: now.max(free).max(r.ready()), hit: NEVER, e: NEVER, due: NEVER, bad: false });
                }
                Step::Opened { ok, ms } => {
                    let Some(c) = r.cards.last_mut().filter(|c| c.hit == NEVER) else { return };
                    c.hit = (c.s + OUT).max(now + 0.15);
                    c.bad = !ok;
                    c.due = now + ms as f64 / 1000.0 + 0.3;
                    if !ok {
                        c.e = c.hit + 0.7;
                    }
                }
                Step::Read => {
                    if let Some(c) = r.cards.last_mut().filter(|c| c.e == NEVER && c.hit < NEVER) {
                        c.e = (now + 0.15).max(c.landed() + 0.2);
                    }
                }
                Step::Paid { goal, keys } => {
                    let read = r.cards.last().filter(|c| c.e < NEVER).map_or(0.0, |c| c.e + 0.15);
                    let before = r.gates.iter().filter(|g| g.open < NEVER).map(|g| g.open + 0.2).fold(read, f64::max);
                    if let Some(g) = r.gates.iter_mut().find(|g| g.at == goal && g.open == NEVER) {
                        (g.open, g.keys) = (now.max(before).max(r.pick) + 0.15, keys);
                    }
                }
                Step::End { ok } => {
                    let open = r.gates.iter().filter(|g| g.open < NEVER).map(|g| g.open + 0.7);
                    let cards = r.cards.iter().filter(|c| c.e < NEVER).map(|c| c.e + 0.3);
                    self.end = open.chain(cards).fold(now, f64::max);
                    // Stopped halfway, or nothing was read.
                    if !ok || r.cards.iter().any(|c| c.e == NEVER) || r.cards.is_empty() {
                        self.gone = now + FADE;
                    }
                }
                _ => {}
            },
            None => {}
        }
    }

    fn over(&self) -> f64 {
        self.gone.min(self.end + STAY + FADE)
    }

    pub fn pulse(&self, t: f64) -> Pulse {
        let over = self.over();
        match &self.kind {
            None => Pulse::Gone,
            _ if t >= over => Pulse::Gone,
            _ if t >= over - FADE => Pulse::Full,
            _ if t >= self.end + SETTLED => Pulse::Rest(over - FADE - t),
            Some(Kind::Scan(_)) => Pulse::Full,
            Some(Kind::Run(r)) => {
                let near = |at: f64, before: f64, after: f64| at.is_finite() && t > at - before && t < at + after;
                let card = r.card(t).is_none_or(|c| t < c.landed() + 0.5 || near(c.e, 0.2, 0.7));
                let next = r.cards.iter().any(|c| near(c.s, 0.1, 0.1));
                if card || next || r.gates.iter().any(|g| near(g.open, 0.2, 1.3)) || t >= self.end { Pulse::Full } else { Pulse::Slow }
            }
        }
    }

    pub fn draw(&self, p: &mut Pen, w: f32, t: f64) {
        let u = since(t, self.end);
        p.faded(self.shown(t), |p| match &self.kind {
            Some(Kind::Scan(s)) => s.draw(p, w, u, t, self.begun),
            Some(Kind::Run(r)) => r.draw(p, w, u, t, self.begun),
            None => {}
        });
    }

    /// What's written over the drawing, at most `WORDS` pieces.
    pub fn words(&self, w: f32, t: f64, name: &dyn Fn(&str) -> String) -> Vec<Word> {
        let (u, a) = (since(t, self.end), self.shown(t));
        let mut all = match &self.kind {
            Some(Kind::Scan(s)) => s.words(w, u, t, name),
            Some(Kind::Run(r)) => r.words(w, u, t, name),
            None => vec![],
        };
        all.iter_mut().for_each(|x| x.a *= a);
        all
    }

    /// The keys flying from an opened mission to the header's key count: how
    /// far each has come, from which x in the strip.
    pub fn keys(&self, w: f32, t: f64) -> Vec<(f32, f32)> {
        let Some(Kind::Run(r)) = &self.kind else { return vec![] };
        let tr = r.track(w);
        let one = |(g, &x): (&Gate, &f32)| {
            let b = since(t, g.open);
            (0..g.keys.min(KEYS as u32)).map(move |k| (flown(b, k), x)).filter(|k| k.0 > 0.0 && k.0 < 1.0).collect::<Vec<_>>()
        };
        r.gates.iter().zip(&tr.gates).flat_map(one).take(KEYS).collect()
    }

    /// What the run has reached. None when there's no run or it has settled:
    /// then the app's own numbers are right.
    pub fn tally(&self, t: f64) -> Option<Tally> {
        let Some(Kind::Run(r)) = &self.kind else { return None };
        if t >= self.over().min(self.end + SETTLED) {
            return None;
        }
        let good = || r.cards.iter().filter(|c| !c.bad);
        let got: u64 = r.gates.iter().map(|g| (0..g.keys).filter(|&k| flown(since(t, g.open), k) >= 1.0).count() as u64).sum();
        let plus = |n: Option<u64>| n.map(|n| n + got);
        Some(Tally {
            read: r.base + good().filter(|c| t >= c.e).count(),
            sum: r.read(t),
            fresh: good().any(|c| (0.0..0.35).contains(&since(t, c.e))),
            keys: plus(r.keys),
            today: plus(r.today),
            week: plus(r.week),
        })
    }

    /// Whether this mission is redeemed in the animation, once it's its turn.
    pub fn opened(&self, goal: usize, t: f64) -> Option<bool> {
        let Some(Kind::Run(r)) = &self.kind else { return None };
        let g = r.gates.iter().find(|g| g.at == goal && g.open < NEVER)?;
        Some(since(t, g.open) >= CUTTING[1])
    }

    /// The cut through this mission's tile, while there's one.
    pub fn cut(&self, goal: usize, t: f64) -> Option<Cut> {
        let b = self.cut_since(goal, t)?;
        Some(Cut { passed: cl((b + 0.03) / 0.33), tick: if b > TICKED { back((b - TICKED) / 0.25) } else { 0.0 } })
    }

    fn cut_since(&self, goal: usize, t: f64) -> Option<f32> {
        let Some(Kind::Run(r)) = &self.kind else { return None };
        let b = since(t, r.gates.iter().find(|g| g.at == goal)?.open);
        (-CUTTING[0]..CUTTING[1]).contains(&b).then_some(b)
    }

    /// The gold blade over a mission's tile of this size, its ring around the
    /// tick at `tick`.
    pub fn draw_cut(&self, p: &mut Pen, goal: usize, w: f32, h: f32, tick: (f32, f32), t: f64) {
        let Some(b) = self.cut_since(goal, t) else { return };
        // The blade's point is where the tile has changed, and flies on.
        let x = w * (b + 0.03) / 0.33;
        let long = (w / 130.0).clamp(0.5, 1.2);
        if x > -10.0 && x < w + 200.0 {
            p.at(0.0, h / 2.0 - MID, 0.0, 1.0, 1.0, |p| {
                p.glow(GOLD, x, MID, 24.0, h * 0.7, 0.9);
                p.blade(x, long, 1.0, GOLD);
            });
        }
        let a = cl((b + 0.03) / 0.06) * (1.0 - cl((b - 0.28) / 0.3));
        p.frame(0.8, 0.8, w - 1.6, h - 1.6, 8.5, GOLD, a, 1.6, None);
        p.wave(tick.0, tick.1, (b - TICKED) / 0.5, GOOD, 18.0);
    }

    /// Keys are just arriving.
    pub fn paid(&self, t: f64) -> bool {
        matches!(&self.kind, Some(Kind::Run(r)) if r.gates.iter().any(|g| g.keys > 0 && t > g.open + 0.6 && t < g.open + 1.2))
    }

    fn shown(&self, t: f64) -> f32 {
        1.0 - io(((t - self.over() + FADE) / FADE) as f32)
    }
}

/// How far a mission's key number `k` has flown, `b` seconds after the cut.
fn flown(b: f32, k: u32) -> f32 {
    (b - 0.1 - k as f32 * 0.06) / FLIGHT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(v: serde_json::Value) -> Step {
        serde_json::from_value(v).unwrap()
    }

    fn run() -> Show {
        let mut s = Show::default();
        s.step(step(serde_json::json!({ "do": "run", "goal": 10, "read": 0, "paid": [], "novels": ["a", "b"] })), 100.0);
        s.step(step(serde_json::json!({ "do": "asked", "slug": "a", "free": 2 })), 100.2);
        s.step(step(serde_json::json!({ "do": "plan", "cards": ["a", "a", "b"] })), 100.5);
        s
    }

    fn cards(s: &Show) -> &[Card] {
        match &s.kind {
            Some(Kind::Run(r)) => &r.cards,
            _ => panic!("not a run"),
        }
    }

    #[test]
    fn a_card_waits_for_the_answer_and_is_cut_over_its_place() {
        let mut s = run();
        s.step(step(serde_json::json!({ "do": "unlock", "slug": "a" })), 100.6);
        // The site takes three seconds: the card hangs there, uncut.
        assert_eq!(s.pulse(103.0), Pulse::Full);
        s.step(step(serde_json::json!({ "do": "opened", "ok": true, "ms": 6000 })), 104.0);
        let c = &cards(&s)[0];
        assert!((c.hit - 104.15).abs() < 1e-6, "{c:?}");
        let Some(Kind::Run(r)) = &s.kind else { panic!() };
        for dt in [0.0, 0.1, 0.19] {
            let o = r.pose(c, 300.0, c.hit + dt);
            assert_eq!((o.x, o.r), (300.0, 0.0), "it holds still while the blade goes through");
        }
        // Reading is calm, and never looks done before it is.
        assert_eq!(s.pulse(107.0), Pulse::Slow);
        assert!(c.share(130.0) < 1.0);
        s.step(Step::Read, 110.3);
        assert_eq!(cards(&s)[0].share(110.5), 1.0);
    }

    #[test]
    fn cards_only_fly_right() {
        let mut s = run();
        s.step(step(serde_json::json!({ "do": "unlock", "slug": "a" })), 101.2);
        s.step(step(serde_json::json!({ "do": "opened", "ok": true, "ms": 0 })), 101.3);
        let (Some(Kind::Run(r)), c) = (&s.kind, &cards(&s)[0]) else { panic!() };
        let mut last = f32::MIN;
        for i in 0..200 {
            let x = r.pose(c, 300.0, c.s + i as f64 * 0.005).x;
            assert!(x >= last - 0.01);
            last = x;
        }
    }

    #[test]
    fn a_locked_chapter_leaves_its_place_to_the_next() {
        let mut s = run();
        s.step(step(serde_json::json!({ "do": "unlock", "slug": "a" })), 101.2);
        s.step(step(serde_json::json!({ "do": "opened", "ok": false, "ms": 0 })), 101.3);
        s.step(step(serde_json::json!({ "do": "plan", "cards": ["b"] })), 101.4);
        s.step(step(serde_json::json!({ "do": "unlock", "slug": "b" })), 101.5);
        let c = cards(&s);
        assert_eq!((c[0].slot, c[1].slot, c[0].bad), (0, 0, true));
        assert!(c[1].s >= c[0].e, "one card at a time");
    }

    #[test]
    fn a_mission_opens_after_its_chapter_and_the_end_after_that() {
        let mut s = run();
        for t in [101.2, 103.2] {
            s.step(step(serde_json::json!({ "do": "unlock", "slug": "a" })), t);
            s.step(step(serde_json::json!({ "do": "opened", "ok": true, "ms": 100 })), t + 0.1);
            s.step(Step::Read, t + 0.3);
        }
        s.step(step(serde_json::json!({ "do": "paid", "goal": 2, "keys": 3 })), 103.6);
        s.step(step(serde_json::json!({ "do": "end", "ok": true })), 103.7);
        let Some(Kind::Run(r)) = &s.kind else { panic!() };
        assert!(r.gates[0].open > r.cards[1].e && s.end > r.gates[0].open);
        assert_eq!(s.keys(900.0, r.gates[0].open + 0.4).len(), 3);
        let words = s.words(900.0, s.end + 2.0, &|x| x.into());
        assert_eq!(words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["2", "of 10 chapters", "+3 keys"]);
        // The result stays a minute and leaves.
        assert!(matches!(s.pulse(s.end + 5.0), Pulse::Rest(x) if x > 50.0));
        assert_eq!(s.pulse(s.end + 61.0), Pulse::Gone);
    }

    #[test]
    fn a_scan_ends_with_the_novels_that_have_free_chapters() {
        let mut s = Show::default();
        s.step(step(serde_json::json!({ "do": "scan", "novels": ["a", "b", "c"] })), 10.0);
        for (slug, ok, free) in [("a", true, 2), ("b", false, 0), ("c", true, 0)] {
            s.step(Step::Start { slug: slug.into() }, 10.1);
            s.step(Step::Done { slug: slug.into(), ok, free }, 10.5);
        }
        // Read again, and now it worked.
        s.step(Step::Start { slug: "b".into() }, 11.0);
        s.step(Step::Done { slug: "b".into(), ok: true, free: 1 }, 11.5);
        s.step(Step::End { ok: true }, 11.6);
        let Some(Kind::Scan(sc)) = &s.kind else { panic!() };
        assert!(s.end > 11.64);
        let row = sc.row(900.0, 5.0, s.end + 5.0);
        assert_eq!(row.seats.iter().map(|x| x.cut.is_some()).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(s.words(900.0, s.end + 5.0, &|x| x.into())[0].text, "3 free chapters ready");
    }

    #[test]
    fn the_window_counts_along_with_the_cards() {
        let mut s = Show::default();
        s.step(step(serde_json::json!({ "do": "run", "goal": 10, "read": 1, "paid": [], "novels": ["a"], "keys": 100, "today": 8, "week": [3, 8] })), 100.0);
        s.step(step(serde_json::json!({ "do": "plan", "cards": ["a", "a"] })), 100.1);
        s.step(step(serde_json::json!({ "do": "unlock", "slug": "a" })), 101.0);
        s.step(step(serde_json::json!({ "do": "opened", "ok": true, "ms": 2000 })), 101.2);
        let mid = s.tally(103.0).unwrap();
        assert!(mid.read == 1 && mid.sum > 1.2 && mid.sum < 2.0, "{mid:?}");
        s.step(Step::Read, 104.0);
        // Read, but not paid yet: nothing says it's redeemed.
        assert_eq!((s.tally(104.5).unwrap().read, s.opened(2, 104.5), s.cut(2, 104.5)), (2, None, None));
        s.step(Step::Paid { goal: 2, keys: 2 }, 105.0);
        let open = 105.15;
        assert_eq!(s.cut(2, open - 0.05).unwrap().passed, 0.0);
        let cut = s.cut(2, open + 0.4).unwrap();
        assert_eq!((cut.passed, cut.tick, s.opened(2, open + 0.4)), (1.0, 0.0, Some(false)));
        assert!(s.cut(2, open + 0.7).unwrap().tick > 0.9);
        // The keys count once they've landed.
        let keys = |t: f64| { let y = s.tally(t).unwrap(); (y.keys, y.today, y.week) };
        assert_eq!(keys(open + 0.5), (Some(100), Some(8), Some(11)));
        assert_eq!(keys(open + 0.67), (Some(101), Some(9), Some(12)));
        assert_eq!(keys(open + 1.3), (Some(102), Some(10), Some(13)));
        assert_eq!((s.cut(2, open + 1.3), s.opened(2, open + 1.3)), (None, Some(true)));
        // Once it's over, the app's own numbers show.
        s.step(Step::End { ok: true }, 107.0);
        assert!(s.tally(s.end + 1.0).is_some() && s.tally(s.end + SETTLED).is_none());
    }

    #[test]
    fn a_failure_fades_away_and_late_steps_change_nothing() {
        let mut s = run();
        s.step(Step::End { ok: false }, 102.0);
        s.step(Step::Unlock { slug: "a".into() }, 102.1);
        assert!(cards(&s).is_empty());
        assert_eq!(s.pulse(102.1), Pulse::Full);
        assert_eq!(s.pulse(102.5), Pulse::Gone);
    }

    #[test]
    fn every_moment_can_be_drawn_at_any_size() {
        let mut art = Art::default();
        let mut all = vec![run()];
        let mut s = run();
        s.step(Step::Unlock { slug: "a".into() }, 101.0);
        s.step(Step::Opened { ok: true, ms: 500 }, 101.5);
        s.step(Step::Read, 102.5);
        s.step(Step::Paid { goal: 2, keys: 2 }, 102.6);
        s.step(Step::End { ok: true }, 102.7);
        all.push(s);
        for s in &all {
            for w in [1u32, 300, 900] {
                for i in 0..100 {
                    let t = 100.0 + i as f64 * 0.07;
                    let mut px = vec![0; (w * 46 * 4) as usize];
                    for x in s.slugs() {
                        art.cover(x, 26, || (None, [BLUE, GOLD]));
                    }
                    s.draw(&mut Pen::new(&mut px, w, 46, 1.0, &mut art).unwrap(), w as f32, t);
                    assert!(s.words(w as f32, t, &|x| x.into()).len() <= WORDS);
                }
            }
        }
    }
}
