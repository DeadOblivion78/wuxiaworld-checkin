//! The window process: started by the app as `<exe> --ui`, it reads what to
//! show from stdin, one JSON message per line, and writes back what the user
//! did. It ends when the app does, or a while after its windows are closed.

use crate::model::Snapshot;
use crate::place::{self, Rect, Screen};
use crate::show::{Show, Step};
use crate::ui::{self, App, Then, Ui};
use crate::unlock::{self, Unlocks};
use serde::Deserialize;
use serde_json::{json, Value};
use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::{Key, ModifiersState};

/// The process stays this long after the last window is hidden, so opening it
/// again is instant; then its memory is freed.
const IDLE: Duration = Duration::from_secs(5 * 60);

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Geom {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "t", rename_all = "kebab-case")]
enum Msg {
    /// First of all: where the cover images are.
    Init { covers: PathBuf },
    State { snap: Value },
    /// A step of a scan or run, `ago` ms ago, for the header's animation.
    Step { step: Step, ago: i64 },
    /// The same for chapters being unlocked with keys, for the chapter grid.
    Unlock { step: unlock::Step, ago: i64 },
    /// Show the main window (or popup). `toggle`: hide it if it's there.
    Main { window: bool, toggle: bool, focus: bool, anchor: Option<Rect>, geom: Option<Geom> },
    CloseMain,
    /// Show the right-click menu, or hide it if it's there.
    Menu { anchor: Option<Rect> },
    HideMenu,
    Res { id: u64, ok: Option<Value>, err: Option<String> },
}

/// Commands to the app and the answers still to come.
#[derive(Default)]
struct Pipe {
    next: Cell<u64>,
    waiting: RefCell<HashMap<u64, Then>>,
    shell: RefCell<Weak<Shell>>,
}

impl Pipe {
    fn write(&self, v: Value) {
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{v}").and_then(|_| out.flush()).is_err() {
            // The app is gone.
            let _ = slint::quit_event_loop();
        }
    }
    fn event(&self, name: &str, args: Value) {
        self.write(json!({ "event": name, "args": args }));
    }
}

impl App for Pipe {
    fn call(&self, cmd: &str, args: Value, then: Then) {
        let id = self.next.get() + 1;
        self.next.set(id);
        self.waiting.borrow_mut().insert(id, then);
        self.write(json!({ "id": id, "cmd": cmd, "args": args }));
    }
    fn tell(&self, event: &str, args: Value) {
        let shell = self.shell.borrow().upgrade();
        match (event, shell) {
            ("escape", Some(s)) if args["menu"] == true => s.hide_menu(),
            ("escape", Some(s)) => s.close_main(),
            ("open-app", Some(s)) => {
                s.hide_menu();
                self.event(event, args);
            }
            _ => self.event(event, args),
        }
    }
}

struct Main {
    ui: Rc<Ui>,
    window: bool,
}

struct Shell {
    pipe: Rc<Pipe>,
    covers: RefCell<PathBuf>,
    font: &'static str,
    snap: RefCell<Option<Rc<Snapshot>>>,
    /// The animation as it is now, for a window opened halfway.
    show: RefCell<Show>,
    unlocks: RefCell<Unlocks>,
    main: RefCell<Option<Main>>,
    menu: RefCell<Option<Rc<Ui>>>,
    menu_shown: Cell<bool>,
    idle: Timer,
    moved: Timer,
    left: Timer,
    menu_left: Timer,
    /// The keys held down, for Command+W.
    held: Cell<ModifiersState>,
    /// When the main window was last closed.
    closed: Cell<Option<Instant>>,
    me: Weak<Shell>,
}

/// Windows 11's own interface font, or Segoe UI before it.
fn font() -> &'static str {
    if cfg!(target_os = "macos") {
        return ".AppleSystemUIFont";
    }
    if !cfg!(windows) {
        return "Inter";
    }
    let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    if fonts.join("SegUIVar.ttf").exists() { "Segoe UI Variable Text" } else { "Segoe UI" }
}

fn screens(w: &winit::window::Window) -> Vec<Screen> {
    w.available_monitors()
        .map(|m| {
            let (p, s) = (m.position(), m.size());
            Screen { x: p.x as f64, y: p.y as f64, w: s.width as f64, h: s.height as f64, scale: m.scale_factor() }
        })
        .collect()
}

impl Shell {
    fn handle(&self, msg: Msg) {
        match msg {
            Msg::Init { covers } => *self.covers.borrow_mut() = covers,
            Msg::State { snap } => match Snapshot::parse(snap) {
                Ok(s) => {
                    let s = Rc::new(s);
                    *self.snap.borrow_mut() = Some(s.clone());
                    // Clones, so a window may close while it's being updated.
                    let main = self.main.borrow().as_ref().map(|m| m.ui.clone());
                    let menu = self.menu.borrow().clone();
                    for ui in main.into_iter().chain(menu) {
                        ui.apply(s.clone());
                    }
                }
                Err(e) => self.pipe.event("problem", json!({ "text": format!("couldn't read the app's state: {e}") })),
            },
            Msg::Step { step, ago } => {
                let at = ui::clock() - ago.max(0) as f64 / 1000.0;
                self.show.borrow_mut().step(step, at);
                let main = self.main.borrow().as_ref().map(|m| m.ui.clone());
                if let Some(ui) = main {
                    ui.play(self.show.borrow().clone());
                }
            }
            Msg::Unlock { step, ago } => {
                let at = ui::clock() - ago.max(0) as f64 / 1000.0;
                self.unlocks.borrow_mut().step(step, at);
                let main = self.main.borrow().as_ref().map(|m| m.ui.clone());
                if let Some(ui) = main {
                    ui.unlocking(self.unlocks.borrow().clone());
                }
            }
            Msg::Main { window, toggle, focus, anchor, geom } => self.show_main(window, toggle, focus, anchor, geom),
            Msg::CloseMain => self.close_main(),
            Msg::Menu { anchor } => {
                if self.menu_shown.get() { self.hide_menu() } else { self.show_menu(anchor) }
            }
            Msg::HideMenu => self.hide_menu(),
            Msg::Res { id, ok, err } => {
                let then = self.pipe.waiting.borrow_mut().remove(&id);
                if let Some(then) = then {
                    then(match err {
                        Some(e) => Err(e),
                        None => Ok(ok.unwrap_or(Value::Null)),
                    });
                }
            }
        }
    }

    fn new_ui(&self, menu: bool) -> Option<Rc<Ui>> {
        let made = Ui::new(self.pipe.clone(), self.covers.borrow().clone(), menu, self.font);
        match made {
            Ok(ui) => {
                if let Some(s) = self.snap.borrow().clone() {
                    ui.apply(s);
                }
                if !menu {
                    ui.play(self.show.borrow().clone());
                    if !self.unlocks.borrow().over(ui::clock()) {
                        ui.unlocking(self.unlocks.borrow().clone());
                    }
                }
                Some(ui)
            }
            Err(e) => {
                self.pipe.event("problem", json!({ "text": format!("couldn't open the window: {e}") }));
                None
            }
        }
    }

    /// Anything in front counts as the new day being seen, and so does a
    /// click or a key in a window that already was.
    fn watch(&self, ui: &Rc<Ui>, menu: bool) {
        let me = self.me.clone();
        let pace = ui.pace.clone();
        ui.win.window().on_winit_window_event(move |_, e| {
            let Some(shell) = me.upgrade() else { return EventResult::Propagate };
            match e {
                WindowEvent::ModifiersChanged(m) => shell.held.set(m.state()),
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && closes(&event.logical_key, shell.held.get()) => {
                    // Not while this window's own event is being handled.
                    let _ = slint::spawn_local(async move { if menu { shell.hide_menu() } else { shell.close_main() } });
                    return EventResult::PreventDefault;
                }
                WindowEvent::Focused(on) => shell.focused(menu, *on),
                WindowEvent::MouseInput { state: ElementState::Pressed, .. } | WindowEvent::KeyboardInput { .. } => {
                    if shell.snap.borrow().as_ref().is_some_and(|s| s.status.reset_badge.is_some()) {
                        shell.pipe.event("seen", json!({}));
                    }
                }
                WindowEvent::Moved(_) | WindowEvent::Resized(_) if !menu => shell.main_moved(),
                _ => {}
            }
            pace.event(e)
        });
    }

    fn focused(&self, menu: bool, on: bool) {
        if let Some(m) = self.main.borrow().as_ref().filter(|_| !menu) {
            m.ui.set_focus(on);
        }
        self.pipe.event("focus", json!({ "win": if menu { "menu" } else { "main" }, "on": on }));
        let timer = if menu { &self.menu_left } else { &self.left };
        if on {
            return timer.stop();
        }
        // Click-away closes the popup and the menu, not the regular window.
        if !menu && self.main.borrow().as_ref().is_none_or(|m| m.window) {
            return;
        }
        let me = self.me.clone();
        timer.start(TimerMode::SingleShot, Duration::from_millis(if menu { 120 } else { 150 }), move || {
            let Some(s) = me.upgrade() else { return };
            if menu { s.hide_menu() } else { s.close_main() }
        });
    }

    // ---------------------------------------------------------------- main --

    fn show_main(&self, window: bool, toggle: bool, focus: bool, anchor: Option<Rect>, geom: Option<Geom>) {
        let now = self.main.borrow().as_ref().map(|m| (m.ui.clone(), m.window));
        match now {
            Some((ui, w)) if w == window => {
                if toggle && !window {
                    return self.close_main();
                }
                ui.win.window().with_winit_window(|w| {
                    w.set_minimized(false);
                    w.focus_window();
                });
                return;
            }
            Some(_) => self.close_main(),
            None => {}
        }
        let Some(ui) = self.new_ui(false) else { return };
        self.idle.stop();
        ui.win.set_frameless(!window);
        ui.win.set_on_top(!window);
        self.watch(&ui, false);
        let me = self.me.clone();
        ui.win.window().on_close_requested(move || {
            if let Some(s) = me.upgrade() {
                s.close_main();
            }
            CloseRequestResponse::HideWindow
        });
        *self.main.borrow_mut() = Some(Main { ui: ui.clone(), window });
        self.pipe.event("shown", json!({ "win": "main" }));
        self.open(&ui, false, focus, move |ui, w| {
            let all = screens(w);
            if !window {
                skip_taskbar(w);
                let here = w.current_monitor().map(|m| m.position()).map(|p| (p.x as f64, p.y as f64));
                return put(ui, place::popup(anchor, &all, here, (380.0, 600.0)));
            }
            w.set_theme(Some(winit::window::Theme::Dark));
            // The size and place it had last time, if that's still on a screen.
            let g = geom.filter(|g| g.width >= 360.0 && g.height >= 520.0);
            let (gw, gh) = g.map_or_else(|| place::first_size(all.first()), |g| (g.width, g.height));
            match g.filter(|g| place::on_screen(&all, g.x, g.y)) {
                Some(g) => ui.win.window().set_position(slint::PhysicalPosition::new(g.x, g.y)),
                None => {
                    if let Some(s) = all.first() {
                        let (x, y) = place::center(s, (gw, gh));
                        ui.win.window().set_position(slint::PhysicalPosition::new(x, y));
                    }
                }
            }
            ui.win.window().set_size(slint::LogicalSize::new(gw as f32, gh as f32));
            if g.is_some_and(|g| g.maximized) {
                ui.win.window().set_maximized(true);
            }
        });
    }

    fn close_main(&self) {
        self.left.stop();
        self.moved.stop();
        let Some(m) = self.main.borrow_mut().take() else { return };
        self.closed.set(Some(Instant::now()));
        m.ui.set_live(false);
        let _ = m.ui.win.hide();
        self.pipe.event("closed", json!({ "win": "main" }));
        self.rest();
        // Dropped once the click, key or timer that closed it is done: its own
        // timers can't go while one is being handled.
        let _ = slint::spawn_local(async move { drop(m) });
    }

    /// Saves the size and place half a second after it stops moving, and
    /// stops the countdowns while it's minimized.
    fn main_moved(&self) {
        let Some((ui, true)) = self.main.borrow().as_ref().map(|m| (m.ui.clone(), m.window)) else { return };
        let small = ui.win.window().with_winit_window(|w| w.is_minimized().unwrap_or(false)).unwrap_or(false);
        ui.set_live(!small);
        let (pipe, ui) = (self.pipe.clone(), Rc::downgrade(&ui));
        self.moved.start(TimerMode::SingleShot, Duration::from_millis(500), move || {
            let Some(ui) = ui.upgrade() else { return };
            ui.win.window().with_winit_window(|w| {
                if w.is_minimized().unwrap_or(false) || w.is_visible() == Some(false) {
                    return;
                }
                let Ok(p) = w.outer_position() else { return };
                let s = w.inner_size().to_logical::<f64>(w.scale_factor());
                pipe.event("geom", json!({ "x": p.x, "y": p.y, "width": s.width, "height": s.height, "maximized": w.is_maximized() }));
            });
        });
    }

    // ---------------------------------------------------------------- menu --

    fn show_menu(&self, anchor: Option<Rect>) {
        let kept = self.menu.borrow().clone();
        let Some(ui) = kept.or_else(|| self.new_ui(true)) else { return };
        if self.menu.borrow().is_none() {
            ui.win.set_frameless(true);
            ui.win.set_on_top(true);
            self.watch(&ui, true);
            *self.menu.borrow_mut() = Some(ui.clone());
        }
        self.idle.stop();
        self.menu_shown.set(true);
        self.open(&ui, true, true, move |ui, w| {
            skip_taskbar(w);
            let all = screens(w);
            let here = w.current_monitor().map(|m| m.position()).map(|p| (p.x as f64, p.y as f64));
            put(ui, place::menu(anchor, &all, here));
        });
        self.pipe.event("shown", json!({ "win": "menu" }));
    }

    fn hide_menu(&self) {
        self.menu_left.stop();
        if !self.menu_shown.replace(false) {
            return;
        }
        let Some(ui) = self.menu.borrow().clone() else { return };
        ui.set_live(false);
        let _ = ui.win.hide();
        ui.reset();
        self.pipe.event("closed", json!({ "win": "menu" }));
        self.rest();
    }

    /// Sizes and places the window before it's first drawn, then shows it.
    fn open(&self, ui: &Rc<Ui>, menu: bool, focus: bool, set_up: impl FnOnce(&Ui, &winit::window::Window) + 'static) {
        let (ui, pipe, me) = (ui.clone(), self.pipe.clone(), self.me.clone());
        let task = slint::spawn_local(async move {
            let made = ui.win.window().winit_window().await;
            match made {
                Ok(w) => set_up(&ui, &w),
                Err(e) => pipe.event("problem", json!({ "text": format!("couldn't place the window: {e}") })),
            }
            // Closed again before it was ready.
            let wanted = me.upgrade().is_some_and(|s| match menu {
                true => s.menu_shown.get(),
                false => s.main.borrow().as_ref().is_some_and(|m| Rc::ptr_eq(&m.ui, &ui)),
            });
            if !wanted {
                return;
            }
            ui.fit();
            if let Err(e) = ui.win.show() {
                return pipe.event("problem", json!({ "text": format!("couldn't show the window: {e}") }));
            }
            ui.set_live(true);
            if focus {
                ui.win.window().with_winit_window(|w| w.focus_window());
            }
        });
        if let Err(e) = task {
            self.pipe.event("problem", json!({ "text": format!("couldn't open the window: {e}") }));
        }
    }

    /// The user's own Quit ends the whole app. Another app's does too, but not
    /// when it follows the window being closed: closing only closes it.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn asked_to_quit(&self, user: bool) {
        let open = self.main.borrow().is_some();
        match on_quit(user, open, self.closed.get().map(|c| c.elapsed())) {
            Quit::All => self.pipe.event("quit", json!({})),
            Quit::Window if !self.menu_shown.get() => {
                self.pipe.event("resting", json!({}));
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    }

    /// Nothing on screen: end the process after a while.
    fn rest(&self) {
        if self.main.borrow().is_some() || self.menu_shown.get() {
            return;
        }
        let pipe = self.pipe.clone();
        self.idle.start(TimerMode::SingleShot, idle(), move || {
            pipe.event("resting", json!({}));
            let _ = slint::quit_event_loop();
        });
    }
}

#[derive(PartialEq, Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum Quit {
    /// The whole app.
    All,
    /// Only this process: the app stays in the menu bar.
    Window,
    Nothing,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn on_quit(user: bool, open: bool, closed: Option<Duration>) -> Quit {
    match (user, open) {
        (true, _) => Quit::All,
        (false, false) => Quit::Window,
        // Meant for the window before this one: opened again meanwhile.
        (false, true) if closed.is_some_and(|c| c < Duration::from_secs(10)) => Quit::Nothing,
        (false, true) => Quit::All,
    }
}

/// Command+W, as in every Mac app. Command+Q comes with the Mac's own menu and
/// quits the whole app (dock.rs).
fn closes(key: &Key, held: ModifiersState) -> bool {
    cfg!(target_os = "macos") && held == ModifiersState::SUPER && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("w"))
}

/// Tests can't wait five minutes.
fn idle() -> Duration {
    let ms = cfg!(debug_assertions).then(|| std::env::var("WW_UI_IDLE_MS").ok()?.parse().ok()).flatten();
    ms.map_or(IDLE, Duration::from_millis)
}

fn put(ui: &Ui, spot: place::Spot) {
    // Placed first: a screen with another scale then sizes it right.
    if let Some((x, y)) = spot.at {
        ui.win.window().set_position(slint::PhysicalPosition::new(x, y));
    }
    ui.win.window().set_size(slint::LogicalSize::new(spot.size.0 as f32, spot.size.1 as f32));
}

fn skip_taskbar(w: &winit::window::Window) {
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowExtWindows;
        w.set_skip_taskbar(true);
    }
    #[cfg(not(windows))]
    let _ = w;
}

/// Runs the windows until the app closes our stdin or they've been idle.
pub fn run() -> Result<(), slint::PlatformError> {
    let backend = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into());
    // The Dock icon and the menus are this process's. The app's Info.plist asks
    // for neither, for the process in the menu bar.
    #[cfg(target_os = "macos")]
    let backend = {
        use slint::winit_030::winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        let mut events = slint::winit_030::winit::event_loop::EventLoop::with_user_event();
        events.with_activation_policy(ActivationPolicy::Regular);
        backend.with_winit_event_loop_builder(events)
    };
    backend.select()?;
    let pipe = Rc::new(Pipe::default());
    let shell = Rc::new_cyclic(|me| Shell {
        pipe: pipe.clone(),
        covers: Default::default(),
        font: font(),
        snap: Default::default(),
        show: Default::default(),
        unlocks: Default::default(),
        main: Default::default(),
        menu: Default::default(),
        menu_shown: Default::default(),
        idle: Default::default(),
        moved: Default::default(),
        left: Default::default(),
        menu_left: Default::default(),
        held: Default::default(),
        closed: Default::default(),
        me: me.clone(),
    });
    *pipe.shell.borrow_mut() = Rc::downgrade(&shell);
    SHELL.with_borrow_mut(|s| *s = Rc::downgrade(&shell));
    std::thread::spawn(|| {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            match serde_json::from_str::<Msg>(&line) {
                Ok(m) => {
                    let sent = slint::invoke_from_event_loop(move || {
                        if let Some(s) = SHELL.with_borrow(Weak::upgrade) {
                            s.handle(m);
                        }
                    });
                    if sent.is_err() {
                        break;
                    }
                }
                Err(e) => eprintln!("unreadable message: {e}"),
            }
        }
        let _ = slint::invoke_from_event_loop(|| drop(slint::quit_event_loop()));
    });
    #[cfg(target_os = "macos")]
    {
        let pipe = pipe.clone();
        let _ = slint::spawn_local(async move {
            let quit = move |who| {
                if let Some(s) = SHELL.with_borrow(Weak::upgrade) {
                    s.asked_to_quit(who == crate::dock::Who::User);
                }
            };
            crate::dock::listen(move || pipe.event("open-app", json!({})), quit);
        });
    }
    shell.rest();
    slint::run_event_loop_until_quit()
}

thread_local! {
    static SHELL: RefCell<Weak<Shell>> = const { RefCell::new(Weak::new()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_app_cannot_quit_the_app_for_closing_its_window() {
        let ago = |s| Some(Duration::from_secs(s));
        assert_eq!(on_quit(true, true, None), Quit::All);
        assert_eq!(on_quit(true, false, ago(2)), Quit::All, "Command+Q with the window closed");
        assert_eq!(on_quit(false, false, ago(2)), Quit::Window, "DockDoor, right after closing");
        assert_eq!(on_quit(false, true, ago(2)), Quit::Nothing, "the same, opened again meanwhile");
        assert_eq!(on_quit(false, true, None), Quit::All);
    }
}
