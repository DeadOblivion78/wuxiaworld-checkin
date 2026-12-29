//! Draws moving things in step with the screen, at whatever rate it runs.
//!
//! Slint times its frames with a timer of whole milliseconds that knows
//! nothing of when the screen refreshes, so frames come a little too early or
//! too late and some are never seen. While something moves, `Pace` holds each
//! drawing back until the monitor the window is on starts a new refresh. A
//! thread waits for that, so the window stays free, and it sleeps otherwise.

use slint::winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

/// A refresh that takes longer than this to come isn't coming.
const LOST: Duration = Duration::from_millis(100);
/// Nothing moves any more this long after the last step.
const STILL: Duration = Duration::from_millis(100);
/// How often to look again which monitor it is and how fast, while moving.
const LOOK: Duration = Duration::from_millis(500);

/// The last refresh came from the monitor itself, for the scroll benchmark.
pub static BY_SCREEN: AtomicBool = AtomicBool::new(false);

/// The monitor to keep up with.
#[derive(Clone, Debug, Default, PartialEq)]
struct Screen {
    name: String,
    /// Refreshes in 1000 seconds.
    millihertz: u32,
}

impl Screen {
    fn period(&self) -> Duration {
        Duration::from_secs_f64(1000.0 / self.millihertz.max(1000) as f64)
    }
}

thread_local! {
    /// The windows' paces, for what other threads and later events tell them.
    static ALL: RefCell<Vec<(usize, Weak<Pace>)>> = const { RefCell::new(Vec::new()) };
}

/// Does something with a window's pace on the windows' thread, after the
/// event being handled now.
fn later(id: usize, f: impl FnOnce(&Pace) + Send + 'static) -> bool {
    slint::invoke_from_event_loop(move || {
        let pace = ALL.with_borrow(|all| all.iter().find(|p| p.0 == id).and_then(|p| p.1.upgrade()));
        if let Some(pace) = pace {
            f(&pace);
        }
    })
    .is_ok()
}

pub struct Pace {
    id: usize,
    win: slint::Weak<crate::AppWindow>,
    ask: Sender<Screen>,
    /// When the next refresh was asked for, until it has come.
    asked: Cell<Option<Instant>>,
    /// The refresh has come: the next drawing may go ahead.
    due: Cell<bool>,
    /// The last refresh something moved in.
    moved: Cell<Option<Instant>>,
    screen: RefCell<Screen>,
    looked: Cell<Option<Instant>>,
    /// For tests: a rate to run at, whatever the monitor's.
    fixed: Option<u32>,
}

impl Pace {
    pub fn new(win: &crate::AppWindow) -> Rc<Self> {
        static IDS: AtomicUsize = AtomicUsize::new(0);
        let id = IDS.fetch_add(1, Ordering::Relaxed);
        let (ask, asks) = channel::<Screen>();
        // Ends when the window's gone, and `ask` with it.
        let _ = std::thread::Builder::new().name("pace".into()).spawn(move || {
            let mut clock = Clock::default();
            while let Ok(screen) = asks.recv() {
                clock.wait(&screen);
                if !later(id, Pace::refresh) {
                    return;
                }
            }
        });
        let pace = Rc::new(Pace {
            id,
            win: win.as_weak(),
            ask,
            asked: Cell::default(),
            due: Cell::default(),
            moved: Cell::default(),
            screen: RefCell::default(),
            looked: Cell::default(),
            fixed: std::env::var("WW_UI_HZ").ok().and_then(|v| v.parse().ok()),
        });
        ALL.with_borrow_mut(|all| {
            all.retain(|p| p.1.strong_count() > 0);
            all.push((id, Rc::downgrade(&pace)));
        });
        pace
    }

    /// Goes first for every event of the window. `PreventDefault` puts a
    /// drawing off until the refresh.
    pub fn event(&self, e: &WindowEvent) -> EventResult {
        if let WindowEvent::MouseWheel { delta, .. } = e {
            crate::wheel::turned(delta);
            if cfg!(target_os = "macos") {
                self.moved.set(Some(Instant::now()));
            }
        }
        // On a Mac, Slint already goes by the screen's own clock.
        if cfg!(target_os = "macos") || !matches!(e, WindowEvent::RedrawRequested) {
            return EventResult::Propagate;
        }
        let moving = self.steps();
        let lost = self.asked.get().is_some_and(|t| t.elapsed() > LOST);
        // What isn't a step of a movement is drawn at once.
        if self.due.replace(false) || lost || !moving {
            later(self.id, Pace::drawn);
            return EventResult::Propagate;
        }
        self.next();
        EventResult::PreventDefault
    }

    /// The window was just drawn: on to the next step, if there is one.
    fn drawn(&self) {
        if self.steps() {
            self.next();
        }
    }

    /// Something is moving on its own. Slint may already have forgotten what
    /// goes by its clock alone, as the header's and the grid's drawings do,
    /// and would go on at 60 a second.
    fn steps(&self) -> bool {
        self.win.upgrade().is_some_and(|w| {
            let s = w.global::<crate::S>();
            w.window().has_active_animations() || w.window().is_visible() && (s.get_show_live() || s.get_unlock_live())
        })
    }

    /// Something is moving, so nothing slow should be done now.
    pub fn moving(&self) -> bool {
        // On a Mac nothing here follows the refreshes, so it asks.
        self.moved.get().is_some_and(|t| t.elapsed() < STILL) || cfg!(target_os = "macos") && self.steps()
    }

    /// Asks for the next refresh, once.
    fn next(&self) {
        if self.asked.get().is_none() {
            self.look();
            self.asked.set(Some(Instant::now()));
            let _ = self.ask.send(self.screen.borrow().clone());
        }
    }

    /// The screen started a refresh.
    fn refresh(&self) {
        self.asked.set(None);
        self.moved.set(Some(Instant::now()));
        self.due.set(true);
        if let Some(w) = self.win.upgrade() {
            w.window().with_winit_window(|w| w.request_redraw());
        }
    }

    /// Which monitor the window is on, and its rate, which can both change.
    fn look(&self) {
        if self.looked.get().is_some_and(|t| t.elapsed() < LOOK) {
            return;
        }
        self.looked.set(Some(Instant::now()));
        let monitor = self.win.upgrade().and_then(|w| w.window().with_winit_window(|w| w.current_monitor())).flatten();
        let rate = monitor.as_ref().and_then(|m| m.refresh_rate_millihertz());
        *self.screen.borrow_mut() = match self.fixed {
            Some(hz) => Screen { name: String::new(), millihertz: hz * 1000 },
            None => Screen { name: monitor.and_then(|m| m.name()).unwrap_or_default(), millihertz: rate.filter(|r| *r > 0).unwrap_or(60_000) },
        };
    }
}

/// Waits for refreshes, on the thread.
#[derive(Default)]
struct Clock {
    /// When the last one was.
    last: Option<Instant>,
    trust: Trust,
    #[cfg(windows)]
    monitor: Option<(String, vblank::Monitor)>,
}

impl Clock {
    fn wait(&mut self, screen: &Screen) {
        let period = screen.period();
        let begun = Instant::now();
        if let Some(missed) = self.last.and_then(|t| missed(begun.saturating_duration_since(t), period)) {
            // The last frame took longer than a refresh. Waiting for the next
            // one would halve the rate, so this one starts now.
            self.last = self.last.map(|t| t + period * missed);
            return;
        }
        let by_screen = self.trust.ask(screen) && self.signal(screen);
        BY_SCREEN.store(by_screen, Ordering::Relaxed);
        if by_screen {
            self.trust.took(begun.elapsed(), period);
            if let Some(gap) = self.last.map(|t| t.elapsed()).filter(|g| *g < period / 2) {
                // A driver that answers at once must not make this a busy loop.
                std::thread::sleep(period - gap);
            }
            self.last = Some(Instant::now());
        } else {
            // No good signal from this screen: keep its rate by the clock.
            let next = begun + until_next(self.last.map(|t| begun.saturating_duration_since(t)), period);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            // Not when it woke up: that would add every delay to the next frame.
            self.last = Some(next);
        }
    }

    /// Waits for the monitor itself. False if it can't.
    #[cfg(windows)]
    fn signal(&mut self, screen: &Screen) -> bool {
        if screen.name.is_empty() {
            return false;
        }
        if self.monitor.as_ref().is_none_or(|m| m.0 != screen.name) {
            self.monitor = vblank::Monitor::open(&screen.name).map(|m| (screen.name.clone(), m));
        }
        let ok = self.monitor.as_ref().is_some_and(|m| m.1.wait());
        if !ok {
            // Asleep or gone: open it again next time.
            self.monitor = None;
        }
        ok
    }

    #[cfg(not(windows))]
    fn signal(&mut self, _: &Screen) -> bool {
        false
    }
}

/// Whether a monitor's signal comes at the rate it says. A virtual one's, and
/// one in a power saving mode, can skip refreshes.
#[derive(Default)]
struct Trust {
    screen: Screen,
    /// Goes up for a skipped refresh, and slowly down for good ones, so the
    /// odd one on a busy computer doesn't count.
    skipped: u32,
}

impl Trust {
    const ENOUGH: u32 = 24;

    fn ask(&mut self, screen: &Screen) -> bool {
        if self.screen != *screen {
            *self = Trust { screen: screen.clone(), skipped: 0 };
        }
        self.skipped < Self::ENOUGH
    }

    /// No refresh is ever further away than one period.
    fn took(&mut self, wait: Duration, period: Duration) {
        self.skipped = if wait > period.mul_f32(1.3) { self.skipped + 8 } else { self.skipped.saturating_sub(1) };
    }
}

/// How long to the next refresh of a steady clock, `since` the last one.
fn until_next(since: Option<Duration>, period: Duration) -> Duration {
    since.map_or(Duration::ZERO, |s| period.saturating_sub(s))
}

/// How many refreshes went by while a frame was drawn, if any did. After a
/// longer time nothing was moving, and there's nothing to catch up with.
fn missed(since: Duration, period: Duration) -> Option<u32> {
    let n = (since.as_nanos() / period.as_nanos()) as u32;
    (1..8).contains(&n).then_some(n)
}

/// The monitor's own signal. This is the graphics kernel's, so it needs no
/// Direct3D device, which would cost memory and draw in overlay tools.
#[cfg(windows)]
mod vblank {
    #[repr(C)]
    struct Open {
        name: [u16; 32],
        adapter: u32,
        luid: [u32; 2],
        source: u32,
    }

    #[repr(C)]
    struct Wait {
        adapter: u32,
        device: u32,
        source: u32,
    }

    #[link(name = "gdi32", kind = "raw-dylib")]
    extern "system" {
        fn D3DKMTOpenAdapterFromGdiDisplayName(open: *mut Open) -> i32;
        fn D3DKMTWaitForVerticalBlankEvent(wait: *const Wait) -> i32;
        fn D3DKMTCloseAdapter(adapter: *const u32) -> i32;
    }

    pub struct Monitor(Wait);

    impl Monitor {
        /// `name` is like `\\\\.\\DISPLAY1`.
        pub fn open(name: &str) -> Option<Self> {
            let mut open = Open { name: [0; 32], adapter: 0, luid: [0; 2], source: 0 };
            // The last one stays 0, which ends the name.
            for (to, c) in open.name[..31].iter_mut().zip(name.encode_utf16()) {
                *to = c;
            }
            // SAFETY: the struct is laid out as Windows wants it and outlives the call.
            let ok = unsafe { D3DKMTOpenAdapterFromGdiDisplayName(&mut open) } >= 0;
            ok.then_some(Monitor(Wait { adapter: open.adapter, device: 0, source: open.source }))
        }

        /// Until the next refresh starts. False if the monitor doesn't say.
        pub fn wait(&self) -> bool {
            // SAFETY: the adapter is open for as long as `self` lives.
            unsafe { D3DKMTWaitForVerticalBlankEvent(&self.0) == 0 }
        }
    }

    impl Drop for Monitor {
        fn drop(&mut self) {
            // SAFETY: opened in `open` and not used after this.
            unsafe { D3DKMTCloseAdapter(&self.0.adapter) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_is_the_screens_own() {
        let at = |millihertz| Screen { name: String::new(), millihertz }.period().as_micros();
        // 144 and 59.94 Hz aren't whole milliseconds.
        assert_eq!([at(60_000), at(59_940), at(144_000), at(200_000), at(360_000)], [16_666, 16_683, 6_944, 5_000, 2_777]);
    }

    #[test]
    fn a_signal_that_skips_refreshes_is_dropped() {
        let (screen, period) = (Screen { name: "a".into(), millihertz: 200_000 }, Duration::from_millis(5));
        let mut trust = Trust::default();
        // One in 20 late is a busy computer.
        for i in 0..1000 {
            assert!(trust.ask(&screen));
            trust.took(period * if i % 20 == 0 { 2 } else { 1 }, period);
        }
        // One in four isn't a refresh signal.
        for i in 0..40 {
            trust.took(period * if i % 4 == 0 { 2 } else { 1 }, period);
        }
        assert!(!trust.ask(&screen));
        // Another monitor gets its own chance.
        assert!(trust.ask(&Screen { name: "b".into(), millihertz: 200_000 }));
    }

    #[test]
    fn a_late_frame_goes_at_once() {
        let ms = Duration::from_millis;
        assert_eq!(until_next(None, ms(5)), ms(0));
        assert_eq!(until_next(Some(ms(2)), ms(5)), ms(3));
        assert_eq!(missed(ms(4), ms(5)), None);
        assert_eq!(missed(ms(6), ms(5)), Some(1));
        assert_eq!(missed(ms(12), ms(5)), Some(2));
        // Nothing moved for a while.
        assert_eq!(missed(ms(400), ms(5)), None);
    }

    #[test]
    fn slow_frames_dont_halve_the_rate() {
        // Frames of 6 ms at 200 Hz: nearly one every 6 ms, not every 10.
        let screen = Screen { name: String::new(), millihertz: 200_000 };
        let (mut clock, begun) = (Clock::default(), Instant::now());
        for _ in 0..30 {
            clock.wait(&screen);
            std::thread::sleep(Duration::from_millis(6));
        }
        let each = begun.elapsed() / 30;
        assert!(each < Duration::from_millis(9), "{each:?}");
    }
}
