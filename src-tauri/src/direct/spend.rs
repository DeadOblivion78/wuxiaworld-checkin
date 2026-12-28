//! Unlocks chapters with keys: the only code in the app that spends any.
//!
//! It runs only for the user's click on "Unlock" in the chapter grid, with
//! the chapters they saw and agreed to. No timer, scan or reading run gets
//! here (see the test `only_the_unlock_button_spends_keys` in main.rs).
//!
//!   - The request always says "with a key". Karma can't be asked for.
//!   - Chapters go one at a time, in the order chosen, and each is looked up
//!     in a fresh chapter list first: one that's already open is skipped.
//!   - After each one, keys and karma are read again. More than one key per
//!     chapter gone, or any karma, halts automation.
//!   - A request that failed is never sent again: the chapter list says
//!     whether it went through. The first chapter that didn't open ends it.

use super::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The site's number for "unlock with a key" (UnlockMethodVoucher).
const WITH_KEY: u64 = 5;
/// Not faster than this, about as long as the grid's animation takes.
const PACE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 950 });

/// What the user agreed to: these chapters of this novel, in this order.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub slug: String,
    pub paths: Vec<String>,
}

/// Waiting for the scheduler, which starts everything the app does.
static NEXT: Mutex<Option<Job>> = Mutex::new(None);
/// The user clicked Stop.
static STOP: AtomicBool = AtomicBool::new(false);

/// The click on "Unlock". Says why when it can't start.
pub fn ask(app: &AppHandle, job: Job) -> Result<(), String> {
    let start = format!("/novel/{}/", job.slug);
    let all: HashSet<&String> = job.paths.iter().collect();
    if job.paths.is_empty() || all.len() != job.paths.len() || job.paths.iter().any(|p| !p.starts_with(&start)) {
        return Err("Those chapters can't be unlocked together. Close the grid and open it again.".into());
    }
    if bridge::SITE.as_str() != "https://www.wuxiaworld.com" && mock_api().is_none() {
        return Err("Unlocking with keys needs the real site".into());
    }
    {
        let st = app.state::<state::AppState>();
        let d = st.data.lock().unwrap();
        if d.status.logged_in != Some(true) {
            return Err("Sign in first".into());
        }
        if d.status.halted.is_some() {
            return Err("Automation is halted. Look at the message in the main window first.".into());
        }
        let mut next = NEXT.lock().unwrap();
        if d.status.running || next.is_some() {
            return Err("The app is busy with something else right now. Try again when it's done.".into());
        }
        STOP.store(false, Ordering::SeqCst);
        crate::ui::unlock_step(json!({ "do": "begin", "slug": job.slug, "paths": job.paths }));
        *next = Some(job);
    }
    app.state::<state::AppState>().wake.notify_one();
    Ok(())
}

/// The click on "Stop": the chapter being unlocked is finished, no other begun.
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

pub fn waiting() -> bool {
    NEXT.lock().unwrap().is_some()
}

pub fn take() -> Option<Job> {
    NEXT.lock().unwrap().take()
}

/// How it ended.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    Done,
    Stopped,
    /// This chapter, if it was one, didn't open.
    Failed(String),
    /// Something was taken that shouldn't have been.
    Halted(String),
}

/// What happens on the way, for the window, the saved state and Activity.
enum News<'a> {
    Keys(i64),
    Try(&'a ChapterRow, usize),
    /// Open now, with a key.
    Opened(&'a ChapterRow, i64),
    /// It already was.
    Had(&'a ChapterRow),
}

fn path(slug: &str, c: &ChapterRow) -> String {
    format!("/novel/{slug}/{}", c.slug)
}

impl Api {
    /// Unlocks one chapter with one key. The answer is whether the site says
    /// it's unlocked now.
    fn unlock_with_key(&self, id: u64) -> Result<bool, String> {
        let r = self.send("Unlocks/UnlockItem", &unlock_request(id))?;
        Ok(r.msg(1).is_some_and(|u| u.uint(2) == id))
    }
}

fn unlock_request(id: u64) -> Vec<u8> {
    let mut item = Vec::new();
    enc_varint(&mut item, 2, id);
    let mut req = Vec::new();
    enc_varint(&mut req, 1, WITH_KEY);
    enc_bytes(&mut req, 2, &item);
    req
}

fn less_karma(before: &[(u64, i64)], now: &[(u64, i64)]) -> bool {
    before.iter().any(|(g, v)| now.iter().find(|n| n.0 == *g).map_or(0, |n| n.1) < *v)
}

/// The keys left, and whether more is gone than `spent` keys.
fn balance(api: &Api, keys0: i64, karma0: &[(u64, i64)], spent: i64) -> Result<(i64, bool), String> {
    let mut keys = api.keys()?;
    if keys > keys0 - spent {
        // The count can be a moment behind the unlock.
        std::thread::sleep(Duration::from_millis(400));
        keys = api.keys()?;
    }
    Ok((keys, keys < keys0 - spent || less_karma(karma0, &api.karma()?)))
}

/// Unlocks them. Returns how many keys it used, and how it ended.
fn unlock_all(api: &Api, job: &Job, stopped: impl Fn() -> bool, mut tell: impl FnMut(News)) -> (usize, End) {
    let mut spent = 0;
    let end = (|| -> Result<End, String> {
        let (id, _, _) = api.novel(&job.slug)?;
        let list = api.chapter_list(id)?;
        let rows: Vec<ChapterRow> = job
            .paths
            .iter()
            .map(|p| list.iter().find(|c| path(&job.slug, c) == *p).cloned())
            .collect::<Option<_>>()
            .ok_or("The site's chapter list has changed. Refresh this novel, then choose again. No key was spent")?;
        let (keys0, karma0) = (api.keys()?, api.karma()?);
        tell(News::Keys(keys0));
        let need = rows.iter().filter(|c| !c.safe()).count() as i64;
        if keys0 < need {
            return Ok(End::Failed(format!("That takes {need} keys and you have {keys0}. No key was spent")));
        }
        for (i, c) in rows.iter().enumerate() {
            if stopped() {
                return Ok(End::Stopped);
            }
            if c.safe() {
                tell(News::Had(c));
                continue;
            }
            let began = std::time::Instant::now();
            tell(News::Try(c, i));
            let answer = api.unlock_with_key(c.id);
            let open = match &answer {
                Ok(true) => true,
                // Not clear: it may have gone through all the same.
                _ => {
                    std::thread::sleep(Duration::from_millis(if cfg!(test) { 0 } else { 1500 }));
                    api.chapter_list(id)?.iter().any(|x| x.id == c.id && x.safe())
                }
            };
            spent += open as usize;
            if open {
                // Said before the count is read: it's the user's now, whatever
                // happens to the next request.
                tell(News::Opened(c, keys0 - spent as i64));
            }
            let (keys, bad) = balance(api, keys0, &karma0, spent as i64)?;
            tell(News::Keys(keys));
            if bad {
                return Ok(End::Halted(format!(
                    "Keys went from {keys0} to {keys} (or karma dropped) after unlocking {spent} with keys. Automation is halted so you can check."
                )));
            }
            if !open {
                let why = answer.err().map(|e| format!(" ({e})")).unwrap_or_default();
                return Ok(End::Failed(format!("{} didn't open{why}", c.name)));
            }
            std::thread::sleep(PACE.saturating_sub(began.elapsed()));
        }
        Ok(End::Done)
    })();
    (spent, end.unwrap_or_else(End::Failed))
}

/// Does the job the user clicked for. The scheduler calls it, so nothing else
/// is going on.
pub async fn run(app: &AppHandle, job: Job) {
    let _lines = state::LogRun::start("Unlock with keys");
    state::update(app, |d| {
        d.status.running = true;
        d.status.phase = Some("Unlocking with keys".into());
    });
    let (app2, job2) = (app.clone(), job.clone());
    let res = tauri::async_runtime::spawn(async move { work(&app2, job2).await }).await;
    let (spent, end) = res.unwrap_or_else(|_| (0, End::Failed("It stopped because of an internal error".into())));
    crate::chapters::resummarize(app, &job.slug);
    let (title, keys) = {
        let st = app.state::<state::AppState>();
        let d = st.data.lock().unwrap();
        (d.stories.iter().find(|s| s.slug == job.slug).map_or(job.slug.clone(), |s| s.title_or_slug()), d.status.keys)
    };
    let left = keys.map(|k| format!(", {k} left")).unwrap_or_default();
    let sum = format!("Unlocked {} of {title} with {}{left}", plural(spent, "chapter"), plural(spent, "key"));
    let (level, line) = match &end {
        End::Done => ("info", sum),
        End::Stopped => ("info", format!("Stopped. {sum}")),
        End::Failed(why) if spent == 0 => ("warn", why.clone()),
        End::Failed(why) => ("warn", format!("{why}. {sum}")),
        End::Halted(why) => ("error", why.clone()),
    };
    state::log_end(app, level, line);
    state::update(app, |d| {
        d.status.running = false;
        d.status.phase = None;
        if let End::Halted(m) = &end {
            d.status.halted = Some(m.clone());
        }
    });
    let why = match &end {
        End::Failed(w) | End::Halted(w) => Some(w.clone()),
        _ => None,
    };
    crate::ui::unlock_step(json!({ "do": "end", "stopped": end == End::Stopped, "why": why }));
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

async fn work(app: &AppHandle, job: Job) -> (usize, End) {
    let _guard = crate::automation::WORKER_LOCK.lock().await;
    let token = match access_token(app).await {
        Ok(t) => t,
        Err(e) => return (0, End::Failed(format!("Couldn't sign in ({e}). No key was spent"))),
    };
    let app = app.clone();
    let done = tauri::async_runtime::spawn_blocking(move || {
        let n = job.paths.len();
        // A long one gets a line for every ten, or it would push everything
        // else out of Activity.
        let each = if n > 40 { 10 } else { 1 };
        let mut lines: Vec<String> = Vec::new();
        let write = |lines: &mut Vec<String>| {
            match &lines[..] {
                [] => return,
                [one] => state::log(&app, "info", format!("Unlocked {one} with 1 key")),
                [a, .., b] => state::log(&app, "info", format!("Unlocked {a} to {b} with {} keys", lines.len())),
            }
            lines.clear();
        };
        let res = unlock_all(&Api::new(token), &job, || STOP.load(Ordering::SeqCst), |news| match news {
            News::Keys(k) => {
                let k = k.max(0) as u64;
                state::update(&app, |d| d.status.keys = Some(k));
                crate::ui::unlock_step(json!({ "do": "keys", "keys": k }));
            }
            News::Try(c, i) => {
                crate::ui::unlock_step(json!({ "do": "try", "path": path(&job.slug, c) }));
                state::set_phase(&app, Some(&format!("Unlocking {} · {} of {n}", c.name, i + 1)));
            }
            News::Opened(c, keys) => {
                let p = path(&job.slug, c);
                crate::chapters::mark_owned(&app, &job.slug, &p);
                crate::ui::unlock_step(json!({ "do": "open", "path": p, "keys": keys.max(0) }));
                lines.push(c.name.clone());
                if lines.len() >= each {
                    write(&mut lines);
                }
            }
            News::Had(c) => {
                let p = path(&job.slug, c);
                crate::chapters::mark_owned(&app, &job.slug, &p);
                crate::ui::unlock_step(json!({ "do": "had", "path": p }));
            }
        });
        write(&mut lines);
        res
    })
    .await;
    let (spent, end) = done.unwrap_or_else(|e| (0, End::Failed(e.to_string())));
    if matches!(&end, End::Failed(e) if e.contains("not signed in")) {
        // The token was refused: take a fresh one next time.
        forget_login();
    }
    (spent, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_one_chapter_with_a_key() {
        // unlockMethod 5 (voucher), item { chapterId 300 }.
        assert_eq!(unlock_request(300), [0x08, 5, 0x12, 3, 0x10, 0xac, 0x02]);
    }

    #[test]
    fn notices_missing_karma() {
        assert!(!less_karma(&[(1, 500), (2, 0)], &[(1, 500)]));
        assert!(!less_karma(&[(1, 500)], &[(1, 510), (2, 3)]));
        assert!(less_karma(&[(1, 500)], &[(1, 470)]));
        assert!(less_karma(&[(1, 500)], &[]));
    }
}
