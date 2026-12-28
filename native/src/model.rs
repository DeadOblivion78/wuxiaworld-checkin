//! What the app sends the window: the same snapshot as state::snapshot in
//! src-tauri. Only the fields the window shows are listed.

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub interval_value: u64,
    pub interval_unit: String,
    pub read_up_to: u32,
    pub key_goal: Option<u64>,
    pub dwell_seconds: u64,
    pub launch_at_login: bool,
    pub notifications: bool,
    pub show_reader: bool,
    pub paused: bool,
    pub app_mode: String,
    pub manual_updates: bool,
    pub fill_gaps: bool,
    pub start_minimized: bool,
    pub refresh_on_start: bool,
    pub shuffle: bool,
    pub reset_check: bool,
    pub direct_mode: bool,
    pub scan_selected: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_value: 15,
            interval_unit: "minutes".into(),
            read_up_to: 10,
            key_goal: None,
            dwell_seconds: 6,
            launch_at_login: false,
            notifications: true,
            show_reader: false,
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
        }
    }
}

impl Settings {
    pub fn window_mode(&self) -> bool {
        self.app_mode == "window"
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ChapterName {
    pub label: String,
    pub title: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Story {
    pub slug: String,
    pub title: String,
    pub enabled: bool,
    pub favorite: bool,
    pub scan_pick: bool,
    pub chapter_label: Option<String>,
    pub chapter_name: ChapterName,
    pub chapter_url: Option<String>,
    pub chapter_status: String,
    pub free_info: Option<String>,
    pub free_status: Option<String>,
    pub free_ready: bool,
    pub free_at_ms: Option<i64>,
    pub free_per_period: Option<u32>,
    pub free_available: Option<u32>,
    pub free_period_hours: Option<u32>,
    pub parked: bool,
    pub next_locked: bool,
    pub auto_unlock_on: bool,
    pub pinned_start: bool,
    pub note: Option<String>,
    pub read_today: u32,
    pub last_read_ms: Option<i64>,
    pub cover_file: Option<String>,
    pub total_chapters: Option<u32>,
    pub chapters_free: Option<u32>,
    pub chapters_owned: Option<u32>,
    pub chapters_locked: Option<u32>,
    pub map_status: Option<String>,
    pub next_status: Option<String>,
    pub next_label: Option<String>,
    pub place: Option<u32>,
    pub owned_ahead: Option<u32>,
    pub upcoming: Option<String>,
    pub fill_gaps: Option<bool>,
    pub gaps: Option<u32>,
    pub first_locked: Option<String>,
    pub complete: bool,
    pub gap_paused: Option<String>,
}

impl Story {
    pub fn name(&self) -> &str {
        if self.title.is_empty() { &self.slug } else { &self.title }
    }
    pub fn period(&self) -> u32 {
        self.free_period_hours.filter(|&h| h > 0).unwrap_or(23)
    }
    pub fn per(&self) -> Option<u32> {
        self.free_per_period.filter(|&n| n > 0)
    }
    pub fn gap_count(&self) -> u32 {
        self.gaps.unwrap_or(0)
    }
    pub fn total(&self) -> Option<u32> {
        self.total_chapters.filter(|&n| n > 0)
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Mission {
    pub target: u32,
    pub progress: u32,
    pub total: u32,
    pub redeemed: bool,
    pub can_redeem: bool,
    pub reward: u32,
}

impl Mission {
    pub fn goal(&self) -> u32 {
        if self.target > 0 { self.target } else { self.total }
    }
    /// Chapters read toward it, as the rewards page counts them.
    pub fn done(&self) -> u32 {
        if self.redeemed { self.goal() } else { self.progress }
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct StreakReward {
    pub day: u32,
    pub keys: u32,
    pub label: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct KeyDay {
    pub day: i64,
    pub keys: u64,
}

#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct LogEntry {
    pub at: i64,
    pub level: String,
    pub msg: String,
    pub run: Option<i64>,
    pub kind: Option<String>,
    pub end: bool,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub logged_in: Option<bool>,
    pub user_name: Option<String>,
    pub keys: Option<u64>,
    pub streak: Option<String>,
    pub missions: Vec<Mission>,
    pub reset_at_ms: Option<i64>,
    pub checkin_for_reset: Option<i64>,
    pub checkin_at_ms: Option<i64>,
    pub last_run_ms: Option<i64>,
    pub last_result: Option<String>,
    pub halted: Option<String>,
    pub update_available: Option<String>,
    pub login_note: Option<String>,
    pub reset_badge: Option<i64>,
    pub streak_tier: Option<String>,
    pub streak_badge_file: Option<String>,
    pub streak_rewards: Vec<StreakReward>,
    pub keys_today: Option<u64>,
    pub keys_week: Vec<u64>,
    pub key_days: Vec<KeyDay>,
    pub log: Vec<LogEntry>,
    pub running: bool,
    pub phase: Option<String>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Snapshot {
    /// The settings exactly as sent, unknown ones included, so saving a
    /// change never drops one this version doesn't know.
    #[serde(skip)]
    pub raw_settings: Value,
    pub settings: Settings,
    pub stories: Vec<Story>,
    pub status: Status,
    pub now: i64,
    pub free_total: u32,
    pub has_credentials: bool,
    pub sync: Sync,
    pub version: String,
}

/// Syncing through Dropbox, as sync.rs in src-tauri tells it.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Sync {
    pub available: bool,
    pub connected: bool,
    pub connecting: bool,
    pub busy: bool,
    pub last_ms: Option<i64>,
    pub others: Vec<String>,
    pub problem: Option<String>,
}

impl Snapshot {
    pub fn parse(v: Value) -> Result<Self, serde_json::Error> {
        let raw = v.get("settings").cloned().unwrap_or(Value::Null);
        let mut s: Snapshot = serde_json::from_value(v)?;
        s.raw_settings = raw;
        Ok(s)
    }
}

/// One novel's chapter list, as saved by chapters.rs.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ChapterMap {
    pub groups: Vec<Group>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Group {
    pub name: String,
    pub index: u32,
    pub chapters: Vec<Chapter>,
    pub unread: bool,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Chapter {
    /// Number as shown ("829.2"); may be empty.
    pub n: String,
    /// The label when it isn't "Chapter N" ("Episode 12").
    pub h: Option<String>,
    pub t: String,
    /// The site hides this title as a spoiler.
    pub sp: Option<bool>,
    /// "o" owned, "f" free, "l" locked.
    pub s: String,
    pub p: String,
}

impl Chapter {
    pub fn label(&self) -> String {
        match &self.h {
            Some(h) if !h.is_empty() => h.clone(),
            _ if !self.n.is_empty() => format!("Ch. {}", self.n),
            _ => String::new(),
        }
    }
}
