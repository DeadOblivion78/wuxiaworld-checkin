#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod automation;
mod bridge;
mod chapter_name;
mod chapters;
mod crash;
mod creds;
mod direct;
mod dropbox;
mod engine;
mod plan;
mod state;
mod sync;
mod tray;
mod tray_art;
mod ui;
mod updater;

use automation::{Mode, Outcome};
use state::{now_ms, AppState, Story};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_notification::NotificationExt;

/// WebView2 browser flags, the same for every window that opens the site
/// (sign-in, and the reader when direct requests fail): they share one
/// browser process, which refuses a window with different flags. Starts from
/// wry's defaults (they're replaced, not added to), without Chromium's
/// "is this window covered?" tracking, which can leave a window blank.
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion \
--disable-backgrounding-occluded-windows --disable-renderer-backgrounding";

/// When the app started: a crash in its first seconds has other causes than
/// one after hours.
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// When the sign-in window was last brought back (ms).
static RECOVERIES: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());

/// A WebView2 process behind the sign-in window died, which leaves it empty:
/// say why, and open it again.
async fn login_failed(app: AppHandle, gen: u64, failure: engine::Failure, why: String) {
    // One that only hangs may still recover.
    if failure == engine::Failure::Hung || LOGIN_GEN.load(Ordering::SeqCst) != gen {
        return;
    }
    let version = tauri::webview_version().unwrap_or_else(|_| "unknown".into());
    let up = STARTED.get().map_or(0, |t| t.elapsed().as_secs());
    let up = if up < 600 { format!("{up} s") } else { format!("{} min", up / 60) };
    state::log(&app, "warn", format!("The sign-in window went blank and is being reopened: {why} (WebView2 {version}, {up} after the app started)"));
    crash::look(&app, 20);
    if ui::may_recover(&mut RECOVERIES.lock().unwrap(), now_ms()) {
        if let Err(e) = open_login(&app) {
            state::log(&app, "warn", format!("Couldn't reopen the sign-in window: {e}"));
        }
    } else {
        state::log(&app, "warn", "The sign-in window keeps going blank; click Sign in to try again");
    }
}

/// macOS: a dock icon only in window mode; menu-bar only in tray mode.
fn apply_activation_policy(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        // The windows are in a process of their own, with its own dock icon.
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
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
    for _ in 0..80 {
        // A click on Unlock doesn't wait for that.
        if direct::spend::waiting() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let mut first = true;
    loop {
        let st = app.state::<AppState>();
        let interval = st.data.lock().unwrap().settings.interval();
        // Woken early, at the daily reset, only for the post-reset rewards check.
        let mut reset_tick = false;
        if !first && !direct::spend::waiting() {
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
        // The chapters the user chose in the grid and clicked Unlock for. The
        // rest of this turn goes on as if that click hadn't woken it.
        if let Some(job) = direct::spend::take() {
            direct::spend::run(&app, job).await;
            if !first && !reset_tick && !st.force_run.load(Ordering::SeqCst) && !st.force_scan.load(Ordering::SeqCst) {
                continue;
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
    ui::close_main();
    let win = bridge::build_site_window(app, "login", &format!("{}/", *bridge::SITE), "Sign in to Wuxiaworld", true, false, false)
        .map_err(|e| e.to_string())?;
    let gen = LOGIN_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    {
        let app2 = app.clone();
        engine::watch(app, &win, move |failure, why| {
            tauri::async_runtime::spawn(login_failed(app2.clone(), gen, failure, why));
        });
    }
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

async fn save_settings(app: AppHandle, settings: state::Settings) -> Result<(), String> {
    let autostart = settings.launch_at_login;
    let mode_changed = state::update(&app, |d| {
        let changed = d.settings.app_mode != settings.app_mode;
        d.settings = settings;
        changed
    });
    if mode_changed {
        // Reopen the UI in the new style.
        ui::show(&app, None);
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

/// Follow the site's Continue Reading again.
fn unpin_start(story: &mut Story) {
    story.pinned_start = false;
    story.chapter_url = None;
    story.chapter_label = None;
    story.chapter_status = "unknown".into();
    story.parked = false;
    story.next_locked = false;
}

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
                unpin_start(st);
                "Follows Continue Reading again".into()
            }
        })
    })?;
    // Only this novel is read; the others are left as they are.
    app.state::<AppState>().queue_scan(Some(vec![slug]));
    Ok(msg)
}

fn remove_story(app: AppHandle, slug: String) {
    state::update(&app, |d| d.stories.retain(|s| s.slug != slug));
    chapters::remove(&app, &slug);
}

/// One story's chapter list (free / owned / locked), as last read.
fn chapter_map(app: AppHandle, slug: String) -> Option<chapters::ChapterMap> {
    chapters::load(&app, &slug)
}

fn set_story_enabled(app: AppHandle, slug: String, enabled: bool) {
    state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.enabled = enabled;
        }
    });
}

/// Fill the gaps for one novel: on, or off. Turning it on also clears a stop
/// from an unlock that couldn't be confirmed, so the next run tries again.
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

fn move_story(app: AppHandle, slug: String, up: bool) {
    state::update(&app, |d| d.move_story(&slug, up));
}

fn run_now(app: AppHandle) {
    app.state::<AppState>().request_run();
}

fn refresh_stories(app: AppHandle) -> Result<(), String> {
    app.state::<AppState>().request_scan(false, false)
}

/// Refresh that also re-reads every chapter group, even fully owned ones.
fn full_scan_stories(app: AppHandle) -> Result<(), String> {
    app.state::<AppState>().request_scan(true, false)
}

/// Full scan that skips nothing: every chapter group of every novel, even
/// the free-ready novels a Refresh only times once the missions are done.
fn deep_scan_stories(app: AppHandle) -> Result<(), String> {
    app.state::<AppState>().request_scan(true, true)
}

/// Star or unstar a novel: favorites are read first.
fn set_story_favorite(app: AppHandle, slug: String, on: bool) {
    state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.favorite = on;
        }
    });
}

/// Tick or untick a novel for Refresh, Full scan and Deep scan.
fn set_story_scan(app: AppHandle, slug: String, on: bool) {
    state::update(&app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.scan_pick = on;
        }
    });
}

/// Direct mode test (v0.2.24): checks Wuxiaworld's own API with your login
/// and reads at most one owned or free chapter through it. See direct.rs.
async fn test_direct(app: AppHandle) -> Result<String, String> {
    direct::run_test(&app).await
}

/// The novel's own page, or its listed chapter if there is one.
fn story_link(s: &Story, chapter: bool) -> String {
    let novel = format!("{}/novel/{}", *bridge::SITE, s.slug);
    s.chapter_url.clone().filter(|u| chapter && u.starts_with(&format!("{novel}/"))).unwrap_or(novel)
}

/// Open a story's novel page or listed chapter in the default browser.
fn open_story(app: AppHandle, slug: String, chapter: bool) -> Result<(), String> {
    let url = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        let s = d.stories.iter().find(|s| s.slug == slug).ok_or("Story not found")?;
        story_link(s, chapter)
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

/// Open the site's daily rewards page in the default browser.
fn open_rewards() -> Result<(), String> {
    open_in_browser(&bridge::rewards_url()).map_err(|e| format!("Couldn't open your browser: {e}"))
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

fn clear_halt(app: AppHandle) {
    state::update(&app, |d| d.status.halted = None);
    state::log(&app, "info", "Halt cleared by you");
}

// Async on purpose: on Windows, creating a webview window from a synchronous
// command (or an event handler) deadlocks WebView2.
async fn sign_in(app: AppHandle) -> Result<(), String> {
    open_login(&app)
}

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

fn save_credentials(app: AppHandle, username: String, password: String) -> Result<(), String> {
    if username.trim().is_empty() || password.is_empty() {
        return Err("Enter both your email/username and password".into());
    }
    creds::set(&creds::Credentials { username: username.trim().into(), password })?;
    state::update(&app, |d| d.settings.auto_relogin = true);
    Ok(())
}

fn clear_credentials(app: AppHandle) {
    creds::clear();
    state::update(&app, |d| d.settings.auto_relogin = false);
}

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

async fn install_update(app: AppHandle) -> Result<(), String> {
    updater::install(&app).await
}

fn quit(app: AppHandle) {
    app.exit(0);
}

/// One of a command's arguments, by name.
fn arg<T: serde::de::DeserializeOwned>(args: &serde_json::Value, name: &str) -> Result<T, String> {
    serde_json::from_value(args[name].clone()).map_err(|e| format!("{name}: {e}"))
}

fn to_json(v: impl serde::Serialize) -> Result<serde_json::Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// What the app's window can ask for (native/src/ui.rs).
pub async fn dispatch(app: &AppHandle, cmd: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
    let app = app.clone();
    match cmd {
        "save_settings" => to_json(save_settings(app, arg(&args, "settings")?).await?),
        "add_story" => to_json(add_story(app, arg(&args, "input")?, arg(&args, "title")?)?),
        "set_story_start" => to_json(set_story_start(app, arg(&args, "slug")?, arg(&args, "input")?)?),
        "remove_story" => to_json(remove_story(app, arg(&args, "slug")?)),
        "chapter_map" => to_json(chapter_map(app, arg(&args, "slug")?)),
        "set_story_enabled" => to_json(set_story_enabled(app, arg(&args, "slug")?, arg(&args, "enabled")?)),
        "set_story_fill_gaps" => to_json(set_story_fill_gaps(app, arg(&args, "slug")?, arg(&args, "on")?)),
        "replace_story" => to_json(replace_story(app, arg(&args, "slug")?, arg(&args, "input")?)?),
        "move_story" => to_json(move_story(app, arg(&args, "slug")?, arg(&args, "up")?)),
        "run_now" => to_json(run_now(app)),
        "unlock_with_keys" => to_json(direct::spend::ask(&app, direct::spend::Job { slug: arg(&args, "slug")?, paths: arg(&args, "paths")? })?),
        "stop_unlocking" => to_json(direct::spend::stop()),
        "refresh_stories" => to_json(refresh_stories(app)?),
        "full_scan_stories" => to_json(full_scan_stories(app)?),
        "deep_scan_stories" => to_json(deep_scan_stories(app)?),
        "set_story_favorite" => to_json(set_story_favorite(app, arg(&args, "slug")?, arg(&args, "on")?)),
        "set_story_scan" => to_json(set_story_scan(app, arg(&args, "slug")?, arg(&args, "on")?)),
        "test_direct" => to_json(test_direct(app).await?),
        "open_story" => to_json(open_story(app, arg(&args, "slug")?, arg(&args, "chapter")?)?),
        "open_rewards" => to_json(open_rewards()?),
        "clear_halt" => to_json(clear_halt(app)),
        "sign_in" => to_json(sign_in(app).await?),
        "sign_out" => to_json(sign_out(app).await?),
        "save_credentials" => to_json(save_credentials(app, arg(&args, "username")?, arg(&args, "password")?)?),
        "clear_credentials" => to_json(clear_credentials(app)),
        "import_bookmarks" => to_json(import_bookmarks(app).await?),
        "check_updates" => to_json(check_updates(app).await?),
        "install_update" => to_json(install_update(app).await?),
        "sync_connect" => to_json(sync::connect(app).await?),
        "sync_disconnect" => to_json(sync::disconnect(app).await),
        "sync_now" => to_json(sync::sync_now(app).await?),
        // For e2e/sync.mjs: busy as during a run.
        #[cfg(debug_assertions)]
        "debug_hold" => {
            let guard = automation::WORKER_LOCK.lock().await;
            let ms = arg(&args, "ms")?;
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                drop(guard);
            });
            Ok(serde_json::Value::Null)
        }
        "quit" => to_json(quit(app)),
        _ => Err(format!("unknown command {cmd}")),
    }
}

/// The window library (winit) can blur what's behind a window, with two calls
/// Apple doesn't document. This app never asks for it. With these here macOS's
/// own aren't looked for, so the app still starts if Apple removes them.
#[cfg(target_os = "macos")]
mod no_blur {
    use std::ffi::c_void;

    #[no_mangle]
    extern "C" fn CGSMainConnectionID() -> *mut c_void {
        std::ptr::null_mut()
    }

    #[no_mangle]
    extern "C" fn CGSSetWindowBackgroundBlurRadius(_: *mut c_void, _: isize, _: i64) -> i32 {
        0
    }
}

#[global_allocator]
static MEMORY: checkin_ui::big::Big = checkin_ui::big::Big;

// ------------------------------------------------------------------- main --

fn main() {
    // The app's own windows are this same exe, started by the app itself.
    if std::env::args().nth(1).as_deref() == Some(ui::FLAG) {
        if let Err(e) = checkin_ui::run() {
            eprintln!("the window failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    let _ = STARTED.set(std::time::Instant::now());
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| ui::show(app, None)))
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

            // Right-click opens the menu window. Linux tray icons can't
            // report clicks, so they keep a plain menu instead.
            #[cfg(target_os = "linux")]
            let tray = tray.menu(&menu).show_menu_on_left_click(false);
            #[cfg(not(target_os = "linux"))]
            let _ = &menu;
            tray
                .tooltip("Wuxiaworld Check-In")
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => ui::show(app, None),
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
                        ui::toggle(tray.app_handle(), Some(rect));
                    }
                    TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, rect, .. } => {
                        ui::toggle_menu(tray.app_handle(), Some(rect));
                    }
                    // Get the window process ready while the pointer is on its way.
                    TrayIconEvent::Enter { .. } => ui::prewarm(tray.app_handle()),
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
                ui::show(app.handle(), None);
            }

            // A crash while no window was watching, or from before the app
            // was restarted.
            crash::look(app.handle(), 1);

            // The check-in, reset and mission marks, as of the saved state.
            tray::refresh(app.handle());
            tauri::async_runtime::spawn(scheduler(app.handle().clone()));
            tauri::async_runtime::spawn(updater::run_loop(app.handle().clone()));
            tauri::async_runtime::spawn(sync::run_loop(app.handle().clone()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![bridge::automation_report])
        .build(tauri::generate_context!())
        .expect("error while building the app");

    app.run(|_app, event| {
        // Opened again while it runs. Clicks on the Dock icon go to the window's
        // own process (native/src/dock.rs).
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen { .. } = event {
            apply_activation_policy(_app);
            ui::show(_app, None);
        }
        if let RunEvent::Exit = event {
            ui::stop();
        }
        // Closing every window must not quit a tray app.
        if let RunEvent::ExitRequested { api, code: None, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(test)]
mod tests {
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

    /// Every webview window must start with the same browser flags: WebView2
    /// refuses (an empty window) one whose flags differ from the others'.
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

    /// Every reader window must be allowed to report probe results, in the
    /// app and in the e2e config, or its probes time out.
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

    /// Every command the window sends is one the app knows, with the
    /// arguments it takes.
    #[test]
    fn window_commands_are_known() {
        let ui = include_str!("../../native/src/ui.rs");
        let main = include_str!("main.rs");
        let table = &main[main.find("pub async fn dispatch").unwrap()..];
        let mut n = 0;
        for how in ["call(\"", "call_then(\"", "scan(\""] {
            for cmd in ui.split(how).skip(1).map(|r| r.split('"').next().unwrap()) {
                n += 1;
                assert!(table.contains(&format!("\n        \"{cmd}\" => ")), "{cmd} is missing from dispatch");
            }
        }
        assert!(n > 20, "found only {n} commands");
    }

    use super::*;

    #[test]
    fn title_opens_the_novel_and_chapter_the_chapter() {
        let novel = format!("{}/novel/overgeared", *bridge::SITE);
        let mut s = Story { slug: "overgeared".into(), chapter_url: Some(format!("{novel}/og-chapter-21")), ..Default::default() };
        assert_eq!(story_link(&s, false), novel);
        assert_eq!(story_link(&s, true), format!("{novel}/og-chapter-21"));
        // Without a chapter of this novel, both open the novel.
        s.chapter_url = Some(format!("{novel}-2/chapter-1"));
        assert_eq!(story_link(&s, true), novel);
        s.chapter_url = None;
        assert_eq!(story_link(&s, true), novel);
    }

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
    fn only_the_unlock_button_spends_keys() {
        // One place asks for it, the window's command, and one does it, the
        // scheduler with what was asked for.
        let main = include_str!("main.rs").split("mod tests").next().unwrap();
        assert_eq!(main.matches("spend::ask(").count(), 1);
        assert!(main.contains("\"unlock_with_keys\" => to_json(direct::spend::ask("));
        assert_eq!(main.matches("spend::run(").count(), 1);
        assert!(main.contains("if let Some(job) = direct::spend::take() {\n            direct::spend::run("));
        // Nothing else can send it.
        for (name, src) in [
            ("automation", include_str!("automation.rs")),
            ("direct", include_str!("direct.rs").split("mod tests").next().unwrap()),
            ("state", include_str!("state.rs")),
            ("sync", include_str!("sync.rs").split("mod tests").next().unwrap()),
            ("tray", include_str!("tray.rs")),
            ("ui", include_str!("ui.rs")),
            ("updater", include_str!("updater.rs")),
        ] {
            assert!(!src.contains("spend::") && !src.contains("UnlockItem") && !src.contains("unlock_with_key"), "{name}");
        }
        assert_eq!(include_str!("direct.rs").matches(".send(method, req)").count(), 1);
        // And the window asks only from the Unlock button.
        let ui = include_str!("../../native/src/ui.rs");
        assert_eq!(ui.matches("\"unlock_with_keys\"").count(), 1);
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
