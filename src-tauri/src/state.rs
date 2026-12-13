//! Settings, stories and status, persisted as one small JSON file in the
//! app's data folder. Nothing secret is stored here: the site session lives in
//! the webview's own cookie store and the optional saved login lives in the OS
//! keychain (see `creds.rs`).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub interval_value: u64,
    /// "seconds" | "minutes" | "hours"
    pub interval_unit: String,
    pub chapter_goal: u32,
    pub dwell_seconds: u64,
    pub launch_at_login: bool,
    pub notifications: bool,
    pub show_reader: bool,
    pub auto_relogin: bool,
    pub paused: bool,
    /// "tray" (popup by the tray icon) or "window" (regular app window).
    pub app_mode: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_value: 15,
            interval_unit: "minutes".into(),
            chapter_goal: 10,
            dwell_seconds: 6,
            launch_at_login: false,
            notifications: true,
            show_reader: false,
            auto_relogin: false,
            paused: false,
            app_mode: "tray".into(),
        }
    }
}

impl Settings {
    pub fn window_mode(&self) -> bool {
        self.app_mode == "window"
    }

    pub fn interval(&self) -> Duration {
        let mult = match self.interval_unit.as_str() {
            "seconds" => 1,
            "hours" => 3600,
            _ => 60,
        };
        Duration::from_secs((self.interval_value.max(1) * mult).max(5))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Story {
    pub slug: String,
    pub title: String,
    pub enabled: bool,
    /// The next chapter the app will read, as the site names it.
    pub chapter_label: Option<String>,
    pub chapter_url: Option<String>,
    /// "owned" | "locked" | "unknown"
    pub chapter_status: String,
    /// e.g. "2 free every 23h"
    pub free_info: Option<String>,
    pub free_ready: bool,
    /// When the next free chapter unlocks (unix ms), if counting down.
    pub free_at_ms: Option<i64>,
    pub auto_unlock_on: bool,
    /// The user chose the start chapter: follow the app's own position
    /// instead of the site's Continue Reading.
    pub pinned_start: bool,
    pub note: Option<String>,
    pub read_today: u32,
    pub checked_at_ms: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Mission {
    pub target: u32,
    pub progress: u32,
    pub total: u32,
    pub redeemed: bool,
    pub can_redeem: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct LogEntry {
    pub at: i64,
    pub level: String,
    pub msg: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub logged_in: Option<bool>,
    pub user_name: Option<String>,
    pub keys: Option<u64>,
    pub streak: Option<String>,
    pub missions: Vec<Mission>,
    /// Next daily reset (unix ms) as the rewards page reports it.
    pub reset_at_ms: Option<i64>,
    /// The `reset_at_ms` of the period whose check-in we have seen.
    pub checkin_for_reset: Option<i64>,
    pub checkin_at_ms: Option<i64>,
    pub last_run_ms: Option<i64>,
    pub last_result: Option<String>,
    pub next_attempt_ms: Option<i64>,
    /// Set by the key-balance tripwire. Automation stays off until cleared.
    pub halted: Option<String>,
    /// Why signing in needs the user (e.g. an authenticator code).
    pub login_note: Option<String>,
    pub log: Vec<LogEntry>,
    #[serde(skip_deserializing)]
    pub running: bool,
    #[serde(skip_deserializing)]
    pub phase: Option<String>,
    #[serde(skip_deserializing)]
    pub next_tick_ms: Option<i64>,
}

impl Status {
    pub fn checkin_done(&self) -> bool {
        self.reset_at_ms.is_some() && self.checkin_for_reset == self.reset_at_ms
    }
    pub fn missions_done(&self) -> bool {
        !self.missions.is_empty() && self.missions.iter().all(|m| m.redeemed)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Persisted {
    pub settings: Settings,
    pub stories: Vec<Story>,
    pub status: Status,
}

pub struct AppState {
    pub data: Mutex<Persisted>,
    pub path: PathBuf,
    pub wake: Notify,
    pub force_run: AtomicBool,
    pub force_scan: AtomicBool,
}

impl AppState {
    pub fn load(path: PathBuf) -> Self {
        let data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Persisted>(&s).ok())
            .unwrap_or_default();
        Self {
            data: Mutex::new(data),
            path,
            wake: Notify::new(),
            force_run: AtomicBool::new(false),
            force_scan: AtomicBool::new(false),
        }
    }

    pub fn save(&self) {
        let json = {
            let d = self.data.lock().unwrap();
            serde_json::to_string_pretty(&*d).unwrap_or_default()
        };
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    pub fn request_run(&self, scan_only: bool) {
        if scan_only {
            self.force_scan.store(true, Ordering::SeqCst);
        } else {
            self.force_run.store(true, Ordering::SeqCst);
        }
        self.wake.notify_one();
    }
}

/// Mutate the shared state, then persist it and tell the popup.
pub fn update<R>(app: &AppHandle, f: impl FnOnce(&mut Persisted) -> R) -> R {
    let st = app.state::<AppState>();
    let r = {
        let mut d = st.data.lock().unwrap();
        f(&mut d)
    };
    st.save();
    emit(app);
    r
}

pub fn snapshot(app: &AppHandle) -> serde_json::Value {
    let st = app.state::<AppState>();
    let d = st.data.lock().unwrap();
    serde_json::json!({
        "settings": d.settings,
        "stories": d.stories,
        "status": d.status,
        "now": now_ms(),
        "hasCredentials": crate::creds::has(),
        "version": app.package_info().version.to_string(),
    })
}

pub fn emit(app: &AppHandle) {
    if app.get_webview_window("popup").is_some() {
        let _ = app.emit_to("popup", "state", snapshot(app));
    }
}

pub fn log(app: &AppHandle, level: &str, msg: impl Into<String>) {
    let msg = msg.into();
    update(app, |d| {
        d.status.log.push(LogEntry { at: now_ms(), level: level.into(), msg });
        let n = d.status.log.len();
        if n > 80 {
            d.status.log.drain(0..n - 80);
        }
    });
}

pub fn set_phase(app: &AppHandle, phase: Option<&str>) {
    let st = app.state::<AppState>();
    st.data.lock().unwrap().status.phase = phase.map(String::from);
    emit(app);
}
