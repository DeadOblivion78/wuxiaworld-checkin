//! Settings, stories and status, persisted as one small JSON file in the
//! app's data folder. Nothing secret is stored here: the site session lives in
//! the webview's own cookie store and the optional saved login lives in the OS
//! keychain (see `creds.rs`).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager};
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
    /// How far a run reads: the 2, 5 or 10 picked beside Run now. The run
    /// stops once today's count is there (see `run_goal`).
    pub read_up_to: u32,
    /// Keys the user wants to hold; None without a goal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_goal: Option<u64>,
    pub dwell_seconds: u64,
    pub launch_at_login: bool,
    pub notifications: bool,
    pub show_reader: bool,
    pub auto_relogin: bool,
    pub paused: bool,
    /// "tray" (popup by the tray icon) or "window" (regular app window).
    pub app_mode: String,
    /// Off by default: updates install on their own. On: only notify.
    pub manual_updates: bool,
    /// Fill the gaps: use free unlocks on each novel's oldest locked chapter
    /// (from the chapter grid) instead of the next chapter after the
    /// current one. Per novel it can be switched off (Story::fill_gaps).
    pub fill_gaps: bool,
    /// Window style: launch hidden in the tray instead of opening the window.
    pub start_minimized: bool,
    /// Re-read the stories when the app starts (after an update, and the
    /// daily chapter-list check on the first tick). Off: show the saved
    /// data and leave refreshing to the schedule and the Refresh button.
    pub refresh_on_start: bool,
    /// Shuffle: each run picks the novels to read (and use free chapters
    /// on) in a random order instead of top to bottom. Chapters within a
    /// novel are still read in order. Off by default.
    pub shuffle: bool,
    /// Right after each daily reset, wake up once and check the daily
    /// rewards page (check-in, missions) and show the red reset dot, even
    /// when the "Check every" interval is long. On by default.
    pub reset_check: bool,
    /// Window-free mode: do what can be done through the site's own API
    /// instead of the off-screen reader window (v0.2.28: the rewards check,
    /// check-in and mission redeems). On by default.
    pub direct_mode: bool,
    /// Refresh, Full scan and Deep scan only read the novels ticked for them
    /// (Story::scan_pick). Off by default: they read every enabled novel.
    pub scan_selected: bool,
    /// Fields from other app versions, kept as-is so nothing is lost when
    /// moving between versions (including back to an older one).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_value: 15,
            interval_unit: "minutes".into(),
            chapter_goal: 10,
            read_up_to: 10,
            key_goal: None,
            dwell_seconds: 6,
            launch_at_login: false,
            notifications: true,
            show_reader: false,
            auto_relogin: false,
            paused: false,
            app_mode: "tray".into(),
            manual_updates: false,
            fill_gaps: true,
            start_minimized: false,
            refresh_on_start: true,
            shuffle: false,
            reset_check: true,
            direct_mode: true,
            scan_selected: false,
            extra: Default::default(),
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
    /// Free chapters per period (e.g. 2 for "2 free every 23h").
    pub free_per_period: Option<u32>,
    /// Free chapters waiting right now, as the site last showed.
    pub free_available: Option<u32>,
    /// What the novel page's timer said, as read (shown as a tooltip).
    pub free_status: Option<String>,
    /// Length of the free-chapter period in hours (e.g. 23).
    pub free_period_hours: Option<u32>,
    /// `chapter_url` is a chapter the app already read; the next step is the
    /// chapter page's Next arrow, without counting this one again.
    pub parked: bool,
    /// The chapter after `chapter_url` is locked: the app is waiting there
    /// for the novel's free-chapter countdown.
    pub next_locked: bool,
    pub auto_unlock_on: bool,
    /// The user chose the start chapter: follow the app's own position
    /// instead of the site's Continue Reading.
    pub pinned_start: bool,
    pub note: Option<String>,
    pub read_today: u32,
    pub checked_at_ms: Option<i64>,
    /// When the app last read a chapter of this story (unix ms).
    pub last_read_ms: Option<i64>,
    /// Cover image address on the site, and its cached copy (covers/<file>).
    pub cover_url: Option<String>,
    pub cover_file: Option<String>,
    /// Chapter counts from the novel page's Chapters tab (see chapters.rs).
    pub total_chapters: Option<u32>,
    /// The site's id for the novel (GetNovel), so a scan can ask for the
    /// chapter list at the same time as the novel. Checked on every scan.
    pub novel_id: Option<u64>,
    pub chapters_free: Option<u32>,
    pub chapters_owned: Option<u32>,
    pub chapters_locked: Option<u32>,
    /// Last full read of the chapter list (unix ms).
    pub chapter_map_at_ms: Option<i64>,
    /// The current chapter's and the next chapter's status in that list:
    /// "o" owned, "f" free, "l" locked.
    pub map_status: Option<String>,
    pub next_status: Option<String>,
    /// The next chapter's label in that list ("Ch. 829.2"), and the current
    /// chapter's place in it, counted from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<u32>,
    /// Owned or free chapters in a row after the current one.
    pub owned_ahead: Option<u32>,
    /// The next chapters after the current one, in order, one letter each
    /// ("o" owned, "f" free, "l" locked), for the run preview (native/src/plan.rs).
    /// Ten are enough: a run never reads more than that from one novel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upcoming: Option<String>,
    /// A favorite: read before the other novels, also with Shuffle on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// Ticked for Refresh, Full scan and Deep scan (Settings::scan_selected).
    pub scan_pick: bool,
    /// Fill the gaps for this novel: None follows the default (on when the
    /// chapter grid shows a gap), Some(false) is the user's off switch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill_gaps: Option<bool>,
    /// Locked chapters with an owned chapter after them, from the grid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gaps: Option<u32>,
    /// The oldest locked chapter, as "Ch. N", from the grid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_locked: Option<String>,
    /// Every chapter in the grid is owned or free: nothing left to unlock.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub complete: bool,
    /// Gap filling stopped on this novel because an unlock couldn't be
    /// confirmed. Cleared when the user switches gap filling back on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_paused: Option<String>,
    /// Free chapters the app saw the novel's timer open during the current
    /// period, and when the first one opened (unix ms). The novel page can
    /// keep showing its default "2 Free Chapters" for a while after they're
    /// used, so this is what tells the app they're gone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_used: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_used_at_ms: Option<i64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Window size (logical pixels) and position (physical, on the desktop).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct WindowGeom {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct StreakReward {
    pub day: u32,
    pub keys: u32,
    /// "TODAY", "KEYS" or "BONUS".
    pub label: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Mission {
    pub target: u32,
    pub progress: u32,
    pub total: u32,
    pub redeemed: bool,
    pub can_redeem: bool,
    /// Keys the mission pays, as the rewards page shows it (0 = unknown).
    #[serde(skip_serializing_if = "is_zero")]
    pub reward: u32,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

impl Mission {
    /// "Read N new chapters" always counts to N, and a redeemed one is full.
    pub fn normalize(&mut self) {
        if self.target > 0 {
            self.total = self.target;
        }
        if self.redeemed {
            self.progress = self.total;
        }
        if self.total > 0 {
            self.progress = self.progress.min(self.total);
        }
    }
}

/// Keys awarded in one day (UTC days since 1970; the site resets at 00:00 UTC).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct KeyDay {
    pub day: i64,
    pub keys: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct LogEntry {
    pub at: i64,
    pub level: String,
    pub msg: String,
    /// The run, scan or rewards check that wrote this line: when it started
    /// (unix ms), which also tells them apart. Activity shows each as one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<i64>,
    /// What it was: "Run", "Refresh", "Deep scan", ...
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Its closing line, with the result.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub end: bool,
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
    /// Set just before the app restarts to update: whether the app's window
    /// was in use, so the new version opens it again only then.
    pub reopen_after_update: Option<bool>,
    /// The sync.json that goes with this file (sync.rs). Missing when the
    /// file was lost and started over or came back from a backup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_device: Option<String>,
    /// The newest WebView2 crash file already noted in Activity (crash.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crash_seen_ms: Option<i64>,
    /// Set by the key-balance tripwire. Automation stays off until cleared.
    pub halted: Option<String>,
    /// A newer version that's ready to install, if any.
    pub update_available: Option<String>,
    /// Why signing in needs the user (e.g. an authenticator code).
    pub login_note: Option<String>,
    /// Last time the daily chapter-list read started (unix ms).
    pub last_chapter_scan_ms: Option<i64>,
    /// The daily reset that passed and the user hasn't looked at yet: the
    /// tray icon shows a red diamond until the app is opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_badge: Option<i64>,
    /// The app window's last size and place (Window style), restored on open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowGeom>,
    /// The streak's tier on the rewards page, e.g. "Immersed Reader".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streak_tier: Option<String>,
    /// The rank's badge picture on the site, and its saved copy (covers/).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streak_badge_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streak_badge_file: Option<String>,
    /// The next streak rewards, as the rewards page lists them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub streak_rewards: Vec<StreakReward>,
    /// The last reset the user has seen (opened the app after it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_seen: Option<i64>,
    /// The reset whose one post-reset rewards check has been done
    /// (Settings::reset_check), so it never runs twice for one reset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_check_for: Option<i64>,
    /// Keys awarded today, and per day for the last 7 days (oldest first).
    pub keys_today: Option<u64>,
    pub keys_week: Vec<u64>,
    /// Keys awarded per day, kept for a year (oldest first), for the key goal.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub key_days: Vec<KeyDay>,
    pub log: Vec<LogEntry>,
    #[serde(skip_deserializing)]
    pub running: bool,
    #[serde(skip_deserializing)]
    pub phase: Option<String>,
    #[serde(skip_deserializing)]
    pub next_tick_ms: Option<i64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Story {
    /// The title, or `fallback` while the title isn't known yet.
    pub fn title_or(&self, fallback: &str) -> String {
        if self.title.is_empty() { fallback.to_string() } else { self.title.clone() }
    }
    fn free_period_ms(&self) -> i64 {
        self.free_period_hours.unwrap_or(23).max(1) as i64 * 3_600_000
    }

    /// Free chapters the app saw open in the current period, and when that
    /// period ends. None once it has run out.
    pub fn free_used_now(&self, now: i64) -> Option<(u32, i64)> {
        match (self.free_used, self.free_used_at_ms) {
            (Some(n), Some(t)) if n > 0 && now < t + self.free_period_ms() => Some((n, t + self.free_period_ms())),
            _ => None,
        }
    }

    /// Every free chapter of this period is known to be used.
    pub fn free_used_up(&self, now: i64) -> bool {
        self.free_used_now(now).is_some_and(|(n, _)| n >= self.free_per_period.unwrap_or(1).max(1))
    }

    /// Record one chapter the novel's free timer opened just now.
    pub fn note_free_use(&mut self, now: i64) {
        match self.free_used_now(now) {
            Some((n, _)) => self.free_used = Some(n + 1),
            None => {
                self.free_used = Some(1);
                self.free_used_at_ms = Some(now);
            }
        }
        let (ready, avail, at) = self.free_view(self.free_ready, self.free_available, self.free_at_ms, now);
        self.free_ready = ready;
        self.free_available = avail;
        self.free_at_ms = at;
    }

    /// What the row shows for the free timer: the novel page's reading
    /// (ready, how many, next countdown end), corrected by the free chapters
    /// the app saw open this period. A running countdown on the page always
    /// wins. A page that still says "ready" after the app used them all is
    /// showing its default before your own timer loaded, so the countdown is
    /// counted from the first use instead.
    pub fn free_view(&self, ready: bool, avail: Option<u32>, at: Option<i64>, now: i64) -> (bool, Option<u32>, Option<i64>) {
        if !ready {
            return (false, Some(0), at);
        }
        let per = self.free_per_period.unwrap_or(1).max(1);
        let avail = avail.filter(|&n| n > 0).unwrap_or(per);
        match self.free_used_now(now) {
            Some((n, end)) if n >= per => (false, Some(0), Some(end)),
            Some((n, _)) => (true, Some(avail.min(per - n)), at),
            None => (true, Some(avail), at),
        }
    }

    /// Some of this period's free chapters are used and some are left. The
    /// site starts the next countdown only once they're all used.
    pub fn partly_used(&self) -> bool {
        self.free_ready && self.free_available.zip(self.free_per_period).is_some_and(|(left, per)| left > 0 && left < per)
    }

    /// Free chapters this story can use now: counted only for enabled stories
    /// without Auto Unlock, and including timers that have run out since the
    /// last look.
    pub fn free_waiting(&self, now: i64) -> u32 {
        if !self.enabled || self.auto_unlock_on {
            return 0;
        }
        if self.free_ready {
            return self.free_available.filter(|&n| n > 0).or(self.free_per_period).unwrap_or(1);
        }
        match self.free_at_ms {
            Some(t) if t <= now => self.free_per_period.unwrap_or(1),
            _ => 0,
        }
    }
}

impl Persisted {
    /// The novels in the order they're read: favorites first, each part in
    /// the saved list order.
    pub fn reading_order(&self) -> Vec<&Story> {
        let mut v: Vec<&Story> = self.stories.iter().collect();
        v.sort_by_key(|s| !s.favorite);
        v
    }
    /// Move a novel one place up or down among the favorites, or among the
    /// rest, so what's shown moves by one row.
    pub fn move_story(&mut self, slug: &str, up: bool) {
        let Some(i) = self.stories.iter().position(|s| s.slug == slug) else { return };
        let fav = self.stories[i].favorite;
        let same = |j: &usize| self.stories[*j].favorite == fav;
        let j = if up { (0..i).rev().find(same) } else { (i + 1..self.stories.len()).find(same) };
        if let Some(j) = j {
            self.stories.swap(i, j);
        }
    }
    /// Today's count is at the 2 / 5 / 10 picked beside Run now.
    pub fn pick_reached(&self) -> bool {
        let m = &self.status.missions;
        let progress = m.iter().map(|m| m.progress).max().unwrap_or(0);
        !m.is_empty() && progress >= run_goal(self.settings.read_up_to, m.iter().map(|m| m.total))
    }
    /// Free chapters waiting across all stories.
    pub fn free_total(&self, now: i64) -> u32 {
        self.stories.iter().map(|s| s.free_waiting(now)).sum()
    }
}

/// Where a run stops: the smallest mission at or above the user's pick, or the
/// largest one. Reading past a mission without reaching the next earns nothing.
pub fn run_goal(pick: u32, missions: impl Iterator<Item = u32>) -> u32 {
    let mut all: Vec<u32> = missions.filter(|&t| t > 0).collect();
    all.sort_unstable();
    all.iter().copied().find(|&t| t >= pick).or(all.last().copied()).unwrap_or(pick).max(1)
}

/// This run's goal, from the 2 / 5 / 10 pick and the site's missions.
pub fn picked_goal(app: &AppHandle, missions: impl Iterator<Item = u32>) -> u32 {
    let pick = app.state::<AppState>().data.lock().unwrap().settings.read_up_to;
    run_goal(pick, missions)
}

pub fn already_there(progress: u32, goal: u32) -> String {
    format!("Already at {progress} chapters today and Run now is set to read up to {goal}, so nothing was read")
}

impl Status {
    /// Keys just redeemed, until the list of awards is read again.
    pub fn add_keys_today(&mut self, keys: u64) {
        if let Some(n) = self.keys_today.as_mut() {
            *n += keys;
        }
        if let Some(n) = self.keys_week.last_mut() {
            *n += keys;
        }
    }

    /// Keys awarded per day for the 7 days up to `reset` (oldest first), from
    /// (time, keys) awards. The last entry is today.
    pub fn set_key_awards(&mut self, reset: i64, awards: &[(i64, u64)]) {
        let day = 86_400_000;
        self.keys_week = (0..7)
            .rev()
            .map(|k| {
                let (from, to) = (reset - (k + 1) * day - 120_000, reset - k * day - 120_000);
                awards.iter().filter(|(t, _)| (from..to).contains(t)).map(|(_, n)| n).sum()
            })
            .collect();
        self.keys_today = self.keys_week.last().copied();
        // Keep the days for the key goal. Days before the oldest award read
        // are unknown, not empty. Awards never shrink, so a shorter read of
        // a day never lowers it.
        let Some(oldest) = awards.iter().map(|a| a.0).min() else { return };
        let today = (reset + day / 2) / day - 1;
        for (k, &keys) in (0..7).rev().zip(&self.keys_week) {
            if reset - k * day - 120_000 <= oldest {
                continue;
            }
            match self.key_days.iter_mut().find(|d| d.day == today - k) {
                Some(d) => d.keys = d.keys.max(keys),
                None => self.key_days.push(KeyDay { day: today - k, keys }),
            }
        }
        self.key_days.sort_by_key(|d| d.day);
        let extra = self.key_days.len().saturating_sub(366);
        self.key_days.drain(..extra);
    }
    pub fn missions_done(&self) -> bool {
        !self.missions.is_empty() && self.missions.iter().all(|m| m.redeemed)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Persisted {
    /// App version that last saved this file.
    pub app_version: String,
    pub settings: Settings,
    pub stories: Vec<Story>,
    pub status: Status,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

pub struct AppState {
    pub data: Mutex<Persisted>,
    pub path: PathBuf,
    pub wake: Notify,
    pub force_run: AtomicBool,
    pub force_scan: AtomicBool,
    /// The next Refresh re-reads every chapter group, settled ones too.
    pub full_scan: AtomicBool,
    /// The next Refresh is a Deep scan: a Full scan that also reads the
    /// chapter list of every novel, even after the missions are done.
    pub deep_scan: AtomicBool,
    /// The novels the next Refresh reads (None: every enabled one), and the
    /// ones the running Refresh does. Apart, so a click during a Refresh
    /// keeps its own selection.
    pub scan_next: Mutex<Option<Vec<String>>>,
    pub scan_now: Mutex<Option<Vec<String>>>,
}

fn newest_backup(dir: &std::path::Path) -> Option<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with("state.v") && n.ends_with(".json")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    v.sort();
    v.pop().map(|(_, p)| p)
}

impl AppState {
    /// Load saved data, carrying it safely across app updates:
    /// - a copy is kept as `state.v<old>.json` the first time a new version runs;
    /// - a file that can't be read is set aside (never overwritten) and the
    ///   newest backup is used instead;
    /// - unknown fields are kept (see `extra`), missing ones get defaults.
    pub fn load(path: PathBuf, version: &str) -> Self {
        let dir = path.parent().map(PathBuf::from).unwrap_or_default();
        let read = |p: &PathBuf| -> Option<Persisted> {
            std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<Persisted>(&s).ok())
        };
        let mut data = match read(&path) {
            Some(d) => d,
            None => {
                if path.exists() {
                    let aside = dir.join(format!("state.unreadable-{}.json", now_ms()));
                    let _ = std::fs::rename(&path, aside);
                }
                let mut d = newest_backup(&dir).and_then(|b| read(&b)).unwrap_or_default();
                // Not what the user last had: a sync mustn't take the
                // difference for changes they made.
                d.status.sync_device = None;
                d
            }
        };
        // Runtime-only status fields are never loaded back.
        for k in ["running", "phase", "nextTickMs"] {
            data.status.extra.remove(k);
        }
        let mut upgraded = false;
        for m in data.status.missions.iter_mut() {
            m.normalize();
        }
        if data.app_version != version {
            if path.exists() {
                // Re-read the rewards page and stories with the new version's
                // reader right away, instead of showing older numbers until the reset.
                upgraded = true;
                let old = if data.app_version.is_empty() { "old".to_string() } else { data.app_version.clone() };
                let _ = std::fs::copy(&path, dir.join(format!("state.v{old}.json")));
            }
            data.app_version = version.to_string();
        }
        // The user can turn off the re-read after an update; the saved data is shown instead.
        let upgraded = upgraded && data.settings.refresh_on_start;
        // e2e: debug builds can make the first Refresh a Deep scan.
        let deep = cfg!(debug_assertions) && std::env::var_os("WW_DEEP_SCAN").is_some();
        Self {
            data: Mutex::new(data),
            path,
            wake: Notify::new(),
            // e2e: nothing clicks Run now there, so debug builds can start with one.
            force_run: AtomicBool::new(cfg!(debug_assertions) && std::env::var_os("WW_RUN_NOW").is_some()),
            force_scan: AtomicBool::new(upgraded),
            full_scan: AtomicBool::new(deep),
            deep_scan: AtomicBool::new(deep),
            scan_next: Mutex::new(None),
            scan_now: Mutex::new(None),
        }
    }

    pub fn save(&self) {
        // One save at a time: scans update stories from several threads, and
        // two writers on the same temp file could leave a mixed or older file.
        static SAVING: Mutex<()> = Mutex::new(());
        let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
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

    /// A Refresh, Full scan or Deep scan button: every enabled novel, or only
    /// the ticked ones.
    pub fn request_scan(&self, full: bool, deep: bool) -> Result<(), String> {
        let only = {
            let d = self.data.lock().unwrap();
            d.settings.scan_selected.then(|| d.stories.iter().filter(|s| s.scan_pick).map(|s| s.slug.clone()).collect::<Vec<_>>())
        };
        if only.as_ref().is_some_and(|o| o.is_empty()) {
            return Err("Tick at least one novel first, or switch back to All".into());
        }
        if full {
            self.full_scan.store(true, Ordering::SeqCst);
        }
        if deep {
            self.deep_scan.store(true, Ordering::SeqCst);
        }
        self.queue_scan(only);
        Ok(())
    }

    /// Have these novels read next (None: every enabled one). Added to a
    /// Refresh that's already waiting to start, never replacing it.
    pub fn queue_scan(&self, only: Option<Vec<String>>) {
        {
            let mut next = self.scan_next.lock().unwrap();
            let waiting = self.force_scan.swap(true, Ordering::SeqCst);
            *next = match (waiting, next.take(), only) {
                (false, _, only) => only,
                (true, Some(mut a), Some(b)) => {
                    a.extend(b.into_iter().filter(|x| !a.contains(x)).collect::<Vec<_>>());
                    Some(a)
                }
                (true, _, _) => None,
            };
        }
        self.wake.notify_one();
    }

    /// Start the waiting Refresh, if any: true, and `scan_now` says what it reads.
    pub fn take_scan(&self) -> bool {
        let mut next = self.scan_next.lock().unwrap();
        let scan = self.force_scan.swap(false, Ordering::SeqCst);
        if scan {
            *self.scan_now.lock().unwrap() = next.take();
        }
        scan
    }

    /// Have a full run (the only one that reads chapters) start now. Only
    /// for the user's click on Run now.
    pub fn request_run(&self) {
        self.force_run.store(true, Ordering::SeqCst);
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
    crate::ui::changed();
    crate::tray::refresh(app);
    crate::sync::touched();
    r
}

/// What the UI and the runs see. The stories come in reading order.
pub fn snapshot(app: &AppHandle) -> serde_json::Value {
    let st = app.state::<AppState>();
    let d = st.data.lock().unwrap();
    // Each story's chapter label comes split into label and title, so the page
    // never reads chapter numbers on its own.
    let mut stories = serde_json::to_value(d.reading_order()).unwrap_or_default();
    for s in stories.as_array_mut().into_iter().flatten() {
        let head = crate::chapter_name::split(s["chapterLabel"].as_str().unwrap_or_default());
        s["chapterName"] = serde_json::json!({ "label": head.short(), "title": head.t });
    }
    serde_json::json!({
        "settings": d.settings,
        "stories": stories,
        "status": d.status,
        "now": now_ms(),
        "freeTotal": d.free_total(now_ms()),
        "hasCredentials": crate::creds::has(),
        "sync": crate::sync::view(),
        "version": app.package_info().version.to_string(),
    })
}

/// The run whose lines are being written now (start, kind).
static LOG_RUN: Mutex<Option<(i64, String)>> = Mutex::new(None);

/// While this lives, Activity lines belong to one run. Only the scheduler
/// starts runs, one at a time.
pub struct LogRun;

impl LogRun {
    pub fn start(kind: &str) -> Self {
        *LOG_RUN.lock().unwrap() = Some((now_ms(), kind.into()));
        LogRun
    }
}

impl Drop for LogRun {
    fn drop(&mut self) {
        *LOG_RUN.lock().unwrap() = None;
    }
}

pub fn log(app: &AppHandle, level: &str, msg: impl Into<String>) {
    push_log(app, level, msg.into(), false);
}

/// The closing line of the current run: Activity shows it for the whole run.
pub fn log_end(app: &AppHandle, level: &str, msg: impl Into<String>) {
    push_log(app, level, msg.into(), true);
}

fn push_log(app: &AppHandle, level: &str, msg: String, end: bool) {
    let (run, kind) = LOG_RUN.lock().unwrap().clone().unzip();
    update(app, |d| {
        d.status.log.push(LogEntry { at: now_ms(), level: level.into(), msg, end: end && run.is_some(), run, kind });
        let n = d.status.log.len();
        if n > 300 {
            d.status.log.drain(0..n - 300);
        }
    });
}

pub fn set_phase(app: &AppHandle, phase: Option<&str>) {
    let st = app.state::<AppState>();
    st.data.lock().unwrap().status.phase = phase.map(String::from);
    crate::ui::changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_read_the_ticked_novels_only_when_asked() {
        let st = AppState::load(std::env::temp_dir().join(format!("ww-scan-{}", std::process::id())).join("state.json"), "test");
        let story = |slug: &str, scan_pick| Story { slug: slug.into(), scan_pick, ..Default::default() };
        st.data.lock().unwrap().stories = vec![story("a", false), story("b", true)];
        // All: no list, so every enabled novel.
        st.request_scan(false, false).unwrap();
        assert!(st.take_scan());
        assert_eq!(*st.scan_now.lock().unwrap(), None);
        assert!(!st.take_scan());
        st.data.lock().unwrap().settings.scan_selected = true;
        st.request_scan(true, false).unwrap();
        assert_eq!(*st.scan_next.lock().unwrap(), Some(vec!["b".to_string()]));
        // A novel added meanwhile joins the waiting refresh.
        st.queue_scan(Some(vec!["new".into()]));
        assert!(st.take_scan());
        assert_eq!(*st.scan_now.lock().unwrap(), Some(vec!["b".to_string(), "new".to_string()]));
        // On its own, only the added novel is read.
        st.queue_scan(Some(vec!["new".into()]));
        assert!(st.take_scan());
        assert_eq!(*st.scan_now.lock().unwrap(), Some(vec!["new".to_string()]));
        // A refresh of every novel that's waiting stays one of every novel.
        st.queue_scan(None);
        st.queue_scan(Some(vec!["new".into()]));
        assert!(st.take_scan());
        assert_eq!(*st.scan_now.lock().unwrap(), None);
        // Nothing ticked: refused, and nothing is started.
        st.data.lock().unwrap().stories[1].scan_pick = false;
        assert!(st.request_scan(false, true).is_err());
        assert!(!st.force_scan.load(Ordering::SeqCst) && !st.deep_scan.load(Ordering::SeqCst));
    }

    #[test]
    fn a_run_stops_at_the_picked_mission() {
        let goal = |pick| run_goal(pick, [10, 2, 5].into_iter());
        assert_eq!((goal(2), goal(5), goal(10)), (2, 5, 10));
        // Odd or old values still land on a mission.
        assert_eq!((goal(0), goal(3), goal(50)), (2, 5, 10));
        assert_eq!(run_goal(5, std::iter::empty()), 5);
        assert_eq!(Settings::default().read_up_to, 10);
        // A file saved before the picker existed reads all 10.
        assert_eq!(serde_json::from_str::<Settings>(r#"{"chapterGoal":3}"#).unwrap().read_up_to, 10);
    }

    #[test]
    fn favorites_are_read_first_and_move_among_themselves() {
        let story = |slug: &str, favorite| Story { slug: slug.into(), favorite, ..Default::default() };
        let mut d = Persisted { stories: vec![story("a", false), story("F", true), story("b", false), story("G", true)], ..Default::default() };
        let order = |d: &Persisted| d.reading_order().iter().map(|s| s.slug.as_str()).collect::<String>();
        assert_eq!(order(&d), "FGab");
        d.move_story("G", true);
        assert_eq!(order(&d), "GFab");
        d.move_story("b", true);
        assert_eq!(order(&d), "GFba");
        // Already first of its part: nothing moves.
        d.move_story("b", true);
        d.move_story("G", true);
        assert_eq!(order(&d), "GFba");
        d.move_story("G", false);
        assert_eq!(order(&d), "FGba");
        // Unstarred, a novel goes back to its place in the list.
        d.stories.iter_mut().for_each(|s| s.favorite = false);
        assert_eq!(order(&d).len(), 4);
    }

    #[test]
    fn keys_per_day_split_at_the_reset() {
        let (day, reset) = (86_400_000, 10 * 86_400_000);
        let mut s = Status::default();
        // Today: check-in 5 and missions 2 + 2. Yesterday: 13. Last one is too old.
        s.set_key_awards(reset, &[(reset - day + 60_000, 5), (reset - 500_000, 2), (reset - 900_000, 2), (reset - day - 600_000, 13), (reset - 8 * day, 7)]);
        assert_eq!((s.keys_today, s.keys_week), (Some(9), vec![0, 0, 0, 0, 0, 13, 9]));
    }

    #[test]
    fn key_days_build_up_over_time() {
        let day = 86_400_000;
        let days = |s: &Status| s.key_days.iter().map(|d| (d.day, d.keys)).collect::<Vec<_>>();
        let mut s = Status::default();
        // Day 9 (its reset is the start of day 10). Nothing is known from
        // before the oldest award; the empty day 8 in between is a real 0.
        s.set_key_awards(10 * day, &[(7 * day + 60_000, 5), (9 * day + 60_000, 5)]);
        assert_eq!(days(&s), [(7, 5), (8, 0), (9, 5)]);
        // Later that day, then days on with the first ones out of reach. The
        // reset as the page tells it can be a little off.
        s.set_key_awards(10 * day + 900, &[(9 * day + 60_000, 5), (9 * day + 90_000, 8)]);
        s.set_key_awards(12 * day - 900, &[(9 * day + 90_000, 8), (10 * day + 60_000, 13), (11 * day + 60_000, 5)]);
        assert_eq!(days(&s), [(7, 5), (8, 0), (9, 13), (10, 13), (11, 5)]);
        s.set_key_awards(12 * day, &[]);
        assert_eq!(days(&s).len(), 5);
    }
}
