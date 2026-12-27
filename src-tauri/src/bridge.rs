//! Drives a Wuxiaworld webview: navigate, wait for the page to load, and run
//! one of the `window.__ww` probes from `page.js`, getting its result back
//! through the `automation_report` command.

use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::{oneshot, watch};

pub const PAGE_JS: &str = include_str!("page.js");
/// The site. Debug builds can point at a local mock with `WW_SITE` for the
/// end-to-end test in `e2e/`; release builds always use the real site.
pub static SITE: LazyLock<String> = LazyLock::new(|| {
    #[cfg(debug_assertions)]
    if let Ok(s) = std::env::var("WW_SITE") {
        return s;
    }
    "https://www.wuxiaworld.com".to_string()
});

/// The site's page with the check-in streak and the missions.
pub fn rewards_url() -> String {
    format!("{}/manage/subscriptions/daily-rewards", *SITE)
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static PENDING: LazyLock<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> =
    LazyLock::new(Default::default);
/// label -> (load counter, last loaded URL)
static LOADS: LazyLock<Mutex<HashMap<String, watch::Sender<(u64, String)>>>> =
    LazyLock::new(Default::default);

/// Called by page.js. Only the reader and sign-in windows may call it (see
/// capabilities/wuxiaworld.json); it can only deliver a result for a probe
/// this app started.
#[tauri::command]
pub fn automation_report(webview: tauri::Webview, id: u64, ok: bool, data: Option<Value>, error: Option<String>) {
    if !matches!(webview.label(), "worker" | "worker2" | "login") {
        return;
    }
    if let Some(tx) = PENDING.lock().unwrap().remove(&id) {
        let _ = tx.send(if ok { Ok(data.unwrap_or(Value::Null)) } else { Err(error.unwrap_or_default()) });
    }
}

pub fn loads(label: &str) -> watch::Receiver<(u64, String)> {
    let mut map = LOADS.lock().unwrap();
    map.entry(label.to_string())
        .or_insert_with(|| watch::channel((0, String::new())).0)
        .subscribe()
}

fn load_sender(label: &str) -> watch::Sender<(u64, String)> {
    let mut map = LOADS.lock().unwrap();
    map.entry(label.to_string())
        .or_insert_with(|| watch::channel((0, String::new())).0)
        .clone()
}

/// A webview window on wuxiaworld.com. `guarded` installs page.js (the safety
/// guard and probes); the reader always uses it.
pub fn build_site_window(
    app: &AppHandle,
    label: &str,
    url: &str,
    title: &str,
    visible: bool,
    offscreen: bool,
    guarded: bool,
) -> tauri::Result<WebviewWindow> {
    let tx = load_sender(label);
    let mut b = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url.parse().expect("valid url")))
        .additional_browser_args(crate::BROWSER_ARGS)
        .title(title)
        .inner_size(1180.0, 860.0);
    if guarded {
        b = b.initialization_script(PAGE_JS);
    } else {
        // Plain browser window for signing in: let login pop-ups (e.g.
        // "Sign in with Google") open the way they would in a browser.
        b = b.on_new_window(|_url, _features| tauri::webview::NewWindowResponse::Allow);
    }
    let mut b = b
        .on_page_load(move |_w, payload| {
            if payload.event() == PageLoadEvent::Finished {
                tx.send_modify(|(n, u)| {
                    *n += 1;
                    *u = payload.url().to_string();
                });
            }
        });
    if !offscreen {
        return b.center().visible(visible).build();
    }
    // Built hidden, moved off every screen, and only then shown. Windows
    // ignores a starting position that isn't on a monitor and uses its
    // default place instead, so a window built visible at -20000 popped up on
    // the screen (up to v0.2.32). It has to be "shown" because WebView2 slows
    // down pages in hidden windows. Not focusable: it can't take the keyboard
    // from another app, and stays out of the taskbar.
    b = b.skip_taskbar(true).focused(false).focusable(false).decorations(false).visible(false);
    let win = b.build()?;
    let parked = win.set_position(tauri::PhysicalPosition::new(OFFSCREEN, OFFSCREEN)).and_then(|_| win.show());
    if let Err(e) = parked {
        let _ = win.destroy();
        return Err(e);
    }
    Ok(win)
}

/// Where the background reader window is kept: left of and above any screen.
const OFFSCREEN: i32 = -20_000;

/// Opens a reader window, safely. Closing a window finishes a moment later
/// on the UI thread, so a run that starts right after another one (a Refresh
/// followed by the check-in at the daily reset) could find the old window's
/// label still taken: "a webview with label `worker` already exists". This
/// waits for any leftover window with the label to go away first, and tries
/// again a few times if building still fails. Callers hold WORKER_LOCK, so a
/// window still there is always a leftover.
pub async fn open_site_window(
    app: &AppHandle,
    label: &str,
    url: &str,
    title: &str,
    visible: bool,
    offscreen: bool,
    guarded: bool,
) -> tauri::Result<WebviewWindow> {
    let mut last = None;
    for attempt in 1..=4u64 {
        wait_closed(app, label, Duration::from_secs(10)).await;
        match build_site_window(app, label, url, title, visible, offscreen, guarded) {
            Ok(w) => return Ok(w),
            Err(e) => {
                last = Some(e);
                tokio::time::sleep(Duration::from_secs(attempt)).await;
            }
        }
    }
    Err(last.expect("at least one attempt"))
}

/// Closes a window with this label if there is one, and waits (up to
/// `timeout`) until it's really gone.
pub async fn wait_closed(app: &AppHandle, label: &str, timeout: Duration) {
    let t0 = std::time::Instant::now();
    let mut asked = false;
    while let Some(w) = app.get_webview_window(label) {
        if !asked {
            let _ = w.destroy();
            asked = true;
        }
        if t0.elapsed() >= timeout {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub struct Site {
    pub win: WebviewWindow,
    loads: watch::Receiver<(u64, String)>,
    /// Page loads that took 15 s or more, or never finished. A sign the site
    /// is struggling; Refresh then goes back to one window.
    pub slow_loads: u32,
}

impl Site {
    pub fn new(win: WebviewWindow) -> Self {
        let loads = loads(win.label());
        Self { win, loads, slow_loads: 0 }
    }

    /// Wait for the next finished page load (or time out quietly).
    pub async fn wait_load(&mut self, timeout: Duration) -> String {
        let t0 = std::time::Instant::now();
        let _ = tokio::time::timeout(timeout, self.loads.changed()).await;
        if t0.elapsed() >= Duration::from_secs(15) {
            self.slow_loads += 1;
        }
        self.loads.borrow_and_update().1.clone()
    }

    pub fn mark_seen(&mut self) {
        self.loads.borrow_and_update();
    }

    pub async fn goto(&mut self, url: &str) -> Result<String, String> {
        let at = self.goto_quick(url).await?;
        tokio::time::sleep(Duration::from_millis(600)).await;
        Ok(at)
    }

    /// Like `goto`, without the fixed pause after the load. For probes that
    /// wait for their own content (the novel page).
    pub async fn goto_quick(&mut self, url: &str) -> Result<String, String> {
        self.mark_seen();
        let parsed: url::Url = url.parse().map_err(|e: url::ParseError| e.to_string())?;
        self.win.navigate(parsed).map_err(|e| e.to_string())?;
        Ok(self.wait_load(Duration::from_secs(45)).await)
    }

    /// Run `body` (an async function body using `window.__ww`) in the page.
    pub async fn call<T: DeserializeOwned>(&self, body: &str, timeout: Duration) -> Result<T, String> {
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        PENDING.lock().unwrap().insert(id, tx);
        let js = format!(
            r#"(async () => {{
  let ok = true, data = null, error = null;
  try {{
    data = await (async () => {{ {body} }})();
  }} catch (e) {{ ok = false; error = String((e && e.message) || e); }}
  const send = () => window.__TAURI_INTERNALS__.invoke('automation_report', {{ id: {id}, ok, data: data === undefined ? null : data, error }});
  try {{ await send(); }} catch (e) {{ setTimeout(() => send().catch(() => {{}}), 500); }}
}})();"#
        );
        if let Err(e) = self.win.eval(&js) {
            PENDING.lock().unwrap().remove(&id);
            return Err(e.to_string());
        }
        // A page that reloads or moves on before answering never answers:
        // its script is gone. Stop waiting a moment after the next page has
        // loaded, instead of sitting out the whole timeout (up to a minute),
        // so the caller can ask the new page right away.
        let mut loads = self.loads.clone();
        loads.borrow_and_update();
        let res = tokio::time::timeout(timeout, async move {
            tokio::pin!(rx);
            tokio::select! {
                r = &mut rx => Ok(r),
                _ = loads.changed() => match tokio::time::timeout(Duration::from_secs(3), &mut rx).await {
                    Ok(r) => Ok(r),
                    Err(_) => Err(()),
                },
            }
        })
        .await;
        PENDING.lock().unwrap().remove(&id);
        let res = match res {
            Ok(Err(())) => return Err("the page reloaded before answering".into()),
            Ok(Ok(r)) => Ok(r),
            Err(e) => Err(e),
        };
        match res {
            Ok(Ok(Ok(v))) => serde_json::from_value(v).map_err(|e| format!("bad probe result: {e}")),
            Ok(Ok(Err(e))) => Err(e),
            _ => Err("the page did not answer in time".into()),
        }
    }

    pub fn close(self) {
        let _ = self.win.destroy();
    }
}

pub fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

pub fn window_exists(app: &AppHandle, label: &str) -> bool {
    app.get_webview_window(label).is_some()
}
