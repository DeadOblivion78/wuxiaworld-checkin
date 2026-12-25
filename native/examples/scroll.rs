//! How long the frames take while the novel list scrolls:
//! cargo run --release -p checkin-ui --example scroll -- 1920x1080 [novels] [grid]
//! Opens a real window, turns the wheel over the list like a person would and
//! prints the time between frames and the time spent making one.
//! With WW_UI_HZ=200 it goes as if the monitor ran at 200 Hz.

use checkin_ui::ui::{App, Then, Ui};
use checkin_ui::{Snapshot, A};
use serde_json::{json, Value};
use slint::winit_030::{winit::event::WindowEvent as WinitEvent, EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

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
                    .map(|c| json!({ "n": (g * 100 + c).to_string(), "t": "The Quiet Night", "s": if c % 7 == 0 { "l" } else { "o" }, "p": format!("/novel/novel-0/ch-{}", g * 100 + c) }))
                    .collect();
                json!({ "name": format!("Volume {}", g + 1), "index": g + 1, "chapters": chapters })
            })
            .collect();
        then(Ok(json!({ "v": 1, "groups": groups })));
    }
    fn tell(&self, _: &str, _: Value) {}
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

#[cfg(not(windows))]
fn wheel(x: i32, y: i32, down: bool) {
    let (x, y) = (x.to_string(), y.to_string());
    let _ = std::process::Command::new("xdotool").args(["mousemove", &x, &y, "click", if down { "5" } else { "4" }]).spawn();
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

    if args.iter().any(|a| a == "grid") {
        ui.win.global::<A>().invoke_act("grid".into(), "novel-0".into());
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

    let (turn, turns) = (Timer::default(), Rc::new(Cell::new(0)));
    let (ui2, n) = (ui.clone(), turns.clone());
    Timer::single_shot(Duration::from_millis(1500), move || {
        // A notch every 60 ms, down and back up.
        turn.start(TimerMode::Repeated, Duration::from_millis(60), move || {
            let i = n.replace(n.get() + 1);
            let at = ui2.win.window().position();
            wheel(at.x + (w * 0.3) as i32, at.y + (h * 0.6) as i32, i / 20 % 2 == 0);
        });
        std::mem::forget(turn);
    });
    let start = Instant::now();
    Timer::single_shot(Duration::from_millis(6500), || slint::quit_event_loop().unwrap());
    slint::run_event_loop().unwrap();

    let frames = frames.borrow();
    let mut gaps: Vec<f64> = frames
        .windows(2)
        .filter(|f| f[0].duration_since(start) > Duration::from_millis(1700))
        .map(|f| f[1].duration_since(f[0]).as_secs_f64() * 1000.0)
        .collect();
    gaps.sort_by(f64::total_cmp);
    let at = |q: f64| gaps[((gaps.len() - 1) as f64 * q) as usize];
    let mut drawn = DRAWN.take();
    drawn.sort_by(f64::total_cmp);
    let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
    println!("SCROLL {} {w}x{h}, {novels} novels: {:.0} frames a second; between frames: middle {:.1} ms, slowest 5% {:.1} ms, worst {:.1} ms; drawing: middle {:.1} ms, slowest 5% {:.1} ms; refresh by {}", if args.len() > 2 { "grid" } else { "list" }, 1000.0 / mean, at(0.5), at(0.95), at(1.0), drawn[drawn.len() / 2], drawn[drawn.len() * 95 / 100], if checkin_ui::pace::BY_SCREEN.load(std::sync::atomic::Ordering::Relaxed) { "the monitor" } else { "the clock" });
}
