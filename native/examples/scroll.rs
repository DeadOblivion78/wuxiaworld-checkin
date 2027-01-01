//! How long the frames take while the novel list scrolls:
//! cargo run --release -p checkin-ui --example scroll -- 1920x1080 [novels] [grid]
//! Opens a real window, turns the wheel over the list like a person would and
//! prints the time between frames and the time spent making one.
//! `notch` instead of `grid` measures how far one notch goes, then five quick ones.
//! `scan` and `run` measure the header's animation instead, with the app's
//! updates coming in meanwhile.
//! `idle` and `away`: the deck between runs, with the window in focus and not.
//! `locked`: the grid with all its chapters in chains. `unlock`: those being
//! unlocked with keys.
//! On a Mac `pad` after the kind scrolls as a trackpad does.
//! `inside`: the wheel is turned inside the app, which needs no permission.
//! On a Mac `watch` also prints what rate the screen gives, and `ask` asks it
//! for its fastest.
//! With WW_UI_HZ=200 it goes as if the monitor ran at 200 Hz.

use checkin_ui::show::{Show, Step};
use checkin_ui::ui::{clock, App, Then, Ui};
use checkin_ui::unlock::Unlocks;
use checkin_ui::{Snapshot, A, S};
use serde_json::{json, Value};
use slint::winit_030::{winit::event::WindowEvent as WinitEvent, EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// As in the app.
#[global_allocator]
static MEMORY: checkin_ui::big::Big = checkin_ui::big::Big;

thread_local! {
    static DRAWN: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
}

struct Quiet;

impl App for Quiet {
    fn call(&self, cmd: &str, _: Value, then: Then) {
        if cmd != "chapter_map" {
            return;
        }
        let groups: Vec<Value> = (0..20)
            .map(|g| {
                let chapters: Vec<Value> = (1..=100)
                    .map(|c| json!({ "n": (g * 100 + c).to_string(), "t": "The Quiet Night", "s": if c % 7 == 0 || chained() { "l" } else { "o" }, "p": format!("/novel/novel-0/ch-{}", g * 100 + c) }))
                    .collect();
                json!({ "name": format!("Volume {}", g + 1), "index": g + 1, "chapters": chapters })
            })
            .collect();
        then(Ok(json!({ "v": 1, "groups": groups })));
    }
    fn tell(&self, _: &str, _: Value) {}
}

/// Every chapter in the grid is locked.
fn chained() -> bool {
    std::env::args().any(|a| a == "locked" || a == "unlock")
}

/// Forty chapters, about as fast as the site lets them go.
fn unlock(ui: &Rc<Ui>) {
    let run: Rc<RefCell<Unlocks>> = Default::default();
    let path = |i: u64| format!("/novel/novel-0/ch-{}", 1901 + i);
    let mut all = vec![(0, json!({ "do": "begin", "slug": "novel-0", "paths": (0..40).map(path).collect::<Vec<_>>() })), (50, json!({ "do": "keys", "keys": 1234 }))];
    for i in 0..40 {
        all.push((100 + i * 950, json!({ "do": "try", "path": path(i) })));
        all.push((600 + i * 950, json!({ "do": "open", "path": path(i), "keys": 1233 - i })));
    }
    for (at, step) in all {
        let (ui, run, step) = (ui.clone(), run.clone(), serde_json::from_value(step).unwrap());
        Timer::single_shot(Duration::from_millis(1500 + at), move || {
            run.borrow_mut().step(step, clock());
            ui.unlocking(run.borrow().clone());
        });
    }
}

/// A real notch of the mouse wheel, so it goes the way the user's does.
#[cfg(windows)]
fn wheel(x: i32, y: i32, down: bool) {
    #[link(name = "user32")]
    extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn mouse_event(flags: u32, dx: i32, dy: i32, data: i32, extra: usize);
    }
    // SAFETY: plain numbers only.
    unsafe {
        SetCursorPos(x, y);
        mouse_event(0x0800, 0, 0, if down { -120 } else { 120 }, 0);
    }
}

/// Puts the pointer there, as a hand does before it turns the wheel.
#[cfg(windows)]
fn point(x: i32, y: i32) {
    #[link(name = "user32")]
    extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> i32;
    }
    // SAFETY: plain numbers only.
    unsafe { SetCursorPos(x, y) };
}

/// Real scrolling on a Mac. A pointer in points, a delta in notches or, as a
/// trackpad sends it, in pixels.
#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    #[repr(C)]
    struct Point(f64, f64);
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGWarpMouseCursorPosition(to: Point) -> i32;
        fn CGEventCreateScrollWheelEvent2(source: *const c_void, unit: u32, count: u32, y: i32, x: i32, z: i32) -> *mut c_void;
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CFRelease(what: *mut c_void);
    }
    pub fn point(x: i32, y: i32) {
        // SAFETY: plain numbers only.
        unsafe { CGWarpMouseCursorPosition(Point(x as f64, y as f64)) };
    }
    pub fn scroll(delta: i32, pixels: bool) {
        // SAFETY: the event is ours until released.
        unsafe {
            let e = CGEventCreateScrollWheelEvent2(std::ptr::null(), !pixels as u32, 1, delta, 0, 0);
            if !e.is_null() {
                CGEventPost(0, e);
                CFRelease(e);
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn point(x: i32, y: i32) {
    mac::point(x, y);
}

/// With "pad", as a trackpad does it.
#[cfg(target_os = "macos")]
fn wheel(x: i32, y: i32, down: bool) {
    mac::point(x, y);
    let pad = std::env::args().any(|a| a == "pad");
    let by = if pad { 9 } else { 1 };
    mac::scroll(if down { -by } else { by }, pad);
}

#[cfg(not(any(windows, target_os = "macos")))]
fn point(x: i32, y: i32) {
    let _ = std::process::Command::new("xdotool").args(["mousemove", &x.to_string(), &y.to_string()]).spawn();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn wheel(x: i32, y: i32, down: bool) {
    use std::sync::atomic::{AtomicBool, Ordering};
    // winit on X11 takes both the press and the release for a notch, so each
    // notch here is only one of them, in turn.
    static HELD: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
    let half = if HELD[down as usize].fetch_xor(true, Ordering::Relaxed) { "mouseup" } else { "mousedown" };
    let (x, y) = (x.to_string(), y.to_string());
    let _ = std::process::Command::new("xdotool").args(["mousemove", &x, &y, half, if down { "5" } else { "4" }]).spawn();
}

/// What the screen gives to a clock of its own, next to the app's.
#[cfg(target_os = "macos")]
mod link {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
    use objc2_foundation::{ns_string, NSObject, NSRunLoop, NSRunLoopCommonModes};
    use objc2_quartz_core::{CADisplayLink, CAFrameRateRange};
    use std::cell::RefCell;

    thread_local! {
        static TICKS: RefCell<Vec<(f64, f64, f64)>> = const { RefCell::new(Vec::new()) };
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        struct Tick;
        impl Tick {
            #[unsafe(method(tick:))]
            fn tick(&self, l: &CADisplayLink) {
                TICKS.with_borrow_mut(|t| t.push((l.timestamp(), l.targetTimestamp(), l.duration())));
            }
        }
    );

    pub fn start(ask: bool) {
        let mtm = MainThreadMarker::new().unwrap();
        // SAFETY: plain AppKit calls on the main thread.
        unsafe {
            let screen: Option<Retained<NSObject>> = msg_send![objc2::class!(NSScreen), mainScreen];
            let Some(screen) = screen else { return println!("SCREEN none") };
            let most: isize = msg_send![&screen, maximumFramesPerSecond];
            let least: f64 = msg_send![&screen, minimumRefreshInterval];
            let longest: f64 = msg_send![&screen, maximumRefreshInterval];
            let scale: f64 = msg_send![&screen, backingScaleFactor];
            let name: Retained<NSObject> = msg_send![&screen, localizedName];
            let info: Retained<NSObject> = msg_send![objc2::class!(NSProcessInfo), processInfo];
            let low: bool = msg_send![&info, isLowPowerModeEnabled];
            println!("SCREEN {name:?}: up to {most} Hz, a refresh takes {:.2} to {:.2} ms, scale {scale}, low power {}", least * 1000.0, longest * 1000.0, low);
            let to: Retained<Tick> = msg_send![Tick::alloc(mtm), init];
            let l: Retained<CADisplayLink> = msg_send![&screen, displayLinkWithTarget: &*to, selector: sel!(tick:)];
            if ask {
                l.setPreferredFrameRateRange(CAFrameRateRange::new(most as f32, most as f32, most as f32));
            }
            let loops: Retained<NSRunLoop> = NSRunLoop::mainRunLoop();
            l.addToRunLoop_forMode(&loops, NSRunLoopCommonModes);
            std::mem::forget((l, to));
            let _: Option<Retained<AnyObject>> = msg_send![&info, beginActivityWithOptions: 0x00ff_ffffu64, reason: ns_string!("measuring")];
        }
    }

    pub fn report() {
        TICKS.with_borrow(|t| {
            if t.len() < 100 {
                return;
            }
            let t = &t[t.len() / 4..];
            let mean = |f: &dyn Fn(&(f64, f64, f64)) -> f64| t.iter().map(f).sum::<f64>() / t.len() as f64 * 1000.0;
            let rate = (t.len() - 1) as f64 / (t[t.len() - 1].0 - t[0].0);
            println!("LINK {rate:.1} ticks a second; the next picture due after {:.2} ms, the fastest is {:.2} ms", mean(&|t| t.1 - t.0), mean(&|t| t.2));
        });
    }
}

/// Processor time used so far, in ms.
#[cfg(unix)]
fn used() -> f64 {
    #[repr(C)]
    #[derive(Default)]
    struct Usage([i64; 18]);
    extern "C" {
        fn getrusage(who: i32, to: *mut Usage) -> i32;
    }
    let mut u = Usage::default();
    // SAFETY: the struct is as big as the system's.
    unsafe { getrusage(0, &mut u) };
    let part = |i: usize| u.0[i] as f64 * 1000.0 + (u.0[i + 1] as u32) as f64 / 1000.0;
    part(0) + part(2)
}
#[cfg(not(unix))]
fn used() -> f64 {
    0.0
}

/// Turns the wheel without the system.
fn turn_inside(ui: &Ui, w: f32, h: f32, by: f32) {
    use slint::platform::WindowEvent;
    use slint::winit_030::winit::event::{DeviceId, MouseScrollDelta, TouchPhase};
    let win = ui.win.window();
    let pad = by.abs() < 20.0;
    let delta = if pad { MouseScrollDelta::PixelDelta((0.0, by as f64).into()) } else { MouseScrollDelta::LineDelta(0.0, by / 60.0) };
    let _ = ui.pace.event(&WinitEvent::MouseWheel { device_id: DeviceId::dummy(), delta, phase: TouchPhase::Moved });
    let s = win.scale_factor();
    // The window may be smaller than it was asked to be.
    let (w, h) = (w.min(win.size().width as f32), h.min(win.size().height as f32));
    let position = slint::LogicalPosition::new(w * 0.3 / s, h * 0.6 / s);
    let _ = win.dispatch_event_with_result(WindowEvent::PointerMoved { position });
    let _ = win.dispatch_event_with_result(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: by });
}

/// Cover pictures in the size the site has them.
fn covers(dir: &std::path::Path) {
    for n in 0..8u32 {
        let img = image::RgbImage::from_fn(300, 420, |x, y| image::Rgb([(x * (n + 1) / 2) as u8, (y / 2) as u8, ((x ^ y) + n * 30) as u8]));
        img.save(dir.join(format!("scroll-{n}.png"))).unwrap();
    }
}

/// Novels with everything a row can show.
fn sample(novels: usize) -> Value {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let hour = 3_600_000;
    let stories: Vec<Value> = (0..novels)
        .map(|i| {
            json!({
                "slug": format!("novel-{i}"), "title": format!("The Long Name of Novel Number {i}"), "enabled": i % 6 != 5,
                "favorite": i < 2, "coverFile": format!("scroll-{}.png", i % 8), "totalChapters": 1200, "chaptersFree": 150, "chaptersOwned": 266, "chaptersLocked": 784,
                "chapterStatus": "owned", "chapterLabel": format!("Chapter {}: The Quiet Night", 100 + i),
                "chapterUrl": format!("https://www.wuxiaworld.com/novel/novel-{i}/ch-{}", 100 + i),
                "nextStatus": "l", "nextLocked": true, "gaps": 3, "nextGap": "82", "freePerPeriod": 2, "freePeriodHours": 23,
                "freeAtMs": now + hour * (i as i64 % 22 + 1), "chapterMapAtMs": now, "readToday": i % 4,
            })
        })
        .collect();
    json!({
        "now": now,
        "settings": { "appMode": "window", "intervalValue": 5, "intervalUnit": "hours", "dwellSeconds": 6, "fillGaps": true },
        "stories": stories,
        "status": { "loggedIn": true, "keys": 1234, "resetAtMs": now + 7 * hour, "log": [] },
    })
}

/// What the app says during a scan or a run, and when, in ms.
fn steps(kind: &str, novels: usize) -> Vec<(u64, Value)> {
    let slugs: Vec<String> = (0..novels).map(|i| format!("novel-{i}")).collect();
    let mut all = vec![];
    if kind == "scan" {
        all.push((0, json!({ "do": "scan", "novels": slugs })));
        for (i, s) in slugs.iter().enumerate() {
            let (at, i) = (i as u64 * 3000 / novels as u64, i as u32);
            all.push((at, json!({ "do": "start", "slug": s })));
            all.push((at + 350, json!({ "do": "done", "slug": s, "ok": i % 9 != 8, "free": if i % 3 == 0 { 0 } else { 2 } })));
        }
        all.push((3500, json!({ "do": "end", "ok": true })));
    } else {
        all.push((0, json!({ "do": "run", "goal": 5, "read": 0, "paid": [], "novels": slugs, "keys": 1200, "today": 8, "week": [8, 8] })));
        all.extend(slugs.iter().map(|s| (300, json!({ "do": "asked", "slug": s, "free": 2 }))));
        all.push((400, json!({ "do": "plan", "cards": &slugs[..5] })));
        for i in 0..5 {
            let at = 900 + i as u64 * 1100;
            all.push((at, json!({ "do": "unlock", "slug": slugs[i] })));
            all.push((at + 100, json!({ "do": "opened", "ok": true, "ms": 600 })));
            all.push((at + 700, json!({ "do": "read" })));
            if i == 1 || i == 4 {
                all.push((at + 800, json!({ "do": "paid", "goal": i + 1, "keys": 2 })));
            }
        }
        all.push((900 + 5 * 1100, json!({ "do": "end", "ok": true })));
    }
    all.sort_by_key(|s| s.0);
    all
}

/// Plays it, with an update of the novels every 250 ms as in a real scan.
fn play(ui: &Rc<Ui>, kind: &str, novels: usize) {
    let show: Rc<RefCell<Show>> = Default::default();
    for (at, step) in steps(kind, novels) {
        let (ui, show, step) = (ui.clone(), show.clone(), serde_json::from_value::<Step>(step).unwrap());
        Timer::single_shot(Duration::from_millis(1500 + at), move || {
            show.borrow_mut().step(step.clone(), clock());
            ui.play(show.borrow().clone());
        });
    }
    for i in 0..18 {
        let ui = ui.clone();
        Timer::single_shot(Duration::from_millis(1500 + i * 250), move || {
            let mut v = sample(novels);
            v["status"]["running"] = json!(true);
            v["status"]["phase"] = json!(format!("Refreshing {i}/{novels}"));
            v["stories"][i as usize % novels]["chapterLabel"] = json!(format!("Chapter {}: Another Night", 300 + i));
            ui.apply(Rc::new(Snapshot::parse(v).unwrap()));
        });
    }
}

fn notches(ui: &Rc<Ui>, w: f32, h: f32, frames: &RefCell<Vec<Instant>>) {
    let track: Rc<RefCell<Vec<(Instant, f32)>>> = Default::default();
    let (seen, ui2) = (track.clone(), ui.clone());
    let look = Timer::default();
    look.start(TimerMode::Repeated, Duration::from_millis(1), move || {
        let (mut t, y) = (seen.borrow_mut(), -ui2.win.global::<S>().get_glided());
        if t.last().is_none_or(|l| l.1 != y) {
            t.push((Instant::now(), y));
        }
    });
    let at = ui.win.window().position();
    let (x, y) = (at.x + (w * 0.3) as i32, at.y + (h * 0.6) as i32);
    // "jump": the pointer arrives with the first notch.
    if !std::env::args().any(|a| a == "jump") {
        Timer::single_shot(Duration::from_millis(1200), move || point(x, y));
    }
    for ms in [1500, 3000, 3050, 3100, 3150, 3200] {
        Timer::single_shot(Duration::from_millis(ms), move || wheel(x, y, true));
    }
    let start = Instant::now();
    Timer::single_shot(Duration::from_millis(4500), || slint::quit_event_loop().unwrap());
    slint::run_event_loop().unwrap();
    let t = track.borrow();
    let part = |from: u64, to: u64| -> Vec<(f32, f32)> {
        t.iter().map(|(i, y)| (i.duration_since(start).as_secs_f32() * 1000.0, *y)).filter(|p| p.0 > from as f32 && p.0 < to as f32).collect()
    };
    let (one, five) = (part(1400, 2900), part(2900, 4500));
    let end = |p: &[(f32, f32)]| p.last().map_or(0.0, |p| p.1);
    let took = |p: &[(f32, f32)]| if p.is_empty() { 0.0 } else { p[p.len() - 1].0 - p[0].0 };
    let back = five.windows(2).any(|p| p[1].1 < p[0].1);
    println!("NOTCH {w}x{h}: one goes {:.0} px in {:.0} ms and {} steps; five quick ones {:.0} px in {:.0} ms, {}; first frame at {:.0} ms", end(&one), took(&one), one.len(), end(&five) - end(&one), took(&five), if back { "with a step back" } else { "always forward" }, frames.borrow().first().map_or(-1.0, |f| f.saturating_duration_since(start).as_secs_f32() * 1000.0));
    if std::env::var_os("TRACK").is_some() {
        println!("{one:.0?}\n{five:.0?}");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (w, h) = args.first().map_or("1920x1080", |a| a.as_str()).split_once('x').unwrap();
    let (w, h): (f32, f32) = (w.parse().unwrap(), h.parse().unwrap());
    let novels = args.get(1).map_or(40, |a| a.parse().unwrap());
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select().unwrap();
    let dir = std::env::temp_dir().join("wuxia-scroll");
    std::fs::create_dir_all(&dir).unwrap();
    covers(&dir);
    let ui = Ui::new(Rc::new(Quiet), dir, false, "Segoe UI").unwrap();
    ui.win.window().set_size(slint::PhysicalSize::new(w as u32, h as u32));
    // In the corner, so the wheel reaches a window bigger than the screen.
    ui.win.window().set_position(slint::PhysicalPosition::new(0, 0));
    ui.apply(Rc::new(Snapshot::parse(sample(novels)).unwrap()));
    ui.fit();
    ui.win.show().unwrap();
    ui.set_live(true);

    if args.iter().any(|a| a == "grid") || chained() {
        ui.win.global::<A>().invoke_act("grid".into(), "novel-0".into());
    }
    if chained() {
        for g in 15..20 {
            ui.win.global::<A>().invoke_act("grid-group".into(), slint::format!("{g}"));
        }
        // From the top, not from the chapter being read.
        let ui = ui.clone();
        Timer::single_shot(Duration::from_millis(700), move || ui.win.global::<S>().set_grid_y(0.0));
    }

    let frames: Rc<RefCell<Vec<Instant>>> = Default::default();
    let seen = frames.clone();
    let pace = ui.pace.clone();
    ui.win.window().on_winit_window_event(move |_, e| {
        let go = pace.event(e);
        // A drawing put off until the refresh isn't a frame.
        if matches!(e, WinitEvent::RedrawRequested) && matches!(go, EventResult::Propagate) {
            let begun = Instant::now();
            seen.borrow_mut().push(begun);
            // Runs right after the drawing this event starts.
            let _ = slint::invoke_from_event_loop(move || DRAWN.with_borrow_mut(|d| d.push(begun.elapsed().as_secs_f64() * 1000.0)));
        }
        go
    });

    if args.iter().any(|a| a == "notch") {
        return notches(&ui, w, h, &frames);
    }

    let kind = args.get(2).map_or("list", |a| a.as_str()).to_string();
    let grid = kind == "grid" || kind == "locked";
    let wheels = !matches!(kind.as_str(), "scan" | "run" | "idle" | "away" | "unlock");
    match kind.as_str() {
        "scan" | "run" => play(&ui, &kind, novels),
        "unlock" => unlock(&ui),
        "idle" | "away" => ui.set_focus(kind == "idle"),
        _ => {}
    }
    let (turn, turns) = (Timer::default(), Rc::new(Cell::new(0)));
    let (ui2, n) = (ui.clone(), turns.clone());
    Timer::single_shot(Duration::from_millis(1500), move || {
        if !wheels {
            return;
        }
        // A notch every 60 ms, down and back up. The sample's grid is short: turn
        // before its end, where there's nothing to draw.
        let pad = std::env::args().any(|a| a == "pad");
        let run = if grid { 5 } else if pad { 150 } else { 20 };
        turn.start(TimerMode::Repeated, Duration::from_millis(if pad { 8 } else { 60 }), move || {
            let i = n.replace(n.get() + 1);
            let down = i / run % 2 == 0;
            if std::env::args().any(|a| a == "inside") {
                return turn_inside(&ui2, w, h, if pad { 9.0 } else { 60.0 } * if down { -1.0 } else { 1.0 });
            }
            let at = ui2.win.window().position();
            wheel(at.x + (w * 0.3) as i32, at.y + (h * 0.6) as i32, down);
        });
        std::mem::forget(turn);
    });
    let start = Instant::now();
    #[cfg(target_os = "macos")]
    {
        *softbuffer::FRAMES.lock().unwrap() = Some(vec![]);
        if args.iter().any(|a| a == "watch" || a == "ask") {
            let ask = args.iter().any(|a| a == "ask");
            Timer::single_shot(Duration::from_millis(1000), move || link::start(ask));
        }
    }
    let busy = Rc::new(Cell::new(0.0));
    let to = busy.clone();
    Timer::single_shot(Duration::from_millis(1700), move || to.set(used()));
    Timer::single_shot(Duration::from_millis(6500), || slint::quit_event_loop().unwrap());
    slint::run_event_loop().unwrap();

    let busy = used() - busy.get();
    let size = ui.win.window().size();
    // On a Mac frames are drawn without an event, so they are counted where
    // they are handed to the screen.
    #[cfg(target_os = "macos")]
    {
        link::report();
        let made = softbuffer::FRAMES.lock().unwrap().take().unwrap();
        *frames.borrow_mut() = made.iter().map(|f| f.0).collect();
        let mut handing: Vec<f64> = made.iter().map(|f| f.2.duration_since(f.1).as_secs_f64() * 1000.0).collect();
        handing.sort_by(f64::total_cmp);
        println!("HANDING to the screen: middle {:.1} ms, slowest 5% {:.1} ms", handing[handing.len() / 2], handing[handing.len() * 95 / 100]);
        DRAWN.set(made.iter().map(|f| f.2.duration_since(f.0).as_secs_f64() * 1000.0).collect());
    }
    let frames = frames.borrow();
    let mut gaps: Vec<f64> = frames
        .windows(2)
        .filter(|f| f[0].duration_since(start) > Duration::from_millis(1700))
        .map(|f| f[1].duration_since(f[0]).as_secs_f64() * 1000.0)
        .collect();
    if gaps.is_empty() {
        return println!("SCROLL nothing moved");
    }
    gaps.sort_by(f64::total_cmp);
    let at = |q: f64| gaps[((gaps.len() - 1) as f64 * q) as usize];
    let mut drawn = DRAWN.take();
    drawn.sort_by(f64::total_cmp);
    println!("{} frames, {:.0} ms of drawing in 4.8 s; processor {:.0} ms, {:.2} ms per frame; the window is really {}x{}", gaps.len() + 1, drawn.iter().sum::<f64>(), busy, busy / (gaps.len() + 1) as f64, size.width, size.height);
    let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
    println!("SCROLL {} {w}x{h}, {novels} novels: {:.0} frames a second; between frames: middle {:.1} ms, slowest 5% {:.1} ms, worst {:.1} ms; drawing: middle {:.1} ms, slowest 5% {:.1} ms; refresh by {}", kind, 1000.0 / mean, at(0.5), at(0.95), at(1.0), drawn[drawn.len() / 2], drawn[drawn.len() * 95 / 100], if checkin_ui::pace::BY_SCREEN.load(std::sync::atomic::Ordering::Relaxed) { "the monitor" } else { "the clock" });
}
