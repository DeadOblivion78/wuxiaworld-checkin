//! Keeps the novels and the reading settings the same on the user's computers,
//! through their own Dropbox (dropbox.rs does the talking).
//!
//! Each computer writes only its own file, `device-<id>.json`, and reads the
//! others', so two never write over each other. A file is a list of entries,
//! one per setting and one per choice of a novel, each with when it was
//! changed. Merging takes the newest of each entry, so it doesn't matter who
//! syncs first or how old a file is. A removed novel stays as an entry too
//! (`in`: false), or an older file would bring it back.
//!
//! Not in it: the sign-in and saved password, what belongs to one computer
//! (app style, window, start, notifications, updates) and what the site knows
//! (countdowns, missions, keys). A sync changes the list and the settings;
//! it never starts a run or spends anything.

use crate::dropbox::{self, Fail};
use crate::state::{self, now_ms, AppState, Persisted, Settings, Story};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::Notify;

/// The layout of the file in Dropbox. Entries this version doesn't know are
/// kept and passed on, so new ones don't need a new number.
const FORMAT: u32 = 1;
/// How often the other computers' files are looked at.
const POLL: Duration = Duration::from_secs(5 * 60);
/// Changes made close together go up together.
const SETTLE: Duration = Duration::from_secs(2);
/// How long a sync waits for whatever else the app is doing.
const BRIEFLY: Duration = Duration::from_secs(2);
/// A click shows "Syncing…" for at least this long, or it looks like nothing
/// happened.
const SEEN: Duration = Duration::from_millis(700);
/// More than anyone's list, so a broken file can't fill the app.
const MAX_NOVELS: usize = 2000;

/// One entry: its value and when it was changed (unix ms). 0: never changed
/// from the default, so any choice made elsewhere goes before it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub v: Value,
    pub t: i64,
}
type Entries = BTreeMap<String, Entry>;
type Values = BTreeMap<String, Value>;

/// What a computer puts in Dropbox.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct File {
    format: u32,
    name: String,
    app_version: String,
    entries: Entries,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Seen {
    rev: String,
    name: String,
}

/// Kept beside state.json, as sync.json.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Local {
    device: String,
    connected: bool,
    entries: Entries,
    /// The synced values as they were on this computer after the last look:
    /// what differs from them was changed here since. Apart from `entries`,
    /// which can hold values this version can't use.
    mine: Values,
    /// The other computers' files, as last read.
    others: BTreeMap<String, Seen>,
    /// `entries` has something the file in Dropbox doesn't.
    dirty: bool,
    last_ms: Option<i64>,
}

// ------------------------------------------------------------- the merge --

/// The settings that sync. Check every goes as one entry: its number and unit
/// belong together.
fn setting_values(s: &Settings) -> Values {
    [
        ("interval", json!({ "value": s.interval_value, "unit": s.interval_unit })),
        ("readUpTo", json!(s.read_up_to)),
        ("keyGoal", json!(s.key_goal)),
        ("dwellSeconds", json!(s.dwell_seconds)),
        ("fillGaps", json!(s.fill_gaps)),
        ("shuffle", json!(s.shuffle)),
        ("resetCheck", json!(s.reset_check)),
        ("scanSelected", json!(s.scan_selected)),
    ]
    .into_iter()
    .map(|(k, v)| (format!("s/{k}"), v))
    .collect()
}

fn novel_key(slug: &str, field: &str) -> String {
    format!("n/{slug}/{field}")
}

/// The novel and the field of an entry like "n/overgeared/favorite".
fn novel_of(key: &str) -> Option<(&str, &str)> {
    key.strip_prefix("n/")?.split_once('/')
}

/// A novel's own choices. `start` is only for a chapter the user picked;
/// other novels follow the site's Continue Reading on each computer.
fn story_values(s: &Story) -> [(&'static str, Value); 5] {
    let chapter = s.chapter_url.as_deref().filter(|_| s.pinned_start);
    let chapter = chapter.and_then(|u| crate::parse_link(u)).and_then(|(_, c)| c);
    [
        ("enabled", json!(s.enabled)),
        ("favorite", json!(s.favorite)),
        ("scanPick", json!(s.scan_pick)),
        ("fillGaps", json!(s.fill_gaps)),
        ("start", chapter.map_or(Value::Null, |c| json!({ "chapter": c, "read": s.parked }))),
    ]
}

/// Everything that syncs, as it is on this computer.
fn values(d: &Persisted) -> Values {
    let mut out = setting_values(&d.settings);
    for s in &d.stories {
        out.insert(novel_key(&s.slug, "in"), json!(true));
        out.extend(story_values(s).map(|(f, v)| (novel_key(&s.slug, f), v)));
    }
    out.insert("order".into(), json!(d.stories.iter().map(|s| &s.slug).collect::<Vec<_>>()));
    out
}

fn is_default(key: &str, v: &Value) -> bool {
    match novel_of(key) {
        Some((_, f)) => story_values(&Story { enabled: true, ..Default::default() }).iter().any(|(k, d)| *k == f && d == v),
        None => setting_values(&Settings::default()).get(key) == Some(v),
    }
}

fn slugs(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect()
}

fn is_in(entries: &Entries, slug: &str) -> bool {
    entries.get(&novel_key(slug, "in")).is_some_and(|e| e.v == true)
}

/// Writes down what changed here since the last look, dated `now` (or just
/// after the entry it replaces, should another computer's clock be ahead).
fn note_changes(entries: &mut Entries, mine: &Values, cur: &Values, now: i64) {
    let put = |entries: &mut Entries, key: &str, v: &Value, t: i64| {
        let t = entries.get(key).map_or(t, |e| t.max(e.t.saturating_add(1)));
        entries.insert(key.into(), Entry { v: v.clone(), t });
    };
    // Novels: added ones in list order, then removed ones.
    let order = slugs(cur.get("order"));
    let mut added = BTreeSet::new();
    let mut again = false;
    for slug in &order {
        let key = novel_key(slug, "in");
        if !mine.contains_key(&key) && !is_in(entries, slug) {
            // One added again starts over, also its place in the list.
            again |= slugs(entries.get("order").map(|e| &e.v)).contains(slug);
            put(entries, &key, &json!(true), now + added.len() as i64);
            added.insert(*slug);
        }
    }
    for key in mine.keys().filter(|k| !cur.contains_key(*k)) {
        if novel_of(key).is_some_and(|(_, f)| f == "in") {
            put(entries, key, &json!(false), now);
        }
    }
    for (key, v) in cur {
        let novel = novel_of(key);
        if key == "order" || novel.is_some_and(|(_, f)| f == "in") {
            continue;
        }
        let known = entries.get(key).map(|e| e.t);
        let anew = novel.is_some_and(|(s, _)| added.contains(s));
        match (mine.get(key), known) {
            (Some(m), _) if m == v => {}
            (Some(_), _) => put(entries, key, v, now),
            // New here: just connected, or an update brought this setting.
            // What another computer chose goes first, then a choice made here.
            (None, Some(t)) if anew && t > 0 => put(entries, key, v, now),
            (None, Some(0)) if !is_default(key, v) => put(entries, key, v, now),
            (None, Some(_)) => {}
            (None, None) => {
                let t = if is_default(key, v) { 0 } else { now };
                entries.insert(key.clone(), Entry { v: v.clone(), t });
            }
        }
    }
    // The order is dated only when novels moved. Adding at the end or removing
    // follows from the novels' own entries, and mustn't undo a move elsewhere.
    let moved = match mine.get("order") {
        None => !entries.contains_key("order") && !order.is_empty(),
        Some(m) => {
            let old = slugs(Some(m));
            let kept = old.iter().filter(|s| order.contains(s));
            let expect: Vec<&str> = kept.chain(order.iter().filter(|s| !old.contains(s))).copied().collect();
            expect != order
        }
    };
    if moved || again {
        put(entries, "order", &cur["order"], now);
    }
}

/// Takes the newest of each entry. Two at the same moment are settled by their
/// value, so every computer picks the same one. True if something came in.
fn merge(entries: &mut Entries, from: &Entries) -> bool {
    let mut news = false;
    for (k, e) in from {
        let newer = entries.get(k).is_none_or(|o| (e.t, e.v.to_string()) > (o.t, o.v.to_string()));
        if newer {
            entries.insert(k.clone(), e.clone());
            news = true;
        }
    }
    news
}

#[derive(Default, Debug, PartialEq)]
struct Changes {
    added: Vec<String>,
    removed: Vec<String>,
    /// Novels whose start chapter changed: their row has to be read again.
    moved: Vec<String>,
    interval: bool,
    /// Something is different now.
    any: bool,
}

/// Brings this computer in line with the entries. A value this version can't
/// use is left alone.
fn apply(d: &mut Persisted, entries: &Entries) -> Changes {
    let before = values(d);
    let mut c = Changes::default();
    let get = |k: &str| entries.get(k).map(|e| &e.v);

    let s = &mut d.settings;
    if let Some(v) = get("s/interval") {
        if let (Some(n @ 1..=100_000), Some(unit @ ("seconds" | "minutes" | "hours"))) = (v["value"].as_u64(), v["unit"].as_str()) {
            c.interval = s.interval_value != n || s.interval_unit != unit;
            (s.interval_value, s.interval_unit) = (n, unit.into());
        }
    }
    if let Some(n @ (2 | 5 | 10)) = get("s/readUpTo").and_then(Value::as_u64) {
        s.read_up_to = n as u32;
    }
    if let Some(v) = get("s/keyGoal").filter(|v| v.is_null() || v.is_u64()) {
        s.key_goal = v.as_u64();
    }
    if let Some(n @ 1..=600) = get("s/dwellSeconds").and_then(Value::as_u64) {
        s.dwell_seconds = n;
    }
    for (key, to) in [
        ("s/fillGaps", &mut s.fill_gaps),
        ("s/shuffle", &mut s.shuffle),
        ("s/resetCheck", &mut s.reset_check),
        ("s/scanSelected", &mut s.scan_selected),
    ] {
        if let Some(on) = get(key).and_then(Value::as_bool) {
            *to = on;
        }
    }

    d.stories.retain(|s| {
        let keep = get(&novel_key(&s.slug, "in")) != Some(&json!(false));
        if !keep {
            c.removed.push(s.slug.clone());
        }
        keep
    });
    let have: BTreeSet<String> = d.stories.iter().map(|s| s.slug.clone()).collect();
    for (key, e) in entries {
        let Some((slug, "in")) = novel_of(key) else { continue };
        // The slug becomes part of addresses and file names.
        let valid = crate::parse_link(slug).is_some_and(|(s, c)| s == slug && c.is_none());
        if e.v == true && valid && !have.contains(slug) && d.stories.len() < MAX_NOVELS {
            c.added.push(slug.into());
            d.stories.push(Story { slug: slug.into(), enabled: true, chapter_status: "unknown".into(), ..Default::default() });
        }
    }
    for s in d.stories.iter_mut() {
        let slug = s.slug.clone();
        let get = |f: &str| get(&novel_key(&slug, f));
        if let (true, Some(t)) = (s.title.is_empty(), get("title").and_then(Value::as_str)) {
            s.title = t.chars().take(200).collect();
        }
        for (f, to) in [("enabled", &mut s.enabled), ("favorite", &mut s.favorite), ("scanPick", &mut s.scan_pick)] {
            if let Some(on) = get(f).and_then(Value::as_bool) {
                *to = on;
            }
        }
        if let Some(v) = get("fillGaps").filter(|v| v.is_null() || v.is_boolean()) {
            if s.fill_gaps != v.as_bool() {
                s.fill_gaps = v.as_bool();
                // As when it's switched on here.
                if s.fill_gaps == Some(true) {
                    s.gap_paused = None;
                }
            }
        }
        let now = story_values(s).into_iter().find(|(f, _)| *f == "start").map(|(_, v)| v);
        if let Some(v) = get("start").filter(|v| Some(*v) != now.as_ref()) {
            let chapter = v["chapter"].as_str().and_then(|c| crate::parse_link(&format!("/novel/{slug}/{c}"))).and_then(|(_, c)| c);
            if let Some(chapter) = chapter {
                crate::pin_start(s, &slug, &chapter, None);
                s.parked = v["read"] == true;
                c.moved.push(slug.clone());
            } else if v.is_null() {
                crate::unpin_start(s);
                c.moved.push(slug.clone());
            }
        }
    }
    // Novels the order doesn't list were added since: they go at the end.
    let place: BTreeMap<&str, usize> = slugs(get("order")).into_iter().enumerate().map(|(i, s)| (s, i)).collect();
    d.stories.sort_by_key(|s| {
        let added = entries.get(&novel_key(&s.slug, "in")).map_or(0, |e| e.t);
        (place.get(s.slug.as_str()).copied().unwrap_or(usize::MAX), added, s.slug.clone())
    });
    c.any = values(d) != before;
    c
}

impl Local {
    /// One look at both sides: what changed here, then what came from the
    /// other computers.
    fn pass(&mut self, d: &mut Persisted, others: &[Entries], now: i64) -> Changes {
        // Another state.json than the one last seen (lost, or an old copy put
        // back): what's missing in it wasn't removed by the user.
        if d.status.sync_device.as_deref() != Some(self.device.as_str()) {
            self.mine.clear();
            d.status.sync_device = Some(self.device.clone());
        }
        let old = self.entries.clone();
        let known = !self.mine.is_empty();
        if known {
            note_changes(&mut self.entries, &self.mine, &values(d), now);
        }
        for o in others {
            merge(&mut self.entries, o);
        }
        // Just connected: both lists are put together, and nothing is removed.
        if !known {
            note_changes(&mut self.entries, &self.mine, &values(d), now);
        }
        for s in &d.stories {
            let key = novel_key(&s.slug, "title");
            if !s.title.is_empty() && !self.entries.contains_key(&key) {
                self.entries.insert(key, Entry { v: json!(s.title), t: 0 });
            }
        }
        let c = apply(d, &self.entries);
        self.mine = values(d);
        self.dirty |= self.entries != old;
        c
    }
}

impl Local {
    /// The first half of `pass`, for when nothing may come in yet. Just
    /// connected, or with another state.json, it takes a whole pass.
    fn note(&mut self, d: &Persisted, now: i64) {
        if self.mine.is_empty() || d.status.sync_device.as_deref() != Some(self.device.as_str()) {
            return;
        }
        let (old, cur) = (self.entries.clone(), values(d));
        note_changes(&mut self.entries, &self.mine, &cur, now);
        self.mine = cur;
        self.dirty |= self.entries != old;
    }
}

// ----------------------------------------------------------- on this side --

static LOCAL: Mutex<Option<Local>> = Mutex::new(None);
/// One sync at a time.
static SYNCING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static ON: AtomicBool = AtomicBool::new(false);
static TOUCHED: Notify = Notify::const_new();
static ASKED: Notify = Notify::const_new();

/// What Settings shows.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// This build has a Dropbox app key.
    available: bool,
    connected: bool,
    connecting: bool,
    last_ms: Option<i64>,
    others: Vec<String>,
    /// What went wrong at the last try.
    problem: Option<String>,
}

static VIEW: Mutex<View> = Mutex::new(View {
    available: false,
    connected: false,
    connecting: false,
    last_ms: None,
    others: Vec::new(),
    problem: None,
});

pub fn view() -> View {
    VIEW.lock().unwrap().clone()
}

fn show(f: impl FnOnce(&mut View)) {
    f(&mut VIEW.lock().unwrap());
    crate::ui::changed();
}

/// The state was saved: something that syncs may have changed.
pub fn touched() {
    if ON.load(Ordering::Relaxed) {
        TOUCHED.notify_one();
    }
}

/// The user opened the app: a good moment to look for news.
pub fn opened() {
    if ON.load(Ordering::Relaxed) && view().last_ms.is_none_or(|t| now_ms() - t > 30_000) {
        ASKED.notify_one();
    }
}

fn this_computer() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows PC",
        "macos" => "Mac",
        _ => "Linux computer",
    }
}

fn path(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().path.with_file_name("sync.json")
}

fn read(path: &PathBuf) -> Local {
    let read = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<Local>(&s).ok());
    // Without it this counts as a new computer: it reads the others' files,
    // its own old one too, before it writes.
    read.filter(|l| file_id(&file_name(&l.device)).is_some())
        .unwrap_or_else(|| Local { device: dropbox::random_hex(), ..Default::default() })
}

/// Works on the saved sync state and saves it again.
fn with<R>(app: &AppHandle, f: impl FnOnce(&mut Local) -> R) -> R {
    let mut slot = LOCAL.lock().unwrap_or_else(|e| e.into_inner());
    let l = slot.get_or_insert_with(|| read(&path(app)));
    let before = serde_json::to_string(l).unwrap_or_default();
    let r = f(l);
    let after = serde_json::to_string(l).unwrap_or_default();
    if after != before {
        let p = path(app);
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, after).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
    r
}

fn file_name(device: &str) -> String {
    format!("device-{device}.json")
}

/// The computer a file belongs to. Anything else in the folder, like a copy
/// someone made, isn't read.
fn file_id(name: &str) -> Option<&str> {
    let id = name.strip_prefix("device-")?.strip_suffix(".json")?;
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

/// Looks at both sides and does what follows from it. The caller holds the
/// reader lock, so no run or scan is halfway through a novel.
fn look(app: &AppHandle, news: Vec<(String, Seen, Entries)>) {
    let from = news.iter().map(|(_, s, _)| s.name.clone()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" and ");
    let c = with(app, |l| {
        let st = app.state::<AppState>();
        let mut d = st.data.lock().unwrap();
        let mut entries = Vec::new();
        for (id, seen, e) in news {
            l.others.insert(id, seen);
            entries.push(e);
        }
        let marked = d.status.sync_device.as_deref() == Some(l.device.as_str());
        let mut c = l.pass(&mut d, &entries, now_ms());
        c.any |= !marked;
        c
    });
    if !c.any {
        return;
    }
    // Saves it and shows it.
    state::update(app, |_| ());
    for slug in &c.removed {
        crate::chapters::remove(app, slug);
    }
    if !from.is_empty() {
        let count = |n: usize, what: &str| (n > 0).then(|| format!("{n} novel{} {what}", if n == 1 { "" } else { "s" }));
        let what: Vec<String> = [count(c.added.len(), "added"), count(c.removed.len(), "removed")].into_iter().flatten().collect();
        let what = if what.is_empty() { "settings updated".into() } else { what.join(", ") };
        state::log(app, "info", format!("Synced from your {from}: {what}"));
    }
    let st = app.state::<AppState>();
    // Like after adding a novel here: only those rows are read again.
    let fresh: Vec<String> = c.added.into_iter().chain(c.moved).collect();
    let signed_in = st.data.lock().unwrap().status.logged_in == Some(true);
    if !fresh.is_empty() && signed_in {
        st.queue_scan(Some(fresh));
    } else if c.interval {
        st.wake.notify_one();
    }
}

/// Only writes down what changed here, while a run or scan goes on. Nothing on
/// this computer changes by it.
fn note(app: &AppHandle) {
    with(app, |l| {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        l.note(&d, now_ms());
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Done {
    Both,
    /// Sent, but a run or scan goes on: what others changed comes in after.
    Sent,
}

/// Reads the other computers' files that changed, merges, and writes this
/// computer's own if it has news. With `all`, it reads and writes every file,
/// changed or not: the user clicked, and wants it done.
async fn sync(app: &AppHandle, all: bool) -> Result<Done, Fail> {
    let (me, seen) = with(app, |l| (l.device.clone(), l.others.clone()));
    let files = dropbox::run(|c| c.list()).await?;
    let mut news = Vec::new();
    for f in &files {
        let Some(id) = file_id(&f.name).filter(|id| *id != me) else { continue };
        if !all && seen.get(id).is_some_and(|s| s.rev == f.rev) {
            continue;
        }
        let name = f.name.clone();
        // Gone again, or not whole: the next look will tell.
        let Some(text) = dropbox::run(move |c| c.download(&name)).await? else { continue };
        let Ok(file) = serde_json::from_slice::<File>(&text) else { continue };
        if file.format != FORMAT {
            return Err(Fail::Other(format!("Your {} has a newer version of the app. Update this one to sync", file.name)));
        }
        let name: String = file.name.chars().take(40).collect();
        news.push((id.to_string(), Seen { rev: f.rev.clone(), name }, file.entries));
    }
    let done = {
        // A run can take an hour. Waiting for it here would hold up a click.
        let free = tokio::time::timeout(BRIEFLY, crate::automation::WORKER_LOCK.lock()).await;
        // Disconnected meanwhile.
        if !ON.load(Ordering::SeqCst) {
            return Ok(Done::Both);
        }
        if free.is_ok() {
            look(app, news);
            Done::Both
        } else {
            note(app);
            Done::Sent
        }
    };
    let gone = !files.iter().any(|f| file_id(&f.name) == Some(me.as_str()));
    let entries = with(app, |l| (all || l.dirty || gone).then(|| l.entries.clone()));
    if let Some(entries) = entries {
        let file = File { format: FORMAT, name: this_computer().into(), app_version: app.package_info().version.to_string(), entries };
        let text = serde_json::to_vec(&file).unwrap_or_default();
        dropbox::run(move |c| c.upload(&file_name(&me), &text)).await?;
        with(app, |l| l.dirty = l.entries != file.entries);
    }
    if done == Done::Sent {
        return Ok(done);
    }
    let now = now_ms();
    let others = with(app, |l| {
        l.last_ms = Some(now);
        names(l)
    });
    show(|v| (v.last_ms, v.others) = (Some(now), others));
    Ok(done)
}

fn names(l: &Local) -> Vec<String> {
    l.others.values().map(|s| s.name.clone()).collect::<BTreeSet<_>>().into_iter().collect()
}

/// A sync, with what Settings says about it.
async fn sync_shown(app: &AppHandle, all: bool) -> Result<Done, String> {
    let _one = SYNCING.lock().await;
    if !ON.load(Ordering::SeqCst) {
        return Err("Dropbox isn't connected".into());
    }
    let r = sync(app, all).await;
    let lost = matches!(r, Err(Fail::SignedOut));
    let r = r.map_err(|e| e.to_string());
    if lost {
        turn_off(app);
        state::log(app, "warn", "Dropbox isn't connected anymore. Connect it again in Settings to keep syncing");
    }
    show(|v| {
        // Nothing to say about a sync that was switched off halfway.
        v.problem = r.clone().err().filter(|_| lost || v.connected);
    });
    r
}

fn turn_off(app: &AppHandle) {
    ON.store(false, Ordering::SeqCst);
    with(app, |l| l.connected = false);
    show(|v| v.connected = false);
}

pub async fn run_loop(app: AppHandle) {
    let (connected, last_ms, others) = with(&app, |l| (l.connected, l.last_ms, names(l)));
    ON.store(connected, Ordering::SeqCst);
    show(|v| *v = View { available: dropbox::available(), connected, last_ms, others, ..Default::default() });
    // The window and the update check go first.
    tokio::time::sleep(Duration::from_secs(if cfg!(debug_assertions) { 1 } else { 12 })).await;
    let mut next = tokio::time::Instant::now();
    loop {
        if !ON.load(Ordering::SeqCst) {
            // Connecting asks for the first sync itself.
            ASKED.notified().await;
            next = tokio::time::Instant::now();
            continue;
        }
        let mut full = tokio::time::Instant::now() >= next;
        if !full {
            tokio::select! {
                _ = tokio::time::sleep_until(next) => full = true,
                _ = ASKED.notified() => full = true,
                _ = TOUCHED.notified() => tokio::time::sleep(SETTLE).await,
            }
        }
        // While a run or scan goes on nothing is touched; it all goes after.
        let guard = crate::automation::WORKER_LOCK.lock().await;
        if !full && ON.load(Ordering::SeqCst) {
            // Changes are dated now, also without a connection to send them.
            look(&app, Vec::new());
        }
        drop(guard);
        // After a failed try, changes wait for the next regular one.
        if full || (with(&app, |l| l.dirty) && view().problem.is_none()) {
            let r = sync_shown(&app, false).await;
            // A run began meanwhile: again as soon as it's over.
            next = tokio::time::Instant::now() + if r == Ok(Done::Sent) { Duration::ZERO } else { POLL };
        }
    }
}

// --------------------------------------------------------------- commands --

/// Connects Dropbox: the user approves it in their browser.
pub async fn connect(app: AppHandle) -> Result<String, String> {
    if !dropbox::available() {
        return Err("Dropbox sync isn't set up in this version yet".into());
    }
    let turn = dropbox::new_turn();
    show(|v| (v.connecting, v.problem) = (true, None));
    let r = dropbox::sign_in(turn).await;
    // A newer click on Connect took over.
    if !dropbox::is_turn(turn) {
        return Ok(String::new());
    }
    show(|v| v.connecting = false);
    r?;
    with(&app, |l| {
        l.connected = true;
        // It may be another Dropbox than before.
        l.others.clear();
        l.dirty = true;
    });
    show(|v| (v.connected, v.last_ms, v.others) = (true, None, Vec::new()));
    ON.store(true, Ordering::SeqCst);
    ASKED.notify_one();
    state::log(&app, "info", "Dropbox connected: your novels and reading settings now sync");
    Ok("Dropbox connected".into())
}

/// Stops syncing on this computer. The list and settings stay as they are,
/// here and in Dropbox.
pub async fn disconnect(app: AppHandle) {
    dropbox::new_turn();
    turn_off(&app);
    show(|v| (v.connecting, v.problem) = (false, None));
    dropbox::sign_out().await;
    state::log(&app, "info", "Dropbox disconnected: this computer no longer syncs");
}

/// A click on Sync now: sends and fetches everything, whatever was synced
/// before and also during a run. Answers what's left to say, if anything.
pub async fn sync_now(app: AppHandle) -> Result<String, String> {
    let (done, _) = tokio::join!(sync_shown(&app, true), tokio::time::sleep(SEEN));
    if done? == Done::Sent {
        ASKED.notify_one();
        return Ok("Sent to Dropbox. Changes from your other computers come in when this run or refresh ends".into());
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A computer: its state, its sync file and its clock.
    struct Pc {
        d: Persisted,
        l: Local,
    }

    fn pc(id: &str, novels: &[&str]) -> Pc {
        let stories = novels.iter().map(|s| Story { slug: s.to_string(), enabled: true, ..Default::default() }).collect();
        Pc { d: Persisted { stories, ..Default::default() }, l: Local { device: id.into(), ..Default::default() } }
    }

    impl Pc {
        /// Changes made while offline.
        fn look(&mut self, now: i64) {
            self.l.pass(&mut self.d, &[], now);
        }
        fn sync(&mut self, others: &[&Pc], now: i64) -> Changes {
            let files: Vec<Entries> = others.iter().map(|o| o.l.entries.clone()).collect();
            self.l.pass(&mut self.d, &files, now)
        }
        fn novels(&self) -> Vec<&str> {
            self.d.stories.iter().map(|s| s.slug.as_str()).collect()
        }
        fn story(&mut self, slug: &str) -> &mut Story {
            self.d.stories.iter_mut().find(|s| s.slug == slug).unwrap()
        }
        fn add(&mut self, slug: &str) {
            self.d.stories.push(Story { slug: slug.into(), enabled: true, ..Default::default() });
        }
        fn remove(&mut self, slug: &str) {
            self.d.stories.retain(|s| s.slug != slug);
        }
    }

    /// Two computers that both know everything.
    fn pair(novels: &[&str]) -> (Pc, Pc) {
        let (mut a, mut b) = (pc("a", novels), pc("b", &[]));
        a.sync(&[], 1000);
        b.sync(&[&a], 1001);
        a.sync(&[&b], 1002);
        settled(&mut a, &mut b, 1003);
        (a, b)
    }

    /// Both say the same, and stay that way without sending more back and forth.
    fn settled(a: &mut Pc, b: &mut Pc, now: i64) {
        (a.l.dirty, b.l.dirty) = (false, false);
        assert_eq!(values(&a.d), values(&b.d));
        assert!(!a.sync(&[b], now).any && !b.sync(&[a], now).any);
        assert!(!a.l.dirty && !b.l.dirty, "still sending");
    }

    #[test]
    fn a_new_computer_gets_everything_whichever_connects_first() {
        for new_first in [false, true] {
            let (mut old, mut new) = (pc("a", &["x", "y", "z"]), pc("b", &[]));
            old.d.settings.interval_value = 3;
            old.d.settings.interval_unit = "hours".into();
            old.d.settings.shuffle = true;
            old.story("y").favorite = true;
            old.story("z").enabled = false;
            old.story("x").title = "The X".into();
            crate::pin_start(old.story("x"), "x", "x-chapter-21", None);
            if new_first {
                new.sync(&[], 5000);
                old.sync(&[&new], 6000);
            } else {
                old.sync(&[], 5000);
            }
            let c = new.sync(&[&old], 7000);
            assert_eq!(c.added, ["x", "y", "z"]);
            assert!(c.interval);
            assert_eq!(new.novels(), ["x", "y", "z"]);
            assert_eq!((new.d.settings.interval_value, new.d.settings.interval_unit.as_str(), new.d.settings.shuffle), (3, "hours", true));
            assert!(new.story("y").favorite && !new.story("z").enabled && new.story("x").pinned_start);
            assert!(new.story("x").chapter_url.as_ref().unwrap().ends_with("/novel/x/x-chapter-21"));
            assert_eq!(new.story("x").title, "The X");
            old.sync(&[&new], 8000);
            settled(&mut old, &mut new, 9000);
        }
    }

    #[test]
    fn connecting_puts_two_lists_together() {
        let (mut a, mut b) = (pc("a", &["x", "y"]), pc("b", &["q", "y", "p"]));
        a.d.settings.read_up_to = 5;
        a.story("y").favorite = true;
        b.d.settings.read_up_to = 2;
        b.d.settings.key_goal = Some(500);
        a.sync(&[], 1000);
        let c = b.sync(&[&a], 2000);
        assert!(c.removed.is_empty());
        assert_eq!(b.novels(), ["x", "y", "q", "p"]);
        // The first computer's choice stays; what only the other chose, too.
        assert_eq!((b.d.settings.read_up_to, b.d.settings.key_goal), (5, Some(500)));
        assert!(b.story("y").favorite);
        a.sync(&[&b], 3000);
        assert_eq!(a.novels(), ["x", "y", "q", "p"]);
        settled(&mut a, &mut b, 4000);
    }

    #[test]
    fn an_offline_computer_cant_undo_newer_changes() {
        let (mut a, mut b) = pair(&["x", "y", "z"]);
        // b goes offline and changes something, then a changes more.
        b.d.settings.shuffle = true;
        b.d.settings.read_up_to = 2;
        b.look(2000);
        a.d.settings.read_up_to = 5;
        a.remove("y");
        a.add("new");
        a.look(3000);
        let old = Pc { d: a.d.clone(), l: b.l.clone() };
        b.sync(&[&a], 4000);
        assert_eq!((b.d.settings.shuffle, b.d.settings.read_up_to), (true, 5));
        assert_eq!(b.novels(), ["x", "z", "new"]);
        a.sync(&[&b], 5000);
        settled(&mut a, &mut b, 6000);
        // A file from long ago changes nothing.
        assert!(!a.sync(&[&old], 7000).any);
        assert_eq!(a.novels(), ["x", "z", "new"]);
    }

    #[test]
    fn adding_and_moving_at_once_keeps_both() {
        let (mut a, mut b) = pair(&["x", "y", "z"]);
        a.d.stories.swap(0, 2);
        a.look(2000);
        b.add("later");
        b.add("even-later");
        b.look(3000);
        a.sync(&[&b], 4000);
        b.sync(&[&a], 4000);
        assert_eq!(a.novels(), ["z", "y", "x", "later", "even-later"]);
        settled(&mut a, &mut b, 5000);
        // One put in another's place stays there.
        a.d.stories[1] = Story { slug: "swap".into(), enabled: true, ..Default::default() };
        a.look(6000);
        b.sync(&[&a], 7000);
        assert_eq!(b.novels(), ["z", "swap", "x", "later", "even-later"]);
        a.sync(&[&b], 7500);
        settled(&mut a, &mut b, 8000);
    }

    #[test]
    fn a_novel_added_again_starts_over() {
        let (mut a, mut b) = pair(&["x", "y", "z"]);
        a.story("x").favorite = true;
        a.look(2000);
        a.remove("x");
        a.look(3000);
        b.sync(&[&a], 3500);
        assert_eq!(b.novels(), ["y", "z"]);
        b.add("x");
        b.look(4000);
        assert_eq!(b.novels(), ["y", "z", "x"], "at the end, not in its old place");
        a.sync(&[&b], 5000);
        assert_eq!(a.novels(), ["y", "z", "x"]);
        assert!(!a.story("x").favorite);
        b.sync(&[&a], 5500);
        settled(&mut a, &mut b, 6000);
    }

    #[test]
    fn a_clock_thats_ahead_doesnt_win_forever() {
        let (mut a, mut b) = pair(&["x"]);
        a.d.settings.read_up_to = 2;
        a.look(9_000_000);
        b.sync(&[&a], 2000);
        b.d.settings.read_up_to = 5;
        b.look(3000);
        a.sync(&[&b], 9_000_001);
        assert_eq!(a.d.settings.read_up_to, 5);
    }

    #[test]
    fn a_lost_state_file_comes_back_and_removes_nothing() {
        let (mut a, mut b) = pair(&["x", "y"]);
        b.d.settings.shuffle = true;
        b.look(2000);
        // Started over empty, as AppState::load does without a backup.
        b.d = Persisted::default();
        let c = b.sync(&[&a], 3000);
        assert_eq!((c.added.len(), b.novels(), b.d.settings.shuffle), (2, vec!["x", "y"], true));
        a.sync(&[&b], 4000);
        assert_eq!(a.novels(), ["x", "y"]);
        // Both files gone: a computer like any new one.
        let mut b = pc("c", &[]);
        b.sync(&[&a], 5000);
        assert_eq!(b.novels(), ["x", "y"]);
    }

    #[test]
    fn versions_can_differ() {
        let (mut a, mut b) = pair(&["x"]);
        // A newer app on a has a setting b doesn't know, and a value b can't use.
        a.l.entries.insert("s/future".into(), Entry { v: json!([1, 2]), t: 2000 });
        a.l.entries.insert("n/x/future".into(), Entry { v: json!("v"), t: 2000 });
        a.l.entries.insert("s/readUpTo".into(), Entry { v: json!(20), t: 2000 });
        b.sync(&[&a], 3000);
        assert_eq!(b.d.settings.read_up_to, 10, "keeps its own");
        assert_eq!(b.l.entries["s/future"], a.l.entries["s/future"], "and passes them on");
        assert_eq!(b.l.entries["n/x/future"].v, "v");
        b.look(4000);
        assert_eq!(b.l.entries["s/readUpTo"].v, 20, "without taking its own for a change");
        // b's update brings a setting it has no memory of: a's choice counts.
        a.d.settings.shuffle = true;
        a.look(5000);
        b.l.mine.remove("s/shuffle");
        b.sync(&[&a], 6000);
        assert!(b.d.settings.shuffle);
    }

    #[test]
    fn the_start_chapter_follows_only_when_chosen() {
        let (mut a, mut b) = pair(&["x"]);
        // Where the site is stays each computer's own business.
        a.story("x").chapter_url = Some("https://www.wuxiaworld.com/novel/x/x-chapter-9".into());
        a.look(2000);
        assert!(!b.sync(&[&a], 2500).any);
        crate::pin_start(a.story("x"), "x", "x-chapter-498.1", None);
        a.story("x").parked = true;
        a.look(3000);
        assert_eq!(b.sync(&[&a], 3500).moved, ["x"]);
        assert!(b.story("x").pinned_start && b.story("x").parked);
        assert!(b.story("x").chapter_url.as_ref().unwrap().ends_with("/x-chapter-498.1"));
        crate::unpin_start(b.story("x"));
        b.look(4000);
        assert_eq!(a.sync(&[&b], 4500).moved, ["x"]);
        assert!(!a.story("x").pinned_start);
    }

    #[test]
    fn odd_values_do_no_harm() {
        let (_, mut b) = pair(&["x"]);
        let bad = |k: &str, v: Value| (k.to_string(), Entry { v, t: i64::MAX });
        let file: Entries = [
            bad("n/../in", json!(true)),
            bad("n/a b/in", json!(true)),
            bad("n/UP/in", json!(true)),
            bad("n//in", json!(true)),
            bad("n/x/enabled", json!("yes")),
            bad("n/x/start", json!({ "chapter": "../../login" })),
            bad("s/interval", json!({ "value": 0, "unit": "years" })),
            bad("s/dwellSeconds", json!(-1)),
            bad("s/keyGoal", json!("lots")),
            bad("order", json!({ "x": 1 })),
        ]
        .into();
        b.l.pass(&mut b.d, &[file], 2000);
        assert_eq!(b.novels(), ["x"]);
        assert!(b.story("x").enabled && !b.story("x").pinned_start);
        assert_eq!((b.d.settings.interval_value, b.d.settings.dwell_seconds, b.d.settings.key_goal), (15, 6, None));
        b.d.settings.dwell_seconds = 9;
        b.look(3000); // no overflow
    }

    #[test]
    fn what_belongs_to_one_computer_stays_there() {
        let mut d = Persisted::default();
        let before = values(&d);
        d.settings.app_mode = "window".into();
        d.settings.launch_at_login = true;
        d.settings.start_minimized = true;
        d.settings.notifications = false;
        d.settings.manual_updates = true;
        d.settings.paused = true;
        d.settings.show_reader = true;
        d.settings.direct_mode = false;
        d.settings.refresh_on_start = false;
        d.status.user_name = Some("someone".into());
        d.status.keys = Some(5);
        assert_eq!(values(&d), before);
    }

    #[test]
    fn a_sync_never_starts_a_run() {
        let src = include_str!("sync.rs").split("mod tests").next().unwrap();
        for bad in ["request_run", "force_run", "run_now", "request_scan", "spend::"] {
            assert!(!src.contains(bad), "{bad}");
        }
    }

    #[test]
    fn only_the_computers_own_files_are_read() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(file_id(&file_name(id)), Some(id));
        assert_eq!(file_id(&format!("device-{id} (conflicted copy).json")), None);
        assert_eq!(file_id("notes.json"), None);
    }
}
