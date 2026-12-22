//! Per-novel chapter maps (which chapters are free, owned or locked) and
//! cached cover images. Both live next to state.json, one file per novel, so
//! the state file and the popup's updates stay small:
//!   chapters/<slug>.json   covers/<slug>.<ext>
//!
//! The full map is read once a day (every group on the novel page's Chapters
//! tab). A normal Refresh only opens the group holding the current chapter
//! and the one after it, and keeps the rest from the last full read.

use crate::state::{self, now_ms, AppState, Story};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// v0.2.3: chapter items are parsed piece by piece (number, title, date, state).
pub const MAP_VERSION: u32 = 2;

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// A full read of every group is due after this long.
pub const FULL_EVERY_MS: i64 = 24 * 3_600_000;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Entry {
    /// Chapter number as shown, e.g. "118 (II)". May be empty.
    pub n: String,
    /// Title without the "Chapter N –" part. Empty for spoiler titles.
    pub t: String,
    /// The site hides this title as a spoiler.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sp: Option<bool>,
    /// "o" owned, "f" free, "l" locked.
    pub s: String,
    /// URL path of the chapter.
    pub p: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Group {
    pub name: String,
    pub index: u32,
    /// None when this read didn't open the group.
    pub chapters: Option<Vec<Entry>>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ListProbe {
    pub groups: Vec<Group>,
    pub total_chapters: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ChapterMap {
    /// Format of the entries. Maps from before MAP_VERSION had dates glued
    /// onto numbers and titles; they're repaired on load and fully re-read.
    #[serde(skip_serializing_if = "is_zero")]
    pub v: u32,
    /// Last time every group was read (unix ms).
    pub full_at_ms: i64,
    pub updated_at_ms: i64,
    /// Oldest group first, chapters in reading order.
    pub groups: Vec<StoredGroup>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct StoredGroup {
    pub name: String,
    pub index: u32,
    pub chapters: Vec<Entry>,
    /// Never read yet (a group the site added since the last full read).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().path.parent().map(PathBuf::from).unwrap_or_default()
}

fn safe(slug: &str) -> bool {
    !slug.is_empty() && slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn map_path(app: &AppHandle, slug: &str) -> PathBuf {
    data_dir(app).join("chapters").join(format!("{slug}.json"))
}

pub fn load(app: &AppHandle, slug: &str) -> Option<ChapterMap> {
    if !safe(slug) {
        return None;
    }
    let s = std::fs::read_to_string(map_path(app, slug)).ok()?;
    let mut m: ChapterMap = serde_json::from_str(&s).ok()?;
    if m.v < MAP_VERSION {
        repair(&mut m);
    }
    Some(m)
}

/// Where a "2024.06.04"-style date starts in s, and where it ends.
fn find_date(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let d = |i: usize| b.get(i).is_some_and(|c| c.is_ascii_digit());
    let sep = |i: usize| matches!(b.get(i), Some(b'.' | b'-' | b'/'));
    (0..b.len()).find_map(|i| {
        let ok = (b[i..].starts_with(b"19") || b[i..].starts_with(b"20"))
            && d(i + 2) && d(i + 3) && sep(i + 4) && d(i + 5) && d(i + 6) && sep(i + 7) && d(i + 8) && d(i + 9) && !d(i + 10);
        ok.then_some((i, i + 10))
    })
}

/// Number and title from an item's text before the date, as page.js parseItem does.
pub(crate) fn split_head(head: &str) -> (Option<String>, String) {
    let head = head.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = head.to_ascii_lowercase();
    let at = if lower.starts_with("chapter ") { Some(0) } else { lower.find(" chapter ").map(|i| i + 1) };
    let Some(at) = at else { return (None, head) };
    let rest = &head[at + 8..];
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return (None, head);
    }
    let mut end = digits;
    if rest[end..].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && !rest[end + 1..].starts_with(|c: char| c.is_alphanumeric()) {
        end += 1;
    }
    let n = rest[..end].to_string();
    if at > 0 {
        return (Some(n), head);
    }
    let t = rest[end..].trim_start_matches(|c: char| c.is_whitespace() || "-–—:".contains(c)).trim().to_string();
    (Some(n), t)
}

/// Fix entries saved by v0.2.0-v0.2.2, whose dates were glued on:
/// n "20502024" + t ".06.04·Owned", or t "Summons2019.04.02·31".
fn repair(m: &mut ChapterMap) {
    for g in &mut m.groups {
        for e in &mut g.chapters {
            let glued = e.t.starts_with('.') && find_date(&format!("{}{}", e.n, e.t)).is_some();
            if !glued && find_date(&e.t).is_none() {
                continue;
            }
            let raw = if glued {
                format!("Chapter {}{}", e.n, e.t)
            } else if e.t.to_ascii_lowercase().contains("chapter ") {
                e.t.clone()
            } else {
                format!("Chapter {} – {}", e.n, e.t)
            };
            let Some((i, _)) = find_date(&raw) else { continue };
            let (n, t) = split_head(&raw[..i]);
            if let Some(n) = n {
                e.n = n;
            }
            if e.sp != Some(true) {
                e.t = t;
            }
        }
    }
}

fn save(app: &AppHandle, slug: &str, map: &ChapterMap) {
    if !safe(slug) {
        return;
    }
    let p = map_path(app, slug);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_string(map).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

pub fn remove(app: &AppHandle, slug: &str) {
    if !safe(slug) {
        return;
    }
    let _ = std::fs::remove_file(map_path(app, slug));
    if let Ok(rd) = std::fs::read_dir(data_dir(app).join("covers")) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&format!("{slug}.")) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// The leading number of "118 (II)" etc., for ordering.
fn num(n: &str) -> Option<u32> {
    let d: String = n.chars().take_while(|c| c.is_ascii_digit()).collect();
    d.parse().ok()
}

fn path_of(url: &str) -> String {
    url::Url::parse(url).map(|u| u.path().trim_end_matches('/').to_string()).unwrap_or_default()
}

/// The chapter number in a label like "Chapter 168 – Heaven and…".
fn label_num(label: &str) -> Option<u32> {
    let l = label.to_ascii_lowercase();
    let i = l.find("chapter")?;
    let rest = l[i + 7..].trim_start();
    num(rest)
}

/// Combine a fresh read with the stored map. Groups this read didn't open
/// keep their chapters from before.
pub fn merge(old: Option<ChapterMap>, probe: ListProbe, full: bool) -> ChapterMap {
    let old = old.unwrap_or_default();
    let now = now_ms();
    let mut groups: Vec<StoredGroup> = probe
        .groups
        .into_iter()
        .map(|g| {
            let prev = old.groups.iter().find(|o| o.name == g.name);
            match g.chapters {
                Some(mut ch) => {
                    // Reading order: by chapter number where there is one
                    // (stable, so "118 (I)" stays before "118 (II)").
                    if ch.iter().all(|e| num(&e.n).is_some()) {
                        ch.sort_by_key(|e| num(&e.n));
                    }
                    StoredGroup { name: g.name, index: g.index, chapters: ch, unread: false }
                }
                None => StoredGroup {
                    name: g.name,
                    index: g.index,
                    chapters: prev.map(|p| p.chapters.clone()).unwrap_or_default(),
                    unread: prev.is_none_or(|p| p.unread),
                },
            }
        })
        .collect();
    groups.sort_by_key(|g| g.index);
    let complete = groups.iter().all(|g| !g.unread);
    ChapterMap {
        v: if full && complete { MAP_VERSION } else { old.v },
        full_at_ms: if full && complete { now } else { old.full_at_ms },
        updated_at_ms: now,
        groups,
    }
}

/// Whether this story's map needs a full read now.
pub fn full_due(app: &AppHandle, story: &Story) -> bool {
    match load(app, &story.slug) {
        None => true,
        Some(m) => m.v < MAP_VERSION || now_ms() - m.full_at_ms >= FULL_EVERY_MS || m.groups.iter().any(|g| g.unread),
    }
}

/// Position of the story's current chapter in the flattened map.
fn find_current(flat: &[(&StoredGroup, &Entry)], story: &Story) -> Option<usize> {
    let path = story.chapter_url.as_deref().map(path_of).unwrap_or_default();
    if !path.is_empty() {
        if let Some(i) = flat.iter().position(|(_, e)| e.p.trim_end_matches('/') == path) {
            return Some(i);
        }
    }
    let n = story.chapter_label.as_deref().and_then(label_num)?;
    flat.iter().position(|(_, e)| num(&e.n) == Some(n))
}

/// Group names a quick Refresh should open: the current chapter's, the next
/// one's, and any the map hasn't read yet.
pub fn quick_groups(map: &ChapterMap, story: &Story) -> Vec<String> {
    let flat: Vec<(&StoredGroup, &Entry)> = map.groups.iter().flat_map(|g| g.chapters.iter().map(move |e| (g, e))).collect();
    let mut out: Vec<String> = map.groups.iter().filter(|g| g.unread).map(|g| g.name.clone()).collect();
    match find_current(&flat, story) {
        Some(i) => {
            out.push(flat[i].0.name.clone());
            if let Some((g, _)) = flat.get(i + 1) {
                out.push(g.name.clone());
            } else if let Some(g) = map.groups.iter().find(|g| g.index > flat[i].0.index) {
                out.push(g.name.clone());
            }
        }
        // Not in the map (new chapters since): the newest group.
        None => out.extend(map.groups.last().map(|g| g.name.clone())),
    }
    out.dedup();
    let settled = settled_groups(map);
    out.retain(|n| !settled.contains(n));
    out
}

/// Groups with nothing left to change: every chapter owned or free. Owned
/// chapters never lock again, so scans skip these until a Full scan. The
/// newest group is never settled, because the site adds chapters to it.
pub fn settled_groups(map: &ChapterMap) -> Vec<String> {
    let newest = map.groups.iter().map(|g| g.index).max();
    map.groups
        .iter()
        .filter(|g| !g.unread && Some(g.index) != newest && !g.chapters.is_empty() && g.chapters.iter().all(|e| e.s == "o" || e.s == "f"))
        .map(|g| g.name.clone())
        .collect()
}

// ---------------------------------------------------------- fill the gaps --

/// What the grid says about gaps: how many locked chapters have an owned
/// chapter after them, the oldest locked chapter (group name and entry),
/// and whether nothing at all is locked.
pub struct Gaps {
    pub count: u32,
    pub oldest: Option<(String, Entry)>,
    pub complete: bool,
}

pub fn gaps(map: &ChapterMap) -> Gaps {
    let flat: Vec<(&StoredGroup, &Entry)> = map.groups.iter().flat_map(|g| g.chapters.iter().map(move |e| (g, e))).collect();
    let last_owned = flat.iter().rposition(|(_, e)| e.s == "o");
    let count = match last_owned {
        Some(i) => flat[..i].iter().filter(|(_, e)| e.s == "l").count() as u32,
        None => 0,
    };
    let oldest = flat.iter().find(|(_, e)| e.s == "l").map(|(g, e)| (g.name.clone(), (*e).clone()));
    let read_all = !map.groups.is_empty() && map.groups.iter().all(|g| !g.unread);
    Gaps { count, complete: read_all && !flat.is_empty() && oldest.is_none(), oldest }
}

/// A chapter's state in a list of entries, by URL path.
pub fn status_in(entries: &[Entry], path: &str) -> Option<String> {
    let path = path.trim_end_matches('/');
    entries.iter().find(|e| e.p.trim_end_matches('/') == path).map(|e| e.s.clone())
}

/// A chapter's state in the stored map, by URL (or path).
pub fn status_of(map: &ChapterMap, url: &str) -> Option<String> {
    let path = if url.starts_with('/') { url.trim_end_matches('/').to_string() } else { path_of(url) };
    map.groups.iter().find_map(|g| status_in(&g.chapters, &path))
}

/// The app just read this chapter, so it's owned now: the map says so until
/// the next read of its group. Without this, a chapter the free timer opened
/// on the way to the current one stayed "locked" and showed up as a gap.
pub fn mark_owned(app: &AppHandle, slug: &str, url: &str) {
    let Some(mut map) = load(app, slug) else { return };
    let path = if url.starts_with('/') { url.trim_end_matches('/').to_string() } else { path_of(url) };
    let mut changed = false;
    for e in map.groups.iter_mut().flat_map(|g| g.chapters.iter_mut()) {
        if e.p.trim_end_matches('/') == path && e.s == "l" {
            e.s = "o".into();
            changed = true;
        }
    }
    if changed {
        save(app, slug, &map);
    }
}

/// The states of the next chapters as one letter each (Story::upcoming).
fn upcoming<'a>(states: impl Iterator<Item = &'a str>) -> String {
    states.take(10).map(|s| if s == "o" || s == "f" { s } else { "l" }).collect()
}

/// Fill in what the run preview needs for novels saved by an older version.
pub fn backfill_upcoming(app: &AppHandle) {
    let slugs: Vec<String> = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        d.stories.iter().filter(|s| s.upcoming.is_none() && s.chapter_map_at_ms.is_some()).map(|s| s.slug.clone()).collect()
    };
    for slug in slugs {
        resummarize(app, &slug);
    }
}

/// Counts and "what's next" for the story row, from the stored map.
pub fn resummarize(app: &AppHandle, slug: &str) {
    let Some(mut map) = load(app, slug) else { return };
    let story = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        d.stories.iter().find(|s| s.slug == slug).cloned()
    };
    let Some(story) = story else { return };
    // The app opened the current chapter and found it owned (e.g. with a
    // free unlock): the map says so too until the next read.
    let mut changed = false;
    {
        let path = story.chapter_url.as_deref().map(path_of).unwrap_or_default();
        if story.chapter_status == "owned" && !path.is_empty() {
            for g in map.groups.iter_mut() {
                for e in g.chapters.iter_mut() {
                    if e.p.trim_end_matches('/') == path && e.s == "l" {
                        e.s = "o".into();
                        changed = true;
                    }
                }
            }
        }
    }
    if changed {
        save(app, slug, &map);
    }
    let flat: Vec<(&StoredGroup, &Entry)> = map.groups.iter().flat_map(|g| g.chapters.iter().map(move |e| (g, e))).collect();
    let count = |k: &str| flat.iter().filter(|(_, e)| e.s == k).count() as u32;
    let (free, owned, locked) = (count("f"), count("o"), count("l"));
    let complete = map.groups.iter().all(|g| !g.unread);
    let cur = find_current(&flat, &story);
    let upcoming = cur.map(|i| upcoming(flat[i + 1..].iter().map(|(_, e)| e.s.as_str())));
    let (cur_status, next_status, ahead) = match cur {
        Some(i) => {
            let next = flat.get(i + 1).map(|(_, e)| e.s.clone());
            let ahead = flat[i + 1..].iter().take_while(|(_, e)| e.s != "l").count() as u32;
            (Some(flat[i].1.s.clone()), next, Some(ahead))
        }
        None => (None, None, None),
    };
    let full_at = map.full_at_ms;
    let gp = gaps(&map);
    state::update(app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            s.gaps = Some(gp.count);
            s.first_locked = gp.oldest.as_ref().map(|(_, e)| if e.n.is_empty() { "next locked".into() } else { format!("Ch. {}", e.n) });
            s.complete = gp.complete;
            if complete {
                s.chapters_free = Some(free);
                s.chapters_owned = Some(owned);
                s.chapters_locked = Some(locked);
                s.total_chapters = Some(free + owned + locked);
            }
            s.map_status = cur_status;
            s.next_status = next_status;
            s.owned_ahead = ahead;
            s.upcoming = upcoming;
            s.chapter_map_at_ms = Some(full_at).filter(|&t| t > 0);
        }
    });
}

/// Store a fresh read and update the story's counts.
pub fn apply(app: &AppHandle, slug: &str, probe: ListProbe, full: bool) {
    if probe.groups.is_empty() {
        return;
    }
    let total = probe.total_chapters;
    let map = merge(load(app, slug), probe, full);
    save(app, slug, &map);
    if let Some(t) = total {
        state::update(app, |d| {
            if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
                s.total_chapters.get_or_insert(t);
            }
        });
    }
    resummarize(app, slug);
}

// ------------------------------------------------------------------ covers --

const MAX_COVER: u64 = 4 * 1024 * 1024;

/// Download the cover once (and again only if its address changes).
pub fn cache_cover(app: &AppHandle, story: &Story, url: &str) {
    if !safe(&story.slug) || !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    let dir = data_dir(app).join("covers");
    let have = story.cover_file.as_ref().is_some_and(|f| dir.join(f).exists());
    if have && story.cover_url.as_deref() == Some(url) {
        return;
    }
    let (app, slug, url) = (app.clone(), story.slug.clone(), url.to_string());
    std::thread::spawn(move || {
        let got = (|| -> Result<(Vec<u8>, &'static str), String> {
            let agent = crate::updater::http_agent(std::time::Duration::from_secs(30), "wuxiaworld-checkin");
            let mut res = agent.get(&url).call().map_err(|e| e.to_string())?;
            let ct = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
            let ext = if ct.contains("png") {
                "png"
            } else if ct.contains("webp") {
                "webp"
            } else if ct.contains("gif") {
                "gif"
            } else if ct.contains("jpeg") || ct.contains("jpg") {
                "jpg"
            } else {
                return Err(format!("not an image ({ct})"));
            };
            let body = res.body_mut().with_config().limit(MAX_COVER).read_to_vec().map_err(|e| e.to_string())?;
            Ok((body, ext))
        })();
        match got {
            Ok((bytes, ext)) => {
                let _ = std::fs::create_dir_all(&dir);
                let name = format!("{slug}.{ext}");
                // Drop an older cover with another extension.
                if let Ok(rd) = std::fs::read_dir(&dir) {
                    for e in rd.flatten() {
                        let n = e.file_name().to_string_lossy().to_string();
                        if n.starts_with(&format!("{slug}.")) && n != name {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                }
                if std::fs::write(dir.join(&name), bytes).is_ok() {
                    state::update(&app, |d| {
                        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
                            s.cover_url = Some(url.clone());
                            s.cover_file = Some(name.clone());
                        }
                    });
                }
            }
            Err(e) => state::log(&app, "warn", format!("{slug}: couldn't save the cover ({e})")),
        }
    });
}

/// Download an image (at most MAX_COVER) and tell its file extension.
fn fetch_image(url: &str) -> Result<(Vec<u8>, &'static str), String> {
    let agent = crate::updater::http_agent(std::time::Duration::from_secs(30), "wuxiaworld-checkin");
    let mut res = agent.get(url).call().map_err(|e| e.to_string())?;
    let ct = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let ext = if ct.contains("png") {
        "png"
    } else if ct.contains("webp") {
        "webp"
    } else if ct.contains("gif") {
        "gif"
    } else if ct.contains("svg") {
        "svg"
    } else if ct.contains("jpeg") || ct.contains("jpg") {
        "jpg"
    } else {
        return Err(format!("not an image ({ct})"));
    };
    let body = res.body_mut().with_config().limit(MAX_COVER).read_to_vec().map_err(|e| e.to_string())?;
    Ok((body, ext))
}

/// The streak rank's badge picture, saved once as covers/_streak-badge.<ext>
/// (and again only when its address changes, i.e. a new rank).
pub fn cache_badge(app: &AppHandle, url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    let dir = data_dir(app).join("covers");
    let (same, have) = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        let s = &d.status;
        (s.streak_badge_url.as_deref() == Some(url), s.streak_badge_file.as_ref().is_some_and(|f| dir.join(f).exists()))
    };
    if same && have {
        return;
    }
    let (app, url) = (app.clone(), url.to_string());
    // A passing network blip (e.g. "No such host is known" right after the
    // PC wakes) is tried again a few times, then left quietly for the next
    // rewards read: the badge is only a picture.
    std::thread::spawn(move || match (0..3).find_map(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_secs(10 * i));
        }
        fetch_image(&url).ok()
    }) {
        Some((bytes, ext)) => {
            let _ = std::fs::create_dir_all(&dir);
            let name = format!("_streak-badge.{ext}");
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.starts_with("_streak-badge.") && n != name {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
            if std::fs::write(dir.join(&name), bytes).is_ok() {
                state::update(&app, |d| {
                    d.status.streak_badge_url = Some(url.clone());
                    d.status.streak_badge_file = Some(name.clone());
                });
            }
        }
        None => {}
    });
}

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Cached covers as data URLs, by slug.
pub fn covers(app: &AppHandle) -> serde_json::Map<String, serde_json::Value> {
    let dir = data_dir(app).join("covers");
    let files: Vec<(String, String)> = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        let mut f: Vec<(String, String)> = d.stories.iter().filter_map(|s| Some((s.slug.clone(), s.cover_file.clone()?))).collect();
        // The streak rank's badge rides along under "_streak".
        if let Some(b) = d.status.streak_badge_file.clone() {
            f.push(("_streak".into(), b));
        }
        f
    };
    let mut out = serde_json::Map::new();
    for (slug, f) in files {
        if !safe(&slug) || f.contains('/') || f.contains('\\') || f.contains("..") {
            continue;
        }
        let mime = match f.rsplit('.').next() {
            Some("png") => "image/png",
            Some("svg") => "image/svg+xml",
            Some("webp") => "image/webp",
            Some("gif") => "image/gif",
            _ => "image/jpeg",
        };
        if let Ok(b) = std::fs::read(dir.join(&f)) {
            out.insert(slug, format!("data:{mime};base64,{}", b64(&b)).into());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(n: &str, s: &str) -> Entry {
        Entry { n: n.into(), t: String::new(), sp: None, s: s.into(), p: format!("/novel/x/chapter-{n}") }
    }

    /// An https request must fail cleanly (here: nothing listening), never
    /// panic for want of a TLS provider.
    #[test]
    fn cover_agent_does_https_without_panicking() {
        // A server that accepts and hangs up, so the TLS handshake starts.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming().take(1) {
                drop(c);
            }
        });
        let agent = crate::updater::http_agent(std::time::Duration::from_secs(5), "test");
        assert!(agent.get(&format!("https://127.0.0.1:{port}/cover.png")).call().is_err());
    }

    #[test]
    fn base64() {
        assert_eq!(b64(b"hello"), "aGVsbG8=");
        assert_eq!(b64(b"hi!"), "aGkh");
        assert_eq!(b64(b"a"), "YQ==");
    }

    #[test]
    fn merges_and_orders() {
        // Newest-first page: groups 2 then 1, group 1 not opened this time.
        let old = ChapterMap {
            v: 0,
            full_at_ms: 5,
            updated_at_ms: 5,
            groups: vec![StoredGroup { name: "Vol 1".into(), index: 1, chapters: vec![e("1", "f"), e("2", "o")], unread: false }],
        };
        let probe = ListProbe {
            groups: vec![
                Group { name: "Vol 2".into(), index: 2, chapters: Some(vec![e("4", "l"), e("3", "o")]) },
                Group { name: "Vol 1".into(), index: 1, chapters: None },
            ],
            total_chapters: Some(4),
        };
        let m = merge(Some(old), probe, false);
        assert_eq!(m.groups[0].name, "Vol 1");
        assert_eq!(m.groups[0].chapters.len(), 2);
        let ns: Vec<_> = m.groups[1].chapters.iter().map(|c| c.n.as_str()).collect();
        assert_eq!(ns, ["3", "4"]);
        assert_eq!(m.full_at_ms, 5, "a partial read is not a full read");
    }

    #[test]
    fn new_group_is_unread_until_opened() {
        let probe = ListProbe { groups: vec![Group { name: "New".into(), index: 3, chapters: None }], total_chapters: None };
        let m = merge(None, probe, true);
        assert!(m.groups[0].unread);
        assert_eq!(m.full_at_ms, 0);
    }

    #[test]
    fn quick_groups_cover_current_and_next() {
        let m = ChapterMap {
            v: 0,
            full_at_ms: 1,
            updated_at_ms: 1,
            groups: vec![
                StoredGroup { name: "A".into(), index: 1, chapters: vec![e("1", "o"), e("2", "o")], unread: false },
                StoredGroup { name: "B".into(), index: 2, chapters: vec![e("3", "l")], unread: false },
            ],
        };
        let story = Story { chapter_url: Some("https://www.wuxiaworld.com/novel/x/chapter-2".into()), ..Default::default() };
        assert_eq!(quick_groups(&m, &story), ["B"], "A is all owned, so it's skipped");
        let story = Story { chapter_label: Some("Chapter 1 – Start".into()), ..Default::default() };
        assert!(quick_groups(&m, &story).is_empty());
        let mut m2 = m.clone();
        m2.groups[0].chapters[1].s = "l".into();
        assert_eq!(quick_groups(&m2, &story), ["A"]);
        let story = Story { chapter_url: Some("https://www.wuxiaworld.com/novel/x/chapter-2".into()), ..Default::default() };
        assert_eq!(quick_groups(&m2, &story), ["A", "B"]);
    }

    #[test]
    fn repairs_glued_dates() {
        let mut m = ChapterMap {
            groups: vec![StoredGroup {
                chapters: vec![
                    Entry { n: "20502024".into(), t: ".06.04 · Owned".into(), s: "o".into(), ..Default::default() },
                    Entry { n: "212017".into(), t: ".10.19 Owned".into(), s: "o".into(), ..Default::default() },
                    Entry { n: "12017".into(), t: ".10.15".into(), s: "f".into(), ..Default::default() },
                    Entry { n: "2210".into(), t: "Summons2019.04.02·31".into(), s: "l".into(), ..Default::default() },
                    Entry { n: "22072019".into(), t: "MW Chapter 22072019.04.01·31".into(), s: "l".into(), ..Default::default() },
                    Entry { n: "2256".into(), t: "Afterword".into(), s: "l".into(), ..Default::default() },
                    Entry { n: "2245B".into(), t: "MW Chapter 2245B2019.04.20 · 39".into(), s: "l".into(), ..Default::default() },
                    Entry { n: "2017".into(), t: "The Year2019.04.02".into(), s: "f".into(), ..Default::default() },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        repair(&mut m);
        let got: Vec<(&str, &str)> = m.groups[0].chapters.iter().map(|e| (e.n.as_str(), e.t.as_str())).collect();
        assert_eq!(
            got,
            vec![
                ("2050", ""),
                ("21", ""),
                ("1", ""),
                ("2210", "Summons"),
                ("2207", "MW Chapter 2207"),
                ("2256", "Afterword"),
                ("2245B", "MW Chapter 2245B"),
                ("2017", "The Year"),
            ]
        );
    }

    #[test]
    fn old_maps_get_a_full_read() {
        let m = merge(None, ListProbe { groups: vec![Group { name: "a".into(), index: 1, chapters: Some(vec![]) }], total_chapters: None }, true);
        assert_eq!(m.v, MAP_VERSION);
        let p = merge(None, ListProbe { groups: vec![Group { name: "a".into(), index: 1, chapters: Some(vec![]) }], total_chapters: None }, false);
        assert_eq!(p.v, 0, "a partial read doesn't mark the map current");
    }

    #[test]
    fn upcoming_keeps_the_next_ten_states() {
        assert_eq!(upcoming(["o", "f", "l", ""].into_iter()), "ofll");
        assert_eq!(upcoming(std::iter::repeat("o")).len(), 10);
        assert_eq!(upcoming(std::iter::empty()), "");
    }

    #[test]
    fn settled_groups_skip_fully_owned_but_not_newest() {
        let g = |name: &str, index, s: &[&str]| StoredGroup {
            name: name.into(),
            index,
            chapters: s.iter().map(|x| e("1", x)).collect(),
            unread: false,
        };
        let m = ChapterMap {
            groups: vec![g("a", 1, &["f", "o"]), g("b", 2, &["o", "l"]), g("c", 3, &["o"]), g("d", 4, &[]), g("e", 5, &["o"])],
            ..Default::default()
        };
        assert_eq!(settled_groups(&m), vec!["a".to_string(), "c".to_string()]);
    }

    #[test]
    fn finds_gaps_oldest_first() {
        let g = |name: &str, index, s: &[(&str, &str)]| StoredGroup {
            name: name.into(),
            index,
            chapters: s.iter().map(|(n, x)| e(n, x)).collect(),
            unread: false,
        };
        let m = ChapterMap {
            groups: vec![g("a", 1, &[("1", "f"), ("2", "o"), ("3", "l")]), g("b", 2, &[("4", "o"), ("5", "l"), ("6", "o"), ("7", "l")])],
            ..Default::default()
        };
        let gp = gaps(&m);
        assert_eq!(gp.count, 2, "3 and 5 have owned chapters after them; 7 doesn't");
        let (grp, oldest) = gp.oldest.unwrap();
        assert_eq!((grp.as_str(), oldest.n.as_str()), ("a", "3"));
        assert!(!gp.complete);
        assert_eq!(status_in(&m.groups[1].chapters, "/novel/x/chapter-5/").as_deref(), Some("l"));

        let done = ChapterMap { groups: vec![g("a", 1, &[("1", "f"), ("2", "o")])], ..Default::default() };
        let gp = gaps(&done);
        assert!(gp.complete && gp.oldest.is_none() && gp.count == 0);
        let mut unread = done.clone();
        unread.groups.push(StoredGroup { name: "new".into(), index: 2, chapters: vec![], unread: true });
        assert!(!gaps(&unread).complete, "a group not read yet may hold locked chapters");
    }

    #[test]
    fn label_numbers() {
        assert_eq!(label_num("Chapter 168 – Heaven"), Some(168));
        assert_eq!(label_num("Chapter 118 (II): I Finally"), Some(118));
        assert_eq!(label_num("Prologue"), None);
    }
}
