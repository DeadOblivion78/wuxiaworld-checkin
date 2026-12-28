//! One window (the main window or popup, or the tray's right-click menu): what
//! it holds between updates, and what each click asks the app to do.

use crate::model::{ChapterMap, Settings, Snapshot, Story};
use crate::view::{View, SORTS};
use crate::pace::Pace;
use crate::paint::{Art, Pen, GOLD};
use crate::idle::Idle;
use crate::present::{Mark, Spot};
use crate::show::{self, Pulse, Show};
use crate::unlock::{self, Now, Unlocks};
use crate::{backdrop, covers, fmt, plan, present, view, wheel, AppWindow, A, S};
use serde_json::{json, Value};
use slint::{ComponentHandle, Global, Image, Model, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// Called with the app's answer to a command.
pub type Then = Box<dyn FnOnce(Result<Value, String>)>;

/// The app on the other end: commands go out, answers come back.
pub trait App {
    fn call(&self, cmd: &str, args: Value, then: Then);
    /// Something that needs no answer, such as "the user saw this window".
    fn tell(&self, event: &str, args: Value);
}

struct Grid {
    slug: String,
    map: ChapterMap,
    newest: bool,
    open: Vec<String>,
    /// What the lines were last drawn from.
    drawn: String,
    squares: RefCell<HashMap<usize, (String, (Image, f32, f32))>>,
    /// The chapters chosen for unlocking.
    pick: Option<Pick>,
    marks: HashMap<String, Mark>,
}

/// The chapter clicked, and how many locked ones from there on.
#[derive(Clone)]
struct Pick {
    from: String,
    n: usize,
    max: usize,
    list: Vec<String>,
}

/// The unlocking with keys in this window.
#[derive(Default)]
struct Bench {
    run: RefCell<Unlocks>,
    /// Where the lines of the list are, and the chapters worked on in them.
    lines: RefCell<Vec<Option<f32>>>,
    spots: RefCell<HashMap<String, Spot>>,
    /// The chapters drawn on their own, and the moment of the frame.
    moment: Cell<(i64, f64)>,
    art: RefCell<Art>,
    next: Timer,
    /// Stop was clicked.
    stopping: Cell<bool>,
    /// Why the app wouldn't start.
    refused: RefCell<String>,
    /// How many are open, and what else the lines were drawn with.
    drawn: RefCell<(usize, String)>,
    /// The tiles' pictures were made for this width and scale.
    faces: Cell<(f32, f32)>,
    /// Where the list has to go so that the chapter worked on is in view.
    goal: Cell<Option<f32>>,
}

/// The window's background: the page's own, and with the grid open a picture
/// of the page with the grid's panel on it.
#[derive(Default)]
struct Backdrop {
    /// What the page's was made for, in physical pixels.
    made_for: ((u32, u32), Option<backdrop::Card>),
    page: Image,
    floating: Option<(backdrop::Card, SharedPixelBuffer<Rgb8Pixel>)>,
}

#[derive(Default)]
struct Data {
    snap: Option<Rc<Snapshot>>,
    /// The app's clock minus ours.
    skew: i64,
    view: View,
    shown: Vec<String>,
    /// Novels with a free chapter ready when the list was drawn.
    ready: usize,
    open_runs: Vec<i64>,
    log_key: String,
    grid: Option<Grid>,
    covers: HashMap<String, (String, Image)>,
    /// Covers asked for: key to file.
    asked: HashMap<String, String>,
    sort_loaded: bool,
}

pub struct Ui {
    pub win: AppWindow,
    app: Rc<dyn App>,
    covers_dir: PathBuf,
    menu: bool,
    data: RefCell<Data>,
    stories: Rc<VecModel<crate::Story>>,
    ticks: Rc<VecModel<crate::Ticks>>,
    flash: RefCell<Option<(String, &'static str)>>,
    flash_timer: Timer,
    /// Until "Synced" goes from the Sync now button again.
    synced: Timer,
    second: Timer,
    pub pace: Rc<Pace>,
    importing: Cell<bool>,
    backdrop: RefCell<Backdrop>,
    /// When the picture of the page behind the grid was taken, and whether
    /// the page has changed since.
    posed: Cell<Option<Instant>>,
    stale: Cell<bool>,
    stage: Stage,
    bench: Bench,
    me: Weak<Ui>,
}

/// The header's animation in this window.
#[derive(Default)]
struct Stage {
    show: RefCell<Show>,
    /// What's there when no scan or run is.
    idle: RefCell<Idle>,
    /// The user is in this window. Only then a card is dealt.
    focus: Cell<bool>,
    art: RefCell<Art>,
    /// When to look at it again.
    next: Timer,
    /// It can be seen.
    live: Cell<bool>,
    /// Every part of a frame is of the same moment: Slint's, and ours.
    moment: Cell<(i64, f64)>,
    /// An update not drawn yet, since when.
    late: Cell<Option<Instant>>,
    /// The missions and keys are as in the animation, not as the app says.
    follow: Cell<bool>,
    /// The user's last click, whose answer never waits.
    touched: Cell<Option<Instant>>,
}

/// Seconds, for the animation.
pub fn clock() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    // Far from 0, so that something may have been before the start.
    1e5 + START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Puts `new` in the model, touching only the rows that changed, so the rest
/// isn't drawn again.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, new: Vec<T>) {
    let old = model.row_count();
    for (i, v) in new.iter().take(old).enumerate() {
        if model.row_data(i).as_ref() != Some(v) {
            model.set_row_data(i, v.clone());
        }
    }
    if new.len() > old {
        model.extend(new.into_iter().skip(old));
    } else {
        for i in (new.len()..old).rev() {
            model.remove(i);
        }
    }
}

/// Replaces a list only when it changed.
fn set_list<T: Clone + PartialEq + 'static>(old: ModelRc<T>, new: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if old.row_count() != new.len() || !old.iter().eq(new.iter().cloned()) {
        set(ModelRc::new(VecModel::from(new)));
    }
}

/// Puts the grid's lines in place, changing only what's different, so that
/// chapters that turn gold or green do it where they are. `set` gets a new
/// model if the lines are others.
fn set_lines(old: ModelRc<crate::GridLine>, mut new: Vec<crate::GridLine>, set: impl FnOnce(ModelRc<crate::GridLine>)) {
    let same = old.row_count() == new.len() && old.iter().zip(&new).all(|(a, b)| (&a.kind, a.group, a.tiles.row_count()) == (&b.kind, b.group, b.tiles.row_count()));
    let Some(m) = old.as_any().downcast_ref::<VecModel<crate::GridLine>>().filter(|_| same && !new.is_empty()) else {
        return set(ModelRc::new(VecModel::from(new)));
    };
    for (a, b) in old.iter().zip(&mut new) {
        if let Some(t) = a.tiles.as_any().downcast_ref::<VecModel<crate::Tile>>() {
            sync(t, b.tiles.iter().collect());
            b.tiles = a.tiles.clone();
        }
    }
    sync(m, new);
}

fn local_now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn s(v: impl AsRef<str>) -> SharedString {
    v.as_ref().into()
}

impl Ui {
    pub fn new(app: Rc<dyn App>, covers_dir: PathBuf, menu: bool, font: &str) -> Result<Rc<Self>, slint::PlatformError> {
        // The backdrop covers every window, so nothing needs clearing under it.
        i_slint_renderer_software::WINDOWS_ARE_COVERED.store(true, std::sync::atomic::Ordering::Relaxed);
        let win = AppWindow::new()?;
        let ui = Rc::new_cyclic(|me| Ui {
            pace: Pace::new(&win),
            win,
            app,
            covers_dir,
            menu,
            data: Default::default(),
            stories: Default::default(),
            ticks: Default::default(),
            flash: Default::default(),
            flash_timer: Timer::default(),
            synced: Timer::default(),
            second: Timer::default(),
            importing: Cell::new(false),
            backdrop: Default::default(),
            posed: Default::default(),
            stale: Default::default(),
            stage: Default::default(),
            bench: Default::default(),
            me: me.clone(),
        });
        let g = ui.win.global::<S>();
        g.set_font(font.into());
        g.set_menu(menu);
        g.set_stories(ui.stories.clone().into());
        g.set_ticks(ui.ticks.clone().into());
        let sorts: Vec<_> = SORTS.iter().map(|x| crate::Choice { key: x.key.into(), label: x.label.into(), header: false }).collect();
        g.set_sorts(ModelRc::new(VecModel::from(sorts)));
        let a = ui.win.global::<A>();
        let me = Rc::downgrade(&ui);
        a.on_act(move |name, arg| if let Some(ui) = me.upgrade() {
            // Starting a scan or run isn't: that's when the animation begins.
            if !matches!(name.as_str(), "run" | "refresh" | "full-scan" | "deep-scan" | "size" | "wide" | "grid-width") {
                ui.stage.touched.set(Some(Instant::now()));
            }
            ui.act(&name, &arg)
        });
        let me = Rc::downgrade(&ui);
        a.on_flag(move |name, arg, on| if let Some(ui) = me.upgrade() {
            ui.stage.touched.set(Some(Instant::now()));
            ui.flag(&name, &arg, on)
        });
        let me = Rc::downgrade(&ui);
        a.on_text(move |name, arg, text| if let Some(ui) = me.upgrade() {
            ui.stage.touched.set(Some(Instant::now()));
            ui.text(&name, &arg, &text)
        });
        let me = Rc::downgrade(&ui);
        a.on_square_tip(move |g, x, y| me.upgrade().map(|ui| ui.square_tip(g, x, y)).unwrap_or_default());
        let me = Rc::downgrade(&ui);
        a.on_frame(move |beat, width| me.upgrade().map(|ui| ui.frame(beat, width)).unwrap_or_default());
        let me = Rc::downgrade(&ui);
        a.on_word(move |beat, width, i| me.upgrade().map(|ui| ui.word(beat, width, i)).unwrap_or_default());
        let me = Rc::downgrade(&ui);
        a.on_fly(move |beat, width, i, to| me.upgrade().map(|ui| ui.fly(beat, width, i, to)).unwrap_or_default());
        let me = Rc::downgrade(&ui);
        a.on_cut(move |beat, goal| me.upgrade().map(|ui| ui.cut(beat, goal)).unwrap_or_default());
        let me = Rc::downgrade(&ui);
        a.on_cut_art(move |beat, goal, w, h| me.upgrade().map(|ui| ui.cut_art(beat, goal, w, h)).unwrap_or_default());
        let me = Rc::downgrade(&ui);
        a.on_line_at(move |i, y| if let Some(ui) = me.upgrade() { ui.line_at(i, y) });
        let me = Rc::downgrade(&ui);
        a.on_lift(move |beat, i| me.upgrade().map(|ui| ui.lift(beat, i)).unwrap_or_default());
        let me = Rc::downgrade(&ui);
        a.on_lift_art(move |beat, i, w, h, name, sub| me.upgrade().map(|ui| ui.lift_art(beat, i, (w, h), (name, sub))).unwrap_or_default());
        a.on_wheel_glides(|| wheel::mouse().glide);
        a.on_wheel_distance(|delta, view| wheel::distance(delta, view, wheel::mouse()));
        let me = Rc::downgrade(&ui);
        ui.win.on_find(move || me.upgrade().is_some_and(|ui| ui.find()));
        let me = Rc::downgrade(&ui);
        ui.win.on_escape(move || if let Some(ui) = me.upgrade() { ui.escape() });
        Ok(ui)
    }

    fn g(&self) -> S<'_> {
        S::get(&self.win)
    }

    fn snap(&self) -> Option<Rc<Snapshot>> {
        self.data.borrow().snap.clone()
    }

    fn now(&self) -> i64 {
        local_now() + self.data.borrow().skew
    }

    /// Makes the background again when the window's size, or the place of the
    /// novel list in it, has changed. At its exact size, drawing it is only
    /// copying.
    pub fn fit(&self) {
        if self.g().get_posing() {
            // Asked by something made for the picture being taken: after that.
            let me = self.me.clone();
            return Timer::single_shot(Duration::ZERO, move || if let Some(ui) = me.upgrade() { ui.fit() });
        }
        let (size, scale) = (self.win.window().size(), self.win.window().scale_factor());
        let size = (size.width, size.height);
        let card = if self.win.get_wide() {
            let b = self.g().get_list_box();
            let px = |v: f32| (v * scale).round();
            Some(backdrop::Card::list(px(b.x), px(b.y), px(b.x + b.width) - px(b.x), px(b.y + b.height) - px(b.y), scale))
        } else {
            None
        };
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let mut b = self.backdrop.borrow_mut();
        let new = b.made_for != (size, card);
        if new {
            b.made_for = (size, card);
            b.page = backdrop::image(size.0, size.1, card);
        }
        let open = self.g().get_grid_open();
        if !open && (b.floating.take().is_some() || new) {
            self.g().set_backdrop(b.page.clone());
        }
        drop(b);
        if open && new {
            self.pose();
        }
    }

    /// Keeps the picture behind the grid up to date, now and then: it takes
    /// much longer than a frame, so never while something moves.
    fn keep_posed(&self) {
        let Some(age) = self.posed.get().filter(|_| self.g().get_grid_open()).map(|t| t.elapsed()) else { return };
        if age > Duration::from_secs(if self.stale.get() { 5 } else { 60 }) {
            self.pose();
        }
    }

    /// Takes a new picture of the page behind the chapter grid. The page
    /// itself isn't drawn there: the grid scrolls as if nothing were behind it.
    fn pose(&self) {
        let (g, win) = (self.g(), self.win.window());
        self.posed.set(Some(Instant::now()));
        self.stale.set(false);
        g.set_backdrop(self.backdrop.borrow().page.clone());
        g.set_posing(true);
        let page = win.take_snapshot();
        g.set_posing(false);
        let mut b = self.backdrop.borrow_mut();
        // Without a picture, the panel is on the plain background.
        let Some(page) = page.ok().or_else(|| b.page.to_rgba8()) else { return };
        let card = backdrop::Card::grid(page.width() as f32, page.height() as f32, win.scale_factor());
        let last = b.floating.take().filter(|f| f.0 == card).map(|f| f.1);
        let px = backdrop::floating(&page, &card, last);
        g.set_backdrop(Image::from_rgb8(px.clone()));
        b.floating = Some((card, px));
    }

    /// Countdowns run only while the window can be seen.
    pub fn set_live(&self, live: bool) {
        self.stage.live.set(live);
        self.look();
        self.tend();
        if !live {
            return self.second.stop();
        }
        self.tick();
        self.each_second();
    }

    /// The user came to this window or left it. Whatever moved between runs
    /// stands still at once when they leave.
    pub fn set_focus(&self, on: bool) {
        self.stage.focus.set(on);
        if !on && self.g().get_show_idle() {
            self.stage.idle.borrow_mut().stop();
            self.look();
        }
    }

    /// The deck's next card, if it's time and somebody is there to see it.
    pub fn deal(&self) {
        let (g, st) = (self.g(), &self.stage);
        let can = g.get_show_idle() && st.focus.get() && st.live.get() && !g.get_grid_open() && !g.get_running();
        if can && st.idle.borrow_mut().deal(clock()) {
            self.look();
        }
    }

    /// The covers for the deck: the novels in use, those with a picture if
    /// there are enough. None where the deck has no room.
    fn deck(&self) -> Vec<String> {
        let d = self.data.borrow();
        let width = self.win.window().size().width as f32 / self.win.window().scale_factor();
        let Some(snap) = d.snap.as_ref().filter(|s| width >= 1150.0 && s.status.logged_in == Some(true)) else { return vec![] };
        let all: Vec<&str> = snap.stories.iter().filter(|s| s.enabled).map(|s| s.slug.as_str()).collect();
        let nice: Vec<&str> = all.iter().copied().filter(|s| d.covers.contains_key(*s)).collect();
        (if nice.len() >= 3 { nice } else { all }).into_iter().map(String::from).collect()
    }

    /// Keeps the countdowns going. They change the text in every row, which
    /// takes longer than a frame, so they wait until nothing moves.
    fn each_second(&self) {
        let (me, wait) = (self.me.clone(), if self.pace.moving() { 100 } else { 1000 - self.now().rem_euclid(1000) });
        self.second.start(TimerMode::SingleShot, Duration::from_millis(wait as u64), move || {
            let Some(ui) = me.upgrade() else { return };
            if !ui.pace.moving() {
                ui.tick();
                ui.keep_posed();
                ui.deal();
            }
            ui.each_second();
        });
    }


    pub fn apply(&self, snap: Rc<Snapshot>) {
        {
            let mut d = self.data.borrow_mut();
            d.skew = snap.now - local_now();
            if !d.sort_loaded {
                d.sort_loaded = true;
                // The sort is remembered; the search and filter start clear, so
                // no novel is missing for a reason set days ago.
                let v = &snap.raw_settings["storySort"];
                if let Some(x) = SORTS.iter().find(|x| v["sort"] == x.key) {
                    d.view.sort = x.key.into();
                    d.view.dir = if v["dir"] == -1 { -1 } else { 1 };
                }
            }
            d.snap = Some(snap);
        }
        // Drawing all of it takes longer than a frame. While the header's
        // animation flies, only what belongs to it is, and the rest soon.
        let asked = self.stage.touched.get().is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        if (self.g().get_show_live() || self.g().get_unlock_live()) && !asked {
            if self.stage.late.get().is_none() {
                self.stage.late.set(Some(Instant::now()));
            }
            if let Some(snap) = self.snap() {
                self.g().set_running(snap.status.running);
                self.g().set_phase(present::phase(&snap, self.now()).into());
            }
            return;
        }
        self.render();
    }

    // --------------------------------------------- the header's animation --

    /// Goes on with the animation as it is now.
    pub fn play(&self, show: Show) {
        *self.stage.show.borrow_mut() = show;
        self.look();
    }

    /// How the animation has to be drawn from now on, and when to ask again.
    fn look(&self) {
        let (g, st, now) = (self.g(), &self.stage, clock());
        // Not where it can't be seen, nor for who switched animations off.
        let can = st.live.get() && !self.menu && self.win.get_wide() && wheel::motion();
        let mut pulse = if can { st.show.borrow().pulse(now) } else { Pulse::Gone };
        let over = pulse == Pulse::Gone;
        if st.show.borrow().on() && st.show.borrow().pulse(now) == Pulse::Gone {
            *st.show.borrow_mut() = Show::default();
        }
        let idle = over && can && !st.idle.borrow().novels().is_empty();
        if idle {
            let mut i = st.idle.borrow_mut();
            if !g.get_show_idle() {
                i.show(now);
                if !st.focus.get() {
                    i.stop();
                }
            }
            pulse = i.pulse(now);
        }
        g.set_show_idle(idle);
        if pulse != Pulse::Gone && !g.get_show() {
            let n = (32.0 * self.win.window().scale_factor()).round().max(1.0) as u32;
            let mut px = SharedPixelBuffer::<Rgba8Pixel>::new(n, n);
            if let Some(mut p) = Pen::new(px.make_mut_bytes(), n, n, n as f32 / 32.0, &mut st.art.borrow_mut()) {
                p.glow(GOLD, 16.0, 16.0, 16.0, 16.0, 0.8);
                p.key(14.5, 16.0, 0.8, GOLD, 1.0);
            }
            g.set_show_key(Image::from_rgba8_premultiplied(px));
        }
        g.set_show(pulse != Pulse::Gone);
        g.set_show_live(pulse == Pulse::Full);
        g.set_show_paid(can && st.show.borrow().paid(now));
        g.set_show_beat(g.get_show_beat().wrapping_add(1));
        if self.stage.follow.get() || (can && st.show.borrow().tally(now).is_some()) {
            self.render_today();
        }
        if st.late.get().is_some_and(|t| pulse != Pulse::Full || t.elapsed() > Duration::from_secs(3)) {
            self.render();
        }
        let wait = match pulse {
            Pulse::Gone => {
                if !st.show.borrow().on() {
                    *st.art.borrow_mut() = Art::default();
                }
                return st.next.stop();
            }
            Pulse::Full => 0.05,
            Pulse::Slow => 0.033,
            Pulse::Rest(s) if s.is_infinite() => return st.next.stop(),
            Pulse::Rest(s) => s.max(0.01),
        };
        let me = self.me.clone();
        st.next.start(TimerMode::SingleShot, Duration::from_secs_f64(wait), move || if let Some(ui) = me.upgrade() { ui.look() });
    }

    /// The moment the frame being drawn shows.
    fn moment(&self, beat: i64) -> f64 {
        let (last, at) = self.stage.moment.get();
        if last == beat && at > 0.0 {
            return at;
        }
        let now = clock();
        self.stage.moment.set((beat, now));
        now
    }

    fn frame(&self, beat: i64, width: f32) -> Image {
        eprintln!("T {:.3} frame {width}", clock());
        let scale = self.win.window().scale_factor();
        let (w, h) = ((width * scale).round() as u32, (show::H * scale).round() as u32);
        if w == 0 || h == 0 {
            return Image::default();
        }
        let (at, show, mut art, d) = (self.moment(beat), self.stage.show.borrow(), self.stage.art.borrow_mut(), self.data.borrow());
        let idle = self.stage.idle.borrow();
        let deck = self.g().get_show_idle();
        let slugs = if deck { idle.novels().iter().map(String::as_str).collect() } else { show.slugs() };
        for slug in slugs {
            art.cover(slug, (28.0 * scale).round() as u32, || {
                let img = d.covers.get(slug).and_then(|c| c.1.to_rgba8());
                let (a, b) = present::cover_colors(slug);
                let rgb = |c: slint::Color| [c.red(), c.green(), c.blue()];
                (img.and_then(|i| image::RgbaImage::from_raw(i.width(), i.height(), i.as_bytes().to_vec())), [rgb(a), rgb(b)])
            });
        }
        let mut px = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        if let Some(mut pen) = Pen::new(px.make_mut_bytes(), w, h, scale, &mut art) {
            if deck { idle.draw(&mut pen, width, at) } else { show.draw(&mut pen, width, at) }
        }
        Image::from_rgba8_premultiplied(px)
    }

    fn word(&self, beat: i64, width: f32, i: i32) -> crate::Word {
        let (at, d) = (self.moment(beat), self.data.borrow());
        let name = |slug: &str| {
            let x = d.snap.as_ref().and_then(|s| s.stories.iter().find(|x| x.slug == slug));
            x.map_or_else(|| slug.to_string(), |x| x.name().to_string())
        };
        let words = self.stage.show.borrow().words(width, at, &name);
        let Some(w) = words.get(i as usize).filter(|w| w.a > 0.0) else { return Default::default() };
        let [r, g, b] = w.color;
        crate::Word {
            text: s(&w.text),
            x: w.x,
            y: w.y,
            w: w.w,
            h: w.h,
            ty: w.ty,
            th: w.th,
            size: w.size,
            weight: w.weight,
            tint: slint::Color::from_argb_u8((w.a.min(1.0) * 255.0) as u8, r, g, b),
        }
    }

    fn fly(&self, beat: i64, width: f32, i: i32, to: f32) -> crate::Fly {
        let keys = self.stage.show.borrow().keys(width, self.moment(beat));
        let Some(&(p, from)) = keys.get(i as usize) else { return Default::default() };
        crate::Fly { on: true, x: crate::paint::mix(from, to, crate::paint::io(p)), y: -crate::paint::bump(p) * 13.0 }
    }

    fn cut(&self, beat: i64, goal: i32) -> crate::Cut {
        let c = self.stage.show.borrow().cut(goal as usize, self.moment(beat));
        c.map_or(crate::Cut { passed: 1.0, tick: 1.0 }, |c| crate::Cut { passed: c.passed, tick: c.tick })
    }

    fn cut_art(&self, beat: i64, goal: i32, width: f32, height: f32) -> Image {
        let scale = self.win.window().scale_factor();
        let (w, h) = ((width * scale).round() as u32, (height * scale).round() as u32);
        if w == 0 || h == 0 {
            return Image::default();
        }
        let at = self.moment(beat);
        let mut px = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        if let Some(mut pen) = Pen::new(px.make_mut_bytes(), w, h, scale, &mut self.stage.art.borrow_mut()) {
            self.stage.show.borrow().draw_cut(&mut pen, goal as usize, width, height, (15.5, 15.0), at);
        }
        Image::from_rgba8_premultiplied(px)
    }

    // ------------------------------------------------------------- drawing --

    /// The missions and keys. While a run is animated they change together
    /// with its cards, and else as the app says.
    fn render_today(&self) {
        let Some(snap) = self.snap() else { return };
        let (g, st, show, at) = (self.g(), &snap.status, self.stage.show.borrow(), clock());
        let run = g.get_show().then(|| show.tally(at)).flatten();
        self.stage.follow.set(run.is_some());
        let t = present::today(st, run.is_some().then_some((&*show, at)));
        g.set_prog(t.prog as i32);
        g.set_goal(t.goal as i32);
        g.set_prog_share(t.share);
        g.set_prog_fresh(run.as_ref().is_some_and(|r| r.fresh));
        g.set_all_done(t.all_done);
        set_list(g.get_fills(), t.fills, |m| g.set_fills(m));
        set_list(g.get_missions(), t.missions, |m| g.set_missions(m));
        let run = run.as_ref();
        let keys = run.and_then(|r| r.keys).or(st.keys);
        g.set_keys(keys.map(fmt::num).unwrap_or_else(|| "–".into()).into());
        let today = run.and_then(|r| r.today).or(st.keys_today);
        g.set_keys_today(today.map(|n| format!("+{n}")).unwrap_or_else(|| "–".into()).into());
        let week = run.and_then(|r| r.week).or((!st.keys_week.is_empty()).then(|| st.keys_week.iter().sum()));
        g.set_keys_week(week.map(|n| format!("{n} in 7 days")).unwrap_or_default().into());
    }

    /// The small popup has only the search box, so it keeps the reading order.
    fn active_view(&self) -> View {
        let v = self.data.borrow().view.clone();
        if self.win.get_wide() { v } else { View { query: v.query, ..Default::default() } }
    }

    pub fn render(&self) {
        self.stale.set(true);
        self.stage.late.set(None);
        let Some(snap) = self.snap() else { return };
        let (g, st, se, now) = (self.g(), &snap.status, &snap.settings, self.now());
        g.set_who(s(present::who(st)));
        self.render_bench();
        self.render_banner(&snap);

        let done = present::checked_in(st, now);
        g.set_running(st.running);
        g.set_paused(se.paused);
        g.set_checked_in(done);
        let at = st.checkin_at_ms.map(fmt::time);
        g.set_checkin(match (done, &at) {
            (true, Some(t)) => format!("Checked in {t}").into(),
            (true, None) => "Checked in".into(),
            _ => "Check-in pending".into(),
        });
        g.set_checkin_short(if done { at.unwrap_or_else(|| "done".into()) } else { "pending".into() }.into());
        g.set_streak(st.streak.as_deref().filter(|t| !t.is_empty()).map(|t| format!("Streak {t}")).unwrap_or_default().into());

        self.render_today();

        let k = present::streak(st);
        g.set_has_streak(k.is_some());
        if let Some(k) = k {
            g.set_streak_tier(k.tier.into());
            g.set_streak_day(k.day.into());
            g.set_streak_of(k.of.into());
            g.set_streak_share(k.share);
            g.set_streak_sub(k.sub.into());
            set_list(g.get_streak_days(), k.days, |m| g.set_streak_days(m));
        }

        let week = &st.keys_week;
        let max = week.iter().copied().max().unwrap_or(0).max(1) as f32;
        set_list(g.get_spark(), week.iter().map(|&k| (k as f32 / max).max(0.04)).collect(), |m| g.set_spark(m));
        set_list(g.get_spark_tips(), week.iter().map(|k| s(format!("{k} keys"))).collect(), |m| g.set_spark_tips(m));
        let k = present::key_goal(&snap, now);
        g.set_goal_text(k.text.into());
        g.set_goal_tip(k.tip.into());
        g.set_goal_set(k.set);
        g.set_goal_reached(k.reached);
        g.set_goal_share(k.share);
        g.set_goal_value(se.key_goal.map(|n| n.to_string()).unwrap_or_default().into());

        let (ready, coming) = (snap.free_total, present::coming(&snap));
        g.set_free_total(ready as i32);
        g.set_free_line(match ready {
            0 => String::new(),
            n => format!("{} ready{}", fmt::plural(n, "free chapter"), if g.get_all_done() { " · saved until the reset" } else { "" }),
        }.into());
        g.set_free_sub(if coming > 0 { format!("ready · {coming} coming") } else { "ready".into() }.into());
        set_list(g.get_stack(), (0..(ready + coming).min(30)).map(|i| i < ready).collect(), |m| g.set_stack(m));

        g.set_story_count(snap.stories.len() as i32);
        self.render_stories();
        let (text, tip) = present::list_eta(&snap);
        g.set_list_eta(text.into());
        g.set_list_eta_tip(tip.into());
        self.render_settings(&snap);
        self.render_log();
        self.render_grid();
        self.load_covers(&snap);
        self.tick();
        self.keep_deck();
    }

    /// Has the header drawn again when the deck's covers changed.
    fn keep_deck(&self) {
        let deck = self.deck();
        if self.stage.idle.borrow_mut().set(deck) && self.stage.show.borrow().pulse(clock()) == Pulse::Gone {
            let me = self.me.clone();
            self.stage.next.start(TimerMode::SingleShot, Duration::ZERO, move || if let Some(ui) = me.upgrade() { ui.look() });
        }
    }

    fn render_banner(&self, snap: &Snapshot) {
        let g = self.g();
        let b = match &*self.flash.borrow() {
            Some((text, kind)) => present::Banner { text: text.clone(), kind, ..Default::default() },
            None => present::banner(snap),
        };
        g.set_banner(b.text.into());
        g.set_banner_kind(b.kind.into());
        g.set_banner_button(b.button.into());
        g.set_banner_action(b.action.into());
    }

    /// A message in the banner for four seconds.
    fn flash(&self, text: impl Into<String>) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        *self.flash.borrow_mut() = Some((text, "warn"));
        let me = self.me.clone();
        self.flash_timer.start(TimerMode::SingleShot, Duration::from_secs(4), move || {
            let Some(ui) = me.upgrade() else { return };
            *ui.flash.borrow_mut() = None;
            if let Some(snap) = ui.snap() {
                ui.render_banner(&snap);
            }
        });
        if let Some(snap) = self.snap() {
            self.render_banner(&snap);
        }
    }

    fn render_stories(&self) {
        let Some(snap) = self.snap() else { return };
        let (g, now) = (self.g(), self.now());
        if !snap.settings.scan_selected && self.data.borrow().view.filter == "ticked" {
            self.data.borrow_mut().view.filter = "all".into();
        }
        let v = self.active_view();
        let mut r = present::rows(&snap, &v, now);
        {
            let mut d = self.data.borrow_mut();
            for (row, slug) in r.rows.iter_mut().zip(&r.slugs) {
                if let Some((_, img)) = d.covers.get(slug) {
                    row.cover = img.clone();
                    row.has_cover = true;
                }
            }
            d.shown = r.slugs.clone();
            d.ready = snap.stories.iter().filter(|x| view::free_now(x, now)).count();
        }
        // The countdowns first: a new row never shows another one's.
        self.render_ticks(&snap, now);
        sync(&self.stories, r.rows);
        let none = !snap.stories.is_empty() && r.slugs.is_empty();
        g.set_no_match(if none { present::no_match(&v) } else { String::new() }.into());
        set_list(g.get_filters(), present::filters(&snap, now), |m| g.set_filters(m));
        let label = g.get_filters().iter().find(|o| !o.header && o.key == v.filter.as_str()).map(|o| o.label);
        g.set_filter(s(&v.filter));
        g.set_filter_label(label.unwrap_or_default());
        g.set_sort(s(&v.sort));
        g.set_sort_label(SORTS.iter().find(|x| x.key == v.sort).map(|x| x.label).unwrap_or_default().into());
        g.set_sort_up(v.dir == 1);
        g.set_dir_tip(present::dir_tip(&v).into());
        let info = present::view_info(&snap, &v, &r.slugs);
        g.set_narrowed(!info.is_empty());
        g.set_view_info(info.into());
    }

    fn render_settings(&self, snap: &Snapshot) {
        let (g, se, st) = (self.g(), &snap.settings, &snap.status);
        g.set_scan_selected(se.scan_selected);
        g.set_picked(snap.stories.iter().filter(|x| x.scan_pick).count() as i32);
        g.set_shuffle(se.shuffle);
        g.set_window_mode(se.window_mode());
        g.set_interval(se.interval_value.to_string().into());
        g.set_unit(s(&se.interval_unit));
        g.set_dwell(se.dwell_seconds.to_string().into());
        g.set_launch(se.launch_at_login);
        g.set_start_min(se.start_minimized);
        g.set_refresh_start(se.refresh_on_start);
        g.set_reset_check(se.reset_check);
        g.set_notify(se.notifications);
        g.set_show_reader(se.show_reader);
        g.set_fill_gaps(se.fill_gaps);
        g.set_auto_update(!se.manual_updates);
        g.set_direct(se.direct_mode);
        g.set_signed_in(st.logged_in == Some(true));
        g.set_account(match st.logged_in {
            Some(true) => present::who(st),
            _ => "Not signed in".into(),
        }.into());
        g.set_has_creds(snap.has_credentials);
        let sy = &snap.sync;
        g.set_sync_on(sy.connected);
        g.set_sync_connecting(sy.connecting);
        g.set_sync_problem(sy.problem.is_some());
        g.set_version(format!("v{}", snap.version).into());
        g.set_update_text(match &st.update_available {
            Some(v) => format!("v{v} available"),
            None => format!("You have v{}", snap.version),
        }.into());
    }

    fn render_log(&self) {
        let Some(snap) = self.snap() else { return };
        let (st, now) = (&snap.status, self.now());
        let open = self.data.borrow().open_runs.clone();
        // Redrawn only when something changed, so the place isn't lost.
        let last = st.log.last();
        let key = format!("{}|{:?}|{}|{}|{open:?}", st.log.len(), last.map(|e| (e.at, &e.msg)), st.running, fmt::day_label(now, now));
        if std::mem::replace(&mut self.data.borrow_mut().log_key, key.clone()) == key {
            return;
        }
        self.g().set_log(ModelRc::new(VecModel::from(present::log_rows(st, &open, now))));
    }

    /// What changes every second.
    fn tick(&self) {
        let Some(snap) = self.snap() else { return };
        let (g, st, now) = (self.g(), &snap.status, self.now());
        g.set_phase(present::phase(&snap, now).into());
        let line = plan::plan_text(&snap, now, fmt::time);
        g.set_plan(line.text.into());
        g.set_plan_tip(line.title.into());
        g.set_plan_kind(line.kind.into());
        let targets = plan::mission_targets(st);
        g.set_pick(plan::run_goal(&snap) as i32);
        if targets.len() == 3 {
            set_list(g.get_picks(), targets.iter().map(|&t| t as i32).collect(), |m| g.set_picks(m));
        }
        g.set_sync_text(present::sync_text(&snap.sync, now).into());
        let left = st.reset_at_ms.map(|r| r - now);
        g.set_reset(left.map(fmt::dur).unwrap_or_else(|| "–".into()).into());
        // Steps of a pixel or so: finer ones redraw the bar for nothing.
        let share = left.map_or(0.0, |l| (1.0 - l as f32 / fmt::DAY as f32).clamp(0.0, 1.0));
        g.set_reset_share((share * 400.0).round() / 400.0);
        g.set_reset_sub(st.reset_at_ms.map(|r| format!("Check-in after {}", fmt::time(r))).unwrap_or_default().into());
        let next = present::next_unlock(&snap, now);
        g.set_next_unlock(next.map(fmt::time).unwrap_or_else(|| "–".into()).into());
        g.set_free_next(next.map(|t| format!("next {} · in {}", fmt::time(t), fmt::dur(t - now))).unwrap_or_default().into());

        self.render_ticks(&snap, now);
        // A countdown ended: put that novel where the sort and filter want it.
        let ready = snap.stories.iter().filter(|x| view::free_now(x, now)).count();
        if ready != self.data.borrow().ready {
            self.render_stories();
        }
        let d = self.data.borrow();
        if let Some(x) = d.grid.as_ref().and_then(|gr| snap.stories.iter().find(|x| x.slug == gr.slug)) {
            g.set_grid_reading(present::grid_reading(x, now).into());
        }
    }

    fn render_ticks(&self, snap: &Snapshot, now: i64) {
        let by: HashMap<&str, &Story> = snap.stories.iter().map(|x| (x.slug.as_str(), x)).collect();
        let shown = self.data.borrow().shown.clone();
        sync(&self.ticks, shown.iter().map(|slug| by.get(slug.as_str()).map(|x| present::ticks(x, now)).unwrap_or_default()).collect());
    }

    // -------------------------------------------------------------- covers --

    fn load_covers(&self, snap: &Snapshot) {
        let badge = snap.status.streak_badge_file.iter().map(|f| ("_streak".to_string(), f.clone()));
        let all = snap.stories.iter().filter_map(|x| Some((x.slug.clone(), x.cover_file.clone()?))).chain(badge);
        let mut d = self.data.borrow_mut();
        let new: Vec<_> = all.filter(|(k, f)| d.asked.get(k) != Some(f)).collect();
        d.asked.extend(new.iter().cloned());
        drop(d);
        let me = slint::ComponentHandle::as_weak(&self.win);
        let scale = self.win.window().scale_factor().max(1.0);
        // The images come back on this thread; the window finds its Ui again
        // through the registry, since an Rc can't cross threads.
        let id = register(&self.me);
        covers::load_all(self.covers_dir.clone(), new, scale, move |key, file, img| {
            if me.upgrade().is_some() {
                if let Some(ui) = registered(id) {
                    ui.cover_ready(key, file, img);
                }
            }
        });
    }

    fn cover_ready(&self, key: String, file: String, img: Image) {
        if key == "_streak" {
            self.g().set_badge(img);
            self.g().set_has_badge(true);
            return;
        }
        let row = self.data.borrow().shown.iter().position(|x| *x == key);
        if let Some(i) = row {
            if let Some(mut r) = self.stories.row_data(i) {
                r.cover = img.clone();
                r.has_cover = true;
                self.stories.set_row_data(i, r);
            }
        }
        self.stale.set(true);
        self.stage.art.borrow_mut().forget(&key);
        self.data.borrow_mut().covers.insert(key, (file, img));
        self.grid_cover();
    }

    // -------------------------------------------------------- chapter grid --

    fn open_grid(&self, slug: &str) {
        let me = self.me.clone();
        let name = slug.to_string();
        self.app.call("chapter_map", json!({ "slug": slug }), Box::new(move |r| {
            let Some(ui) = me.upgrade() else { return };
            let Some(snap) = ui.snap() else { return };
            let Some(x) = snap.stories.iter().find(|x| x.slug == name) else { return };
            let mut map: ChapterMap = r.ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            // One the app already unlocked is still locked here until its
            // animation gets there.
            let left = ui.bench.run.borrow().left(clock());
            map.groups.iter_mut().flat_map(|gr| &mut gr.chapters).filter(|c| left.contains(&c.p)).for_each(|c| c.s = "l".into());
            // Start with the group holding the current chapter open.
            let open = map.groups.iter().filter(|gr| gr.chapters.iter().any(|c| present::is_current(x, c))).map(|gr| gr.name.clone()).collect();
            ui.data.borrow_mut().grid = Some(Grid { slug: name, map, newest: true, open, drawn: String::new(), squares: Default::default(), pick: None, marks: Default::default() });
            *ui.bench.drawn.borrow_mut() = Default::default();
            ui.bench.refused.take();
            ui.render_grid();
            ui.grid_cover();
            ui.g().set_grid_y(0.0);
            // Before the grid is made: made while hidden, its list stays empty.
            ui.pose();
            ui.g().set_grid_open(true);
            ui.win.invoke_focus_keys(); // Escape closes it
            ui.tick();
            ui.tend();
        }));
    }

    fn close_grid(&self) {
        self.data.borrow_mut().grid = None;
        if self.bench.run.borrow().over(clock()) {
            self.bench.run.take();
        }
        self.bench.lines.take();
        self.bench.faces.set((0.0, 0.0));
        self.g().set_pick_open(false);
        self.tend();
        self.g().set_grid_open(false);
        self.fit();
        self.g().set_grid_lines(Default::default());
        self.win.invoke_focus_keys();
    }

    fn grid_cover(&self) {
        let d = self.data.borrow();
        let Some(gr) = &d.grid else { return };
        let g = self.g();
        let img = d.covers.get(&gr.slug).map(|c| c.1.clone());
        g.set_grid_has_cover(img.is_some());
        g.set_grid_cover(img.unwrap_or_default());
    }

    fn render_grid(&self) {
        let Some(snap) = self.snap() else { return };
        let now = self.now();
        let mut d = self.data.borrow_mut();
        let Some(gr) = d.grid.as_mut() else { return };
        let Some(x) = snap.stories.iter().find(|x| x.slug == gr.slug) else {
            drop(d);
            return self.close_grid();
        };
        let g = self.g();
        let (c1, c2) = present::cover_colors(&x.slug);
        g.set_grid_slug(s(&x.slug));
        g.set_grid_title(x.name().into());
        g.set_grid_initials(present::initials(x).into());
        g.set_grid_c1(c1);
        g.set_grid_c2(c2);
        g.set_grid_newest(gr.newest);
        g.set_grid_can_fill(snap.settings.fill_gaps && !x.complete);
        g.set_grid_fill(present::fill_on(&snap, x) && x.gap_paused.is_none() && !x.complete);
        let Some(h) = present::grid_head(&gr.map) else {
            g.set_grid_count(SharedString::new());
            return;
        };
        g.set_grid_count(h.count.into());
        g.set_grid_free(h.free.into());
        g.set_grid_owned(h.owned.into());
        g.set_grid_locked(h.locked.into());
        g.set_grid_free_share(h.free_share);
        g.set_grid_owned_share(h.owned_share);
        g.set_grid_pct(h.pct.into());
        g.set_grid_pct_sub(h.pct_sub.into());
        g.set_grid_locked_pct(h.locked_pct.into());
        let eta = present::eta(&snap, x, now);
        g.set_grid_eta(eta.as_ref().map(|e| format!("{}, at the earliest", e.0)).unwrap_or_default().into());
        g.set_grid_eta_tip(eta.map(|e| e.1).unwrap_or_default().into());
        // The width is known once the list is on screen.
        let width = g.get_grid_width();
        if width < 50.0 {
            return;
        }
        let scale = self.win.window().scale_factor().max(1.0);
        self.make_faces(present::tile_width(width), scale);
        let key = format!("{width}|{scale}|{}|{:?}|{:?}|{:?}|{}|{}|{:?}", gr.newest, gr.open, x.chapter_url, x.chapter_name.label, g.get_grid_fill(), gr.slug, self.bench.drawn.borrow());
        if key == gr.drawn {
            return;
        }
        let first = gr.drawn.is_empty();
        gr.drawn = key;
        let look = present::GridLook { newest: gr.newest, open: &gr.open, width, scale, marks: &gr.marks, drawn: &gr.squares };
        let (lines, at) = present::grid_lines(&snap, x, &gr.map, &look);
        // Only these are ever drawn on their own or have the card beside them.
        let run = self.bench.run.borrow();
        let want = run.paths().filter(|_| run.slug == gr.slug).chain(gr.pick.as_ref().map(|p| p.from.as_str()));
        *self.bench.spots.borrow_mut() = want.filter_map(|p| Some((p.to_string(), present::spot(&gr.map, &look, p)?))).collect();
        drop(run);
        drop(d);
        set_lines(g.get_grid_lines(), lines, |m| {
            self.bench.lines.take();
            g.set_grid_lines(m)
        });
        self.place_pick();
        if first {
            // Once the list has its lines, go to the group being read.
            let me = self.me.clone();
            Timer::single_shot(Duration::from_millis(20), move || if let Some(ui) = me.upgrade() { ui.g().set_grid_y(-at) });
        }
    }

    fn square_tip(&self, group: i32, x: f32, y: f32) -> SharedString {
        // Asked while drawing, so it must not wait for a borrow.
        let Ok(d) = self.data.try_borrow() else { return SharedString::new() };
        let Some(gr) = &d.grid else { return SharedString::new() };
        present::square_at(&gr.map, group as usize, gr.newest, self.g().get_grid_width(), x, y).map(present::chapter_tip).unwrap_or_default().into()
    }

    // ------------------------------------------------- unlocking with keys --

    /// A locked chapter was clicked: the card opens next to it.
    fn pick(&self, path: &str) {
        {
            let mut d = self.data.borrow_mut();
            let Some(gr) = d.grid.as_mut() else { return };
            let run = self.bench.run.borrow();
            if (run.on() && !run.over(clock())) || path.is_empty() {
                return;
            }
            let max = present::locked_from(&gr.map, path).len();
            if max == 0 || !gr.map.groups.iter().flat_map(|g| &g.chapters).any(|c| c.p == path && present::is_locked(c)) {
                return;
            }
            gr.pick = Some(Pick { from: path.into(), n: 0, max, list: vec![] });
        }
        self.bench.run.take();
        self.bench.refused.take();
        self.choose(1);
    }

    fn unpick(&self) {
        if let Some(gr) = self.data.borrow_mut().grid.as_mut() {
            gr.pick = None;
        }
        self.win.invoke_focus_keys();
        self.tend();
    }

    /// This many chapters, as far as there are that many and keys for them.
    fn choose(&self, n: usize) {
        let keys = self.snap().and_then(|x| x.status.keys).unwrap_or(0) as usize;
        if let Some(gr) = self.data.borrow_mut().grid.as_mut() {
            if let Some(p) = gr.pick.as_mut() {
                p.n = n.clamp(1, p.max.min(keys.max(1)));
                p.list = present::locked_from(&gr.map, &p.from).iter().take(p.n).map(|c| c.p.clone()).collect();
            }
        }
        self.tend();
    }

    fn picked(&self) -> Option<usize> {
        self.data.borrow().grid.as_ref()?.pick.as_ref().map(|p| p.n)
    }

    /// The user's click on Unlock: the only thing that spends keys.
    fn unlock(&self, slug: &str, paths: Vec<String>) {
        let me = self.me.clone();
        self.bench.refused.take();
        self.app.call("unlock_with_keys", json!({ "slug": slug, "paths": paths }), Box::new(move |r| {
            let (Some(ui), Err(e)) = (me.upgrade(), r) else { return };
            ui.bench.refused.replace(e);
            ui.tend();
        }));
    }

    /// The unlocking as it is now.
    pub fn unlocking(&self, run: Unlocks) {
        let new = !self.bench.run.borrow().on() || self.bench.run.borrow().over(clock());
        *self.bench.run.borrow_mut() = run;
        if new {
            self.bench.stopping.set(false);
            self.bench.refused.take();
            if let Some(gr) = self.data.borrow_mut().grid.as_mut() {
                gr.pick = None;
            }
        }
        self.tend();
    }

    /// Brings the grid up to this moment, and says when to look again.
    fn tend(&self) {
        let (g, b, now) = (self.g(), &self.bench, clock());
        let open = g.get_grid_open() && self.data.borrow().grid.as_ref().is_some_and(|gr| gr.slug == b.run.borrow().slug);
        let calm = !wheel::motion();
        let pulse = b.run.borrow().pulse(now);
        g.set_grid_calm(calm);
        g.set_unlock_live(pulse == Pulse::Full && open && !calm && self.stage.live.get());
        g.set_unlock_beat(g.get_unlock_beat().wrapping_add(1));
        if self.data.borrow().grid.is_some() {
            self.mark(now, open, calm);
            self.render_grid();
            if open {
                self.follow(now);
            }
        }
        self.render_bench();
        if self.stage.late.get().is_some_and(|t| !g.get_unlock_live() && !g.get_show_live() || t.elapsed() > Duration::from_secs(3)) {
            self.render();
        }
        let wait = match pulse {
            Pulse::Gone => return b.next.stop(),
            Pulse::Rest(s) if s.is_infinite() => return b.next.stop(),
            Pulse::Rest(s) => s.max(0.01),
            Pulse::Full => 0.02,
            Pulse::Slow => 0.033,
        };
        let me = self.me.clone();
        b.next.start(TimerMode::SingleShot, Duration::from_secs_f64(wait), move || if let Some(ui) = me.upgrade() { ui.tend() });
    }

    /// Which chapters are gold, open or refused now.
    fn mark(&self, now: f64, open: bool, calm: bool) {
        let mut d = self.data.borrow_mut();
        let Some(gr) = d.grid.as_mut() else { return };
        let run = self.bench.run.borrow();
        let mut done = 0;
        if open {
            let yours: Vec<&str> = run.open(now).collect();
            done = yours.len();
            if done != self.bench.drawn.borrow().0 {
                gr.map.groups.iter_mut().flat_map(|g| &mut g.chapters).filter(|c| present::is_locked(c) && yours.contains(&c.p.as_str())).for_each(|c| c.s = "o".into());
            }
        }
        let mut marks: HashMap<String, Mark> = HashMap::new();
        if let Some(p) = &gr.pick {
            // Gold runs into newly chosen chapters one after another.
            let was = |p: &String| gr.marks.get(p).filter(|m| m.gold);
            let each = (450 / p.list.iter().filter(|p| was(p).is_none()).count().max(1)).min(30) as i32;
            let mut k = 0;
            for path in &p.list {
                let m = was(path).copied().unwrap_or_else(|| {
                    k += 1;
                    Mark { gold: true, delay: (k - 1) * each, ..Mark::default() }
                });
                marks.insert(path.clone(), m);
            }
        } else if open {
            let bad = if calm && run.over(now) { run.bad(f64::MAX) } else { run.bad(now) };
            if !run.over(now) {
                marks.extend(run.left(now).into_iter().map(|p| (p, Mark { gold: true, ..Mark::default() })));
            }
            marks.extend(run.wave(now).into_iter().map(|(p, ms)| (p.to_string(), Mark { wave: Some(ms), ..Mark::default() })));
            marks.extend(bad.map(|p| (p.to_string(), Mark { bad: true, ..Mark::default() })));
            marks.extend(run.shaking(now).filter(|_| !calm).map(|p| (p.to_string(), Mark { gone: true, ..Mark::default() })));
        }
        if marks != gr.marks || done != self.bench.drawn.borrow().0 {
            // The latest change, however often it goes back and forth.
            thread_local!(static CHANGES: Cell<u64> = const { Cell::new(0) });
            CHANGES.set(CHANGES.get() + 1);
            *self.bench.drawn.borrow_mut() = (done, CHANGES.get().to_string());
            gr.marks = marks;
        }
    }

    /// Scrolls along once the chapter worked on has left the list's view.
    fn follow(&self, now: f64) {
        let (g, b) = (self.g(), &self.bench);
        let run = b.run.borrow();
        let Now::At(path, _) = run.now(now) else { return b.goal.set(None) };
        let spots = b.spots.borrow();
        let Some(sp) = spots.get(&path) else { return };
        let (view, y) = (g.get_grid_view(), g.get_grid_y());
        let top = b.lines.borrow().get(sp.line).copied().flatten().unwrap_or(sp.top) + sp.y;
        let seen = top + y >= 0.0 && top + sp.h + y <= view;
        // Only if the one before was in view: the user may be looking elsewhere.
        let before = run.open(now).last().and_then(|p| spots.get(p)).is_none_or(|p| {
            let t = b.lines.borrow().get(p.line).copied().flatten().unwrap_or(p.top) + y;
            t > -60.0 && t < view + 20.0
        });
        if b.goal.get().is_none() && !seen && before {
            b.goal.set(Some((view * 0.5 - top).min(0.0)));
        }
        if let Some(to) = b.goal.get() {
            let next = if g.get_grid_calm() { to } else { y + (to - y) * 0.22 };
            if (to - next).abs() < 1.0 {
                b.goal.set(None);
            }
            let k = self.win.window().scale_factor();
            g.set_grid_y((next * k).round() / k);
        }
    }

    /// The pictures of a locked, a chosen and a refused tile.
    fn make_faces(&self, w: f32, scale: f32) {
        if self.bench.faces.replace((w, scale)) == (w, scale) {
            return;
        }
        let (pw, ph) = (((w * scale) as u32).max(1), (unlock::TILE * scale).round().max(1.0) as u32);
        let make = |kind| {
            let mut px = SharedPixelBuffer::<Rgba8Pixel>::new(pw, ph);
            if let Some(mut p) = Pen::new(px.make_mut_bytes(), pw, ph, scale, &mut self.bench.art.borrow_mut()) {
                unlock::face(&mut p, pw as f32 / scale, kind);
            }
            Image::from_rgba8_premultiplied(px)
        };
        let g = self.g();
        g.set_face_locked(make('l'));
        g.set_face_chosen(make('g'));
        g.set_face_refused(make('b'));
        g.set_face_width(pw as f32 / scale);
    }

    /// The list says where one of its lines is.
    fn line_at(&self, i: i32, y: f32) {
        let mut l = self.bench.lines.borrow_mut();
        let i = i.max(0) as usize;
        if l.len() <= i {
            l.resize(i + 1, None);
        }
        if l[i] != Some(y) {
            l[i] = Some(y);
            drop(l);
            self.place_pick();
        }
    }

    fn place_pick(&self) {
        let Ok(d) = self.data.try_borrow() else { return };
        let Some(p) = d.grid.as_ref().and_then(|gr| gr.pick.as_ref()) else { return };
        let (spots, g) = (self.bench.spots.borrow(), self.g());
        let Some(sp) = spots.get(&p.from) else { return };
        let top = self.bench.lines.borrow().get(sp.line).copied().flatten().unwrap_or(sp.top);
        g.set_pick_x(sp.x + sp.w / 2.0);
        g.set_pick_y(top + sp.y);
        g.set_pick_h(sp.h);
    }

    /// One of the chapters drawn on its own in this frame: where, and its words.
    fn lift(&self, beat: i64, i: i32) -> crate::Lift {
        let (g, b) = (self.g(), &self.bench);
        let (last, at) = b.moment.get();
        let now = if last == beat && at > 0.0 { at } else { clock() };
        b.moment.set((beat, now));
        let (run, spots, lines) = (b.run.borrow(), b.spots.borrow(), b.lines.borrow());
        let lifts = run.lifts(now);
        let Some((path, l)) = lifts.get(i as usize).filter(|_| !g.get_grid_calm()) else { return Default::default() };
        let Some(sp) = spots.get(*path) else { return Default::default() };
        let Some(top) = lines.get(sp.line).copied().flatten() else { return Default::default() };
        let y = top + sp.y;
        if sp.small {
            let n = sp.w + 2.0 * unlock::AROUND;
            return crate::Lift { on: true, x: sp.x - unlock::AROUND, y: y - unlock::AROUND, w: n, h: n, ..Default::default() };
        }
        let mid = sp.x + sp.w / 2.0;
        let p = unlock::place(*l, sp.w, (mid, g.get_grid_width() + 22.0 - mid));
        // Its words are where the tile's are, seen from its middle.
        let to = |x: f32, y: f32| (p.x + (x - sp.w / 2.0) * p.size, p.y + (y - unlock::TILE / 2.0) * p.size);
        let ((x, y1), (_, y2)) = (to(29.0, if sp.sub.is_empty() { 19.0 } else { 12.0 }), to(29.0, 26.5));
        let [r, gr, bl] = p.ink;
        crate::Lift {
            on: true,
            x: sp.x - unlock::SIDE,
            y: y - unlock::OVER,
            w: sp.w + 2.0 * unlock::SIDE,
            h: unlock::TILE + 2.0 * unlock::OVER,
            text: s(&sp.text),
            sub: s(&sp.sub),
            tx: x,
            ty: y1,
            sy: y2,
            tw: (sp.w - 36.0) * p.size,
            size: p.size,
            tint: slint::Color::from_rgb_u8(r, gr, bl),
        }
    }

    fn lift_art(&self, beat: i64, i: i32, (width, height): (f32, f32), words: (f32, f32)) -> Image {
        let (g, b, scale) = (self.g(), &self.bench, self.win.window().scale_factor());
        let (w, h) = ((width * scale).round() as u32, (height * scale).round() as u32);
        let (last, now) = b.moment.get();
        let run = b.run.borrow();
        let lifts = run.lifts(if last == beat { now } else { clock() });
        let (Some((path, l)), true) = (lifts.get(i as usize), w > 0 && h > 0) else { return Image::default() };
        let spots = b.spots.borrow();
        let Some(sp) = spots.get(*path) else { return Image::default() };
        let mut px = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        if let Some(mut pen) = Pen::new(px.make_mut_bytes(), w, h, scale, &mut b.art.borrow_mut()) {
            if sp.small {
                unlock::draw_small(&mut pen, *l, sp.w);
            } else {
                let mid = sp.x + sp.w / 2.0;
                let at = unlock::place(*l, sp.w, (mid, g.get_grid_width() + 22.0 - mid));
                unlock::draw(&mut pen, *l, sp.w, at, words, path.len() + i as usize);
            }
        }
        Image::from_rgba8_premultiplied(px)
    }

    /// The card, the line under the grid and the key count.
    fn render_bench(&self) {
        let (g, now) = (self.g(), clock());
        let Some(snap) = self.snap() else { return };
        let d = self.data.borrow();
        let Some(gr) = &d.grid else { return g.set_pick_open(false) };
        let run = self.bench.run.borrow();
        let mine = run.on() && run.slug == gr.slug;
        let (spent, left) = run.keys(now);
        let have = snap.status.keys;
        let shown = if mine { left.or(have) } else { have };
        g.set_grid_keys(shown.map(fmt::num).unwrap_or_else(|| "–".into()).into());
        g.set_grid_hot(mine && run.hot(now));

        g.set_pick_open(gr.pick.is_some());
        if let Some(p) = &gr.pick {
            let keys = have.unwrap_or(0);
            let all = present::locked_from(&gr.map, &p.from);
            let (range, skip) = present::chosen(&gr.map, &all[..p.n.min(all.len())]);
            g.set_pick_range(range.into());
            g.set_pick_skip(skip.into());
            if g.get_pick_text().parse() != Ok(p.n) {
                g.set_pick_text(p.n.to_string().into());
            }
            let can = keys >= p.n as u64;
            g.set_pick_can(can && !snap.status.running);
            g.set_pick_cost(fmt::plural(p.n as u64, "key").into());
            g.set_pick_left(match (can, snap.status.running) {
                (false, _) => "You have no keys to spend".into(),
                (_, true) => "The app is busy right now".into(),
                _ => format!("{} left after", fmt::num(keys - p.n as u64)).into(),
            });
            g.set_pick_go(format!("Unlock {}", p.n).into());
            let max = p.max.min(keys.max(1) as usize);
            let mut chips: Vec<crate::Chip> = [5, 10, 25].into_iter().filter(|&n| n < max).map(|n| crate::Chip { n: n as i32, label: n.to_string().into() }).collect();
            let word = if max < p.max { "Most" } else { "All" };
            chips.push(crate::Chip { n: max as i32, label: format!("{word} {}", fmt::num(max as u64)).into() });
            set_list(g.get_pick_chips(), chips, |m| g.set_pick_chips(m));
            g.set_pick_n(p.n as i32);
        }

        let any = gr.map.groups.iter().flat_map(|g| &g.chapters).any(present::is_locked);
        let total = format!("{spent} {}, {} left.", if spent == 1 { "key spent" } else { "keys spent" }, shown.map(fmt::num).unwrap_or_else(|| "–".into()));
        let opened = run.open(now).count();
        let (mut tone, mut line, mut more, mut button, mut action) = ("", String::new(), String::new(), "", "");
        let refused = self.bench.refused.borrow();
        if !refused.is_empty() {
            (tone, line) = ("bad", refused.clone());
        } else if let Some(p) = &gr.pick {
            line = format!("{} chosen.", fmt::plural(p.n as u64, "chapter"));
        } else if mine {
            let done = fmt::plural(opened as u64, "chapter");
            match run.now(now) {
                Now::Begun => (tone, line) = ("gold", "Getting ready".into()),
                Now::At(p, n) => (tone, line, more) = ("gold", format!("Unlocking {}", present::label_of(&gr.map, &p)), format!("· {n} of {}", run.len())),
                Now::Done => (tone, line, more) = ("good", format!("{done} unlocked."), total),
                Now::Stopped => (line, more, button) = (format!("Stopped after {done}."), total, "Continue"),
                Now::Failed(Some(p), _) => (tone, line, more, button) = ("bad", format!("{} didn’t open, so it stopped.", present::label_of(&gr.map, &p)), format!("{done} unlocked, {total}"), "Try it again"),
                Now::Failed(None, why) => (tone, line, more, button) = ("bad", format!("{}.", why.trim_end_matches('.')), if spent > 0 { format!("{done} unlocked, {total}") } else { String::new() }, "Try it again"),
            }
            if !run.over(now) {
                (button, action) = if self.bench.stopping.get() { ("Stopping", "") } else { ("Stop", "unlock-stop") };
            } else if run.left(now).is_empty() || snap.status.halted.is_some() {
                button = "";
            } else {
                action = "unlock-again";
            }
        } else if any {
            line = "Click a locked chapter to unlock it with keys.".into();
        }
        g.set_unlock_tone(tone.into());
        g.set_unlock_line(line.into());
        g.set_unlock_more(more.into());
        g.set_unlock_button(button.into());
        g.set_unlock_action(action.into());
        g.set_unlock_bar(mine && gr.pick.is_none() && refused.is_empty());
        g.set_unlock_share(opened as f32 / run.len().max(1) as f32);
    }

    // ------------------------------------------------------------- actions --

    /// Asks the app to do something; what goes wrong shows in the banner.
    fn call(&self, cmd: &str, args: Value) {
        self.call_then(cmd, args, |_, _| {});
    }

    fn call_then(&self, cmd: &str, args: Value, then: impl FnOnce(&Ui, Value) + 'static) {
        let me = self.me.clone();
        self.app.call(cmd, args, Box::new(move |r| {
            let Some(ui) = me.upgrade() else { return };
            match r {
                Ok(v) => then(&ui, v),
                Err(e) => ui.flash(e),
            }
        }));
    }

    /// Saves changed settings along with all the others, unknown ones too.
    fn save(&self, patch: Value, then: impl FnOnce(&Ui, Value) + 'static) {
        let Some(snap) = self.snap() else { return };
        self.call_then("save_settings", json!({ "settings": patched(&snap.raw_settings, patch) }), then);
    }

    fn settings(&self) -> Settings {
        self.snap().map(|x| x.settings.clone()).unwrap_or_default()
    }

    fn change_view(&self, change: impl FnOnce(&mut View)) {
        let v = {
            let mut d = self.data.borrow_mut();
            let old = d.view.clone();
            change(&mut d.view);
            (old.sort != d.view.sort || old.dir != d.view.dir).then(|| d.view.clone())
        };
        if let Some(v) = v {
            self.app.tell("sort", json!({ "sort": v.sort, "dir": v.dir }));
        }
        self.render_stories();
        self.win.set_top_now(self.win.get_top_now() + 1);
    }

    fn clear_view(&self) {
        self.g().set_query(SharedString::new());
        self.change_view(|v| {
            v.query.clear();
            v.filter = "all".into();
        });
    }

    /// "all novels" or "3 selected novels": what the scans read.
    fn scan_what(&self) -> String {
        match self.snap() {
            Some(x) if x.settings.scan_selected => fmt::plural(x.stories.iter().filter(|x| x.scan_pick).count() as u64, "selected novel"),
            _ => "all novels".into(),
        }
    }

    fn scan(&self, cmd: &str, text: String) {
        self.call_then(cmd, json!({}), move |ui, _| ui.flash(text));
    }

    /// The button says what goes on: "Syncing…", then "Synced", or the reason
    /// it failed.
    fn sync_now(&self) {
        let g = self.g();
        g.set_sync_asked(true);
        g.set_sync_done(false);
        let me = self.me.clone();
        self.app.call("sync_now", json!({}), Box::new(move |r| {
            let Some(ui) = me.upgrade() else { return };
            let g = ui.g();
            g.set_sync_asked(false);
            // During a run there's more to say than "Synced".
            g.set_sync_done(r.as_ref().is_ok_and(|v| v.as_str().is_none_or(str::is_empty)));
            ui.synced.start(TimerMode::SingleShot, Duration::from_secs(4), move || if let Some(ui) = me.upgrade() { ui.g().set_sync_done(false) });
            match r {
                Ok(v) => ui.flash(v.as_str().unwrap_or_default()),
                Err(e) => ui.flash(e),
            }
        }));
    }

    fn act(&self, name: &str, arg: &str) {
        let g = self.g();
        match name {
            "run" => self.call("run_now", json!({})),
            "pause" => self.save(json!({ "paused": !self.settings().paused }), |_, _| {}),
            "pick-goal" => self.save(json!({ "readUpTo": arg.parse::<u32>().unwrap_or(10) }), |_, _| {}),
            "clear-halt" => self.call("clear_halt", json!({})),
            "sign-in" => self.call("sign_in", json!({})),
            "sign-out" => self.call("sign_out", json!({})),
            "clear-credentials" => self.call("clear_credentials", json!({})),
            "sync-connect" => self.call_then("sync_connect", json!({}), |ui, v| ui.flash(v.as_str().unwrap_or_default())),
            "sync-disconnect" => self.call("sync_disconnect", json!({})),
            "sync-now" => self.sync_now(),
            "install-update" => {
                self.flash("Installing…");
                self.call("install_update", json!({}));
            }
            "check-updates" => {
                g.set_checking(true);
                let me = self.me.clone();
                self.app.call("check_updates", json!({}), Box::new(move |r| {
                    let Some(ui) = me.upgrade() else { return };
                    ui.g().set_checking(false);
                    ui.flash(match &r { Ok(v) => v.as_str().unwrap_or_default(), Err(e) => e });
                }));
            }
            "test-direct" => {
                g.set_testing(true);
                g.set_direct_text("Testing…".into());
                let me = self.me.clone();
                self.app.call("test_direct", json!({}), Box::new(move |r| {
                    let Some(ui) = me.upgrade() else { return };
                    ui.g().set_testing(false);
                    ui.g().set_direct_text(match &r { Ok(v) => v.as_str().unwrap_or_default(), Err(e) => e }.into());
                }));
            }
            "import" => {
                if self.importing.replace(true) {
                    return;
                }
                g.set_importing(true);
                let me = self.me.clone();
                self.app.call("import_bookmarks", json!({}), Box::new(move |r| {
                    let Some(ui) = me.upgrade() else { return };
                    ui.importing.set(false);
                    ui.g().set_importing(false);
                    ui.flash(match r {
                        Ok(v) if v.as_u64().unwrap_or(0) > 0 => format!("Added {v} bookmarked stories (switched off; turn on the ones to read)"),
                        Ok(_) => "No new bookmarks found".into(),
                        Err(e) => e,
                    });
                }));
            }
            "refresh" => self.scan("refresh_stories", format!("Refreshing {} in the background…", self.scan_what())),
            "full-scan" => self.scan("full_scan_stories", format!("Full scan: re-reading every chapter group of {} in the background…", self.scan_what())),
            "deep-scan" => self.scan("deep_scan_stories", format!("Deep scan: re-reading everything in {} in the background…", self.scan_what())),
            "shuffle" => {
                let on = !self.settings().shuffle;
                let favorites = self.snap().is_some_and(|x| x.stories.iter().any(|x| x.favorite));
                self.save(json!({ "shuffle": on }), move |ui, _| {
                    ui.flash(match (on, favorites) {
                        (true, true) => "Shuffle on: favorites are read first, then the other novels in a random order",
                        (true, false) => "Shuffle on: novels are picked in a random order each run",
                        _ => "Shuffle off: novels are read top to bottom",
                    })
                });
            }
            "mode" => self.save(json!({ "appMode": arg }), |_, _| {}),
            "unit" => self.save(json!({ "intervalUnit": arg }), |_, _| {}),
            "filter" => self.change_view(|v| v.filter = arg.into()),
            "sort" => self.change_view(|v| {
                v.sort = arg.into();
                v.dir = SORTS.iter().find(|x| x.key == arg).map_or(1, |x| x.dir);
            }),
            "sort-dir" => self.change_view(|v| v.dir = -v.dir),
            "clear-view" => self.clear_view(),
            "size" => {
                self.fit();
                self.keep_deck();
            }
            "wide" => {
                self.look();
                self.fit();
                self.render_stories();
            }
            "edit" => {
                // One editor at a time, holding the link picked before.
                let url = self.snap().and_then(|x| x.stories.iter().find(|x| x.slug == arg && x.pinned_start)?.chapter_url.clone());
                g.set_replacing(SharedString::new());
                g.set_edit_text(url.unwrap_or_default().into());
                g.set_editing(arg.into());
            }
            "follow" => self.start_at(arg, Value::Null),
            "up" => self.call("move_story", json!({ "slug": arg, "up": true })),
            "remove" => self.call("remove_story", json!({ "slug": arg })),
            "open" => self.call("open_story", json!({ "slug": arg, "chapter": false })),
            "open-chapter" => self.call("open_story", json!({ "slug": arg, "chapter": true })),
            "open-rewards" => self.call("open_rewards", json!({})),
            "log" => {
                if let Ok(run) = arg.parse::<i64>() {
                    let mut d = self.data.borrow_mut();
                    match d.open_runs.iter().position(|&r| r == run) {
                        Some(i) => drop(d.open_runs.remove(i)),
                        None => d.open_runs.push(run),
                    }
                }
                self.render_log();
            }
            "grid" => self.open_grid(arg),
            "grid-close" => self.close_grid(),
            "grid-width" => self.render_grid(),
            "pick" => self.pick(arg),
            "pick-square" => {
                let at: Vec<f32> = arg.split(' ').filter_map(|v| v.parse().ok()).collect();
                let path = match (&self.data.borrow().grid, &at[..]) {
                    (Some(gr), [i, x, y]) => present::square_at(&gr.map, *i as usize, gr.newest, g.get_grid_width(), *x, *y).map(|c| c.p.clone()),
                    _ => None,
                };
                self.pick(&path.unwrap_or_default());
            }
            "pick-n" => self.choose(arg.parse().unwrap_or(1)),
            "pick-less" => self.choose(self.picked().unwrap_or(1).saturating_sub(1)),
            "pick-more" => self.choose(self.picked().unwrap_or(1) + 1),
            "pick-cancel" => self.unpick(),
            "unlock" => {
                let job = self.data.borrow().grid.as_ref().and_then(|gr| Some((gr.slug.clone(), gr.pick.as_ref()?.list.clone())));
                if let Some((slug, list)) = job.filter(|_| g.get_pick_can()) {
                    self.unlock(&slug, list);
                }
            }
            // The rest of the ones agreed to before.
            "unlock-again" => {
                let (slug, left) = {
                    let run = self.bench.run.borrow();
                    (run.slug.clone(), run.left(clock()))
                };
                self.unlock(&slug, left);
            }
            "unlock-stop" => {
                self.bench.stopping.set(true);
                self.call("stop_unlocking", json!({}));
                self.render_bench();
            }
            "grid-sort" => {
                if let Some(gr) = &mut self.data.borrow_mut().grid {
                    gr.newest = arg == "newest";
                }
                self.render_grid();
            }
            "grid-group" => {
                if let Some(gr) = &mut self.data.borrow_mut().grid {
                    if let Some(name) = arg.parse::<usize>().ok().and_then(|i| gr.map.groups.get(i)).map(|x| x.name.clone()) {
                        match gr.open.iter().position(|o| *o == name) {
                            Some(i) => drop(gr.open.remove(i)),
                            None => gr.open.push(name),
                        }
                    }
                }
                self.render_grid();
            }
            "open-app" => self.app.tell("open-app", json!({})),
            "quit" => self.call("quit", json!({})),
            _ => eprintln!("unknown action {name}"),
        }
    }

    fn flag(&self, name: &str, slug: &str, on: bool) {
        let story = json!({ "slug": slug, "on": on });
        let setting = match name {
            "favorite" => return self.call("set_story_favorite", story),
            "pick" => return self.call("set_story_scan", story),
            "gaps" => return self.call("set_story_fill_gaps", story),
            "enabled" => return self.call("set_story_enabled", json!({ "slug": slug, "enabled": on })),
            "scan-selected" => {
                return self.save(json!({ "scanSelected": on }), move |ui, _| {
                    if on {
                        ui.flash("Tick the novels that Refresh, Full scan and Deep scan should read");
                    }
                })
            }
            "launch" => json!({ "launchAtLogin": on }),
            "start-min" => json!({ "startMinimized": on }),
            "refresh-start" => json!({ "refreshOnStart": on }),
            "reset-check" => json!({ "resetCheck": on }),
            "notify" => json!({ "notifications": on }),
            "show-reader" => json!({ "showReader": on }),
            "fill-gaps" => json!({ "fillGaps": on }),
            "auto-update" => json!({ "manualUpdates": !on }),
            "direct" => json!({ "directMode": on }),
            _ => return eprintln!("unknown setting {name}"),
        };
        self.save(setting, |_, _| {});
    }

    fn text(&self, name: &str, arg: &str, text: &str) {
        let text = text.trim();
        // A number that isn't one goes back to what it was.
        let number = |min: u64, max: u64| text.parse::<f64>().ok().map(|n| (n as u64).clamp(min, max));
        match name {
            "search" => self.change_view(|v| v.query = text.into()),
            "start" => self.start_at(arg, text.into()),
            "replace" => self.call_then("replace_story", json!({ "slug": arg, "input": text }), |ui, v| {
                ui.g().set_replacing(SharedString::new());
                ui.flash(v.as_str().unwrap_or_default());
            }),
            "add" if !text.is_empty() => self.call_then("add_story", json!({ "input": text, "title": null }), |ui, v| {
                ui.g().set_add_text(SharedString::new());
                ui.clear_view(); // so the new novel is in view
                ui.flash(v.as_str().unwrap_or_default());
            }),
            "key-goal" => self.save(json!({ "keyGoal": number(0, 100_000_000).filter(|&n| n > 0) }), |_, _| {}),
            // Half typed, it's not a number yet.
            "pick" => if let Some(n) = number(1, 100_000).filter(|_| !text.is_empty()) { self.choose(n as usize) },
            "interval" => self.save(json!({ "intervalValue": number(1, 1_000_000).unwrap_or(1) }), |_, _| {}),
            "dwell" => self.save(json!({ "dwellSeconds": number(1, 120).unwrap_or(6) }), |_, _| {}),
            "credentials" => self.call("save_credentials", json!({ "username": arg, "password": text })),
            _ => {}
        }
    }

    fn start_at(&self, slug: &str, input: Value) {
        self.call_then("set_story_start", json!({ "slug": slug, "input": input }), |ui, v| {
            ui.g().set_editing(SharedString::new());
            ui.flash(v.as_str().unwrap_or_default());
        });
    }

    // ------------------------------------------------------------ keyboard --

    /// Ctrl+F: go to the search box.
    fn find(&self) -> bool {
        if self.g().get_grid_open() || self.g().get_story_count() == 0 {
            return false;
        }
        self.g().set_tab("stories".into());
        self.win.set_search_now(self.win.get_search_now() + 1);
        true
    }

    fn escape(&self) {
        let g = self.g();
        if g.get_grid_open() && self.picked().is_some() {
            self.unpick();
        } else if g.get_grid_open() {
            self.close_grid();
        } else if !g.get_editing().is_empty() || !g.get_replacing().is_empty() {
            g.set_editing(SharedString::new());
            g.set_replacing(SharedString::new());
        } else if self.menu || !self.settings().window_mode() {
            self.app.tell("escape", json!({ "menu": self.menu }));
        }
    }

    /// The menu is hidden, not closed, so it goes back to how it starts.
    pub fn reset(&self) {
        let g = self.g();
        if g.get_grid_open() {
            self.close_grid();
        }
        g.set_editing(SharedString::new());
        g.set_replacing(SharedString::new());
        g.set_query(SharedString::new());
        self.change_view(|v| v.query.clear());
        g.set_tab("stories".into());
    }
}

/// The settings with some changed; everything else stays as it was.
fn patched(raw: &Value, patch: Value) -> Value {
    let mut all = raw.clone();
    if let (Some(all), Value::Object(patch)) = (all.as_object_mut(), patch) {
        all.extend(patch);
    }
    all
}

thread_local! {
    static WINDOWS: RefCell<Vec<Weak<Ui>>> = const { RefCell::new(Vec::new()) };
}

fn register(ui: &Weak<Ui>) -> usize {
    WINDOWS.with_borrow_mut(|w| match w.iter().position(|x| x.ptr_eq(ui)) {
        Some(i) => i,
        None => {
            w.push(ui.clone());
            w.len() - 1
        }
    })
}

fn registered(id: usize) -> Option<Rc<Ui>> {
    WINDOWS.with_borrow(|w| w.get(id).and_then(Weak::upgrade))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_a_setting_keeps_the_ones_it_doesnt_know() {
        let raw = json!({ "paused": false, "fromTheFuture": [1, 2] });
        assert_eq!(patched(&raw, json!({ "paused": true })), json!({ "paused": true, "fromTheFuture": [1, 2] }));
    }

    #[test]
    fn only_changed_rows_are_touched() {
        let m = VecModel::from(vec![1, 2, 3, 4]);
        sync(&m, vec![1, 5]);
        assert_eq!(m.iter().collect::<Vec<_>>(), [1, 5]);
        sync(&m, vec![1, 5, 6]);
        assert_eq!(m.iter().collect::<Vec<_>>(), [1, 5, 6]);
    }
}
