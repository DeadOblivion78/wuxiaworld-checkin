//! Shows a window filled from a JSON snapshot and saves a picture of it:
//! cargo run --example preview -- snap.json 1280x820 out.png [step ...]
//! A step is what a click would do, such as `tab=settings`, `act:grid=slug`
//! `query=text`, `size=1000x700`, `y=-300` (scrolls the grid) or `wait=900`.

use checkin_ui::ui::{App, Then, Ui};
use checkin_ui::{Snapshot, A, S};
use serde_json::{json, Value};
use slint::{ComponentHandle, Timer};
use std::rc::Rc;
use std::time::Duration;

struct Fake(Value);

impl App for Fake {
    fn call(&self, cmd: &str, args: Value, then: Then) {
        eprintln!("call {cmd} {args}");
        then(Ok(if cmd == "chapter_map" { self.0["_map"].clone() } else { json!("ok") }));
    }
    fn tell(&self, event: &str, args: Value) {
        eprintln!("tell {event} {args}");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&args[0]).unwrap()).unwrap();
    let (w, h) = args[1].split_once('x').unwrap();
    let covers = std::path::Path::new(&args[0]).parent().unwrap().join("covers");
    let menu = args.iter().any(|a| a == "menu");
    let ui = Ui::new(Rc::new(Fake(v.clone())), covers, menu, "Inter").unwrap();
    ui.win.window().set_size(slint::LogicalSize::new(w.parse().unwrap(), h.parse().unwrap()));
    ui.apply(Rc::new(Snapshot::parse(v).unwrap()));
    ui.fit();
    ui.win.show().unwrap();
    ui.set_live(true);
    let (ui2, out) = (ui.clone(), args[2].clone());
    let steps: Vec<String> = args[3..].to_vec();
    Timer::single_shot(Duration::from_millis(600), move || {
        go(ui2, steps, out);
    });
    slint::run_event_loop().unwrap();
}

/// Takes the steps one by one, then the picture.
fn go(ui2: Rc<Ui>, mut steps: Vec<String>, out: String) {
    while !steps.is_empty() {
        let s = steps.remove(0);
        let Some((k, v)) = s.split_once('=') else { continue };
        match k {
            "wait" => {
                let ms = v.parse().unwrap();
                return Timer::single_shot(Duration::from_millis(ms), move || go(ui2, steps, out));
            }
            "size" => {
                let (w, h) = v.split_once('x').unwrap();
                ui2.win.window().set_size(slint::LogicalSize::new(w.parse().unwrap(), h.parse().unwrap()));
            }
            "y" => ui2.win.global::<S>().set_grid_y(v.parse().unwrap()),
            "tab" => ui2.win.global::<S>().set_tab(v.into()),
            "query" => {
                ui2.win.global::<S>().set_query(v.into());
                ui2.win.global::<A>().invoke_text("search".into(), "".into(), v.into());
            }
            _ => ui2.win.global::<A>().invoke_act(k.trim_start_matches("act:").into(), v.into()),
        }
    }
    Timer::single_shot(Duration::from_millis(700), move || {
        let px = ui2.win.window().take_snapshot().unwrap();
        image::save_buffer(&out, px.as_bytes(), px.width(), px.height(), image::ColorType::Rgba8).unwrap();
        slint::quit_event_loop().unwrap();
    });
}
