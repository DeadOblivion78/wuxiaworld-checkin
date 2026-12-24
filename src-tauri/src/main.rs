#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod automation;
mod bridge;
mod chapter_name;
mod chapters;
mod crash;
mod creds;
mod direct;
mod engine;
mod plan;
mod state;
mod tray;
mod tray_art;
mod updater;

use automation::{Mode, Outcome};
use state::{now_ms, AppState, Story};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, PhysicalPosition, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_notification::NotificationExt;

const POPUP_W: f64 = 380.0;
const POPUP_H: f64 = 600.0;

// ------------------------------------------------------------------ popup --

fn window_mode(app: &AppHandle) -> bool {
    app.state::<AppState>().data.lock().unwrap().settings.window_mode()
}

fn toggle_popup(app: &AppHandle, anchor: Option<tauri::Rect>) {
    *LAST_ANCHOR.lock().unwrap() = anchor;
    if let Some(w) = app.get_webview_window("popup") {
        if window_mode(app) {
            bring_back_popup(app, &w);
        } else {
            let _ = w.destroy();
        }
        return;
    }
    show_popup_async(app, anchor);
}

// ----------------------------------------------------------- blank guard --
// Why a window could come up blank on Windows, and what handles each cause:
//
// 1. Chromium's own "is this window covered?" tracking (native window
//    occlusion) can decide a hidden or minimized window is still hidden
//    after it's shown again, so it never paints. Every webview now starts
//    with that tracking and the backgrounding of hidden windows turned off
//    (browser_args).
// 2. A WebView2 process behind the window can die at any time. The window
//    stays, empty, until it's reloaded or rebuilt. This is the one cause
//    reproduced on real Windows (e2e/windows-blank.py). engine::watch hears
//    of it the moment it happens and popup_failed / overlay_failed bring the
//    page back; Activity says what died and why.
//    As a fallback the app also asks the page to answer when it's shown or
//    focused (window.__wwAlive -> ui_alive), and whether it's drawing
//    (ui_drawn).
// 3. Overlay build, reveal, drop and rebuild used to run on separate tasks
//    and could cross (showing a window that was being destroyed). They now
//    take turns (OVERLAY_LOCK).
// 4. Right after an update the old copy's webview helpers can still hold the
//    data folder, so a new window can fail to build. It's tried again.

/// WebView2 browser flags, the same for every window: all webviews in the
/// app share one browser process, which refuses a window with different
/// flags. Starts from wry's defaults (they're replaced, not added to).
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion \
--disable-backgrounding-occluded-windows --disable-renderer-backgrounding";

/// Answers from each UI page: [popup, overlay]. get_state (page loaded) and
/// ui_alive (page still running) both count.
static PONGS: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

fn pong_slot(label: &str) -> Option<usize> {
    match label {
        "popup" => Some(0),
        "overlay" => Some(1),
        _ => None,
    }
}

fn pongs(label: &str) -> u64 {
    pong_slot(label).map_or(0, |i| PONGS[i].load(Ordering::SeqCst))
}

fn note_pong(label: &str) {
    if let Some(i) = pong_slot(label) {
        PONGS[i].fetch_add(1, Ordering::SeqCst);
    }
}

/// Waits up to `wait` for the page to answer after the count was `since`.
async fn answered_since(label: &str, since: u64, wait: Duration) -> bool {
    let t0 = std::time::Instant::now();
    loop {
        if pongs(label) != since {
            return true;
        }
        if t0.elapsed() >= wait {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Asks a page that already loaded whether it's still running. `shown`: the
/// window is on screen, so it also reports whether it's drawing (ui_drawn).
async fn page_answers(app: &AppHandle, label: &str, shown: bool, wait: Duration) -> bool {
    let Some(w) = app.get_webview_window(label) else { return false };
    let since = pongs(label);
    if w.eval(format!("window.__wwAlive && window.__wwAlive({shown})")).is_err() {
        return false;
    }
    answered_since(label, since, wait).await
}

/// Waits (up to 3s) until a destroyed window's label is free again.
async fn wait_gone(app: &AppHandle, label: &str) {
    for _ in 0..30 {
        if app.get_webview_window(label).is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Where the tray icon was at the last click, to put a rebuilt popup or tray
/// list back beside it.
static LAST_ANCHOR: std::sync::Mutex<Option<tauri::Rect>> = std::sync::Mutex::new(None);

/// When windows were last brought back (ms). A page that dies again and
/// again would otherwise be rebuilt forever.
static RECOVERIES: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());

/// Notes a recovery; false after 4 within a minute.
fn may_recover(past: &mut Vec<i64>, now: i64) -> bool {
    past.retain(|t| now - t < 60_000);
    let ok = past.len() < 4;
    if ok {
        past.push(now);
    }
    ok
}

/// The last failure logged: when the browser process dies, every window
/// reports the same thing.
static LAST_FAILURE: std::sync::Mutex<(i64, String)> = std::sync::Mutex::new((0, String::new()));

/// When the app started: a crash in its first seconds has other causes than
/// one after hours.
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn log_failure(app: &AppHandle, why: &str) {
    {
        let mut last = LAST_FAILURE.lock().unwrap();
        if last.1 == why && now_ms() - last.0 < 5_000 {
            return;
        }
        *last = (now_ms(), why.to_string());
    }
    let version = tauri::webview_version().unwrap_or_else(|_| "unknown".into());
    let up = STARTED.get().map_or(0, |t| t.elapsed().as_secs());
    let up = if up < 600 { format!("{up} s") } else { format!("{} min", up / 60) };
    state::log(
        app,
        "warn",
        format!("The window went blank and is being reopened: {why} (WebView2 {version}, {up} after the app started)"),
    );
    crash::look(app, 20);
}

/// Windows: a 1px size change after showing a window that was hidden makes
/// WebView2 lay out and paint a fresh frame.
fn repaint(win: &tauri::WebviewWindow) {
    #[cfg(target_os = "windows")]
    {
        let (Ok(size), Ok(false)) = (win.inner_size(), win.is_maximized()) else { return };
        let _ = win.set_size(tauri::PhysicalSize::new(size.width, size.height + 1));
        let _ = win.set_size(size);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = win;
}

// ---------------------------------------------------------------- overlay --
// Right-click on the tray shows the popup's page (index.html) with an Open and
// Quit bar; window.__trayMenu tells the page which one it is. The
// window is built ahead of time (when the pointer reaches the tray icon) and
// only hidden between uses, so it appears instantly. After a few idle minutes
// it's dropped again to keep the app light.

const OVERLAY_W: f64 = 400.0;
const OVERLAY_H: f64 = 960.0;
const OVERLAY_MIN_H: f64 = 420.0;
const OVERLAY_IDLE: Duration = Duration::from_secs(5 * 60);
static OVERLAY_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Building, showing, dropping and rebuilding the overlay take turns.
static OVERLAY_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Each opening gets a number, so an older check leaves a newer opening alone.
static OVERLAY_OPEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Each overlay built gets a number, so news about an older one is ignored.
static OVERLAY_BUILD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// As tall as the design, or as much as fits in `room` (both logical px).
fn overlay_height(room: f64) -> f64 {
    room.clamp(OVERLAY_MIN_H, OVERLAY_H)
}

/// Builds the hidden overlay window, or returns the one there is. Must not
/// run inside an event handler on Windows (WebView2 deadlock): callers are
/// async tasks holding OVERLAY_LOCK. Also returns the answer count from
/// before the build, to tell when the new page has loaded.
fn build_overlay(app: &AppHandle) -> Option<(tauri::WebviewWindow, Option<u64>)> {
    if let Some(w) = app.get_webview_window("overlay") {
        return Some((w, None));
    }
    let since = pongs("overlay");
    // Solid, not frosted glass: a hidden, unfocused window can come back
    // without its Acrylic backdrop on Windows, which left a blank white box
    // (the page's light text on white) in v0.2.x.
    let built = WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("index.html".into()))
        .initialization_script("window.__trayMenu = true;")
        .additional_browser_args(BROWSER_ARGS)
        .background_color(tauri::window::Color(11, 14, 21, 255))
        .title("Wuxiaworld stories")
        .inner_size(OVERLAY_W, OVERLAY_H)
        .resizable(false)
        .decorations(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        .focused(false)
        .build();
    let win = match built {
        Ok(w) => w,
        Err(e) => {
            state::log(app, "warn", format!("Couldn't build the tray list: {e}"));
            return None;
        }
    };
    let build = OVERLAY_BUILD.fetch_add(1, Ordering::SeqCst) + 1;
    let app2 = app.clone();
    engine::watch(app, &win, move |failure, why| {
        tauri::async_runtime::spawn(overlay_failed(app2.clone(), build, failure, why));
    });
    let app2 = app.clone();
    win.on_window_event(move |e| {
        if let WindowEvent::Focused(true) = e {
            clear_reset_badge(&app2);
        }
        if let WindowEvent::Focused(false) = e {
            let app3 = app2.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(120)).await;
                if let Some(w) = app3.get_webview_window("overlay") {
                    if !w.is_focused().unwrap_or(false) {
                        hide_overlay(&app3);
                    }
                }
            });
        }
    });
    schedule_overlay_drop(app);
    Some((win, Some(since)))
}

/// Builds the overlay again from scratch (holding OVERLAY_LOCK).
async fn rebuild_overlay(app: &AppHandle) -> Option<(tauri::WebviewWindow, Option<u64>)> {
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.destroy();
    }
    wait_gone(app, "overlay").await;
    build_overlay(app)
}

/// A WebView2 process behind the overlay died: open it again if it's on
/// screen, otherwise just drop it (the next hover builds a fresh one).
async fn overlay_failed(app: AppHandle, build: u64, failure: engine::Failure, why: String) {
    if failure == engine::Failure::Hung && page_answers(&app, "overlay", false, Duration::from_secs(3)).await {
        return;
    }
    let _turn = OVERLAY_LOCK.lock().await;
    if OVERLAY_BUILD.load(Ordering::SeqCst) != build {
        return;
    }
    let Some(w) = app.get_webview_window("overlay") else { return };
    let shown = w.is_visible().unwrap_or(false);
    if shown {
        log_failure(&app, &why);
    }
    if shown && may_recover(&mut RECOVERIES.lock().unwrap(), now_ms()) {
        if let Some((w, _)) = rebuild_overlay(&app).await {
            let anchor = *LAST_ANCHOR.lock().unwrap();
            place_and_show_overlay(&app, &w, anchor);
        }
    } else {
        let _ = w.destroy();
        wait_gone(&app, "overlay").await;
    }
}

/// Drop the hidden overlay after a few idle minutes.
fn schedule_overlay_drop(app: &AppHandle) {
    let gen = OVERLAY_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(OVERLAY_IDLE).await;
        let _turn = OVERLAY_LOCK.lock().await;
        if OVERLAY_GEN.load(Ordering::SeqCst) != gen {
            return;
        }
        if let Some(w) = app.get_webview_window("overlay") {
            if !w.is_visible().unwrap_or(false) {
                let _ = w.destroy();
                wait_gone(&app, "overlay").await;
            }
        }
    });
}

fn hide_overlay(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.hide();
        // Next time it opens on the stories again, not where it was left.
        let _ = w.eval("window.__menuReset && window.__menuReset()");
        schedule_overlay_drop(app);
    }
}

fn place_and_show_overlay(app: &AppHandle, win: &tauri::WebviewWindow, anchor: Option<tauri::Rect>) {
    clear_reset_badge(app);
    let mon = anchor
        .and_then(|r| {
            let p: PhysicalPosition<f64> = r.position.to_physical(1.0);
            win.monitor_from_point(p.x, p.y).ok().flatten()
        })
        .or_else(|| win.current_monitor().ok().flatten());
    if let (Some(rect), Some(mon)) = (anchor, mon) {
        let scale = mon.scale_factor();
        let pos: PhysicalPosition<f64> = rect.position.to_physical(scale);
        let size: tauri::PhysicalSize<f64> = rect.size.to_physical(scale);
        let (mx, my) = (mon.position().x as f64, mon.position().y as f64);
        let (mw, mh) = (mon.size().width as f64, mon.size().height as f64);
        // Tray at the top of the screen: open below it; otherwise above.
        let below = pos.y < my + mh / 2.0;
        let room = if below { my + mh - pos.y - size.height } else { pos.y - my } - 14.0;
        let height = overlay_height(room / scale);
        let _ = win.set_size(tauri::LogicalSize::new(OVERLAY_W, height));
        let (w, h) = (OVERLAY_W * scale, height * scale);
        let mut x = pos.x + size.width / 2.0 - w / 2.0;
        let mut y = if below { pos.y + size.height + 6.0 } else { pos.y - h - 6.0 };
        x = x.clamp(mx + 8.0, mx + mw - w - 8.0);
        y = y.clamp(my + 8.0, my + mh - h - 8.0);
        let _ = win.set_position(PhysicalPosition::new(x, y));
    } else {
        let _ = win.set_size(tauri::LogicalSize::new(OVERLAY_W, overlay_height(OVERLAY_H)));
        let _ = win.center();
    }
    OVERLAY_GEN.fetch_add(1, Ordering::SeqCst); // cancel a pending drop
    let _ = win.show();
    repaint(win);
    let _ = win.set_focus();
}

/// Shows the overlay by the tray icon and makes sure its page is alive:
/// a new page must load within 3s, a kept one must answer within 1.5s.
/// Otherwise reload it, and if that doesn't help, build it again, once
/// per opening so it can't loop.
async fn open_overlay(app: AppHandle, anchor: Option<tauri::Rect>) {
    let open = OVERLAY_OPEN.fetch_add(1, Ordering::SeqCst) + 1;
    let current = || OVERLAY_OPEN.load(Ordering::SeqCst) == open;
    let since = {
        let _turn = OVERLAY_LOCK.lock().await;
        let Some((w, since)) = build_overlay(&app) else { return };
        place_and_show_overlay(&app, &w, anchor);
        since
    };
    let alive = match since {
        Some(n) => answered_since("overlay", n, Duration::from_secs(3)).await,
        None => page_answers(&app, "overlay", true, Duration::from_millis(1500)).await,
    };
    if alive || !current() {
        return;
    }
    let shown = |app: &AppHandle| app.get_webview_window("overlay").is_some_and(|w| w.is_visible().unwrap_or(false));
    if !shown(&app) {
        return;
    }
    state::log(&app, "warn", "The tray list didn't respond; reloading it");
    let n = pongs("overlay");
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.reload();
    }
    if answered_since("overlay", n, Duration::from_secs(4)).await || !current() || !shown(&app) {
        return;
    }
    state::log(&app, "warn", "The tray list still didn't load; opening it again");
    let _turn = OVERLAY_LOCK.lock().await;
    if !current() {
        return;
    }
    if let Some((w, _)) = rebuild_overlay(&app).await {
        place_and_show_overlay(&app, &w, anchor);
    }
}

fn toggle_overlay(app: &AppHandle, anchor: Option<tauri::Rect>) {
    *LAST_ANCHOR.lock().unwrap() = anchor;
    if let Some(w) = app.get_webview_window("overlay") {
        if w.is_visible().unwrap_or(false) {
            hide_overlay(app);
            return;
        }
    }
    tauri::async_runtime::spawn(open_overlay(app.clone(), anchor));
}

/// The pointer reached the tray icon: get the overlay ready, or check that
/// the hidden one is still alive (and quietly build a fresh one if not).
fn prewarm_overlay(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let had = {
            let _turn = OVERLAY_LOCK.lock().await;
            match app.get_webview_window("overlay") {
                Some(w) => !w.is_visible().unwrap_or(false),
                None => {
                    build_overlay(&app);
                    false
                }
            }
        };
        if !had || page_answers(&app, "overlay", false, Duration::from_millis(1500)).await {
            return;
        }
        let _turn = OVERLAY_LOCK.lock().await;
        // Not shown meanwhile: swap the dead page for a fresh one.
        if app.get_webview_window("overlay").is_some_and(|w| !w.is_visible().unwrap_or(true)) {
            state::log(&app, "info", "The hidden tray list stopped responding; rebuilt it");
            rebuild_overlay(&app).await;
        }
    });
}

#[tauri::command]
fn overlay_action(app: AppHandle, action: String) {
    hide_overlay(&app);
    if action == "open" {
        show_popup_async(&app, None);
    }
}

/// Frosted-glass window background: Acrylic (popups) or Mica (the regular
/// window, which stays smooth while dragging) on Windows, vibrancy on macOS.
/// The page gets a `glass` class so it lets the blur show through.
fn glass<'a, M: Manager<tauri::Wry>>(
    b: WebviewWindowBuilder<'a, tauri::Wry, M>,
    regular_window: bool,
) -> WebviewWindowBuilder<'a, tauri::Wry, M> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        use tauri::window::{Effect, EffectState, EffectsBuilder};
        let fx = if cfg!(target_os = "macos") {
            EffectsBuilder::new().effect(Effect::HudWindow).state(EffectState::Active)
        } else if regular_window {
            EffectsBuilder::new().effect(Effect::MicaDark)
        } else {
            EffectsBuilder::new().effect(Effect::Acrylic).color(tauri::window::Color(12, 15, 22, 120))
        };
        b.transparent(true)
            .effects(fx.build())
            .initialization_script("document.documentElement.classList.add('glass');")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = regular_window;
        b
    }
}

/// macOS: a dock icon only in window mode; menu-bar only in tray mode.
fn apply_activation_policy(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let policy = if window_mode(app) { tauri::ActivationPolicy::Regular } else { tauri::ActivationPolicy::Accessory };
        let _ = app.set_activation_policy(policy);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Each popup window built gets a new number, so an old check leaves a
/// newer window alone.
static POPUP_GEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The number of a window that died while minimized. It's rebuilt when it's
/// next brought up, so it doesn't pop up by itself.
static POPUP_DEAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Only one rebuild at a time.
static POPUP_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// When the open window was last checked (ms), so focus changes don't ask
/// over and over.
static POPUP_CHECKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A WebView2 process behind the popup / app window died.
async fn popup_failed(app: AppHandle, gen: u32, failure: engine::Failure, why: String) {
    if failure == engine::Failure::Hung && page_answers(&app, "popup", false, Duration::from_secs(3)).await {
        return;
    }
    if POPUP_GEN.load(Ordering::SeqCst) == gen && app.get_webview_window("popup").is_some() {
        log_failure(&app, &why);
        recover_popup(app, gen, failure).await;
    }
}

/// Fallback for a window nobody reported on: a new page must load (ask for
/// the state) within 10s, an open one must answer within 2s.
async fn heal_popup(app: AppHandle, gen: u32, since: Option<u64>) {
    let alive = match since {
        Some(n) => answered_since("popup", n, Duration::from_secs(10)).await,
        None => page_answers(&app, "popup", true, Duration::from_secs(2)).await,
    };
    if alive || POPUP_GEN.load(Ordering::SeqCst) != gen || app.get_webview_window("popup").is_none() {
        return;
    }
    log_failure(&app, "its page didn't answer");
    recover_popup(app, gen, engine::Failure::Page).await;
}

/// Brings an empty window back: reload its page if that can work, otherwise
/// build the window again where it was.
async fn recover_popup(app: AppHandle, gen: u32, failure: engine::Failure) {
    let _turn = POPUP_LOCK.lock().await;
    let current = || if POPUP_GEN.load(Ordering::SeqCst) == gen { app.get_webview_window("popup") } else { None };
    let Some(w) = current() else { return };
    if !may_recover(&mut RECOVERIES.lock().unwrap(), now_ms()) {
        state::log(&app, "warn", "The window keeps going blank; click the tray icon to try again");
        POPUP_DEAD.store(gen, Ordering::SeqCst);
        return;
    }
    if failure != engine::Failure::Browser {
        let n = pongs("popup");
        if w.reload().is_ok() && answered_since("popup", n, Duration::from_secs(5)).await {
            return;
        }
    }
    // Closed or replaced meanwhile: nothing to bring back.
    let Some(w) = current() else { return };
    if w.is_minimized().unwrap_or(false) {
        POPUP_DEAD.store(gen, Ordering::SeqCst);
        return;
    }
    let focus = w.is_focused().unwrap_or(false);
    rebuild_popup(&app, w, focus).await;
}

/// Builds the window again (holding POPUP_LOCK).
async fn rebuild_popup(app: &AppHandle, w: tauri::WebviewWindow, focus: bool) {
    let _ = w.destroy();
    wait_gone(app, "popup").await;
    let anchor = *LAST_ANCHOR.lock().unwrap();
    show_popup_try(app, anchor, focus, 1);
}

/// If the window died while minimized, build it again now that it's wanted.
fn revive_popup(app: &AppHandle) -> bool {
    let gen = POPUP_GEN.load(Ordering::SeqCst);
    if POPUP_DEAD.compare_exchange(gen, 0, Ordering::SeqCst, Ordering::SeqCst).is_err() || gen == 0 {
        return false;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _turn = POPUP_LOCK.lock().await;
        if POPUP_GEN.load(Ordering::SeqCst) == gen {
            if let Some(w) = app.get_webview_window("popup") {
                rebuild_popup(&app, w, true).await;
            }
        }
    });
    true
}

/// The user asked for the window that's already open: bring it to the front
/// and make sure there's something in it.
fn bring_back_popup(app: &AppHandle, w: &tauri::WebviewWindow) {
    if revive_popup(app) {
        return;
    }
    let _ = w.unminimize();
    let _ = w.set_focus();
    POPUP_CHECKED.store(now_ms() as u64, Ordering::SeqCst);
    tauri::async_runtime::spawn(heal_popup(app.clone(), POPUP_GEN.load(Ordering::SeqCst), None));
}

/// The open window got the focus: check its page, at most every 20 seconds.
fn check_popup(app: &AppHandle) {
    if revive_popup(app) {
        return;
    }
    let now = now_ms() as u64;
    let last = POPUP_CHECKED.load(Ordering::SeqCst);
    if now.saturating_sub(last) < 20_000 || POPUP_CHECKED.compare_exchange(last, now, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    tauri::async_runtime::spawn(heal_popup(app.clone(), POPUP_GEN.load(Ordering::SeqCst), None));
}

/// Tray, menu and single-instance callbacks are event handlers. On Windows,
/// building a webview inside one deadlocks WebView2, so do it on another thread.
fn show_popup_async(app: &AppHandle, anchor: Option<tauri::Rect>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { show_popup(&app, anchor) });
}

fn show_popup(app: &AppHandle, anchor: Option<tauri::Rect>) {
    show_popup_try(app, anchor, true, 1);
}

/// A window that couldn't be built (the data folder still held by the
/// previous copy right after an update) is tried again a few times.
fn popup_build_failed(app: &AppHandle, anchor: Option<tauri::Rect>, focus: bool, attempt: u32, e: &tauri::Error) {
    state::log(app, "warn", format!("Couldn't open the window: {e}"));
    if attempt >= 4 {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2 * attempt as u64)).await;
        if app.get_webview_window("popup").is_none() {
            show_popup_try(&app, anchor, focus, attempt + 1);
        }
    });
}

/// Starts the blank guard for a window that was just built.
fn guard_new_popup(app: &AppHandle, win: &tauri::WebviewWindow, since: u64) {
    let gen = POPUP_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let app2 = app.clone();
    engine::watch(app, win, move |failure, why| {
        tauri::async_runtime::spawn(popup_failed(app2.clone(), gen, failure, why));
    });
    POPUP_CHECKED.store(now_ms() as u64, Ordering::SeqCst);
    tauri::async_runtime::spawn(heal_popup(app.clone(), gen, Some(since)));
}

/// `focus` is off when a window the user wasn't in is rebuilt.
fn show_popup_try(app: &AppHandle, anchor: Option<tauri::Rect>, focus: bool, attempt: u32) {
    clear_reset_badge(app);
    if let Some(w) = app.get_webview_window("popup") {
        bring_back_popup(app, &w);
        return;
    }
    let since = pongs("popup");
    if window_mode(app) {
        // Regular app window: title bar, taskbar/dock entry, stays open.
        // Closing it keeps the app checking in from the tray.
        // The size and place it had last time, if that place is still on a screen.
        let saved = app.state::<AppState>().data.lock().unwrap().status.window;
        let mut b = glass(WebviewWindowBuilder::new(app, "popup", WebviewUrl::App("index.html".into())), true)
            .additional_browser_args(BROWSER_ARGS)
            .title("Wuxiaworld Check-In")
            .inner_size(1280.0, 820.0)
            .min_inner_size(360.0, 520.0)
            .resizable(true)
            .visible(false)
            .focused(focus);
        if let Some(g) = saved.filter(|g| g.width >= 360.0 && g.height >= 520.0) {
            b = b.inner_size(g.width, g.height).maximized(g.maximized);
        }
        let win = match b.build() {
            Ok(w) => w,
            Err(e) => return popup_build_failed(app, anchor, focus, attempt, &e),
        };
        guard_new_popup(app, &win, since);
        match saved.filter(|g| on_screen(&win, g)) {
            Some(g) => {
                let _ = win.set_position(PhysicalPosition::new(g.x, g.y));
            }
            None => {
                let _ = win.center();
            }
        }
        let app2 = app.clone();
        win.on_window_event(move |e| {
            if matches!(e, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
                remember_window(&app2);
                // Restored from the taskbar after its webview died: a dead
                // webview never reports the focus, so this is the only sign.
                if app2.get_webview_window("popup").is_some_and(|w| !w.is_minimized().unwrap_or(true)) {
                    revive_popup(&app2);
                }
            }
            // Switching to the open window counts as seeing the new day,
            // and is a good moment to check its page is still alive.
            if let WindowEvent::Focused(true) = e {
                clear_reset_badge(&app2);
                check_popup(&app2);
            }
        });
        let _ = win.show();
        if focus {
            let _ = win.set_focus();
        }
        return;
    }
    let built = glass(WebviewWindowBuilder::new(app, "popup", WebviewUrl::App("index.html".into())), false)
        .additional_browser_args(BROWSER_ARGS)
        .title("Wuxiaworld Check-In")
        .inner_size(POPUP_W, POPUP_H)
        .resizable(false)
        .decorations(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        .focused(focus)
        .build();
    let win = match built {
        Ok(w) => w,
        Err(e) => return popup_build_failed(app, anchor, focus, attempt, &e),
    };
    guard_new_popup(app, &win, since);

    // Place it next to the tray icon, kept on screen.
    if let (Some(rect), Ok(Some(mon))) = (anchor, win.current_monitor()) {
        let scale = mon.scale_factor();
        let pos: PhysicalPosition<f64> = rect.position.to_physical(scale);
        let size: tauri::PhysicalSize<f64> = rect.size.to_physical(scale);
        let (w, h) = (POPUP_W * scale, POPUP_H * scale);
        let m_pos = mon.position();
        let m_size = mon.size();
        let (mx, my) = (m_pos.x as f64, m_pos.y as f64);
        let (mw, mh) = (m_size.width as f64, m_size.height as f64);
        let mut x = pos.x + size.width / 2.0 - w / 2.0;
        // Tray at the top of the screen (macOS menu bar) → below it; otherwise above.
        let mut y = if pos.y < my + mh / 2.0 { pos.y + size.height + 6.0 } else { pos.y - h - 6.0 };
        x = x.clamp(mx + 8.0, mx + mw - w - 8.0);
        y = y.clamp(my + 8.0, my + mh - h - 8.0);
        let _ = win.set_position(PhysicalPosition::new(x, y));
    } else {
        let _ = win.center();
    }

    let app2 = app.clone();
    win.on_window_event(move |e| {
        if let WindowEvent::Focused(true) = e {
            clear_reset_badge(&app2);
        }
        if let WindowEvent::Focused(false) = e {
            if window_mode(&app2) {
                return;
            }
            // Close on click-away; destroying it frees the webview's memory.
            let app3 = app2.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if let Some(w) = app3.get_webview_window("popup") {
                    if !w.is_focused().unwrap_or(false) {
                        let _ = w.destroy();
                    }
                }
            });
        }
    });
    let _ = win.show();
    if focus {
        let _ = win.set_focus();
    }
}

// ------------------------------------------------------- window geometry --

/// Whether a saved window's title bar would land on one of the screens now
/// connected (a monitor may have been unplugged since).
fn on_screen(win: &tauri::WebviewWindow, g: &state::WindowGeom) -> bool {
    let (x, y) = (g.x + 60, g.y + 15);
    win.available_monitors().unwrap_or_default().iter().any(|m| {
        let (p, s) = (m.position(), m.size());
        x >= p.x && y >= p.y && x < p.x + s.width as i32 && y < p.y + s.height as i32
    })
}

static GEOM_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Save the app window's size and place half a second after it stops
/// moving, so a drag isn't written to disk on every pixel.
fn remember_window(app: &AppHandle) {
    let gen = GEOM_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if GEOM_GEN.load(Ordering::SeqCst) != gen || !window_mode(&app) {
            return;
        }
        let Some(w) = app.get_webview_window("popup") else { return };
        if w.is_minimized().unwrap_or(false) || !w.is_visible().unwrap_or(false) {
            return;
        }
        let maximized = w.is_maximized().unwrap_or(false);
        let scale = w.scale_factor().unwrap_or(1.0);
        let (Ok(pos), Ok(size)) = (w.outer_position(), w.inner_size()) else { return };
        let size = size.to_logical::<f64>(scale);
        state::update(&app, |d| {
            let mut g = d.status.window.unwrap_or_default();
            g.maximized = maximized;
            // A maximized window keeps the size and place it goes back to.
            if !maximized {
                g.x = pos.x;
                g.y = pos.y;
                g.width = size.width;
                g.height = size.height;
            }
            if d.status.window != Some(g) {
                d.status.window = Some(g);
            }
        });
    });
}

// ---------------------------------------------------------- notifications --

fn notify(app: &AppHandle, title: &str, body: &str) {
    let on = app.state::<AppState>().data.lock().unwrap().settings.notifications;
    if on {
        let _ = app.notification().builder().title(title).body(body).show();
    }
}

// ------------------------------------------------------------- reset badge --

/// Opening the app (popup, window or the right-click list), switching to it,
/// or clicking or typing in it counts as seeing it.
fn clear_reset_badge(app: &AppHandle) {
    // Focus and clicks call this often: no save unless there's a badge.
    if app.state::<AppState>().data.lock().unwrap().status.reset_badge.is_none() {
        return;
    }
    let had = state::update(app, |d| match d.status.reset_badge.take() {
        Some(r) => {
            d.status.reset_seen = Some(r);
            true
        }
        None => false,
    });
    if had {
        tray::refresh(app);
    }
}

// -------------------------------------------------------------- scheduler --

/// Once a day, re-read every story's chapter list (free / owned / locked)
/// in the background. At most every 6 hours, so a page that can't be read
/// doesn't cause a loop.
///
/// Returns the novels to read: never-read ones, and when any is due for its
/// daily read, all that are close to due, so they stay on one schedule. A
/// novel that was just switched on doesn't bring the others along.
fn chapters_due(d: &state::Persisted, now: i64) -> Vec<String> {
    let s = &d.status;
    if d.settings.paused || s.halted.is_some() || s.running || s.logged_in != Some(true) {
        return Vec::new();
    }
    if s.last_chapter_scan_ms.is_some_and(|t| now - t < 6 * 3_600_000) {
        return Vec::new();
    }
    let older = |st: &Story, ms: i64| st.chapter_map_at_ms.is_some_and(|t| now - t >= ms);
    let on = || d.stories.iter().filter(|st| st.enabled);
    let daily = on().any(|st| older(st, chapters::FULL_EVERY_MS));
    on().filter(|st| st.chapter_map_at_ms.is_none() || (daily && older(st, chapters::FULL_EVERY_MS - 6 * 3_600_000)))
        .map(|st| st.slug.clone())
        .collect()
}

/// The light rewards check on the "Check every" timer: only when nothing else
/// is running, and not more often than once a minute however short the
/// interval is, so the app stays light. Signed out with a saved login, it
/// tries to sign back in at most every half hour.
fn light_due(d: &state::Persisted, now: i64, last: i64) -> bool {
    let every = if d.status.logged_in == Some(false) { 30 * 60_000 } else { LIGHT_MIN_MS };
    light_allowed(d) && now - last >= every
}

/// The rewards page may be opened: not paused or halted, nothing else
/// running, and not waiting for the user to sign in.
fn light_allowed(d: &state::Persisted) -> bool {
    let s = &d.status;
    let signed_out = s.logged_in == Some(false) && !(d.settings.auto_relogin && creds::has());
    !(d.settings.paused || s.halted.is_some() || s.running || signed_out)
}

/// How long after the reset the post-reset check waits, so the site has
/// surely moved on to the new day.
const RESET_CHECK_DELAY_MS: i64 = 90_000;

/// When the one post-reset rewards check is due (None: switched off, or
/// already done for this reset).
fn reset_check_at(d: &state::Persisted) -> Option<i64> {
    let r = d.status.reset_at_ms?;
    (d.settings.reset_check && d.status.reset_check_for != Some(r)).then_some(r + RESET_CHECK_DELAY_MS)
}

/// The reset whose check is due now, if any.
fn reset_check_due(d: &state::Persisted, now: i64) -> Option<i64> {
    reset_check_at(d).filter(|&t| now >= t).and(d.status.reset_at_ms)
}
const LIGHT_MIN_MS: i64 = if cfg!(debug_assertions) { 10_000 } else { 60_000 };
static LAST_LIGHT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Runs the light check. It writes to Activity only when it did something
/// (a check-in confirmed, a mission redeemed) or the tripwire fired.
async fn do_light(app: &AppHandle, reset: bool) {
    let _lines = state::LogRun::start(if reset { "Daily reset" } else { "Rewards check" });
    if reset {
        state::log(app, "info", "Daily reset: checking the daily rewards page");
    }
    LAST_LIGHT.store(now_ms(), Ordering::SeqCst);
    state::update(app, |d| {
        d.status.running = true;
        d.status.phase = Some("Checking daily rewards".into());
    });
    let app2 = app.clone();
    let res = tauri::async_runtime::spawn(async move { automation::run(&app2, Mode::Light).await }).await;
    if res.is_err() {
        if let Some(w) = app.get_webview_window("worker") {
            let _ = w.destroy();
        }
    }
    let outcome = res.unwrap_or_else(|_| Outcome::Done(String::new()));
    state::update(app, |d| {
        d.status.running = false;
        d.status.phase = None;
        if let Outcome::Halted(m) = &outcome {
            d.status.halted = Some(m.clone());
        }
    });
    match outcome {
        Outcome::Done(m) if !m.is_empty() => state::log_end(app, "info", m),
        Outcome::Halted(m) => {
            state::log_end(app, "error", m.clone());
            notify(app, "Automation halted", &m);
        }
        Outcome::NeedsLogin => {
            state::log_end(app, "warn", SIGN_IN_NEEDED);
            notify(app, "Sign in needed", SIGN_IN_NEEDED);
        }
        _ => {}
    }
}

const SIGN_IN_NEEDED: &str = "Open the tray popup and sign in to Wuxiaworld so the daily check-in can continue.";

/// A run in its own task: if anything in it fails badly, the run ends with
/// a note in Activity and the app carries on.
async fn do_run_guarded(app: &AppHandle, mode: Mode, kind: &str) {
    let _lines = state::LogRun::start(kind);
    let app2 = app.clone();
    let res = tauri::async_runtime::spawn(async move { do_run(&app2, mode).await }).await;
    if res.is_err() {
        for label in ["worker", "worker2"] {
            if let Some(w) = app.get_webview_window(label) {
                let _ = w.destroy();
            }
        }
        state::update(app, |d| {
            d.status.running = false;
            d.status.phase = None;
        });
        state::log_end(app, "error", "A run stopped because of an internal error.");
    }
}

async fn do_run(app: &AppHandle, mode: Mode) {
    state::update(app, |d| {
        d.status.running = true;
        d.status.phase = Some("Starting".into());
    });
    let outcome = automation::run(app, mode).await;
    let now = now_ms();
    let (title, body, level) = match &outcome {
        Outcome::Done(m) => ("Wuxiaworld Check-In", m.clone(), "info"),
        Outcome::Retry(m) => ("Wuxiaworld Check-In", m.clone(), "warn"),
        Outcome::NeedsLogin => (
            "Sign in needed",
            SIGN_IN_NEEDED.to_string(),
            "warn",
        ),
        Outcome::Halted(m) => ("Automation halted", m.clone(), "error"),
    };
    state::log_end(app, level, body.clone());
    let notify_it = state::update(app, |d| {
        d.status.running = false;
        d.status.phase = None;
        d.status.last_run_ms = Some(now);
        d.status.last_result = Some(body.clone());
        if let Outcome::Halted(m) = &outcome {
            d.status.halted = Some(m.clone());
        }
        // Notify on problems always, on success once per day.
        !matches!(outcome, Outcome::Done(_) | Outcome::Retry(_)) || (mode == Mode::Full && (d.status.missions_done() || d.pick_reached()))
    });
    if notify_it {
        notify(app, title, &body);
    }
    // The reader window couldn't open: try a Refresh again shortly, a few
    // times at most. A reading run waits for the user to click Run now again.
    if mode == Mode::Scan && matches!(outcome, Outcome::Retry(_)) {
        if RETRIES.fetch_add(1, Ordering::SeqCst) < MAX_RETRIES {
            let app = app.clone();
            let only = app.state::<AppState>().scan_now.lock().unwrap().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(RETRY_MS)).await;
                let st = app.state::<AppState>();
                st.queue_scan(only);
            });
        }
    } else {
        RETRIES.store(0, Ordering::SeqCst);
    }
}

/// How soon a run that couldn't open its reader window is tried again, and
/// how many times in a row.
const RETRY_MS: u64 = 2 * 60_000;
const MAX_RETRIES: u32 = 3;
static RETRIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

async fn scheduler(app: AppHandle) {
    chapters::backfill(&app);
    // The update check goes first (updater::run_loop, at 8 s).
    tokio::time::sleep(Duration::from_secs(20)).await;
    let mut first = true;
    loop {
        let st = app.state::<AppState>();
        let interval = st.data.lock().unwrap().settings.interval();
        // Woken early, at the daily reset, only for the post-reset rewards check.
        let mut reset_tick = false;
        if !first {
            state::update(&app, |d| d.status.next_tick_ms = Some(now_ms() + interval.as_millis() as i64));
            let until_reset = {
                let d = st.data.lock().unwrap();
                reset_check_at(&d).map(|t| Duration::from_millis((t - now_ms()).max(0) as u64))
            };
            let early = until_reset.filter(|&u| u < interval);
            tokio::select! {
                _ = tokio::time::sleep(early.unwrap_or(interval)) => reset_tick = early.is_some(),
                _ = st.wake.notified() => {}
            }
        }
        let boot = std::mem::replace(&mut first, false);
        // Chapters are read only when the user clicked Run now. Nothing on a
        // timer may start a full run (user's rule, 2026-12-22).
        let go = st.force_run.swap(false, Ordering::SeqCst);
        let scan = st.take_scan();
        let now = now_ms();
        let new_period = st.data.lock().unwrap().status.reset_at_ms.is_some_and(|r| now >= r);
        if new_period {
            let badge = state::update(&app, |d| {
                for s in d.stories.iter_mut() {
                    s.read_today = 0;
                }
                let r = d.status.reset_at_ms;
                let raise = d.status.reset_seen != r && d.status.reset_badge.is_none();
                if raise {
                    d.status.reset_badge = r;
                }
                raise
            });
            if badge {
                tray::refresh(&app);
            }
        }
        // Once per reset (setting "Check rewards right after the reset"):
        // the red mark is up (above), and the rewards page is read now. On
        // a tick that runs a full run anyway, that run reads it instead.
        let reset_due = {
            let d = st.data.lock().unwrap();
            reset_check_due(&d, now)
        };
        if let Some(r) = reset_due {
            let can = state::update(&app, |d| {
                d.status.reset_check_for = Some(r);
                light_allowed(d)
            });
            if reset_tick || !(go || scan) {
                if can {
                    do_light(&app, true).await;
                }
                // The reset wake does only this.
                if reset_tick && !go && !scan {
                    continue;
                }
            }
        }
        // A Refresh someone asked for goes first and only reads novel pages;
        // a run the user started follows right after.
        if scan {
            let kind = match (st.deep_scan.load(Ordering::SeqCst), st.full_scan.load(Ordering::SeqCst)) {
                (true, _) => "Deep scan",
                (_, true) => "Full scan",
                _ => "Refresh",
            };
            do_run_guarded(&app, Mode::Scan, kind).await;
            *st.scan_now.lock().unwrap() = None;
            st.full_scan.store(false, Ordering::SeqCst);
            st.deep_scan.store(false, Ordering::SeqCst);
        }
        if go {
            do_run_guarded(&app, Mode::Full, "Run").await;
        }
        // Right after launch the chapter-list check waits for the next tick
        // when the user chose not to refresh on start.
        let due = {
            let d = st.data.lock().unwrap();
            if scan || (boot && !d.settings.refresh_on_start) { Vec::new() } else { chapters_due(&d, now_ms()) }
        };
        let daily = !due.is_empty();
        if daily {
            *st.scan_now.lock().unwrap() = Some(due);
            state::update(&app, |d| d.status.last_chapter_scan_ms = Some(now_ms()));
            do_run_guarded(&app, Mode::Scan, "Daily refresh").await;
            *st.scan_now.lock().unwrap() = None;
        }
        // Nothing heavier ran on this tick: the light check reads only the
        // daily rewards page (check-in, mission progress, redeem if due).
        // Ticks woken by a button press (Run now, Refresh) don't count.
        let light = !scan && !go && !daily && {
            let d = st.data.lock().unwrap();
            light_due(&d, now_ms(), LAST_LIGHT.load(Ordering::SeqCst))
        };
        if light {
            do_light(&app, false).await;
        }
    }
}

// --------------------------------------------------------------- sign-in --

/// Reads the site's own "who is signed in" value. Runs in the plain sign-in
/// window, which has none of page.js.
const LOGIN_PROBE: &str = r#"
  let u = null;
  try { u = JSON.parse(localStorage.getItem('user') || 'null'); } catch (_) {}
  const name = u && (u.userName || u.username || u.name || (u.profile && u.profile.name));
  return { loggedIn: !!name, userName: name ? String(name) : null };
"#;

fn open_login(app: &AppHandle) -> Result<(), String> {
    // Always start from a fresh window, so a stuck or crashed one can never
    // block signing in until the app restarts.
    if let Some(w) = app.get_webview_window("login") {
        let _ = w.destroy();
    }
    if let Some(p) = app.get_webview_window("popup") {
        let _ = p.destroy();
    }
    let win = bridge::build_site_window(app, "login", &format!("{}/", *bridge::SITE), "Sign in to Wuxiaworld", true, false, false)
        .map_err(|e| e.to_string())?;
    let gen = LOGIN_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    {
        // Record why the window goes away, so a surprise close shows up in Activity.
        let app = app.clone();
        win.on_window_event(move |e| {
            if let WindowEvent::Destroyed = e {
                if LOGIN_GEN.load(Ordering::SeqCst) == gen {
                    let signed_in = app.state::<AppState>().data.lock().unwrap().status.logged_in == Some(true);
                    if !signed_in {
                        state::log(&app, "warn", "Sign-in window closed before sign-in finished");
                    }
                }
            }
        });
    }
    let _ = win.set_focus();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut site = bridge::Site::new(win);
        // Watch page loads until the user is signed in or closes the window.
        // Up to an hour: plenty of time for an authenticator code.
        for _ in 0..1200 {
            if LOGIN_GEN.load(Ordering::SeqCst) != gen || !bridge::window_exists(&app, "login") {
                return; // closed, or replaced by a newer sign-in window
            }
            let url = site.wait_load(Duration::from_secs(3)).await;
            if !url.is_empty() && !url.starts_with(bridge::SITE.as_str()) {
                continue;
            }
            #[derive(serde::Deserialize, Default)]
            #[serde(default, rename_all = "camelCase")]
            struct L {
                logged_in: bool,
                user_name: Option<String>,
            }
            if let Ok(l) = site.call::<L>(LOGIN_PROBE, Duration::from_secs(5)).await {
                if l.logged_in {
                    state::update(&app, |d| {
                        d.status.logged_in = Some(true);
                        d.status.user_name = l.user_name.clone();
                        d.status.login_note = None;
                    });
                    state::log(&app, "info", format!("Signed in as {}", l.user_name.unwrap_or_default()));
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    site.close();
                    // Check in and find each novel's place. No chapter is read.
                    app.state::<AppState>().queue_scan(None);
                    return;
                }
            }
        }
    });
    Ok(())
}

/// Bumped for each new sign-in window, so an old watcher stops when a newer
/// window replaces its own.
static LOGIN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// --------------------------------------------------------------- commands --

#[tauri::command]
fn get_state(app: AppHandle, webview: tauri::Webview) -> serde_json::Value {
    note_pong(webview.label());
    state::snapshot(&app)
}

/// The popup or overlay page answering the blank-window check.
#[tauri::command]
fn ui_alive(webview: tauri::Webview) {
    note_pong(webview.label());
}

/// Whether the page drew a frame while its window was up. A page that runs
/// but doesn't draw is as blank as a dead one: note it, and have WebView2
/// hide and show it, which starts it drawing again. `visible` is what the
/// page was told about itself.
#[tauri::command]
fn ui_drawn(app: AppHandle, window: tauri::WebviewWindow, drew: bool, visible: bool) {
    if drew || !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return;
    }
    let told = if visible { "visible" } else { "hidden" };
    state::log(&app, "warn", format!("The window was open but not drawing (WebView2 had it as {told}); redrew it"));
    let view: &tauri::Webview = window.as_ref();
    let _ = view.hide();
    let _ = view.show();
}

#[tauri::command]
async fn save_settings(app: AppHandle, settings: state::Settings) -> Result<(), String> {
    let autostart = settings.launch_at_login;
    let mode_changed = state::update(&app, |d| {
        let changed = d.settings.app_mode != settings.app_mode;
        d.settings = settings;
        changed
    });
    if mode_changed {
        // Reopen the UI in the new style.
        apply_activation_policy(&app);
        if let Some(w) = app.get_webview_window("popup") {
            let _ = w.destroy();
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        show_popup(&app, None);
    }
    let al = app.autolaunch();
    let _ = if autostart { al.enable() } else { al.disable() };
    app.state::<AppState>().wake.notify_one();
    Ok(())
}

/// Accepts a slug, a novel link or a chapter link.
/// Returns the novel slug and, for a chapter link, the chapter part.
fn parse_link(input: &str) -> Option<(String, Option<String>)> {
    let t = input.trim().trim_end_matches('/');
    let valid = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    // Part chapters can have a dot: "puluo-chapter-498.1".
    let valid_chapter = |p: &str| p.split('.').all(valid);
    let (slug, chapter) = if let Some(i) = t.find("/novel/") {
        let rest = t[i + 7..].split(['?', '#']).next().unwrap_or("");
        let mut parts = rest.split('/');
        (parts.next().unwrap_or(""), parts.next().filter(|p| !p.is_empty()))
    } else {
        (t, None)
    };
    if !valid(slug) || chapter.is_some_and(|c| !valid_chapter(c)) {
        return None;
    }
    Some((slug.to_lowercase(), chapter.map(|c| c.to_lowercase())))
}

/// A chapter's label from its address, until the next scan brings the site's
/// own name: "og-chapter-21" → "Chapter 21", "gtr-chapter-829-2" and
/// "puluo-chapter-829.2" → "Chapter 829.2"; otherwise the address in words.
fn chapter_label(chapter: &str) -> String {
    let words = || chapter.replace('-', " ");
    let Some(i) = chapter.rfind("chapter-") else { return words() };
    let mut parts = chapter[i + 8..].split(['-', '.']);
    let mut number = || parts.next().filter(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()));
    match (number(), number(), parts.next()) {
        (Some(n), Some(part), None) => format!("Chapter {n}.{part}"),
        (Some(n), ..) => format!("Chapter {n}"),
        _ => words(),
    }
}

/// `name`: the site's name for that chapter, if the saved list has it.
fn pin_start(story: &mut Story, slug: &str, chapter: &str, name: Option<&str>) {
    story.chapter_url = Some(format!("{}/novel/{slug}/{chapter}", *bridge::SITE));
    story.chapter_label = Some(name.map_or_else(|| chapter_label(chapter), str::to_string));
    story.next_label = None; // the scan that follows brings it
    story.chapter_status = "unknown".into();
    story.pinned_start = true;
    story.parked = false;
    story.next_locked = false;
    story.note = None;
}

#[tauri::command]
fn add_story(app: AppHandle, input: String, title: Option<String>) -> Result<String, String> {
    let (slug, chapter) =
        parse_link(&input).ok_or("Paste a novel or chapter link, like wuxiaworld.com/novel/overgeared/og-chapter-21")?;
    let name = chapter.as_ref().and_then(|c| chapters::name_of(&app, &slug, &format!("{}/novel/{slug}/{c}", *bridge::SITE)));
    let msg = state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            return match &chapter {
                Some(c) => {
                    pin_start(s, &slug, c, name.as_deref());
                    Ok(format!("{} will now start from {}", if s.title.is_empty() { &slug } else { &s.title }, name.clone().unwrap_or_else(|| chapter_label(c))))
                }
                None => Err("That story is already in the list".to_string()),
            };
        }
        let mut st = Story {
            title: title.unwrap_or_default(),
            slug: slug.clone(),
            enabled: true,
            chapter_status: "unknown".into(),
            ..Default::default()
        };
        if let Some(c) = &chapter {
            pin_start(&mut st, &slug, c, name.as_deref());
        }
        d.stories.push(st);
        Ok(match &chapter {
            Some(c) => format!("Added, starting from {}", name.clone().unwrap_or_else(|| chapter_label(c))),
            None => "Added, starting from Continue Reading".into(),
        })
    })?;
    // Only this novel is read; the others are left as they are.
    app.state::<AppState>().queue_scan(Some(vec![slug]));
    Ok(msg)
}

/// Set where a story starts: a chapter link, or None to follow the site's
/// Continue Reading again.
#[tauri::command]
fn set_story_start(app: AppHandle, slug: String, input: Option<String>) -> Result<String, String> {
    let chapter = match input.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(i) => {
            let (s, c) = parse_link(i).ok_or("Paste a chapter link, like wuxiaworld.com/novel/overgeared/og-chapter-21")?;
            if s != slug {
                return Err("That link is for a different novel".into());
            }
            Some(c.ok_or("That's the novel page; paste a chapter link instead")?)
        }
    };
    let name = chapter.as_ref().and_then(|c| chapters::name_of(&app, &slug, &format!("{}/novel/{slug}/{c}", *bridge::SITE)));
    let msg = state::update(&app, |d| {
        let Some(st) = d.stories.iter_mut().find(|s| s.slug == slug) else {
            return Err("Story not found".to_string());
        };
        Ok(match &chapter {
            Some(c) => {
                pin_start(st, &slug, c, name.as_deref());
                format!("Starts from {}", name.clone().unwrap_or_else(|| chapter_label(c)))
            }
            None => {
                st.pinned_start = false;
                st.chapter_url = None;
                st.chapter_label = None;
                st.chapter_status = "unknown".into();
                st.parked = false;
                st.next_locked = false;
                "Follows Continue Reading again".into()
            }
        })
    })?;
    // Only this novel is read; the others are left as they are.
    app.state::<AppState>().queue_scan(Some(vec![slug]));
    Ok(msg)
}

#[tauri::command]
fn remove_story(app: AppHandle, slug: String) {
    state::update(&app, |d| d.stories.retain(|s| s.slug != slug));
    chapters::remove(&app, &slug);
}

/// Cached cover images, as data URLs by story slug.
#[tauri::command]
fn story_covers(app: AppHandle) -> serde_json::Map<String, serde_json::Value> {
    chapters::covers(&app)
}

/// One story's chapter list (free / owned / locked), as last read.
#[tauri::command]
fn chapter_map(app: AppHandle, slug: String) -> Option<chapters::ChapterMap> {
    chapters::load(&app, &slug)
}

#[tauri::command]
fn set_story_enabled(app: AppHandle, slug: String, enabled: bool) {
    state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.enabled = enabled;
        }
    });
}

/// Fill the gaps for one novel: on, or off. Turning it on also clears a stop
/// from an unlock that couldn't be confirmed, so the next run tries again.
#[tauri::command]
fn set_story_fill_gaps(app: AppHandle, slug: String, on: bool) {
    state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.fill_gaps = Some(on);
            if on {
                s.gap_paused = None;
            }
        }
    });
}

/// Swap a finished novel for another one, in the same place in the list.
/// The old novel's chapter map and cover are removed.
#[tauri::command]
fn replace_story(app: AppHandle, slug: String, input: String) -> Result<String, String> {
    let (new_slug, chapter) =
        parse_link(&input).ok_or("Paste a novel or chapter link, like wuxiaworld.com/novel/overgeared")?;
    if new_slug == slug {
        return Err("That's the same novel".into());
    }
    let msg = state::update(&app, |d| {
        if d.stories.iter().any(|s| s.slug == new_slug) {
            return Err("That story is already in the list".to_string());
        }
        let Some(i) = d.stories.iter().position(|s| s.slug == slug) else {
            return Err("Story not found".to_string());
        };
        let old = d.stories[i].title_or(&slug);
        let mut st = Story { slug: new_slug.clone(), enabled: true, chapter_status: "unknown".into(), ..Default::default() };
        if let Some(c) = &chapter {
            pin_start(&mut st, &new_slug, c, None);
        }
        d.stories[i] = st;
        Ok(format!("Replaced {old} with {new_slug}"))
    })?;
    chapters::remove(&app, &slug);
    // Only this novel is read; the others are left as they are.
    app.state::<AppState>().queue_scan(Some(vec![new_slug]));
    Ok(msg)
}

#[tauri::command]
fn move_story(app: AppHandle, slug: String, up: bool) {
    state::update(&app, |d| d.move_story(&slug, up));
}

#[tauri::command]
fn run_now(app: AppHandle) {
    app.state::<AppState>().request_run();
}

#[tauri::command]
fn refresh_stories(app: AppHandle) -> Result<(), String> {
    app.state::<AppState>().request_scan(false, false)
}

/// Refresh that also re-reads every chapter group, even fully owned ones.
#[tauri::command]
fn full_scan_stories(app: AppHandle) -> Result<(), String> {
    app.state::<AppState>().request_scan(true, false)
}

/// Full scan that skips nothing: every chapter group of every novel, even
/// the free-ready novels a Refresh only times once the missions are done.
#[tauri::command]
fn deep_scan_stories(app: AppHandle) -> Result<(), String> {
    app.state::<AppState>().request_scan(true, true)
}

/// Star or unstar a novel: favorites are read first.
#[tauri::command]
fn set_story_favorite(app: AppHandle, slug: String, on: bool) {
    state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.favorite = on;
        }
    });
}

/// Tick or untick a novel for Refresh, Full scan and Deep scan.
#[tauri::command]
fn set_story_scan(app: AppHandle, slug: String, on: bool) {
    state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.scan_pick = on;
        }
    });
}

/// Direct mode test (v0.2.24): checks Wuxiaworld's own API with your login
/// and reads at most one owned or free chapter through it. See direct.rs.
#[tauri::command]
async fn test_direct(app: AppHandle) -> Result<String, String> {
    direct::run_test(&app).await
}

/// Open a story's listed chapter (or its novel page) in the default browser.
#[tauri::command]
fn open_story(app: AppHandle, slug: String) -> Result<(), String> {
    let url = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        let s = d.stories.iter().find(|s| s.slug == slug).ok_or("Story not found")?;
        let novel = format!("{}/novel/{}", *bridge::SITE, s.slug);
        s.chapter_url.clone().filter(|u| u.starts_with(&format!("{novel}/"))).unwrap_or(novel)
    };
    let url = url.split('#').next().unwrap_or(&url).to_string();
    // Only plain site links, so nothing odd ever reaches the shell.
    if !url.starts_with(&format!("{}/novel/", *bridge::SITE))
        || !url.chars().all(|c| c.is_ascii_alphanumeric() || "-._~:/?=&%".contains(c))
    {
        return Err("That link doesn't look right".into());
    }
    open_in_browser(&url).map_err(|e| format!("Couldn't open your browser: {e}"))
}

fn open_in_browser(url: &str) -> std::io::Result<()> {
    let mut cmd;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // Hands the link to the default browser, like clicking it; no cmd
        // quoting involved. CREATE_NO_WINDOW keeps a console from flashing.
        cmd = std::process::Command::new("rundll32.exe");
        cmd.arg("url.dll,FileProtocolHandler").arg(url).creation_flags(0x0800_0000);
    }
    #[cfg(target_os = "macos")]
    {
        cmd = std::process::Command::new("open");
        cmd.arg(url);
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        cmd = std::process::Command::new("xdg-open");
        cmd.arg(url);
    }
    cmd.spawn().map(|_| ())
}

#[tauri::command]
fn clear_halt(app: AppHandle) {
    state::update(&app, |d| d.status.halted = None);
    state::log(&app, "info", "Halt cleared by you");
}

// Async on purpose: on Windows, creating a webview window from a synchronous
// command (or an event handler) deadlocks WebView2.
#[tauri::command]
async fn sign_in(app: AppHandle) -> Result<(), String> {
    open_login(&app)
}

#[tauri::command]
async fn sign_out(app: AppHandle) -> Result<(), String> {
    let _guard = automation::WORKER_LOCK.lock().await;
    let win = bridge::open_site_window(&app, "worker", "about:blank", "Wuxiaworld reader", false, true, true)
        .await
        .map_err(|e| e.to_string())?;
    let res = win.clear_all_browsing_data().map_err(|e| e.to_string());
    let _ = win.destroy();
    creds::clear();
    creds::clear_session();
    direct::forget_login();
    state::update(&app, |d| {
        d.status.logged_in = Some(false);
        d.status.user_name = None;
        d.settings.auto_relogin = false;
    });
    state::log(&app, "info", "Signed out and cleared the saved session");
    res
}

#[tauri::command]
fn save_credentials(app: AppHandle, username: String, password: String) -> Result<(), String> {
    if username.trim().is_empty() || password.is_empty() {
        return Err("Enter both your email/username and password".into());
    }
    creds::set(&creds::Credentials { username: username.trim().into(), password })?;
    state::update(&app, |d| d.settings.auto_relogin = true);
    Ok(())
}

#[tauri::command]
fn clear_credentials(app: AppHandle) {
    creds::clear();
    state::update(&app, |d| d.settings.auto_relogin = false);
}

#[tauri::command]
async fn import_bookmarks(app: AppHandle) -> Result<u32, String> {
    let items = automation::import_bookmarks(&app).await?;
    let added = state::update(&app, |d| {
        let mut n = 0;
        for it in items {
            if !d.stories.iter().any(|s| s.slug == it.slug) {
                d.stories.push(Story {
                    slug: it.slug,
                    title: it.title,
                    enabled: false,
                    chapter_status: "unknown".into(),
                    ..Default::default()
                });
                n += 1;
            }
        }
        n
    });
    Ok(added)
}

#[tauri::command]
async fn check_updates(app: AppHandle) -> Result<String, String> {
    match updater::check(&app).await? {
        Some(v) => {
            let manual = app.state::<AppState>().data.lock().unwrap().settings.manual_updates;
            if !manual {
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = updater::install(&app2).await {
                        state::log(&app2, "warn", format!("Update didn't install: {e}"));
                    }
                });
                Ok(format!("Installing v{v}; the app will restart in a moment"))
            } else {
                Ok(format!("Version {v} is available"))
            }
        }
        None => Ok(format!("You're on the latest version (v{})", app.package_info().version)),
    }
}

#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    updater::install(&app).await
}

/// The app's page saw the user click, type or bring it to the front. This
/// covers a window that was already in front when the reset came, which
/// gets no new focus event.
#[tauri::command]
fn app_seen(app: AppHandle) {
    clear_reset_badge(&app);
}

#[tauri::command]
fn hide_popup(app: AppHandle) {
    if let Some(w) = app.get_webview_window("popup") {
        let _ = w.destroy();
    }
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

// ------------------------------------------------------------------- main --

fn main() {
    let _ = STARTED.set(std::time::Instant::now());
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_popup_async(app, None)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--background"])))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let path = app.path().app_data_dir()?.join("state.json");
            let version = app.package_info().version.to_string();
            app.manage(AppState::load(path, &version));
            app.state::<AppState>().save();
            apply_activation_policy(app.handle());

            let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
            let run = MenuItem::with_id(app, "run", "Run now", true, None::<&str>)?;
            let pause = MenuItem::with_id(app, "pause", "Pause / resume", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &run, &pause, &sep, &quit])?;

            #[cfg(target_os = "macos")]
            let tray = TrayIconBuilder::with_id("main")
                .icon_templated(tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))?);
            #[cfg(not(target_os = "macos"))]
            let tray = TrayIconBuilder::with_id("main")
                .icon(tray::image(tray::Look::default(), tray::icon_size()));

            // Right-click opens the stories overlay. Linux tray icons can't
            // report clicks, so they keep a plain menu instead.
            #[cfg(target_os = "linux")]
            let tray = tray.menu(&menu).show_menu_on_left_click(false);
            #[cfg(not(target_os = "linux"))]
            let _ = &menu;
            tray
                .tooltip("Wuxiaworld Check-In")
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => show_popup_async(app, None),
                    "run" => run_now(app.clone()),
                    "pause" => {
                        state::update(app, |d| d.settings.paused = !d.settings.paused);
                        app.state::<AppState>().wake.notify_one();
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| match e {
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } => {
                        hide_overlay(tray.app_handle());
                        toggle_popup(tray.app_handle(), Some(rect));
                    }
                    TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, rect, .. } => {
                        toggle_overlay(tray.app_handle(), Some(rect));
                    }
                    // Get the overlay ready while the pointer is on its way.
                    TrayIconEvent::Enter { .. } => prewarm_overlay(tray.app_handle()),
                    _ => {}
                })
                .build(app)?;

            // Keep autostart in step with the saved setting.
            let want = app.state::<AppState>().data.lock().unwrap().settings.launch_at_login;
            let al = app.autolaunch();
            if al.is_enabled().unwrap_or(false) != want {
                let _ = if want { al.enable() } else { al.disable() };
            }

            // First launch: show the popup so there's something to set up.
            // The window style opens its window too, unless set to start minimized.
            // After an update it opens only if it was in use before.
            let reopen = state::update(app.handle(), |d| d.status.reopen_after_update.take());
            let fresh = {
                let st = app.state::<AppState>();
                let d = st.data.lock().unwrap();
                (d.stories.is_empty() && d.status.logged_in != Some(true))
                    || (d.settings.window_mode() && reopen.unwrap_or(!d.settings.start_minimized))
            };
            if fresh {
                show_popup(app.handle(), None);
            }

            // A crash while no window was watching, or from before the app
            // was restarted.
            crash::look(app.handle(), 1);

            // The check-in, reset and mission marks, as of the saved state.
            tray::refresh(app.handle());
            tauri::async_runtime::spawn(scheduler(app.handle().clone()));
            tauri::async_runtime::spawn(updater::run_loop(app.handle().clone()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bridge::automation_report,
            get_state,
            ui_alive,
            ui_drawn,
            save_settings,
            add_story,
            set_story_start,
            remove_story,
            set_story_enabled,
            set_story_fill_gaps,
            replace_story,
            move_story,
            run_now,
            refresh_stories,
            full_scan_stories,
            deep_scan_stories,
            set_story_scan,
            set_story_favorite,
            test_direct,
            open_story,
            clear_halt,
            sign_in,
            sign_out,
            save_credentials,
            clear_credentials,
            import_bookmarks,
            hide_popup,
            app_seen,
            overlay_action,
            story_covers,
            chapter_map,
            check_updates,
            install_update,
            quit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building the app");

    app.run(|_app, event| {
        // Closing every window must not quit a tray app.
        if let RunEvent::ExitRequested { api, code: None, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(test)]
mod tests {
    /// Every UI command must be registered for the ACL (build.rs) and allowed
    /// for the popup/overlay (capabilities/popup.json), or clicking it fails
    /// with "not allowed by ACL" (v0.1.12's open_story).
    /// Every reader window must be allowed to report probe results, in the
    /// app and in the e2e config, or its probes time out.
    /// Every webview window must start with the same browser flags: WebView2
    /// refuses (an empty window) one whose flags differ from the others'.
    #[test]
    fn daily_read_takes_only_the_novels_that_are_due() {
        let (h, now) = (3_600_000, 100 * 86_400_000);
        let story = |slug: &str, age: Option<i64>| Story {
            slug: slug.into(),
            enabled: true,
            chapter_map_at_ms: age.map(|a| now - a * h),
            ..Default::default()
        };
        let mut d = state::Persisted { stories: vec![story("a", Some(2)), story("new", None)], ..Default::default() };
        d.status.logged_in = Some(true);
        // A novel that was never read doesn't bring the others along.
        assert_eq!(chapters_due(&d, now), ["new"]);
        // Once one is a day old, the ones close to it are read too.
        d.stories = vec![story("a", Some(2)), story("b", Some(25)), story("c", Some(20))];
        assert_eq!(chapters_due(&d, now), ["b", "c"]);
        d.stories.remove(1);
        assert!(chapters_due(&d, now).is_empty());
    }

    #[test]
    fn a_page_that_keeps_dying_isnt_rebuilt_forever() {
        let mut past = Vec::new();
        assert!((0..4).all(|i| may_recover(&mut past, i * 1000)));
        assert!(!may_recover(&mut past, 5_000));
        // A minute later it may try again.
        assert!(may_recover(&mut past, 60_500));
    }

    #[test]
    fn every_window_uses_the_shared_browser_args() {
        for (name, src) in [("main.rs", include_str!("main.rs")), ("bridge.rs", include_str!("bridge.rs"))] {
            let builds = src.matches("WebviewWindowBuilder::new(").count();
            let args = src.matches(".additional_browser_args(").count();
            assert_eq!(builds, args, "{name}: a window without BROWSER_ARGS");
        }
        assert!(super::BROWSER_ARGS.contains("msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion"));
        assert_eq!(super::BROWSER_ARGS.matches("--disable-features").count(), 1, "only one --disable-features counts");
    }

    /// The update script waits for webview helpers by the app's identifier.
    #[test]
    fn webview_marker_matches_identifier() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], crate::updater::WEBVIEW_DIR_MARK);
    }

    #[test]
    fn reader_windows_can_report() {
        let caps = include_str!("../capabilities/wuxiaworld.json");
        let e2e = include_str!("../../e2e/tauri.e2e.json");
        let bridge = include_str!("bridge.rs");
        for label in ["worker", "worker2"] {
            let q = format!("\"{label}\"");
            assert!(caps.contains(&q) && e2e.contains(&q) && bridge.contains(&q), "{label} can't report back");
        }
    }

    #[test]
    fn ui_commands_are_allowed() {
        let main = include_str!("main.rs");
        let build = include_str!("../build.rs");
        let caps = include_str!("../capabilities/popup.json");
        let mut lines = main.lines();
        let mut n = 0;
        while let Some(l) = lines.next() {
            if l.trim() != "#[tauri::command]" {
                continue;
            }
            let sig = lines.next().unwrap_or_default();
            let name = sig.split("fn ").nth(1).and_then(|r| r.split(['(', '<']).next()).unwrap_or_default().trim();
            if name.is_empty() || name == "automation_report" {
                continue;
            }
            n += 1;
            assert!(build.contains(&format!("\"{name}\"")), "{name} missing from build.rs COMMANDS");
            let perm = format!("\"allow-{}\"", name.replace('_', "-"));
            assert!(caps.contains(&perm), "{name} not allowed in capabilities/popup.json");
        }
        assert!(n > 10, "found only {n} commands");
    }

    use super::*;

    #[test]
    fn parses_links() {
        assert_eq!(parse_link("overgeared"), Some(("overgeared".into(), None)));
        assert_eq!(
            parse_link("https://www.wuxiaworld.com/novel/overgeared"),
            Some(("overgeared".into(), None))
        );
        assert_eq!(
            parse_link("https://www.wuxiaworld.com/novel/overgeared/og-chapter-21"),
            Some(("overgeared".into(), Some("og-chapter-21".into())))
        );
        assert_eq!(
            parse_link("wuxiaworld.com/novel/realm-walker/chapter-1-the-gift/?x=1#top"),
            Some(("realm-walker".into(), Some("chapter-1-the-gift".into())))
        );
        assert_eq!(parse_link("https://www.wuxiaworld.com/novel/bad slug"), None);
        assert_eq!(chapter_label("og-chapter-21"), "Chapter 21");
        assert_eq!(chapter_label("prologue"), "prologue");
        assert_eq!(chapter_label("chapter-1-the-gift"), "Chapter 1");
        assert_eq!(chapter_label("gtr-chapter-829-2"), "Chapter 829.2");
        assert_eq!(chapter_label("puluo-chapter-829.2"), "Chapter 829.2");
        assert_eq!(
            parse_link("https://www.wuxiaworld.com/novel/the-overlord-of-puluo/puluo-chapter-498.1"),
            Some(("the-overlord-of-puluo".into(), Some("puluo-chapter-498.1".into())))
        );
        assert_eq!(parse_link("https://www.wuxiaworld.com/novel/x/../y"), None);
    }
}

#[cfg(test)]
mod data_tests {
    use super::*;

    #[test]
    fn fixes_mission_totals() {
        // What v0.1.7 saved for the user: every card read as 2/2.
        let mut ms: Vec<state::Mission> = [2, 5, 10]
            .iter()
            .map(|&t| state::Mission { target: t, progress: 2, total: 2, redeemed: true, can_redeem: false, reward: 0 })
            .collect();
        ms.iter_mut().for_each(|m| m.normalize());
        let got: Vec<(u32, u32)> = ms.iter().map(|m| (m.progress, m.total)).collect();
        assert_eq!(got, vec![(2, 2), (5, 5), (10, 10)]);
        let mut m = state::Mission { target: 10, progress: 4, total: 10, redeemed: false, can_redeem: false, reward: 0 };
        m.normalize();
        assert_eq!((m.progress, m.total), (4, 10));
    }

    #[test]
    fn counts_free_chapters() {
        let now = 1_000_000;
        let story = |ready: bool, avail: Option<u32>, at: Option<i64>, auto: bool| state::Story {
            slug: "s".into(),
            enabled: true,
            free_ready: ready,
            free_available: avail,
            free_per_period: Some(2),
            free_at_ms: at,
            auto_unlock_on: auto,
            ..Default::default()
        };
        let mut d = state::Persisted::default();
        d.stories = vec![
            story(true, Some(2), None, false),
            story(true, Some(1), None, false),
            story(false, None, Some(now - 5), false), // timer ran out since the last look
            story(false, None, Some(now + 5), false), // still counting down
            story(true, Some(2), None, true),         // Auto Unlock on: never counted
        ];
        assert_eq!(d.free_total(now), 5);
        d.stories.push(story(true, Some(2), None, false));
        d.stories.push(story(true, Some(2), None, false));
        d.stories.push(story(true, Some(1), None, false));
        assert_eq!(d.free_total(now), 10);
    }

    #[test]
    fn only_run_now_reads_chapters() {
        // A full run is the only thing that reads, and only the user's click
        // asks for one.
        let src = include_str!("main.rs").split("mod tests").next().unwrap();
        assert_eq!(src.matches("do_run_guarded(&app, Mode::Full").count(), 1);
        assert_eq!(src.matches(".request_run()").count(), 1);
        assert!(src.contains("fn run_now(app: AppHandle) {\n    app.state::<AppState>().request_run();"));
    }

    #[test]
    fn rewards_check_waits_for_a_sign_in() {
        let mut d = state::Persisted::default();
        assert!(light_due(&d, 100_000_000, 0), "finds out whether there's a sign-in");
        d.status.logged_in = Some(false);
        assert!(!light_due(&d, 100_000_000, 0));
        d.status.logged_in = Some(true);
        assert!(light_due(&d, 100_000_000, 0));
        d.settings.paused = true;
        assert!(!light_due(&d, 100_000_000, 0));
    }

    #[test]
    fn keeps_unknown_settings() {
        // "Use free chapters once 10 are ready" was removed in v0.2.36. An
        // older version still finds the user's choice in the file.
        let old: state::Settings = serde_json::from_str(r#"{"intervalValue":5,"freeSweep":false}"#).unwrap();
        assert_eq!(serde_json::to_value(&old).unwrap()["freeSweep"], false);
    }

    #[test]
    fn keeps_data_across_versions() {
        let dir = std::env::temp_dir().join(format!("ww-test-{}", state::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        // A file from an older version, plus a field from some future version.
        std::fs::write(
            &path,
            r#"{"settings":{"intervalValue":3,"intervalUnit":"hours","futureSetting":true},
               "stories":[{"slug":"overgeared","enabled":true,"futureField":"x"}],"futureTop":1}"#,
        )
        .unwrap();
        let st = AppState::load(path.clone(), "9.9.9");
        st.save();
        let d = st.data.lock().unwrap().clone();
        assert_eq!(d.settings.interval_value, 3);
        assert_eq!(d.settings.app_mode, "tray"); // new field gets its default
        assert!(d.settings.fill_gaps, "fill the gaps is on by default for existing users");
        assert!(!d.settings.start_minimized && d.settings.refresh_on_start, "startup behaves as before until changed");
        assert!(d.settings.reset_check, "the post-reset rewards check is on for existing users");
        assert!(st.force_scan.load(Ordering::SeqCst), "an update re-reads the stories by default");
        assert_eq!(d.stories[0].fill_gaps, None);
        assert_eq!(d.stories[0].slug, "overgeared");
        assert!(dir.join("state.vold.json").exists()); // backup made
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("futureSetting") && saved.contains("futureField") && saved.contains("futureTop"));
        assert!(saved.contains("\"appVersion\": \"9.9.9\""));

        // A corrupt file is set aside and the backup is used.
        std::fs::write(&path, "{ not json").unwrap();
        let st = AppState::load(path.clone(), "9.9.9");
        assert_eq!(st.data.lock().unwrap().stories.len(), 1);
        assert!(std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("state.unreadable-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn post_reset_check_runs_once_per_reset() {
        let mut d = state::Persisted::default();
        assert!(d.settings.reset_check, "on by default");
        assert_eq!(reset_check_at(&d), None, "no reset known yet");
        d.status.reset_at_ms = Some(1_000_000);
        assert_eq!(reset_check_at(&d), Some(1_000_000 + RESET_CHECK_DELAY_MS));
        assert_eq!(reset_check_due(&d, 1_000_000), None, "waits a little past the reset");
        assert_eq!(reset_check_due(&d, 1_000_000 + RESET_CHECK_DELAY_MS), Some(1_000_000));
        d.status.reset_check_for = Some(1_000_000);
        assert_eq!(reset_check_due(&d, 2_000_000), None, "only once for that reset");
        d.status.reset_at_ms = Some(1_000_000 + 86_400_000);
        assert_eq!(reset_check_at(&d), Some(1_000_000 + 86_400_000 + RESET_CHECK_DELAY_MS), "armed for the next one");
        d.settings.reset_check = false;
        assert_eq!(reset_check_at(&d), None, "switched off");
    }

    #[test]
    fn skips_refresh_on_start_when_asked() {
        let dir = std::env::temp_dir().join(format!("ww-test-nr-{}", state::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(&path, r#"{"appVersion":"0.2.10","settings":{"refreshOnStart":false,"startMinimized":true,"appMode":"window"}}"#).unwrap();
        let st = AppState::load(path.clone(), "9.9.9");
        assert!(!st.force_scan.load(Ordering::SeqCst), "no re-read after an update when switched off");
        st.save();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("\"refreshOnStart\": false") && saved.contains("\"startMinimized\": true"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
