//! The app's own windows (main window or popup, and the tray's right-click
//! menu) run in a second process of this same exe, started with `--ui` when
//! they're first needed (see native/). This end starts it, keeps it up to
//! date, and does what its clicks ask for. Closing the windows ends that
//! process, so in the background the app is only this one, and if it ever
//! crashes, the check-ins don't.
//!
//! Messages are one JSON object per line: down its stdin, back up its stdout.

use crate::state::{self, now_ms, AppState};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// How often a run's changes are drawn at most.
const EVERY: Duration = Duration::from_millis(250);

enum Out {
    /// The app's state changed.
    Changed,
    /// A message, sent after the state as it is now.
    Say(Value),
    /// A step of a scan or run, for the animation. The state waits for its
    /// own beat: drawing it takes the window longer than a frame.
    Step(Value),
}

struct Proc {
    pid: u32,
    tx: Sender<Out>,
    child: Child,
}

static PROC: Mutex<Option<Proc>> = Mutex::new(None);
/// The main window is open / in front.
static MAIN_OPEN: AtomicBool = AtomicBool::new(false);
static MAIN_FOCUSED: AtomicBool = AtomicBool::new(false);
/// When it was last closed.
static MAIN_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);
/// The app is quitting: don't start it again.
static STOPPED: AtomicBool = AtomicBool::new(false);
/// A window asked for that hasn't opened yet, in case the process was just
/// ending by itself.
static WANTED: Mutex<Option<Value>> = Mutex::new(None);
/// The steps of the scan or run going on, with when each was, for a window
/// opened halfway. Locked only while holding PROC, so none comes twice.
static STEPS: Mutex<Vec<(i64, Value)>> = Mutex::new(Vec::new());
/// The same for the chapters being unlocked with keys.
static UNLOCK: Mutex<Vec<(i64, Value)>> = Mutex::new(Vec::new());
/// The window process said it ends by itself.
static RESTING: AtomicBool = AtomicBool::new(false);
static RECOVERIES: Mutex<Vec<i64>> = Mutex::new(Vec::new());

fn proc_lock() -> std::sync::MutexGuard<'static, Option<Proc>> {
    PROC.lock().unwrap_or_else(|e| e.into_inner())
}

/// When to send a changed state: at once after a quiet spell, otherwise with
/// the next beat. None: nothing to send.
fn due(changed: bool, last: Option<Instant>, now: Instant) -> Option<Duration> {
    changed.then(|| last.map_or(Duration::ZERO, |l| (l + EVERY).saturating_duration_since(now)))
}

/// Feeds the window process. It has its own thread, so a window that's slow
/// to read never holds up a run or the tray.
fn feed(app: AppHandle, mut to: ChildStdin, rx: Receiver<Out>) {
    let mut changed = true;
    let mut last: Option<Instant> = None;
    loop {
        let next = match due(changed, last, Instant::now()) {
            Some(wait) => rx.recv_timeout(wait),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let say = match next {
            Ok(Out::Changed) => {
                changed = true;
                continue;
            }
            Ok(Out::Step(v)) => {
                if to.write_all(format!("{v}\n").as_bytes()).and_then(|_| to.flush()).is_err() {
                    return;
                }
                continue;
            }
            Ok(Out::Say(v)) => Some(v),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut lines = String::new();
        // The state goes first, so an answer never comes before what it changed.
        if changed {
            changed = false;
            last = Some(Instant::now());
            lines += &format!("{}\n", json!({ "t": "state", "snap": state::snapshot(&app) }));
        }
        if let Some(v) = say {
            lines += &format!("{v}\n");
        }
        if to.write_all(lines.as_bytes()).and_then(|_| to.flush()).is_err() {
            return;
        }
    }
}

/// Starts the window process unless it's running. The caller holds the lock.
fn start<'a>(app: &AppHandle, slot: &'a mut Option<Proc>) -> Option<&'a mut Proc> {
    if STOPPED.load(Ordering::SeqCst) {
        return None;
    }
    if slot.is_none() {
        // e2e/unlock.mjs plays the window itself, in debug builds.
        let stand_in = cfg!(debug_assertions).then(|| std::env::var_os("WW_UI_EXE")).flatten();
        let exe = stand_in.map(Into::into).or_else(|| std::env::current_exe().ok())?;
        let made = Command::new(exe).arg(FLAG).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = match made {
            Ok(c) => c,
            Err(e) => {
                // Not from here: this may be the tray's thread, holding the lock.
                let app = app.clone();
                std::thread::spawn(move || state::log(&app, "warn", format!("Couldn't open the window: {e}")));
                return None;
            }
        };
        let (to, from) = (child.stdin.take()?, child.stdout.take()?);
        let (tx, rx) = std::sync::mpsc::channel();
        let covers = app.path().app_data_dir().map(|d| d.join("covers")).unwrap_or_default();
        let _ = tx.send(Out::Say(json!({ "t": "init", "covers": covers })));
        for (at, step) in STEPS.lock().unwrap().iter() {
            let _ = tx.send(Out::Step(json!({ "t": "step", "ago": now_ms() - at, "step": step })));
        }
        for (at, step) in UNLOCK.lock().unwrap().iter() {
            let _ = tx.send(Out::Step(json!({ "t": "unlock", "ago": now_ms() - at, "step": step })));
        }
        let pid = child.id();
        RESTING.store(false, Ordering::SeqCst);
        let app2 = app.clone();
        std::thread::spawn(move || feed(app2, to, rx));
        let app2 = app.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(from).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    heard(&app2, v);
                }
            }
            ended(&app2, pid);
        });
        *slot = Some(Proc { pid, tx, child });
    }
    slot.as_mut()
}

pub const FLAG: &str = "--ui";

/// The window process is gone: it was idle, or it failed.
fn ended(app: &AppHandle, pid: u32) {
    let how = {
        let mut slot = proc_lock();
        match slot.as_ref() {
            Some(p) if p.pid == pid => {}
            _ => return, // stopped on purpose
        }
        slot.take().and_then(|mut p| p.child.wait().ok())
    };
    let was_open = MAIN_OPEN.swap(false, Ordering::SeqCst);
    MAIN_FOCUSED.store(false, Ordering::SeqCst);
    let wanted = WANTED.lock().unwrap().take();
    let failed = how.is_none_or(|s| !s.success());
    // Never a reason to quit the app: only the user's own Quit is ("quit" in
    // heard()).
    if !failed && !RESTING.load(Ordering::SeqCst) && !STOPPED.load(Ordering::SeqCst) {
        state::log(app, "info", "The window's process was ended from outside; the app keeps running");
    }
    if failed {
        let code = how.and_then(|s| s.code()).map_or("no exit code".into(), |c| format!("code 0x{:08X}", c as u32));
        state::log(app, "warn", format!("The window stopped unexpectedly ({code})"));
    }
    // Bring back the regular window, or one that was just asked for.
    let again = wanted.or_else(|| (was_open && failed && window_mode(app)).then(|| main_msg(app, None, false, false)));
    if let Some(msg) = again {
        if may_recover(&mut RECOVERIES.lock().unwrap(), now_ms()) {
            open(app, msg);
        } else {
            state::log(app, "warn", "The window keeps failing; click the tray icon to try again");
        }
    }
}

/// On a Mac the windows' process has the app's Dock icon and menu, so
/// Notes a recovery; false after 4 within a minute, so something that fails
/// over and over isn't started forever.
pub fn may_recover(past: &mut Vec<i64>, now: i64) -> bool {
    past.retain(|t| now - t < 60_000);
    let ok = past.len() < 4;
    if ok {
        past.push(now);
    }
    ok
}

/// Something the window said: a command to run, or news.
fn heard(app: &AppHandle, v: Value) {
    if let Some(cmd) = v["cmd"].as_str() {
        let (app, id, cmd, args) = (app.clone(), v["id"].clone(), cmd.to_string(), v["args"].clone());
        tauri::async_runtime::spawn(async move {
            let res = match crate::dispatch(&app, &cmd, args).await {
                Ok(v) => json!({ "t": "res", "id": id, "ok": v }),
                Err(e) => json!({ "t": "res", "id": id, "err": e }),
            };
            // Always with the state it left behind.
            changed();
            say(res);
        });
        return;
    }
    let (args, main) = (&v["args"], v["args"]["win"] == "main");
    match v["event"].as_str().unwrap_or_default() {
        "shown" => {
            *WANTED.lock().unwrap() = None;
            if main {
                MAIN_OPEN.store(true, Ordering::SeqCst);
            }
        }
        "closed" if main => {
            *MAIN_CLOSED.lock().unwrap() = Some(Instant::now());
            MAIN_OPEN.store(false, Ordering::SeqCst);
            MAIN_FOCUSED.store(false, Ordering::SeqCst);
        }
        "focus" => {
            let on = args["on"] == true;
            if main {
                MAIN_FOCUSED.store(on, Ordering::SeqCst);
            }
            if on {
                crate::sync::opened();
                crate::clear_reset_badge(app);
            }
        }
        // Command+Q and every other Quit on a Mac: the user means the whole app.
        "quit" => app.exit(0),
        "resting" => RESTING.store(true, Ordering::SeqCst),
        "seen" => crate::clear_reset_badge(app),
        "open-app" => show(app, None),
        "geom" => {
            if let Ok(g) = serde_json::from_value::<state::WindowGeom>(args.clone()) {
                remember(app, g);
            }
        }
        "sort" => {
            let sort = args.clone();
            state::update(app, |d| d.settings.extra.insert("storySort".into(), sort));
        }
        "problem" => state::log(app, "warn", format!("The window {}", args["text"].as_str().unwrap_or("had a problem"))),
        _ => {}
    }
}

fn remember(app: &AppHandle, new: state::WindowGeom) {
    let mut g = app.state::<AppState>().data.lock().unwrap().status.window.unwrap_or_default();
    let old = g;
    g.maximized = new.maximized;
    // A maximized window keeps the size and place it goes back to.
    if !new.maximized {
        g = new;
    }
    if g != old {
        state::update(app, |d| d.status.window = Some(g));
    }
}

fn say(msg: Value) {
    if let Some(p) = proc_lock().as_ref() {
        let _ = p.tx.send(Out::Say(msg));
    }
}

/// What a scan or run just did, for the animation in the window's header (the
/// steps are listed in native/src/show.rs). A new one starts with "scan" or
/// "run" and ends with "end".
pub fn step(step: Value) {
    let slot = proc_lock();
    let mut all = STEPS.lock().unwrap();
    match step["do"].as_str() {
        Some("scan" | "run") => *all = vec![(now_ms(), step.clone())],
        _ if all.is_empty() => return,
        Some("end") => all.clear(),
        _ => all.push((now_ms(), step.clone())),
    }
    if let Some(p) = slot.as_ref() {
        let _ = p.tx.send(Out::Step(json!({ "t": "step", "ago": 0, "step": step })));
    }
}

/// What the unlocking with keys just did, for the chapter grid (the steps are
/// listed in native/src/unlock.rs). It starts with "begin" and ends with "end".
pub fn unlock_step(step: Value) {
    let slot = proc_lock();
    let mut all = UNLOCK.lock().unwrap();
    match step["do"].as_str() {
        Some("begin") => *all = vec![(now_ms(), step.clone())],
        Some("end") => all.clear(),
        _ => all.push((now_ms(), step.clone())),
    }
    if let Some(p) = slot.as_ref() {
        let _ = p.tx.send(Out::Step(json!({ "t": "unlock", "ago": 0, "step": step })));
    }
}

/// The state changed: the open windows get it, a few times a second at most.
pub fn changed() {
    if let Some(p) = proc_lock().as_ref() {
        let _ = p.tx.send(Out::Changed);
    }
}

fn window_mode(app: &AppHandle) -> bool {
    app.state::<AppState>().data.lock().unwrap().settings.window_mode()
}

fn anchor_json(anchor: Option<tauri::Rect>) -> Value {
    // The tray reports physical pixels already.
    anchor.map_or(Value::Null, |r| {
        let (p, s) = (r.position.to_physical::<f64>(1.0), r.size.to_physical::<f64>(1.0));
        json!({ "x": p.x, "y": p.y, "w": s.width, "h": s.height })
    })
}

fn main_msg(app: &AppHandle, anchor: Option<tauri::Rect>, toggle: bool, focus: bool) -> Value {
    let geom = app.state::<AppState>().data.lock().unwrap().status.window;
    json!({ "t": "main", "window": window_mode(app), "toggle": toggle, "focus": focus, "anchor": anchor_json(anchor), "geom": geom })
}

/// Has the window process show a window, starting it if needed.
fn open(app: &AppHandle, msg: Value) {
    *WANTED.lock().unwrap() = Some(msg.clone());
    let mut slot = proc_lock();
    if let Some(p) = start(app, &mut slot) {
        allow_front(p.pid);
        let _ = p.tx.send(Out::Say(msg));
    }
}

/// Windows lets only the program that got the click put a window in front;
/// the click went to the tray icon, so pass that on.
fn allow_front(pid: u32) {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn AllowSetForegroundWindow(pid: u32) -> i32;
        }
        // SAFETY: takes a plain number; failing only means no focus.
        unsafe { AllowSetForegroundWindow(pid) };
    }
    #[cfg(not(windows))]
    let _ = pid;
}

/// Opens the main window (or popup), or brings it to the front.
pub fn show(app: &AppHandle, anchor: Option<tauri::Rect>) {
    crate::clear_reset_badge(app);
    open(app, main_msg(app, anchor, false, true));
}

/// A click on the tray icon: a second one closes the popup again.
pub fn toggle(app: &AppHandle, anchor: Option<tauri::Rect>) {
    crate::clear_reset_badge(app);
    say(json!({ "t": "hide-menu" }));
    open(app, main_msg(app, anchor, true, true));
}

pub fn toggle_menu(app: &AppHandle, anchor: Option<tauri::Rect>) {
    crate::clear_reset_badge(app);
    open(app, json!({ "t": "menu", "anchor": anchor_json(anchor) }));
}

/// The pointer reached the tray icon: have the process ready by the click.
pub fn prewarm(app: &AppHandle) {
    let _ = start(app, &mut proc_lock());
}

pub fn close_main() {
    say(json!({ "t": "close-main" }));
}

/// Whether the main window is open and being used.
pub fn in_use() -> bool {
    MAIN_OPEN.load(Ordering::SeqCst) && MAIN_FOCUSED.load(Ordering::SeqCst)
}

/// Whether the user is at the main window, or was a moment ago.
pub fn busy() -> bool {
    MAIN_OPEN.load(Ordering::SeqCst) || recent(*MAIN_CLOSED.lock().unwrap(), Instant::now())
}

fn recent(closed: Option<Instant>, now: Instant) -> bool {
    closed.is_some_and(|c| now.saturating_duration_since(c) < Duration::from_secs(120))
}

/// The app is quitting: end the window process too, and wait until it's gone,
/// so an update can replace the exe it runs from.
pub fn stop() {
    STOPPED.store(true, Ordering::SeqCst);
    let p = proc_lock().take();
    if let Some(mut p) = p {
        let _ = p.child.kill();
        let _ = p.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_keeps_failing_isnt_reopened_forever() {
        let mut past = Vec::new();
        assert!((0..4).all(|i| may_recover(&mut past, i * 1000)));
        assert!(!may_recover(&mut past, 5_000));
        // A minute later it may try again.
        assert!(may_recover(&mut past, 60_500));
    }

    #[test]
    fn a_window_just_closed_may_be_opened_again() {
        let t = Instant::now();
        assert!(!recent(None, t));
        assert!(recent(Some(t), t + Duration::from_secs(60)));
        assert!(!recent(Some(t), t + Duration::from_secs(121)));
    }

    #[test]
    fn changes_are_sent_at_once_then_with_the_beat() {
        let t = Instant::now();
        assert_eq!(due(false, None, t), None);
        assert_eq!(due(true, None, t), Some(Duration::ZERO), "the first at once");
        let ms = |n| t + Duration::from_millis(n);
        assert_eq!(due(true, Some(t), ms(100)), Some(Duration::from_millis(150)), "a burst waits for the beat");
        assert_eq!(due(true, Some(t), ms(400)), Some(Duration::ZERO), "after a quiet spell, at once again");
        assert_eq!(due(false, Some(t), ms(400)), None, "nothing new, nothing sent");
    }
}
