//! One run: check in, read chapters for the daily missions, redeem rewards.
//!
//! HARD RULE: this never spends keys or karma. (Only the Unlock button in the
//! chapter grid spends keys, in direct/spend.rs.) Layers that enforce it:
//!   1. page.js refuses every purchase/unlock request and swallows clicks on
//!      "Unlock with", "Buy and read", auto-unlock and similar controls.
//!   2. A locked chapter is only ever opened with unlocks allowed when the
//!      novel's own free-chapter timer says a free chapter is ready, the
//!      chapter page shows no running countdown, and auto-unlock is off.
//!   3. The key balance is read before and after every such free unlock. If it
//!      ever drops, automation halts until the user looks at it.

use crate::bridge::{js_str, open_site_window, rewards_url, Site, SITE};
use crate::chapters;
use crate::state::{self, now_ms, Mission, Story};
use serde::Deserialize;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const SECS: fn(u64) -> Duration = Duration::from_secs;

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct LoginState {
    logged_in: bool,
    user_name: Option<String>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Award {
    keys: u64,
    at: Option<i64>,
    reason: String,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Rewards {
    logged_in: bool,
    user_name: Option<String>,
    has_rewards: bool,
    keys: Option<u64>,
    streak: Option<String>,
    streak_tier: Option<String>,
    streak_badge: Option<String>,
    streak_rewards: Vec<state::StreakReward>,
    reset_in_ms: Option<i64>,
    missions: Vec<Mission>,
    awards: Vec<Award>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Redeem {
    clicked: bool,
    target: Option<u32>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Free {
    found: bool,
    status: String,
    per_period: Option<u32>,
    period_hours: Option<u32>,
    countdown_ms: Option<i64>,
    ready: bool,
    available: Option<u32>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Novel {
    title: String,
    continue_url: Option<String>,
    continue_label: Option<String>,
    free: Free,
    logged_in: bool,
    cover_url: Option<String>,
    total_chapters: Option<u32>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
struct Chapter {
    url: String,
    path: String,
    title: String,
    locked: bool,
    next: Option<String>,
    countdown_ms: Option<i64>,
    auto_unlock: bool,
    free_button: bool,
    blocked_unlock_attempts: u32,
    blocked: Vec<String>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default)]
struct Nav {
    clicked: bool,
    from: String,
    href: Option<String>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default)]
struct Bookmarks {
    items: Vec<BookmarkItem>,
}
#[derive(Deserialize, Debug, Default, Clone)]
#[serde(default)]
pub struct BookmarkItem {
    pub slug: String,
    pub title: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Check in, read for missions, redeem.
    Full,
    /// Only refresh rewards and each story's next chapter / free timer.
    Scan,
    /// The lightest check, on the "Check every" timer: only the daily
    /// rewards page (check-in, mission progress, redeem what's complete).
    Light,
}

/// What a free unlock attempt came to.
enum Freed {
    /// Now owned; the chapter page as it reads after the unlock.
    Unlocked(Chapter),
    /// No free chapter is ready (or the page shows a running countdown).
    NotReady,
    /// It was tried and the chapter is still locked.
    Failed,
}

/// A seed for the shuffle that differs on every run.
pub(crate) fn random_seed() -> u64 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    t ^ ((std::process::id() as u64) << 32) ^ 0x9E37_79B9_7F4A_7C15
}

/// Fisher-Yates shuffle with a small xorshift generator; no extra crate.
pub(crate) fn shuffle<T>(v: &mut [T], seed: u64) {
    let mut x = seed | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

/// Shuffle for a run: partly used novels, then the favorites, stay first in
/// list order (`stories` starts with them), and only the rest is mixed.
/// Returns the note for Activity, or None with nothing to mix.
pub(crate) fn shuffle_stories(stories: &mut [Story]) -> Option<String> {
    let front = stories.iter().take_while(|s| s.partly_used() || s.favorite).count();
    let partly = stories.iter().any(|s| s.partly_used());
    let favorites = stories[..front].iter().any(|s| s.favorite && !s.partly_used());
    let rest = &mut stories[front..];
    if rest.len() < 2 {
        return None;
    }
    shuffle(rest, random_seed());
    let order: Vec<String> = stories.iter().map(|s| s.title_or_slug()).collect();
    let first = match (partly, favorites) {
        (true, true) => ", partly used novels and favorites first",
        (true, false) => ", partly used novels first",
        (false, true) => ", favorites first",
        (false, false) => "",
    };
    Some(format!("Shuffle on{first}: this run's order is {}", order.join(", ")))
}

/// Whether a story fills its gaps this run: the global switch is on, the
/// user hasn't switched it off for this novel, it isn't stopped on an
/// unconfirmed unlock, and the grid shows a gap (a locked chapter with an
/// owned one after it). A novel the user switched on explicitly fills from
/// its oldest locked chapter even without a gap behind it.
pub fn gap_mode(global: bool, story: &Story, map: Option<&chapters::ChapterMap>) -> bool {
    if !global || story.fill_gaps == Some(false) || story.gap_paused.is_some() {
        return false;
    }
    let Some(g) = map.map(chapters::gaps) else { return false };
    g.count > 0 || (story.fill_gaps == Some(true) && g.oldest.is_some())
}

pub enum Outcome {
    Done(String),
    /// Something passing went wrong before the run could start (the reader
    /// window couldn't open); the run is tried again in a few minutes.
    Retry(String),
    NeedsLogin,
    Halted(String),
}

struct Run<'a> {
    app: &'a AppHandle,
    site: Site,
    keys: Option<u64>,
    /// Free chapters opened this run.
    freed: u32,
    dwell: Duration,
}

impl Run<'_> {
    fn log(&self, msg: impl Into<String>) {
        state::log(self.app, "info", msg);
    }
    fn warn(&self, msg: impl Into<String>) {
        state::log(self.app, "warn", msg);
    }

    async fn rewards(&mut self) -> Result<Rewards, String> {
        self.site.goto(&rewards_url()).await?;
        let r: Rewards = self.site.call("return await __ww.probeRewards()", SECS(40)).await?;
        self.apply_rewards(&r);
        Ok(r)
    }

    fn apply_rewards(&mut self, r: &Rewards) {
        let now = now_ms();
        if r.keys.is_some() {
            self.keys = r.keys;
        }
        if let Some(url) = r.streak_badge.as_deref() {
            chapters::cache_badge(self.app, url);
        }
        state::update(self.app, |d| {
            let prev_missions = d.status.missions.clone();
            let s = &mut d.status;
            if r.logged_in || r.has_rewards {
                s.logged_in = Some(true);
            }
            if r.user_name.is_some() {
                s.user_name = r.user_name.clone();
            }
            if r.keys.is_some() {
                s.keys = r.keys;
            }
            if r.streak.is_some() {
                s.streak = r.streak.clone();
            }
            if r.streak_tier.is_some() {
                s.streak_tier = r.streak_tier.clone();
            }
            if !r.streak_rewards.is_empty() {
                s.streak_rewards = r.streak_rewards.clone();
            }
            // Missions keep the key reward from the last read if this one
            // didn't show it.
            for m in s.missions.iter_mut().filter(|m| m.reward == 0) {
                if let Some(old) = prev_missions.iter().find(|o| o.target == m.target && o.reward > 0) {
                    m.reward = old.reward;
                }
            }
            if !r.missions.is_empty() {
                s.missions = r.missions.clone();
                for m in s.missions.iter_mut() {
                    m.normalize();
                }
            }
            // Period boundaries: the page says "Resets in HH:MM Hour(s)".
            // Round to the minute so repeated reads agree.
            // The page only shows minutes, so snap to the nearest 15 minutes
            // (the real reset is on the hour) to keep repeated reads equal.
            let q = 15 * 60_000;
            let reset_at = r
                .reset_in_ms
                .map(|ms| ((now + ms + q / 2) / q) * q)
                .or_else(|| {
                    // Fallback: the reset observed for this account is 00:00 UTC.
                    let day = 86_400_000;
                    Some((now / day + 1) * day)
                });
            s.reset_at_ms = reset_at;
            // Keys awarded per day for the last 7 days (oldest first), from
            // the page's award log. The last entry is today.
            if let (Some(reset), false) = (reset_at, r.awards.is_empty()) {
                let awards: Vec<(i64, u64)> = r.awards.iter().filter_map(|a| Some((a.at?, a.keys))).collect();
                s.set_key_awards(reset, &awards);
            }
            if let Some(reset) = reset_at {
                let period_start = reset - 86_400_000 - 120_000;
                if let Some(a) = r
                    .awards
                    .iter()
                    .filter(|a| a.reason.to_lowercase().replace('-', "").contains("checkin"))
                    .filter_map(|a| a.at)
                    .find(|&at| at >= period_start)
                {
                    s.checkin_for_reset = Some(reset);
                    s.checkin_at_ms = Some(a);
                }
            }
        });
    }

    /// Redeem every finished mission, one per page load. Returns the fresh
    /// rewards state and how many were redeemed.
    async fn redeem_all(&mut self) -> Result<(Rewards, u32), String> {
        let mut n = 0;
        for _ in 0..4 {
            let r = self.rewards().await?;
            if !r.missions.iter().any(|m| m.can_redeem) {
                return Ok((r, n));
            }
            match self.site.call::<Redeem>("return await __ww.redeemOne()", SECS(40)).await {
                Ok(x) if x.clicked => {
                    n += 1;
                    self.log(format!("Redeemed the {}-chapter mission", x.target.unwrap_or(0)));
                }
                Ok(_) => {}
                // The click may reload the page before the answer arrives.
                Err(_) => n += 1,
            }
            tokio::time::sleep(SECS(3)).await;
        }
        Ok((self.rewards().await?, n))
    }

    /// Tripwire: the balance may only ever go up.
    async fn verify_keys(&mut self, before: u64, context: &str) -> Result<(), String> {
        let r = self.rewards().await?;
        match r.keys {
            Some(k) if k < before => Err(format!(
                "Key balance dropped from {before} to {k} after {context}. Automation is halted so you can check."
            )),
            Some(_) => Ok(()),
            None => Err(format!("Couldn't read the key balance after {context}; halting to be safe.")),
        }
    }

    async fn novel(&mut self, slug: &str) -> Result<Novel, String> {
        self.novel_checked(slug, false, false).await
    }

    /// Read a novel page. A running countdown is trusted at once. "Free
    /// chapters ready" is only believed when a second, fresh load of the page
    /// says the same, because the page can show its default "free" state
    /// before your own timer has loaded.
    async fn novel_checked(&mut self, slug: &str, quick: bool, already_here: bool) -> Result<Novel, String> {
        let target = format!("{}/novel/{slug}", *SITE);
        let probe = format!("return await __ww.probeNovel({}, {{ quick: {quick} }})", js_str(slug));
        if !already_here {
            self.site.goto_quick(&target).await?;
        }
        let first: Novel = self.site.call(&probe, SECS(45)).await?;
        if !first.free.ready {
            return Ok(first);
        }
        self.site.goto_quick(&target).await?;
        let second: Novel = self.site.call(&probe, SECS(45)).await?;
        if !second.free.ready {
            self.log(format!(
                "{}: the page first showed free chapters, then your timer ({}); using the timer",
                if second.title.is_empty() { slug } else { &second.title },
                second.free.status
            ));
        }
        Ok(second)
    }

    /// One look at the novel page, without the confirming second load.
    async fn novel_once(&mut self, slug: &str, quick: bool) -> Result<Novel, String> {
        self.site.goto_quick(&format!("{}/novel/{slug}", *SITE)).await?;
        let probe = format!("return await __ww.probeNovel({}, {{ quick: {quick} }})", js_str(slug));
        self.site.call(&probe, SECS(45)).await
    }

    fn story_now(&self, slug: &str) -> Option<Story> {
        let st = self.app.state::<state::AppState>();
        let d = st.data.lock().unwrap();
        d.stories.iter().find(|s| s.slug == slug).cloned()
    }

    /// The novel's free timer just opened a chapter.
    fn note_free_use(&self, slug: &str) {
        self.set_story(slug, |s| s.note_free_use(now_ms()));
    }

    /// Refresh one story from its novel page alone: free chapters per
    /// countdown, the countdown, and the Continue Reading chapter. No chapter
    /// pages are opened.
    /// `status_only`: just the free timer and Continue Reading, no Chapters
    /// tab (see `refresh`).
    async fn refresh_story(&mut self, story: &Story, status_only: bool) -> Result<bool, String> {
        let slug = story.slug.clone();
        let target = format!("{}/novel/{slug}", *SITE);
        let here = self.site.win.url().map(|u| u.to_string()).unwrap_or_default();
        let n = self.novel_checked(&slug, true, here.trim_end_matches('/') == target).await?;
        self.apply_free(&slug, &n);
        // The app's own place (a chapter it waits on, or a start chapter the
        // user picked) stays; otherwise follow the site's Continue Reading.
        let own = story.pinned_start || (story.parked && story.next_locked);
        if !own {
            let (url, label) = (n.continue_url.clone(), n.continue_label.clone().filter(|l| !l.is_empty()));
            self.set_story(&slug, |s| {
                if url.is_some() && url != s.chapter_url {
                    s.chapter_url = url;
                    s.chapter_status = "unknown".into();
                    s.parked = false;
                    s.next_locked = false;
                }
                if label.is_some() {
                    s.chapter_label = label;
                }
            });
        }
        if let Some(url) = n.cover_url.as_deref() {
            chapters::cache_cover(self.app, story, url);
        }
        if let Some(t) = n.total_chapters {
            self.set_story(&slug, |s| s.total_chapters = Some(t));
        }
        // The Chapters tab on the same page: once a day every group, otherwise
        // only the group with the current chapter and the next one.
        if n.logged_in && !status_only {
            if let Err(e) = self.chapter_list(&slug).await {
                self.log(format!("{}: couldn't read the chapter list ({e})", story.title_or_slug()));
            }
        }
        Ok(n.logged_in)
    }

    /// Read the novel page's Chapters tab (already open) into the chapter map.
    async fn chapter_list(&mut self, slug: &str) -> Result<(), String> {
        let story = {
            let st = self.app.state::<state::AppState>();
            let d = st.data.lock().unwrap();
            d.stories.iter().find(|s| s.slug == slug).cloned()
        };
        let Some(story) = story else { return Ok(()) };
        // Full scan button: every group. Otherwise groups that are all owned
        // or free are skipped, since nothing in them can change.
        let everything = self.app.state::<state::AppState>().full_scan.load(std::sync::atomic::Ordering::SeqCst);
        let full = everything || chapters::full_due(self.app, &story);
        let map = chapters::load(self.app, slug);
        let skip = if everything { Vec::new() } else { map.as_ref().map(chapters::settled_groups).unwrap_or_default() };
        let groups = if full { Vec::new() } else { map.map(|m| chapters::quick_groups(&m, &story)).unwrap_or_default() };
        let opts = serde_json::json!({ "all": full, "groups": groups, "skip": skip });
        let probe: chapters::ListProbe = self
            .site
            .call(&format!("return await __ww.probeChapterList({}, {opts})", js_str(slug)), SECS(if full { 240 } else { 60 }))
            .await?;
        if probe.groups.is_empty() {
            return Err("no chapter groups on the page".into());
        }
        chapters::apply(self.app, slug, probe, full);
        Ok(())
    }

    async fn chapter(&mut self, slug: &str, url: &str) -> Result<Chapter, String> {
        self.site.goto(url).await?;
        self.site
            .call(&format!("return await __ww.probeChapter({})", js_str(slug)), SECS(40))
            .await
    }

    fn set_story(&self, slug: &str, f: impl FnOnce(&mut Story)) {
        state::update(self.app, |d| {
            if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
                f(s);
                s.checked_at_ms = Some(now_ms());
            }
        });
    }

    fn apply_free(&self, slug: &str, n: &Novel) {
        let free = &n.free;
        let title = n.title.clone();
        let info = match (free.per_period, free.period_hours) {
            (Some(c), Some(h)) => Some(format!("{c} free every {h}h")),
            _ if !free.found => Some("No free timer".into()),
            _ => None,
        };
        let at = free.countdown_ms.map(|ms| now_ms() + ms);
        let ready = free.ready;
        let raw = free.status.chars().take(80).collect::<String>();
        let (per, avail, hours) = (free.per_period, free.available, free.period_hours);
        self.set_story(slug, |s| {
            if per.is_some() {
                s.free_per_period = per;
            }
            if hours.is_some() {
                s.free_period_hours = hours;
            }
            if !title.is_empty() {
                s.title = title;
            }
            s.free_info = info;
            let (ready, avail, at) = s.free_view(ready, avail, at, now_ms());
            s.free_ready = ready;
            s.free_available = avail;
            s.free_at_ms = at;
            // A running countdown answers the last failed try: the app tries
            // again on its own once it ends.
            if !ready && at.is_some() && s.note.as_deref().is_some_and(|n| n.starts_with("Free chapter didn't unlock")) {
                s.note = None;
            }
            s.free_status = Some(raw).filter(|r| !r.is_empty());
        });
    }

    /// Move one chapter with the chapter page's arrow (`next` or prev) and
    /// look at where it landed. None when there's nowhere to go.
    async fn step(&mut self, slug: &str, from: &Chapter, next: bool) -> Result<Option<Chapter>, String> {
        self.site.mark_seen();
        let f = if next { "goNext" } else { "goPrev" };
        let nav: Nav = self.site.call(&format!("return __ww.{f}({})", js_str(slug)), SECS(15)).await?;
        if nav.clicked {
            // A quick full page load answers here. A client-side route has
            // no load at all, so this waits only briefly (it used to sit out
            // 6 s on every chapter); the probe below waits for the address
            // to change, and a slower full load makes it ask again below.
            self.site.wait_load(Duration::from_millis(1500)).await;
            let probe = format!(
                "return await __ww.probeChapter({}, {{ from: {}, fromTitle: {} }})",
                js_str(slug),
                js_str(&nav.from),
                js_str(&from.title)
            );
            let mut got = self.site.call::<Chapter>(&probe, SECS(50)).await;
            if got.is_err() {
                // The page was still loading when asked; ask the new one.
                self.site.wait_load(SECS(10)).await;
                got = self.site.call::<Chapter>(&probe, SECS(50)).await;
            }
            if let Ok(c) = got {
                if c.path != nav.from && !c.path.is_empty() {
                    return Ok(Some(c));
                }
            }
        }
        // No arrow found, or the click went nowhere: follow the link instead.
        match nav.href.or_else(|| if next { from.next.clone() } else { None }) {
            Some(h) => Ok(Some(self.chapter(slug, &h).await?)),
            None => Ok(None),
        }
    }

    /// After a free unlock: whether this period still has a free chapter. The
    /// run uses them all before it leaves a novel, even past its goal.
    fn free_left(&self, slug: &str) -> bool {
        self.story_now(slug).is_some_and(|s| {
            s.free_used_now(now_ms()).is_some_and(|(n, _)| n < s.free_per_period.unwrap_or(1)) && !s.auto_unlock_on
        })
    }

    /// Whether the chapter after `url` is locked in the saved chapter list.
    fn next_is_locked(&self, slug: &str, url: &str) -> bool {
        chapters::load(self.app, slug).and_then(|m| chapters::status_after(&m, url)).as_deref() == Some("l")
    }

    /// Read up to `need` chapters of one story, in order, moving with the
    /// chapter page's Next arrow. When it reaches a locked chapter and no free
    /// chapter is ready, it steps back to the owned chapter just before it and
    /// waits there; the next run opens that chapter and clicks Next again once
    /// the novel's countdown is done. Returns chapters read.
    async fn read_story(&mut self, story: &Story, need: u32, resume: bool, scan_only: bool) -> Result<u32, String> {
        let slug = story.slug.clone();
        // Where to start: the chapter the app is waiting on (already read), a
        // start chapter the user picked, or the site's Continue Reading.
        let waiting = story.parked && story.next_locked && story.chapter_url.is_some();
        let own = resume || story.pinned_start || waiting;
        let start = if own { story.chapter_url.clone() } else { None };
        // The novel page is only needed for its Continue Reading link. The
        // free timer is looked at again right before any free unlock, so a
        // single look is enough here; an unconfirmed "ready" isn't shown.
        let novel = if start.is_some() {
            None
        } else {
            let n = self.novel_once(&slug, false).await?;
            if !n.free.ready {
                self.apply_free(&slug, &n);
            }
            Some(n)
        };
        let Some(url) = start.or(novel.as_ref().and_then(|n| n.continue_url.clone())) else {
            self.set_story(&slug, |s| s.note = Some("Couldn't find a Continue Reading chapter".into()));
            self.warn(format!("{}: no Continue Reading link found", story.title_or_slug()));
            return Ok(0);
        };
        // The app's own last-read chapter isn't counted again.
        let parked_url = story.chapter_url.clone().filter(|_| story.parked);
        let same = |a: &str, b: &str| a.split('#').next() == b.split('#').next();
        let mut skip_first = parked_url.as_deref().is_some_and(|p| same(p, &url));
        if let Some(label) = novel.as_ref().and_then(|n| n.continue_label.as_ref()).filter(|_| !own) {
            let label = label.clone();
            self.set_story(&slug, |s| s.chapter_label = Some(label));
        }

        let mut read = 0u32;
        let mut free_attempted = false;
        // Chapters the novel's free timer opened on the way (the grid had
        // them locked), and whether the last one came from try_free.
        let mut freed_here = 0u32;
        let mut just_freed = false;
        let mut unlocked_here = false;
        let mut last_owned: Option<(String, String)> = None;
        let mut ch = self.chapter(&slug, &url).await?;
        let mut steps = 0;
        loop {
            steps += 1;
            if steps > need + 8 {
                break;
            }
            if ch.blocked_unlock_attempts > 0 {
                self.log(format!(
                    "{}: guard refused {} unlock request(s) on {}",
                    story.title_or_slug(),
                    ch.blocked_unlock_attempts,
                    ch.title
                ));
            }
            let (title, u) = (ch.title.clone(), ch.url.clone());
            if !ch.locked {
                if scan_only {
                    // Keep "waiting for the next free chapter" as it was.
                    if !skip_first {
                        self.set_story(&slug, |s| {
                            s.chapter_label = Some(title);
                            s.chapter_url = Some(u);
                            s.chapter_status = "owned".into();
                            s.parked = false;
                            s.next_locked = false;
                            s.note = None;
                        });
                    }
                    return Ok(0);
                }
                let counted = !skip_first;
                skip_first = false;
                // The grid had it locked and it opened anyway: the site used
                // the novel's free chapter timer when it was opened.
                let by_timer = counted
                    && !just_freed
                    && chapters::load(self.app, &slug).and_then(|m| chapters::status_of(&m, &u)).as_deref() == Some("l");
                unlocked_here |= by_timer || just_freed;
                just_freed = false;
                if counted {
                    // Give the site a moment on the chapter, then move on.
                    tokio::time::sleep(self.dwell).await;
                    read += 1;
                    chapters::mark_owned(self.app, &slug, &u);
                    if by_timer {
                        freed_here += 1;
                        self.note_free_use(&slug);
                        self.log(format!("Read {} · {} (opened with the free chapter timer)", story.title_or_slug(), ch.title));
                    } else {
                        self.log(format!("Read {} · {}", story.title_or_slug(), ch.title));
                    }
                }
                self.set_story(&slug, |s| {
                    if counted {
                        s.read_today += 1;
                        s.last_read_ms = Some(now_ms());
                    }
                    s.chapter_label = Some(title.clone());
                    s.chapter_url = Some(u.clone());
                    s.chapter_status = "owned".into();
                    s.parked = true;
                    s.next_locked = false;
                    s.note = None;
                });
                last_owned = Some((u, title));
                let u = &last_owned.as_ref().unwrap().0;
                if read >= need && !(unlocked_here && self.free_left(&slug) && self.next_is_locked(&slug, u)) {
                    break;
                }
                match self.step(&slug, &ch, true).await? {
                    Some(c) => {
                        ch = c;
                        free_attempted = false;
                        continue;
                    }
                    None => {
                        self.set_story(&slug, |s| s.note = Some("Caught up: no next chapter yet".into()));
                        break;
                    }
                }
            }

            // ---- locked chapter ----
            skip_first = false;
            let auto = ch.auto_unlock;
            if auto {
                self.set_story(&slug, |s| {
                    s.auto_unlock_on = true;
                    s.note = Some(
                        "Auto Unlock is on for this novel, so free chapters are skipped to protect your keys".into(),
                    );
                });
            } else {
                self.set_story(&slug, |s| s.auto_unlock_on = false);
            }
            // The free chapters of this period are already used: the ones the
            // site opened on the way here, or (when the site opened one
            // itself and this page has no free button) none are left, since
            // the site would have opened this one the same way.
            let used_up = self.story_now(&slug).is_some_and(|s| s.free_used_up(now_ms()))
                || (freed_here > 0 && !ch.free_button);
            if used_up && !scan_only {
                self.set_story(&slug, |s| s.note = None);
            }
            if !(scan_only || auto || free_attempted || used_up) {
                free_attempted = true;
                match self.try_free(story, &ch).await? {
                    Freed::Unlocked(after) => {
                        ch = after;
                        just_freed = true;
                        continue; // now owned: read it and click Next
                    }
                    Freed::Failed => {
                        self.set_story(&slug, |s| s.note = Some("Free chapter didn't unlock; the next run tries again".into()));
                    }
                    Freed::NotReady => {}
                }
            }
            // Wait on the owned chapter just behind the locked one.
            if last_owned.is_none() {
                if let Ok(Some(p)) = self.step(&slug, &ch, false).await {
                    if !p.locked {
                        last_owned = Some((p.url.clone(), p.title.clone()));
                    }
                }
            }
            let locked_title = title.clone();
            match last_owned.clone() {
                Some((pu, pt)) => {
                    self.log(format!(
                        "{}: {} is locked{}; waiting on {} for the free chapter countdown",
                        story.title_or_slug(),
                        locked_title,
                        if used_up { " and today's free chapters are used" } else { "" },
                        pt
                    ));
                    self.set_story(&slug, |s| {
                        s.chapter_label = Some(pt);
                        s.chapter_url = Some(pu);
                        s.chapter_status = "owned".into();
                        s.parked = true;
                        s.next_locked = true;
                    });
                }
                None => self.set_story(&slug, |s| {
                    s.chapter_label = Some(locked_title);
                    s.chapter_url = Some(u);
                    s.chapter_status = "locked".into();
                    s.parked = false;
                    s.next_locked = false;
                }),
            }
            break;
        }

        // Refresh the timer shown in the popup: one look. A countdown is
        // trusted as read; a "ready" only corrects what the app saw used.
        if let Ok(n) = self.novel_once(&slug, true).await {
            if !n.free.ready || freed_here > 0 || self.story_now(&slug).is_some_and(|s| s.free_used_now(now_ms()).is_some()) {
                self.apply_free(&slug, &n);
            }
        }
        chapters::resummarize(self.app, &slug);
        Ok(read)
    }

    /// Open a locked chapter with the novel's free timer, only if that is
    /// certainly free.
    async fn try_free(&mut self, story: &Story, ch: &Chapter) -> Result<Freed, String> {
        let slug = story.slug.clone();
        let Some(keys_before) = self.keys else {
            self.warn("Key balance unknown, so free unlocks are skipped this run");
            return Ok(Freed::NotReady);
        };
        if ch.auto_unlock {
            return Ok(Freed::NotReady);
        }
        // Quick answers first, without loading anything: the chapter page
        // shows a running countdown, or this period's free chapters are
        // known to be used.
        let period = story.free_period_hours.unwrap_or(23) as i64 * 3_600_000;
        if ch.countdown_ms.is_some_and(|ms| ms > 0 && ms < period - 60_000) {
            return Ok(Freed::NotReady);
        }
        if self.story_now(&slug).is_some_and(|s| s.free_used_up(now_ms())) {
            return Ok(Freed::NotReady);
        }
        // Fresh look at the free timer right before deciding. This leaves the
        // chapter, so the armed load below brings it back.
        let novel = self.novel(&slug).await?;
        self.apply_free(&slug, &novel);
        let countdown_running = ch.countdown_ms.is_some_and(|ms| {
            let period = novel.free.period_hours.unwrap_or(23) as i64 * 3_600_000;
            ms > 0 && ms < period - 60_000
        });
        if !novel.free.ready || countdown_running {
            return Ok(Freed::NotReady);
        }
        self.log(format!("{}: using the free chapter timer on {}", story.title_or_slug(), ch.title));
        let armed = format!("{}#ww-free-unlock", ch.url.split('#').next().unwrap_or(&ch.url));
        self.site.goto(&armed).await?;
        let after: Chapter = match self
            .site
            .call(
                &format!("return await __ww.probeChapter({}, {{ waitUnlocked: 15000 }})", js_str(&slug)),
                SECS(60),
            )
            .await
        {
            Ok(c) => c,
            // The unlock reloaded the page before the answer got out: ask
            // the reloaded page (it presses nothing).
            Err(_) => {
                self.site.wait_load(SECS(10)).await;
                self.site.call(&format!("return await __ww.probeChapter({})", js_str(&slug)), SECS(40)).await?
            }
        };
        self.verify_keys(keys_before, &format!("opening a free chapter of {}", story.title_or_slug()))
            .await?;
        if after.locked {
            return Ok(Freed::Failed);
        }
        self.freed += 1;
        self.note_free_use(&slug);
        // verify_keys left the chapter for the rewards page: come back to it.
        let back = self.chapter(&slug, ch.url.split('#').next().unwrap_or(&ch.url)).await?;
        if back.locked {
            return Ok(Freed::Failed);
        }
        Ok(Freed::Unlocked(back))
    }

    /// Re-read one group of the novel's Chapters tab (and nothing else) into
    /// the chapter map. Returns that group's chapters exactly as the page
    /// shows them now (not merged with what the app assumed).
    async fn reread_group(&mut self, slug: &str, group: &str) -> Result<Vec<chapters::Entry>, String> {
        self.site.goto(&format!("{}/novel/{slug}", *SITE)).await?;
        let opts = serde_json::json!({ "all": false, "groups": [group], "skip": [] });
        let probe: chapters::ListProbe = self
            .site
            .call(&format!("return await __ww.probeChapterList({}, {opts})", js_str(slug)), SECS(60))
            .await?;
        let Some(seen) = probe.groups.iter().find(|g| g.name == group).and_then(|g| g.chapters.clone()) else {
            return Err(format!("couldn't open the \"{group}\" group of the chapter list"));
        };
        chapters::apply(self.app, slug, probe, false);
        Ok(seen)
    }

    /// Fill the gaps: open the novel's oldest locked chapter straight from
    /// the chapter grid, use a free unlock on it, read it, and confirm it now
    /// shows Owned by re-reading only its group. Then the next oldest, for as
    /// long as free chapters are ready and the missions still need chapters.
    /// Only chapters unlocked here are counted. If an unlock can't be
    /// confirmed, gap filling stops on this novel until the user turns it
    /// back on. Never spends keys or karma: try_free has the same checks as
    /// the forward reader (free timer, no countdown on the page, auto-unlock
    /// off, key balance before and after).
    async fn fill_gaps(&mut self, story: &Story, need: u32) -> Result<u32, String> {
        let slug = story.slug.clone();
        let name = story.title_or_slug();
        let mut done = 0u32;
        // A running countdown is trusted as read: nothing to open until it ends.
        if !story.free_ready && story.free_at_ms.is_some_and(|t| t > now_ms() + 60_000) {
            if let Some(first) = story.first_locked.as_ref() {
                let first = first.clone();
                self.set_story(&slug, |s| s.note = Some(format!("Next gap: {first}, waiting for the free chapter countdown")));
            }
            return Ok(0);
        }
        // A free unlock can only be used once per countdown, so a handful of
        // tries covers every case without any chance of a loop.
        for _ in 0..(need.min(4) + 2) {
            if done >= need && !self.free_left(&slug) {
                break;
            }
            let Some(map) = chapters::load(self.app, &slug) else { break };
            let Some((group, target)) = chapters::gaps(&map).oldest else { break };
            let label = Some(crate::chapter_name::full_label(&target.n, target.h.as_deref())).filter(|l| !l.is_empty()).unwrap_or_else(|| "the oldest locked chapter".to_string());
            if done > 0 {
                // After an unlock the novel page is open (the group re-read):
                // only go on if its timer still has a free chapter.
                let n = self.novel_checked(&slug, true, true).await?;
                self.apply_free(&slug, &n);
                if !n.free.ready || self.story_now(&slug).is_some_and(|s| s.free_used_up(now_ms())) {
                    self.set_story(&slug, |s| s.note = Some(format!("Next gap: {label}, waiting for the free chapter countdown")));
                    break;
                }
            }
            let url = format!("{}{}", *SITE, target.p);
            let ch = self.chapter(&slug, &url).await?;
            if ch.blocked_unlock_attempts > 0 {
                self.log(format!("{name}: guard refused {} unlock request(s) on {label}", ch.blocked_unlock_attempts));
            }
            self.set_story(&slug, |s| s.auto_unlock_on = ch.auto_unlock);
            if ch.auto_unlock {
                self.set_story(&slug, |s| {
                    s.note = Some("Auto Unlock is on for this novel, so free chapters are skipped to protect your keys".into())
                });
                break;
            }
            if !ch.locked {
                // The grid had it locked and it opened anyway: the site used
                // the novel's free chapter timer just by opening it (the same
                // live behaviour the forward reader counts). It's a free use
                // and a new chapter read, so count both; otherwise the next
                // gap would be tried with a timer that's already spent.
                tokio::time::sleep(self.dwell).await;
                done += 1;
                chapters::mark_owned(self.app, &slug, &url);
                self.note_free_use(&slug);
                self.log(format!(
                    "Filled a gap in {name}: read {} (opened with the free chapter timer)",
                    if ch.title.is_empty() { &label } else { &ch.title }
                ));
                self.set_story(&slug, |s| {
                    s.read_today += 1;
                    s.last_read_ms = Some(now_ms());
                    s.note = None;
                });
                let fresh = self.reread_group(&slug, &group).await?;
                if chapters::status_in(&fresh, &target.p).as_deref() == Some("l") {
                    self.pause_gaps(&slug, &name, &format!("{label} opens as owned but the chapter list still shows it locked"));
                    break;
                }
                continue;
            }
            match self.try_free(story, &ch).await? {
                Freed::NotReady => {
                    self.set_story(&slug, |s| s.note = Some(format!("Next gap: {label}, waiting for the free chapter countdown")));
                    break;
                }
                // A free chapter already opened this period and the page
                // still said "ready": that was its default before your own
                // timer loaded, not a broken unlock. Wait for the countdown.
                Freed::Failed if self.story_now(&slug).is_some_and(|s| s.free_used_now(now_ms()).is_some()) => {
                    self.set_story(&slug, |s| s.note = Some(format!("Next gap: {label}, waiting for the free chapter countdown")));
                    break;
                }
                Freed::Failed => {
                    self.pause_gaps(&slug, &name, &format!("the free unlock on {label} didn't go through"));
                    break;
                }
                Freed::Unlocked(c) => {
                    tokio::time::sleep(self.dwell).await;
                    done += 1;
                    self.log(format!("Filled a gap in {name}: unlocked and read {}", if c.title.is_empty() { &label } else { &c.title }));
                    // The story's own place (current chapter) stays where it
                    // is; the site's Continue Reading may move, which is fine.
                    self.set_story(&slug, |s| {
                        s.read_today += 1;
                        s.last_read_ms = Some(now_ms());
                        s.note = None;
                    });
                    // Confirm in the grid: only this chapter's group.
                    let fresh = match self.reread_group(&slug, &group).await {
                        Ok(m) => m,
                        Err(e) => {
                            self.pause_gaps(&slug, &name, &format!("couldn't re-read the chapter list after unlocking {label} ({e})"));
                            break;
                        }
                    };
                    let now = chapters::status_in(&fresh, &target.p);
                    if now.as_deref() != Some("o") {
                        self.pause_gaps(
                            &slug,
                            &name,
                            &format!("{label} was unlocked but the chapter list shows it as {}", now.as_deref().map(state_word).unwrap_or("missing")),
                        );
                        break;
                    }
                }
            }
        }
        chapters::resummarize(self.app, &slug);
        if let Ok(n) = self.novel_checked(&slug, true, false).await {
            self.apply_free(&slug, &n);
        }
        Ok(done)
    }

    fn pause_gaps(&self, slug: &str, name: &str, why: &str) {
        self.warn(format!("{name}: gap filling stopped because {why}. Turn Fill gaps back on for this novel to try again."));
        let why = why.to_string();
        // The row shows the reason on its gap line.
        self.set_story(slug, |s| {
            s.gap_paused = Some(why.clone());
            s.note = None;
        });
    }
}

fn state_word(s: &str) -> &'static str {
    match s {
        "o" => "owned",
        "f" => "free",
        "l" => "locked",
        _ => "unknown",
    }
}

pub(crate) trait TitleOr {
    fn title_or_slug(&self) -> String;
}
impl TitleOr for Story {
    fn title_or_slug(&self) -> String {
        if self.title.is_empty() { self.slug.clone() } else { self.title.clone() }
    }
}

async fn ensure_login(app: &AppHandle, site: &mut Site) -> Result<bool, String> {
    site.goto(&format!("{}/", *SITE)).await?;
    let st: LoginState = site.call("return await __ww.waitLogin(8000)", SECS(20)).await?;
    if st.logged_in {
        state::update(app, |d| {
            d.status.logged_in = Some(true);
            d.status.user_name = st.user_name.clone();
        });
        return Ok(true);
    }
    let auto = state::snapshot(app)["settings"]["autoRelogin"] == true;
    let creds = if auto { crate::creds::get() } else { None };
    let Some(c) = creds else { return Ok(false) };
    state::log(app, "info", "Session expired; signing in again with your saved login");
    let _: serde_json::Value = site.call("return await __ww.startLogin()", SECS(20)).await?;
    site.wait_load(SECS(30)).await;
    let _: serde_json::Value = site
        .call(
            &format!("return await __ww.fillLogin({}, {})", js_str(&c.username), js_str(&c.password)),
            SECS(30),
        )
        .await?;
    let after = site.wait_load(SECS(40)).await;
    // Still on the login server: it wants something we can't type for you,
    // like an authenticator code. Leave that to a manual sign-in.
    if after.contains("identity.") || after.to_lowercase().contains("/account/login") {
        state::log(
            app,
            "warn",
            "Wuxiaworld asked for more than the saved login (probably your authenticator code). Click Sign in to finish it.",
        );
        state::update(app, |d| {
            d.status.login_note = Some("Wuxiaworld wants your authenticator code. Sign in to finish.".into())
        });
        return Ok(false);
    }
    site.goto(&format!("{}/", *SITE)).await?;
    let st: LoginState = site.call("return await __ww.waitLogin(10000)", SECS(25)).await?;
    if st.logged_in {
        state::update(app, |d| {
            d.status.logged_in = Some(true);
            d.status.user_name = st.user_name.clone();
        });
    }
    Ok(st.logged_in)
}

/// Only one reader window at a time.
pub static WORKER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn run(app: &AppHandle, mode: Mode) -> Outcome {
    let _guard = WORKER_LOCK.lock().await;
    let out = run_mode(app, mode).await;
    // However it ended, no animation goes on after it.
    crate::ui::step(serde_json::json!({ "do": "end", "ok": false }));
    out
}

async fn run_mode(app: &AppHandle, mode: Mode) -> Outcome {
    // Window-free mode (v0.2.28): the rewards check goes straight to the
    // site's API. If that fails, the window below does it as before.
    if mode == Mode::Light && crate::direct::enabled(app) {
        state::set_phase(app, Some("Checking daily rewards"));
        match crate::direct::light(app).await {
            Ok(crate::direct::LightResult::Done(m)) => return Outcome::Done(m),
            Ok(crate::direct::LightResult::Halted(m)) => return Outcome::Halted(m),
            Err(e) => state::log(app, "warn", format!("Rewards check without a window failed ({e}); using the window")),
        }
    }
    // v0.2.29: the full run (check in, read for the missions, redeem) also
    // goes through the API. A failure hands over to the window, which
    // carries on from the stories' updated places.
    if mode == Mode::Full && crate::direct::enabled(app) {
        state::set_phase(app, Some("Checking in"));
        match crate::direct::full(app).await {
            Ok(crate::direct::LightResult::Done(m)) => return Outcome::Done(m),
            Ok(crate::direct::LightResult::Halted(m)) => return Outcome::Halted(m),
            Err(e) => state::log(app, "warn", format!("Reading without a window failed ({e}); using the window")),
        }
    }
    // v0.2.30: Refresh, Full scan and Deep scan too.
    if mode == Mode::Scan && crate::direct::enabled(app) {
        match crate::direct::scan(app).await {
            Ok(crate::direct::LightResult::Done(m)) => return Outcome::Done(m),
            Ok(crate::direct::LightResult::Halted(m)) => return Outcome::Halted(m),
            Err(e) => state::log(app, "warn", format!("Refreshing without a window failed ({e}); using the window")),
        }
    }
    let (show, dwell) = {
        let s = state::snapshot(app);
        (
            s["settings"]["showReader"] == true,
            s["settings"]["dwellSeconds"].as_u64().unwrap_or(6).clamp(1, 120),
        )
    };
    // A refresh opens straight onto the first novel page.
    let first = if mode == Mode::Scan {
        scan_list(app)
            .first()
            .map(|s| format!("{}/novel/{}", *SITE, s.slug))
    } else {
        None
    };
    let start = match mode {
        Mode::Light => rewards_url(),
        _ => first.unwrap_or_else(|| format!("{}/", *SITE)),
    };
    let win = match open_site_window(app, "worker", &start, "Wuxiaworld reader", show, !show, true).await {
        Ok(w) => w,
        Err(e) => {
            let next = if mode == Mode::Full { "Click Run now to try again" } else { "Trying again in a few minutes" };
            return Outcome::Retry(format!("Couldn't open the reader: {e}. {next}"));
        }
    };
    let mut site = Site::new(win);
    site.wait_load(SECS(45)).await;
    let mut run = Run { app, site, keys: None, freed: 0, dwell: SECS(dwell) };
    let out = run_inner(&mut run, mode).await;
    run.site.close();
    out
}

async fn run_inner(run: &mut Run<'_>, mode: Mode) -> Outcome {
    let app = run.app;
    if mode == Mode::Scan {
        return refresh(run).await;
    }
    if mode == Mode::Light {
        return light(run).await;
    }
    state::set_phase(app, Some("Checking in"));
    match ensure_login(app, &mut run.site).await {
        Ok(true) => {}
        Ok(false) => {
            state::update(app, |d| d.status.logged_in = Some(false));
            return Outcome::NeedsLogin;
        }
        Err(e) => return Outcome::Done(format!("Couldn't reach Wuxiaworld: {e}")),
    }
    // Visiting the site while signed in is what grants the daily check-in.
    let mut r = match run.rewards().await {
        Ok(r) => r,
        Err(e) => return Outcome::Done(format!("Couldn't read daily rewards: {e}")),
    };
    if !r.has_rewards {
        return Outcome::Done("Daily rewards page didn't load as expected".into());
    }
    let keys_start = r.keys;

    let mut redeemed = 0;
    if r.missions.iter().any(|m| m.can_redeem) {
        state::set_phase(app, Some("Redeeming rewards"));
        if let Ok((after, n)) = run.redeem_all().await {
            redeemed += n;
            r = after;
        }
    }

    let stories: Vec<Story> = {
        let s = state::snapshot(app);
        serde_json::from_value::<Vec<Story>>(s["stories"].clone()).unwrap_or_default()
    }
    .into_iter()
    .filter(|s| s.enabled)
    .collect();
    let fill_gaps = state::snapshot(app)["settings"]["fillGaps"] != false;
    // Shuffle: a fresh random novel order for this run, so reading and free
    // chapters are spread over the list instead of always starting at the top.
    let mut stories = stories;
    // Novels with a free chapter left over from last time come first: their
    // countdown starts again only once it's used.
    stories.sort_by_key(|s| !s.partly_used());
    if state::snapshot(app)["settings"]["shuffle"] == true && mode == Mode::Full {
        if let Some(note) = shuffle_stories(&mut stories) {
            run.log(note);
        }
    }

    // Missions already redeemed for this reset period: reading more (and
    // using free chapters) earns nothing, so leave everything for tomorrow.
    let all_redeemed = !r.missions.is_empty() && r.missions.iter().all(|m| m.redeemed);
    if all_redeemed && mode == Mode::Full {
        run.log("Missions already redeemed for today; no chapters read and free chapters saved until the reset");
    }
    let goal = state::picked_goal(app, r.missions.iter().map(|m| m.total));
    let progress = r.missions.iter().map(|m| m.progress).max().unwrap_or(0);
    if !all_redeemed && progress >= goal {
        run.log(state::already_there(progress, goal));
    }

    let mut total_read = 0;
    if mode == Mode::Full && all_redeemed {
        // Nothing to do until the reset.
    } else {
        // Chapters read since the rewards page was last checked.
        let mut unchecked = false;
        for round in 0..3 {
            let progress = r.missions.iter().map(|m| m.progress).max().unwrap_or(0);
            if progress >= goal || stories.is_empty() {
                break;
            }
            let mut need = goal - progress;
            let mut read_round = 0;
            let fresh: Vec<Story> = {
                let s = state::snapshot(app);
                serde_json::from_value::<Vec<Story>>(s["stories"].clone()).unwrap_or_default()
            };
            for st in stories.iter() {
                if need == 0 {
                    break;
                }
                let st = fresh.iter().find(|f| f.slug == st.slug).cloned().unwrap_or_else(|| st.clone());
                if !st.enabled {
                    continue;
                }
                let map = chapters::load(app, &st.slug);
                // Every chapter owned: this novel is done. The row offers
                // Replace / Remove; nothing is read here.
                if map.as_ref().is_some_and(|m| chapters::gaps(m).complete) {
                    if !st.complete {
                        run.log(format!("{} is complete: every chapter is owned. Replace or remove it in the list.", st.title_or_slug()));
                        run.set_story(&st.slug, |s| s.complete = true);
                    }
                    continue;
                }
                // Stopped on an unlock that couldn't be confirmed: left alone
                // until the user switches gap filling back on.
                if fill_gaps && st.gap_paused.is_some() && st.fill_gaps != Some(false) {
                    continue;
                }
                let gaps = gap_mode(fill_gaps, &st, map.as_ref());
                let res = if gaps {
                    state::set_phase(app, Some(&format!("Filling gaps in {}", st.title_or_slug())));
                    run.fill_gaps(&st, need).await
                } else {
                    state::set_phase(app, Some(&format!("Reading {}", st.title_or_slug())));
                    run.read_story(&st, need, round > 0, false).await
                };
                let n = match res {
                    Ok(n) => n,
                    Err(e) if e.contains("Key balance") || e.contains("halting") => return Outcome::Halted(e),
                    Err(e) => {
                        run.warn(format!("{}: {e}", st.title_or_slug()));
                        // It may have read a few chapters before it stopped.
                        unchecked = true;
                        0
                    }
                };
                need = need.saturating_sub(n);
                read_round += n;
                if n > 0 {
                    unchecked = true;
                }
                // This novel is done for now: check the missions right away
                // and redeem any that are complete (2, 5, 10), instead of
                // waiting for the end of the run.
                if unchecked {
                    state::set_phase(app, Some("Checking missions"));
                    match run.redeem_all().await {
                        Ok((after, k)) => {
                            unchecked = false;
                            redeemed += k;
                            r = after;
                            let p = r.missions.iter().map(|m| m.progress).max().unwrap_or(0);
                            // The page's count only ever lowers what's left,
                            // so a page that lags never adds extra reading.
                            need = need.min(goal.saturating_sub(p));
                            if !r.missions.is_empty() && r.missions.iter().all(|m| m.redeemed) {
                                run.log("All missions redeemed; the rest of the free chapters are saved for after the reset");
                                need = 0;
                            }
                        }
                        Err(e) => run.warn(e),
                    }
                }
            }
            total_read += read_round;
            if unchecked {
                state::set_phase(app, Some("Redeeming rewards"));
                match run.redeem_all().await {
                    Ok((after, n)) => {
                        unchecked = false;
                        redeemed += n;
                        r = after;
                    }
                    Err(e) => run.warn(e),
                }
            }
            if read_round == 0 {
                break;
            }
        }
    }

    // Final tripwire over the whole run.
    if let (Some(start), Some(end)) = (keys_start, r.keys) {
        if end < start {
            return Outcome::Halted(format!(
                "Key balance went from {start} to {end} during this run. Automation is halted so you can check."
            ));
        }
    }

    let s = state::snapshot(app);
    let progress = r.missions.iter().map(|m| m.progress).max().unwrap_or(0);
    let total = r.missions.iter().map(|m| m.total).max().unwrap_or(goal);
    let checked = s["status"]["checkinForReset"] == s["status"]["resetAtMs"] && !s["status"]["resetAtMs"].is_null();
    let gained = match (keys_start, r.keys) {
        (Some(a), Some(b)) if b > a => format!(" · +{} keys", b - a),
        _ => String::new(),
    };
    let msg = if mode == Mode::Scan {
        "Stories refreshed".to_string()
    } else {
        format!(
            "{} · {progress}/{total} chapters{}{}{}{gained}",
            if checked { "Checked in" } else { "Check-in not confirmed yet" },
            if total_read > 0 { format!(" (read {total_read})") } else { String::new() },
            if run.freed > 0 { format!(" · {} free unlocked", run.freed) } else { String::new() },
            if redeemed > 0 { format!(" · redeemed {redeemed}") } else { String::new() },
        )
    };
    Outcome::Done(msg)
}

/// The lightest check: the reader window opened straight onto the daily
/// rewards page. Reading it confirms the check-in and mission progress, and
/// any complete mission is redeemed. No novel or chapter page is opened.
/// The message is empty when there's nothing worth a line in Activity.
async fn light(run: &mut Run<'_>) -> Outcome {
    let app = run.app;
    state::set_phase(app, Some("Checking daily rewards"));
    let before = {
        let s = state::snapshot(app);
        s["status"]["checkinForReset"] == s["status"]["resetAtMs"] && !s["status"]["resetAtMs"].is_null()
    };
    let first: Result<Rewards, String> = run.site.call("return await __ww.probeRewards()", SECS(40)).await;
    let r = match first {
        Ok(r) if r.has_rewards => {
            run.apply_rewards(&r);
            Ok(r)
        }
        // Not loaded yet, or the site sent us somewhere else: one fresh load.
        _ => run.rewards().await,
    };
    let mut r = match r {
        Ok(r) if r.has_rewards => r,
        // Signed out? Sign back in with the saved login, or ask the user.
        // An outage stays quiet; the next check tries again.
        _ => match ensure_login(app, &mut run.site).await {
            Ok(true) => match run.rewards().await {
                Ok(r) if r.has_rewards => r,
                _ => return Outcome::Done(String::new()),
            },
            Ok(false) => {
                state::update(app, |d| d.status.logged_in = Some(false));
                return Outcome::NeedsLogin;
            }
            Err(_) => return Outcome::Done(String::new()),
        },
    };
    let keys_start = r.keys;
    let mut redeemed = 0;
    if r.missions.iter().any(|m| m.can_redeem) {
        state::set_phase(app, Some("Redeeming rewards"));
        match run.redeem_all().await {
            Ok((after, n)) => {
                redeemed = n;
                r = after;
            }
            Err(e) => run.warn(e),
        }
    }
    if let (Some(a), Some(b)) = (keys_start, r.keys) {
        if b < a {
            return Outcome::Halted(format!(
                "Key balance went from {a} to {b} during a rewards check. Automation is halted so you can check."
            ));
        }
    }
    let after = {
        let s = state::snapshot(app);
        s["status"]["checkinForReset"] == s["status"]["resetAtMs"] && !s["status"]["resetAtMs"].is_null()
    };
    let progress = r.missions.iter().map(|m| m.progress).max().unwrap_or(0);
    let total = r.missions.iter().map(|m| m.total).max().unwrap_or(10);
    let mut parts = Vec::new();
    if after && !before {
        parts.push("Checked in".to_string());
    }
    if redeemed > 0 {
        parts.push(format!("redeemed {redeemed} · {progress}/{total} chapters"));
    }
    Outcome::Done(if parts.is_empty() { String::new() } else { format!("Rewards check: {}", parts.join(" · ")) })
}

/// Novels waiting to be refreshed, shared by the two reader windows.
struct Shared {
    queue: std::sync::Mutex<std::collections::VecDeque<Story>>,
    /// Novels that failed while two windows were running; read again at the
    /// end with one window.
    retry: std::sync::Mutex<Vec<Story>>,
    /// Set when the site slows down or errors: the second window stops.
    solo: std::sync::atomic::AtomicBool,
    started: std::sync::atomic::AtomicUsize,
    signed_in: std::sync::atomic::AtomicBool,
    total: usize,
    /// Novels refreshed without their Chapters tab (see `refresh`).
    status_only: std::collections::HashSet<String>,
}

/// The steps of a scan, for the animation in the window's header.
pub(crate) fn scan_begins(stories: &[Story]) {
    let slugs: Vec<&str> = stories.iter().map(|s| s.slug.as_str()).collect();
    crate::ui::step(serde_json::json!({ "do": "scan", "novels": slugs }));
}

/// One novel of the scan was read, or not. Says how many of its free chapters wait.
pub(crate) fn scanned(app: &AppHandle, slug: &str, ok: bool) {
    let free = {
        let state = app.state::<state::AppState>();
        let d = state.data.lock().unwrap();
        d.stories.iter().find(|s| s.slug == slug).map_or(0, |s| s.free_waiting(now_ms()))
    };
    crate::ui::step(serde_json::json!({ "do": "done", "slug": slug, "ok": ok, "free": free }));
}

/// One reader window working through the shared list of novels.
async fn refresh_worker(run: &mut Run<'_>, mut first: Option<Story>, sh: &Shared, second: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    loop {
        if second && sh.solo.load(SeqCst) {
            break;
        }
        let Some(st) = first.take().or_else(|| sh.queue.lock().unwrap().pop_front()) else { break };
        let n = sh.started.fetch_add(1, SeqCst) + 1;
        state::set_phase(run.app, Some(&format!("Refreshing {n}/{}", sh.total)));
        crate::ui::step(serde_json::json!({ "do": "start", "slug": st.slug }));
        let res = run.refresh_story(&st, sh.status_only.contains(&st.slug)).await;
        scanned(run.app, &st.slug, res.is_ok());
        if run.site.slow_loads > 0 && !sh.solo.swap(true, SeqCst) {
            run.log("The site is slow right now; refreshing one novel at a time");
        }
        match res {
            Ok(li) => {
                if li {
                    sh.signed_in.store(true, SeqCst);
                }
            }
            Err(e) if !sh.solo.load(SeqCst) => {
                if !sh.solo.swap(true, SeqCst) {
                    run.log(format!("{}: {e}; refreshing one novel at a time and trying it again", st.title_or_slug()));
                }
                sh.retry.lock().unwrap().push(st);
            }
            Err(e) => run.warn(format!("{}: {e}", st.title_or_slug())),
        }
    }
}

/// The novels a Refresh, Full scan or Deep scan reads: the ones the user
/// ticked when it was started for selected novels (switched off for daily
/// reading or not), otherwise every enabled one.
pub(crate) fn scan_list(app: &AppHandle) -> Vec<Story> {
    let st = app.state::<state::AppState>();
    let only = st.scan_now.lock().unwrap().clone();
    let d = st.data.lock().unwrap();
    d.stories.iter().filter(|s| only.as_ref().map_or(s.enabled, |o| o.contains(&s.slug))).cloned().collect()
}

/// Novels that get only a timer check in this scan. Today's missions are all
/// redeemed (as the dashboard shows them): a novel with a free chapter ready
/// that wasn't read today has nothing new in its chapter grid, so only its
/// free timer and Continue Reading are read. Nothing will be read until the
/// reset anyway. A Deep scan skips nothing.
pub(crate) fn scan_status_only(app: &AppHandle, stories: &[Story]) -> std::collections::HashSet<String> {
    let state = app.state::<state::AppState>();
    if state.deep_scan.load(std::sync::atomic::Ordering::SeqCst) {
        state::log(app, "info", "Deep scan: reading every chapter group of every novel in it");
        return Default::default();
    }
    let now = now_ms();
    let done = {
        let d = state.data.lock().unwrap();
        d.status.missions_done() && d.status.reset_at_ms.is_some_and(|r| now < r)
    };
    let only: std::collections::HashSet<String> =
        stories.iter().filter(|s| done && s.read_today == 0 && s.free_waiting(now) > 0).map(|s| s.slug.clone()).collect();
    if !only.is_empty() {
        state::log(
            app,
            "info",
            format!(
                "Missions are done for today: {} novel{} with a free chapter ready get only a timer check, no chapter list",
                only.len(),
                if only.len() == 1 { "" } else { "s" }
            ),
        );
    }
    only
}

/// The Refresh button: each enabled (or selected) story's novel page, read and left. Two
/// reader windows share the list, so two novels are read at a time. If the
/// site slows down or a novel fails, the second window stops and anything
/// that failed is read again with one window.
async fn refresh(run: &mut Run<'_>) -> Outcome {
    use std::sync::atomic::Ordering::SeqCst;
    let app = run.app;
    let stories = scan_list(app);
    let total = stories.len();
    let status_only = scan_status_only(app, &stories);
    scan_begins(&stories);
    let mut queue: std::collections::VecDeque<Story> = stories.into();
    // The first window already has the first novel open. The second one
    // opens straight onto the second novel.
    let first = queue.pop_front();
    let mut second = None;
    if !queue.is_empty() {
        let st = queue.pop_front().unwrap();
        let url = format!("{}/novel/{}", *SITE, st.slug);
        let show = state::snapshot(app)["settings"]["showReader"] == true;
        match open_site_window(app, "worker2", &url, "Wuxiaworld reader 2", show, !show, true).await {
            Ok(w) => {
                let mut site = Site::new(w);
                site.wait_load(SECS(45)).await;
                second = Some((Run { app, site, keys: None, freed: 0, dwell: run.dwell }, st));
            }
            Err(e) => {
                run.log(format!("Couldn't open a second reader window ({e}); using one"));
                queue.push_front(st);
            }
        }
    }
    let sh = Shared {
        queue: std::sync::Mutex::new(queue),
        retry: Default::default(),
        solo: Default::default(),
        started: Default::default(),
        signed_in: Default::default(),
        total,
        status_only,
    };
    match second {
        Some((mut run2, st2)) => {
            // A slow first load of the second window counts as the site being slow.
            if run2.site.slow_loads > 0 {
                sh.solo.store(true, SeqCst);
                sh.queue.lock().unwrap().push_front(st2);
                run2.site.close();
                refresh_worker(run, first, &sh, false).await;
            } else {
                tokio::join!(refresh_worker(run, first, &sh, false), refresh_worker(&mut run2, Some(st2), &sh, true));
                run2.site.close();
            }
        }
        None => refresh_worker(run, first, &sh, false).await,
    }
    // Anything that failed with two windows, once more with one.
    let retry = std::mem::take(&mut *sh.retry.lock().unwrap());
    for st in retry {
        state::set_phase(app, Some(&format!("Retrying {}", st.title_or_slug())));
        crate::ui::step(serde_json::json!({ "do": "start", "slug": st.slug }));
        let res = run.refresh_story(&st, sh.status_only.contains(&st.slug)).await;
        scanned(app, &st.slug, res.is_ok());
        match res {
            Ok(li) => {
                if li {
                    sh.signed_in.store(true, SeqCst);
                }
            }
            Err(e) => run.warn(format!("{}: {e}", st.title_or_slug())),
        }
    }
    crate::ui::step(serde_json::json!({ "do": "end", "ok": true }));
    // Then the daily rewards page: missions, streak, keys and the award log,
    // so the header is as fresh as the stories. Read only; nothing is
    // redeemed or clicked here.
    state::set_phase(app, Some("Reading daily rewards"));
    match run.rewards().await {
        Ok(r) if r.has_rewards => {
            if r.logged_in {
                sh.signed_in.store(true, SeqCst);
            }
        }
        Ok(_) => run.log("The daily rewards page didn't load as expected; missions and keys stay as last read"),
        Err(e) => run.log(format!("Couldn't read the daily rewards page ({e}); missions and keys stay as last read")),
    }
    if total > 0 && !sh.signed_in.load(SeqCst) {
        state::update(app, |d| d.status.logged_in = Some(false));
        return Outcome::NeedsLogin;
    }
    Outcome::Done("Stories and rewards refreshed".into())
}

pub async fn import_bookmarks(app: &AppHandle) -> Result<Vec<BookmarkItem>, String> {
    let _guard = WORKER_LOCK.lock().await;
    if crate::direct::enabled(app) {
        match crate::direct::bookmarks(app).await {
            Ok(items) => return Ok(items),
            Err(e) => state::log(app, "warn", format!("Reading bookmarks without a window failed ({e}); using the window")),
        }
    }
    let win = open_site_window(app, "worker", &format!("{}/bookmarks", *SITE), "Wuxiaworld reader", false, true, true)
        .await
        .map_err(|e| e.to_string())?;
    let mut site = Site::new(win);
    site.wait_load(SECS(45)).await;
    let res = site.call::<Bookmarks>("return await __ww.probeBookmarks()", SECS(40)).await;
    site.close();
    Ok(res?.items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chapters::{ChapterMap, Entry, StoredGroup};

    #[test]
    fn shuffle_keeps_every_novel_and_varies_the_order() {
        let base: Vec<u32> = (0..8).collect();
        let mut firsts = std::collections::HashSet::new();
        for seed in 0..200u64 {
            let mut v = base.clone();
            shuffle(&mut v, seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
            let mut sorted = v.clone();
            sorted.sort();
            assert_eq!(sorted, base, "a shuffle must keep every novel exactly once");
            firsts.insert(v[0]);
        }
        // Every novel gets to go first some of the time.
        assert_eq!(firsts.len(), base.len());
        let mut one = vec![7];
        shuffle(&mut one, 42);
        assert_eq!(one, vec![7]);
    }

    #[test]
    fn shuffle_leaves_the_favorites_in_front() {
        let story = |i: u32| Story { slug: format!("n{i}"), favorite: i < 2, ..Default::default() };
        for _ in 0..20 {
            let mut v: Vec<Story> = (0..8).map(story).collect();
            let note = shuffle_stories(&mut v).unwrap();
            assert_eq!((v[0].slug.as_str(), v[1].slug.as_str(), v.len()), ("n0", "n1", 8));
            assert!(note.starts_with("Shuffle on, favorites first"));
            // A partly used novel, sorted to the front, stays there too.
            let mut v: Vec<Story> = (0..8).map(story).collect();
            v.insert(0, Story { slug: "p".into(), free_ready: true, free_available: Some(1), free_per_period: Some(4), ..Default::default() });
            let note = shuffle_stories(&mut v).unwrap();
            assert_eq!((v[0].slug.as_str(), v[1].slug.as_str(), v[2].slug.as_str()), ("p", "n0", "n1"));
            assert!(note.starts_with("Shuffle on, partly used novels and favorites first"));
        }
        // One other novel, or none: nothing to mix.
        assert!(shuffle_stories(&mut (0..3).map(story).collect::<Vec<_>>()).is_none());
        assert!(shuffle_stories(&mut []).is_none());
    }

    fn map(states: &[&str]) -> ChapterMap {
        let chapters = states
            .iter()
            .enumerate()
            .map(|(i, s)| Entry { n: (i + 1).to_string(), s: s.to_string(), p: format!("/novel/x/ch-{}", i + 1), ..Default::default() })
            .collect();
        ChapterMap { groups: vec![StoredGroup { name: "g".into(), index: 1, chapters, unread: false }], ..Default::default() }
    }

    #[test]
    fn free_chapters_seen_used_override_the_default_ready() {
        let h = 3_600_000;
        let mut st = Story { free_per_period: Some(2), free_period_hours: Some(23), free_ready: true, free_available: Some(2), ..Default::default() };
        let t0 = 1_000 * h;
        // Nothing used: the page's reading stands.
        assert_eq!(st.free_view(true, Some(2), None, t0), (true, Some(2), None));
        st.note_free_use(t0);
        assert_eq!((st.free_ready, st.free_available), (true, Some(1)), "one of two left");
        assert!(!st.free_used_up(t0));
        st.note_free_use(t0 + 60_000);
        assert!(st.free_used_up(t0 + 60_000));
        assert_eq!((st.free_ready, st.free_available, st.free_at_ms), (false, Some(0), Some(t0 + 23 * h)));
        // The page still shows its default "2 Free Chapters": not believed.
        assert_eq!(st.free_view(true, Some(2), None, t0 + h), (false, Some(0), Some(t0 + 23 * h)));
        // A countdown on the page always wins.
        assert_eq!(st.free_view(false, None, Some(t0 + 22 * h), t0 + h), (false, Some(0), Some(t0 + 22 * h)));
        // Once the period is over, the page is believed again.
        assert_eq!(st.free_view(true, Some(2), None, t0 + 23 * h + 1), (true, Some(2), None));
        assert!(!st.free_used_up(t0 + 23 * h + 1));
        st.note_free_use(t0 + 24 * h);
        assert_eq!((st.free_used, st.free_used_at_ms), (Some(1), Some(t0 + 24 * h)), "a new period starts counting again");
    }

    #[test]
    fn gap_mode_rules() {
        let st = Story::default();
        let gappy = map(&["f", "l", "o", "l"]);
        let frontier = map(&["f", "o", "l", "l"]);
        assert!(gap_mode(true, &st, Some(&gappy)), "on by default when there's a gap");
        assert!(!gap_mode(false, &st, Some(&gappy)), "global switch off");
        assert!(!gap_mode(true, &st, None), "no grid read yet");
        assert!(!gap_mode(true, &st, Some(&frontier)), "no gap: the forward reader handles it");
        let off = Story { fill_gaps: Some(false), ..Default::default() };
        assert!(!gap_mode(true, &off, Some(&gappy)), "switched off for this novel");
        let on = Story { fill_gaps: Some(true), ..Default::default() };
        assert!(gap_mode(true, &on, Some(&frontier)), "switched on: oldest locked even without a gap");
        assert!(!gap_mode(true, &on, Some(&map(&["f", "o"]))), "nothing locked");
        let paused = Story { gap_paused: Some("x".into()), ..Default::default() };
        assert!(!gap_mode(true, &paused, Some(&gappy)), "stopped after an unconfirmed unlock");
    }
}
