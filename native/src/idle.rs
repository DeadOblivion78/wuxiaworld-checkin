//! The wide window's header between scans and runs: a deck of cards. Every few
//! seconds its top card slides off and turns over, and the row of covers moves
//! one place to the right.
//!
//! It never moves by itself. The window deals a card (`deal`) only while it's
//! in focus, right after the countdowns' second, and it's done before the next
//! one. In between nothing is drawn.

use crate::paint::*;
use crate::show::Pulse;

/// Seconds a card takes, and from one to the next.
pub const MOVE: f64 = 0.8;
pub const EVERY: f64 = 3.0;
const FADE: f64 = 0.4;

/// The deck's middle, and the first cover's.
const DECK: f32 = 30.0;
const FIRST: f32 = 80.0;
const CARD: f32 = 26.0;
const BACK: Rgb = [0x1c, 0x2c, 0x55];

#[derive(Default)]
pub struct Idle {
    novels: Vec<String>,
    /// Cards dealt so far.
    dealt: usize,
    /// When the last one was, and when the row came up.
    at: f64,
    born: f64,
}

impl Idle {
    /// The novels whose covers are on the cards. Says whether that changed.
    pub fn set(&mut self, novels: Vec<String>) -> bool {
        let new = self.novels != novels;
        self.novels = novels;
        new
    }

    pub fn novels(&self) -> &[String] {
        &self.novels
    }

    /// It can be seen from now on.
    pub fn show(&mut self, now: f64) {
        (self.at, self.born) = (f64::NEG_INFINITY, now);
    }

    /// The next card, unless the last one was only just dealt.
    pub fn deal(&mut self, now: f64) -> bool {
        // The second it's dealt on isn't exact.
        let go = !self.novels.is_empty() && now > self.at + EVERY - 0.5 && now > self.born + FADE;
        if go {
            (self.at, self.dealt) = (now, self.dealt + 1);
        }
        go
    }

    /// Everything is in its place at once.
    pub fn stop(&mut self) {
        (self.at, self.born) = (self.at - MOVE, f64::NEG_INFINITY);
    }

    pub fn pulse(&self, t: f64) -> Pulse {
        if t < self.at + MOVE || t < self.born + FADE { Pulse::Full } else { Pulse::Rest(f64::INFINITY) }
    }

    pub fn draw(&self, p: &mut Pen, w: f32, t: f64) {
        let n = self.novels.len();
        if n == 0 || w < FIRST + CARD {
            return;
        }
        // A few covers get more room each.
        let pitch = ((w - FIRST - 20.0) / n as f32).clamp(42.0, 60.0);
        let row = (((w - FIRST - 20.0) / pitch) as usize).clamp(1, n);
        let u = ((t - self.at).min(MOVE)) as f32;
        let go = io(u / 0.5);
        let x = |j: f32| FIRST + j * pitch;
        // The card at place `j` was dealt `j` cards ago.
        let novel = |j: usize| self.novels[(self.dealt + n * (j / n + 1) - j) % n].as_str();
        p.faded(io(((t - self.born) / FADE) as f32), |p| {
            for j in (1..=row).rev() {
                let hop = bump((u - 0.04 - j as f32 * 0.018) / 0.42);
                let a = if j == row { 1.0 - go } else { 1.0 };
                p.at(x(j as f32 - 1.0 + go), MID - hop * 1.6, hop * 0.05, 1.0, 1.0, |p| p.cover(novel(j), 0.0, 0.0, CARD, a));
            }
            for d in (0..5).rev() {
                p.at(DECK - d as f32 * 1.4, MID + d as f32 * 0.5, 0.0, 1.0, 1.0, |p| back_side(p, 0.0));
            }
            // The new one: off the deck, turning over on its way.
            let (up, flip) = (bump(go), (io((u - 0.1) / 0.36) * std::f32::consts::PI).cos());
            let z = 1.0 + up * 0.12;
            p.at(mix(DECK, x(0.0), go), MID - up * 4.0, up * 0.12, z * flip.abs().max(0.05), z, |p| {
                if flip > 0.0 {
                    return back_side(p, up);
                }
                p.cover(novel(0), 0.0, 0.0, CARD, 1.0);
                // A gleam runs over it once it lies there.
                let s = (u - 0.45) / 0.33;
                if s > 0.0 && s < 1.0 {
                    let (h, x) = (CARD * 0.7 - 0.5, mix(-CARD / 2.0, CARD / 2.0 - 5.0, s));
                    p.rect(x, -h, 5.0, h * 2.0, WHITE, 0.35 * bump(s));
                }
                p.frame(-CARD / 2.0, -CARD * 0.7, CARD, CARD * 1.4, 3.0, WHITE, up * 0.8, 1.4, None);
            });
        });
    }
}

/// A card face down, a small sword on it.
fn back_side(p: &mut Pen, lit: f32) {
    let (w, h) = (CARD, CARD * 1.4);
    p.card(-w / 2.0, -h / 2.0, w, h, 3.0, BACK, 1.0);
    p.frame(-w / 2.0, -h / 2.0, w, h, 3.0, WHITE, 0.18 + 0.6 * lit, 1.0, None);
    p.frame(-w / 2.0 + 2.5, -h / 2.0 + 2.5, w - 5.0, h - 5.0, 2.0, GOLD, 0.9, 1.0, None);
    p.line(&[(0.0, -h * 0.27), (0.0, h * 0.27)], SKY, 1.0, 1.4, None);
    p.line(&[(-w * 0.17, h * 0.1), (w * 0.17, h * 0.1)], SKY, 1.0, 1.4, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_dealt_only_when_asked_and_is_done_within_a_second() {
        let mut i = Idle::default();
        assert!(!i.deal(10.0), "no novels");
        assert!(i.set(vec!["a".into(), "b".into()]) && !i.set(vec!["a".into(), "b".into()]));
        i.show(10.0);
        assert_eq!(i.pulse(10.1), Pulse::Full);
        // Left alone it stands still for good.
        assert_eq!(i.pulse(1e6), Pulse::Rest(f64::INFINITY));
        assert!(i.deal(11.0) && !i.deal(12.0) && !i.deal(13.0));
        assert_eq!((i.pulse(11.5), i.pulse(11.9)), (Pulse::Full, Pulse::Rest(f64::INFINITY)));
        assert!(i.deal(14.0));
        i.stop();
        assert_eq!(i.pulse(14.1), Pulse::Rest(f64::INFINITY));
    }

    #[test]
    fn it_can_be_drawn_with_any_number_of_novels() {
        let mut art = Art::default();
        for n in 0..20 {
            let mut i = Idle::default();
            i.set((0..n).map(|x| x.to_string()).collect());
            i.show(0.0);
            for x in i.novels() {
                art.cover(x, 26, || (None, [BLUE, GOLD]));
            }
            for (k, w) in [1u32, 90, 300, 1500].into_iter().enumerate() {
                i.deal(10.0 * (k + 1) as f64);
                for ms in 0..10 {
                    let mut px = vec![0; (w * 46 * 4) as usize];
                    i.draw(&mut Pen::new(&mut px, w, 46, 1.0, &mut art).unwrap(), w as f32, i.at + ms as f64 * 0.1);
                }
            }
        }
    }
}
