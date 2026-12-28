//! Turns the app's snapshot into what the window shows: every label, tooltip
//! and share of a bar. Nothing here touches the window, so it's all testable.

use crate::fmt::{self, num, plural};
use crate::model::{Chapter, ChapterMap, Snapshot, Status, Story, Sync};
use crate::show::Show;
use crate::view::{free_now, View, FILTERS};
use crate::{forecast, log, plan, view};
use slint::{Color, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;

fn list<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

// ----------------------------------------------------------------- novels --

/// The current chapter's status: the app's own check first, then the chapter
/// list. "o" owned, "f" free, "l" locked, "" unknown.
fn cur_status(s: &Story) -> &str {
    match s.chapter_status.as_str() {
        "owned" => "o",
        "locked" if s.free_ready && !s.auto_unlock_on => "f",
        "locked" => "l",
        _ => s.map_status.as_deref().unwrap_or(""),
    }
}

struct Shares {
    f: u32,
    o: u32,
    l: u32,
    n: f32,
    pct: u32,
}

fn percent(part: u32, of: f32) -> u32 {
    (part as f32 / of * 100.0).round() as u32
}

fn shares(s: &Story) -> Option<Shares> {
    let (f, o, l) = (s.chapters_free?, s.chapters_owned?, s.chapters_locked?);
    let n = (f + o + l).max(1) as f32;
    Some(Shares { f, o, l, n, pct: percent(f + o, n) })
}

/// "~10 months left" on a novel, and what it's based on.
pub fn eta(snap: &Snapshot, s: &Story, now: i64) -> Option<(String, String)> {
    let goal = plan::run_goal(snap);
    let d = forecast::novel_days(s, snap.settings.fill_gaps, goal).filter(|&d| d > 0)?;
    Some((
        format!("~{} left", forecast::about(d)),
        format!(
            "Fully unlocked around {} at the earliest: {} locked, {} free every {}h, one run a day. Your novels share the {goal} reads a day, and new chapters push it back.",
            fmt::month_year(now + d * fmt::DAY),
            num(s.chapters_locked.unwrap_or(0)),
            s.per().unwrap_or(0),
            s.period(),
        ),
    ))
}

/// Whether "Fill the gaps" works on this novel right now.
pub fn fill_on(snap: &Snapshot, s: &Story) -> bool {
    snap.settings.fill_gaps && s.fill_gaps != Some(false)
}

/// "Waiting for the free chapter countdown" is written when a run finds none
/// ready, so it's left out once that countdown has ended.
fn note(s: &Story, now: i64) -> &str {
    let n = s.note.as_deref().unwrap_or("");
    if free_now(s, now) && n.ends_with("waiting for the free chapter countdown") { "" } else { n }
}

/// A placeholder cover: the novel's initials on its own color.
pub fn cover_colors(slug: &str) -> (Color, Color) {
    let h = slug.encode_utf16().fold(0u32, |h, c| (h * 31 + c as u32) % 360);
    // hsl(h 55% l) as hsv
    let hsl = |h: u32, l: f32| {
        let v = l + 0.55 * l.min(1.0 - l);
        Color::from_hsva(h as f32, 2.0 * (1.0 - l / v), v, 1.0)
    };
    (hsl(h, 0.5), hsl((h + 30) % 360, 0.22))
}

pub fn initials(s: &Story) -> String {
    s.name().split_whitespace().filter_map(|w| w.chars().next()).take(2).collect::<String>().to_uppercase()
}

/// One row, apart from the cover image and the countdowns.
pub fn story(snap: &Snapshot, s: &Story, now: i64, can_up: bool, up_tip: &str) -> crate::Story {
    let sh = shares(s);
    let eta = eta(snap, s, now);
    let (c1, c2) = cover_colors(&s.slug);
    let chapter = s.chapter_label.as_deref().filter(|c| !c.is_empty());
    let (label, title) = match chapter {
        Some(_) => (s.chapter_name.label.as_str(), s.chapter_name.title.as_str()),
        None => ("", "Continue Reading"),
    };
    let locked = s.next_locked || s.next_status.as_deref() == Some("l");
    let owned_next = !locked && matches!(s.next_status.as_deref(), Some("o" | "f"));
    let ahead = s.owned_ahead.unwrap_or(0);
    let per = s.per();
    // Shown when there's something to fill, or the user switched it on.
    let gaps = s.gap_count();
    let on = fill_on(snap, s);
    let stopped = s.gap_paused.as_deref().filter(|_| on);
    let show_gaps = !s.complete && snap.settings.fill_gaps && (gaps > 0 || s.fill_gaps == Some(true) || s.gap_paused.is_some());
    let first = s.first_locked.as_deref().filter(|f| !f.is_empty());
    let (a, b, c) = match stopped {
        Some(why) => (format!("Gap filling stopped: {why}. Switch on to retry."), String::new(), String::new()),
        None if on => ("Filling".into(), plural(gaps, "gap"), first.map(|f| format!("· next {f}")).unwrap_or_default()),
        None => (format!("{} · gap filling off", plural(gaps, "gap")), String::new(), String::new()),
    };
    crate::Story {
        slug: s.slug.as_str().into(),
        title: s.name().into(),
        title_tip: format!("Open {} in your browser", s.name()).into(),
        initials: initials(s).into(),
        c1,
        c2,
        enabled: s.enabled,
        favorite: s.favorite,
        fav_tip: if s.favorite {
            "Favorite: read before the other novels, also with Shuffle on. Click to remove"
        } else {
            "Make this a favorite: read before the other novels, also with Shuffle on"
        }
        .into(),
        pick: s.scan_pick,
        per: per.map(|n| format!("{n} free / {}h", s.period())).unwrap_or_default().into(),
        per_short: per.map(|n| format!("{n} / {}h", s.period())).unwrap_or_default().into(),
        per_tip: per.map(|n| format!("{} every {} hours", plural(n, "free chapter"), s.period())).unwrap_or_default().into(),
        total: s.total().map(|n| format!("{} chapters", num(n))).unwrap_or_default().into(),
        has_shares: sh.is_some(),
        free_count: sh.as_ref().map(|x| format!("{} free", num(x.f))).unwrap_or_default().into(),
        owned_count: sh.as_ref().map(|x| format!("{} owned", num(x.o))).unwrap_or_default().into(),
        locked_count: sh.as_ref().map(|x| format!("{} locked", num(x.l))).unwrap_or_default().into(),
        free_share: sh.as_ref().map_or(0.0, |x| x.f as f32 / x.n),
        owned_share: sh.as_ref().map_or(0.0, |x| x.o as f32 / x.n),
        place: match (&sh, s.place.filter(|&p| p > 0)) {
            (Some(x), Some(p)) => (p as f32 / x.n).min(1.0),
            _ => -1.0,
        },
        pct: sh.as_ref().map(|x| format!("{}%", x.pct)).unwrap_or_default().into(),
        pct_tip: sh
            .as_ref()
            .map(|x| {
                let left = eta.as_ref().map(|e| format!(". {}, at the earliest", e.0)).unwrap_or_default();
                format!("{}% of the novel is yours ({} free + {} owned), {} locked{left}", x.pct, x.f, x.o, x.l)
            })
            .unwrap_or_default()
            .into(),
        eta: eta.as_ref().map(|e| e.0.as_str()).unwrap_or("").into(),
        eta_tip: eta.as_ref().map(|e| e.1.as_str()).unwrap_or("").into(),
        cur: cur_status(s).into(),
        ch_label: label.into(),
        ch_title: title.into(),
        ch_tip: format!(
            "Open {}{} in your browser",
            chapter.unwrap_or(if s.chapter_url.is_some() { "this chapter" } else { "the novel's page" }),
            if s.pinned_start { " (your pick)" } else { "" }
        )
        .into(),
        pinned: s.pinned_start,
        next_icon: if locked { "l" } else if owned_next { s.next_status.as_deref().unwrap_or("") } else { "" }.into(),
        next_ahead: if owned_next && ahead > 1 { format!("{ahead} ahead") } else { String::new() }.into(),
        free_tip: [
            s.free_info.clone().filter(|t| !t.is_empty()),
            s.free_status.as_deref().filter(|t| !t.is_empty()).map(|t| format!("Novel page shows: {t}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
        .into(),
        today: match s.last_read_ms {
            _ if s.read_today > 0 => format!("{} read", s.read_today),
            Some(t) => fmt::time(t),
            None => String::new(),
        }
        .into(),
        today_tip: s.last_read_ms.map(|t| format!("Last read {}", fmt::full(t))).unwrap_or_default().into(),
        note: note(s, now).into(),
        gaps: show_gaps,
        gaps_stopped: stopped.is_some(),
        gaps_on: on && s.gap_paused.is_none(),
        gaps_a: a.into(),
        gaps_b: b.into(),
        gaps_c: c.into(),
        gaps_tip: match stopped {
            Some(why) => why,
            None if on => "Free chapters go to the oldest locked chapter first",
            None => "Free chapters go to the next chapter after where you are",
        }
        .into(),
        complete: s.complete,
        can_up,
        up_tip: up_tip.into(),
        ..Default::default()
    }
}

/// The parts of a row that change every second.
pub fn ticks(s: &Story, now: i64) -> crate::Ticks {
    let left = s.free_at_ms.filter(|&t| t > now).map(|t| t - now);
    let name = s.next_label.as_deref().filter(|l| !l.is_empty()).unwrap_or("Next chapter");
    let next = if s.next_locked || s.next_status.as_deref() == Some("l") {
        match left {
            Some(l) => format!("{name} · {}", fmt::dur(l)),
            None if s.free_ready => format!("{name} · free ready"),
            None => format!("{name} · locked"),
        }
    } else {
        match s.next_status.as_deref() {
            Some("f") => format!("{name} · free"),
            Some("o") => format!("{name} · owned"),
            _ => String::new(),
        }
    };
    let n = s.free_available.filter(|&n| n > 0).or(s.per()).unwrap_or(0);
    let free = if s.free_ready {
        format!("{} ready", if n > 1 { format!("{n} free") } else { "Free".into() })
    } else if let Some(l) = left {
        format!("{} {}", if s.next_locked { "Next free in" } else { "Free in" }, fmt::dur(l))
    } else if s.free_at_ms.is_some() {
        "Free ready".into()
    } else {
        String::new()
    };
    let bar = match left {
        Some(l) => (1.0 - l as f32 / (s.period() as f32 * 3_600_000.0)).max(0.02),
        None => (s.free_ready as u8) as f32,
    };
    // Whole pixels are all a 60 px bar can show.
    crate::Ticks { next: next.into(), free: free.into(), free_ready: s.free_ready, free_bar: (bar * 120.0).round() / 120.0 }
}

pub struct Rows {
    pub slugs: Vec<String>,
    pub rows: Vec<crate::Story>,
}

pub fn rows(snap: &Snapshot, v: &View, now: i64) -> Rows {
    let shown = view::view_stories(&snap.stories, v, now);
    // Reordering only makes sense while the list shows the reading order.
    let in_order = v.sort == "order" && shown.len() == snap.stories.len();
    let rows = shown
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let top = i == 0 || shown[i - 1].favorite != s.favorite;
            let tip = match (in_order, top && i > 0) {
                (false, _) => "To move novels, sort by Reading order and clear the search and filter",
                (_, true) => "Already first after the favorites",
                _ => "Move up",
            };
            story(snap, s, now, in_order && !top, tip)
        })
        .collect();
    Rows { slugs: shown.iter().map(|s| s.slug.clone()).collect(), rows }
}

/// The filter list with its counts, under its headings.
pub fn filters(snap: &Snapshot, now: i64) -> Vec<crate::Choice> {
    let mut out: Vec<crate::Choice> = Vec::new();
    let mut group = "";
    for f in FILTERS {
        if f.key == "ticked" && !snap.settings.scan_selected {
            continue;
        }
        if f.group != group {
            group = f.group;
            out.push(crate::Choice { key: "".into(), label: group.into(), header: true });
        }
        let n = snap.stories.iter().filter(|s| (f.test)(s, now)).count();
        out.push(crate::Choice { key: f.key.into(), label: format!("{} ({n})", f.label).into(), header: false });
    }
    out
}

/// What the ↑ / ↓ button says for this sort.
pub fn dir_tip(v: &View) -> String {
    let (asc, desc) = match v.sort.as_str() {
        "title" => ("A to Z", "Z to A"),
        "next" => ("Soonest first", "Latest first"),
        "read" => ("Oldest first", "Newest first"),
        _ => ("Fewest first", "Most first"),
    };
    let (now, then) = if v.dir == 1 { (asc, desc) } else { (desc, asc) };
    format!("{now}. Click for {}", then.to_lowercase())
}

/// Says what's hidden, and that hidden ticks still count for the scans.
pub fn view_info(snap: &Snapshot, v: &View, shown: &[String]) -> String {
    if v.query.trim().is_empty() && v.filter == "all" {
        return String::new();
    }
    let ticks = match snap.settings.scan_selected {
        true => snap.stories.iter().filter(|s| s.scan_pick && !shown.contains(&s.slug)).count(),
        false => 0,
    };
    let hidden = match ticks {
        0 => String::new(),
        1 => " · 1 ticked novel is hidden but still scanned".into(),
        n => format!(" · {n} ticked novels are hidden but still scanned"),
    };
    format!("{} of {} shown{hidden}", shown.len(), snap.stories.len())
}

pub fn no_match(v: &View) -> String {
    match v.query.trim() {
        "" => "No novels match this filter.".into(),
        q => format!("No novels match “{q}”{}.", if v.filter != "all" { " with this filter" } else { "" }),
    }
}

pub fn list_eta(snap: &Snapshot) -> (String, String) {
    let goal = plan::run_goal(snap);
    let f = forecast::list_forecast(&snap.stories, snap.settings.fill_gaps, goal);
    if f.left == 0 {
        return Default::default();
    }
    let who = if f.counted == 1 { "1 novel".into() } else { format!("All {} novels", f.counted) };
    let skipped = match f.skipped {
        0 => String::new(),
        n => format!(
            " {} counted: no chapter list or free timer yet, or Auto Unlock is on.",
            if n == 1 { "1 novel isn't".into() } else { format!("{n} novels aren't") }
        ),
    };
    (
        format!("{who}: ~{} at the earliest", forecast::about(f.days)),
        format!(
            "{} chapters left to unlock in the novels that are switched on, at up to {goal} a day. New chapters push it back.{skipped}",
            num(f.left)
        ),
    )
}

// ------------------------------------------------------------------ today --

pub struct Today {
    pub prog: u32,
    pub goal: u32,
    pub all_done: bool,
    pub share: f32,
    pub missions: Vec<crate::Mission>,
    /// How full each mission's bar is.
    pub fills: Vec<f32>,
}

/// Missions, exactly as the rewards page shows them (2/2, 5/5, 10/10).
/// While a run is animated they follow its cards: `show` at the time `t`.
pub fn today(st: &Status, show: Option<(&Show, f64)>) -> Today {
    let run = show.and_then(|(s, t)| Some((s, t, s.tally(t)?)));
    // Steps a bar can take, so that it isn't drawn again for less than a pixel.
    let fine = |x: f32| if run.is_some() { (x.min(1.0) * 500.0).round() / 500.0 } else { x.min(1.0) };
    let mut missions = match st.missions.is_empty() {
        false => st.missions.clone(),
        true => [2, 5, 10].map(|t| crate::model::Mission { target: t, total: t, ..Default::default() }).to_vec(),
    };
    let mut live = vec![false; missions.len()];
    if let Some((s, t, now)) = &run {
        for (m, live) in missions.iter_mut().zip(&mut live) {
            let goal = m.goal();
            *live = s.cut(goal as usize, *t).is_some();
            // Without its own step it was redeemed some other way.
            m.redeemed = s.opened(goal as usize, *t).unwrap_or(m.redeemed);
            m.progress = if m.redeemed || *live { goal } else { now.read as u32 };
            m.can_redeem = !m.redeemed && m.progress >= goal;
        }
    }
    let goal = missions.iter().map(|m| m.goal()).max().unwrap_or(10).max(1);
    let prog = run.as_ref().map(|r| r.2.read as u32).or(missions.iter().map(|m| m.done()).max()).unwrap_or(0).min(goal);
    let part = |of: u32, done: u32| fine(run.as_ref().map_or(done as f32, |r| r.2.sum) / of.max(1) as f32);
    Today {
        prog,
        goal,
        share: part(goal, prog),
        all_done: !st.missions.is_empty() && missions.iter().all(|m| m.redeemed),
        fills: missions.iter().map(|m| if m.redeemed || m.can_redeem { 1.0 } else { part(m.goal(), m.done()) }).collect(),
        missions: missions
            .iter()
            .zip(live)
            .map(|(m, live)| {
                let t = m.goal();
                let p = m.done().min(t);
                let state = if m.redeemed { "Redeemed".into() } else if m.can_redeem { "Ready to redeem".into() } else { format!("{} to go", t - p) };
                crate::Mission {
                    goal: t as i32,
                    count: format!("{p}/{t}").into(),
                    tip: format!("Read {t} new chapters: {state}").into(),
                    state: state.into(),
                    done: m.redeemed,
                    claim: m.can_redeem && !m.redeemed,
                    live,
                    reward: if m.reward > 0 { m.reward.to_string() } else { String::new() }.into(),
                }
            })
            .collect(),
    }
}

pub fn checked_in(st: &Status, now: i64) -> bool {
    st.reset_at_ms.is_some_and(|r| st.checkin_for_reset == Some(r) && now < r)
}

pub struct Streak {
    pub tier: String,
    pub day: String,
    pub of: String,
    pub share: f32,
    pub sub: String,
    pub days: Vec<crate::StreakDay>,
}

/// The rewards page's streak tier and the next streak rewards.
pub fn streak(st: &Status) -> Option<Streak> {
    let text = st.streak.as_deref()?;
    let (a, b) = text.split_once('/')?;
    let day: u32 = a.trim_end().rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    let of: u32 = b.trim_start().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    let bonus = st.streak_rewards.iter().find(|r| r.label == "BONUS");
    let left = of.saturating_sub(day);
    Some(Streak {
        tier: st.streak_tier.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "Check-in streak".into()),
        day: day.to_string(),
        of: of.to_string(),
        share: (day as f32 / of.max(1) as f32).min(1.0),
        sub: match left {
            0 => "Streak complete".into(),
            n => format!("{} to finish{}", plural(n, "day"), bonus.map(|b| format!(" · bonus on day {}", b.day)).unwrap_or_default()),
        },
        days: st
            .streak_rewards
            .iter()
            .take(5)
            .map(|r| {
                let (now, bonus) = (r.label == "TODAY", r.label == "BONUS");
                crate::StreakDay {
                    day: format!("Day {}", r.day).into(),
                    keys: r.keys.to_string().into(),
                    label: if now { "Today" } else if bonus { "Bonus" } else { "keys" }.into(),
                    now,
                    bonus,
                    tip: format!("Day {}: {} keys{}", r.day, r.keys, if bonus { " (bonus)" } else { "" }).into(),
                }
            })
            .collect(),
    })
}

pub struct KeyGoal {
    pub text: String,
    pub tip: String,
    pub set: bool,
    pub reached: bool,
    pub share: f32,
}

pub fn key_goal(snap: &Snapshot, now: i64) -> KeyGoal {
    let Some(g) = forecast::goal_forecast(&snap.settings, &snap.status, now) else {
        return KeyGoal {
            text: "Set a key goal".into(),
            tip: "Pick how many keys you want to hold, and see roughly when you get there".into(),
            set: false,
            reached: false,
            share: 0.0,
        };
    };
    let when = match g.at {
        Some(at) => format!("~{}", fmt::short_date(at, at - now > 300 * fmt::DAY)),
        None => "no date yet".into(),
    };
    let state = match g.left {
        Some(0) => "reached".into(),
        None => "keys not read yet".into(),
        Some(left) => format!("{} to go · {when}", num(left)),
    };
    let based = g.avg.map(|a| format!("Based on {:.1} keys a day over the last {}. ", a.rate, plural(a.days as u64, "full day")));
    KeyGoal {
        text: format!("Goal {} · {state}", num(g.goal)),
        tip: format!("{}Counts the keys you hold, so spending some moves the date back. Click to change.", based.unwrap_or_default()),
        set: true,
        reached: g.left == Some(0),
        share: g.share as f32,
    }
}

/// Free chapters on the way in the novels that are switched on.
pub fn coming(snap: &Snapshot) -> u32 {
    let on = snap.stories.iter().filter(|s| s.enabled && !s.auto_unlock_on);
    on.filter(|s| !s.free_ready && s.free_at_ms.is_some()).map(|s| s.per().unwrap_or(1)).sum()
}

pub fn next_unlock(snap: &Snapshot, now: i64) -> Option<i64> {
    snap.stories.iter().filter(|s| s.enabled && !s.auto_unlock_on).filter_map(|s| s.free_at_ms).filter(|&t| t > now).min()
}

pub fn phase(snap: &Snapshot, now: i64) -> String {
    let st = &snap.status;
    if st.running {
        return st.phase.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| "Working…".into());
    }
    if snap.settings.paused {
        return "Paused".into();
    }
    match st.last_run_ms.filter(|&t| t > 0) {
        Some(t) => format!("{} · {}", st.last_result.as_deref().filter(|r| !r.is_empty()).unwrap_or("Last run"), fmt::ago(t, now)),
        None => "Idle".into(),
    }
}

#[derive(Default, Clone, PartialEq, Debug)]
pub struct Banner {
    pub text: String,
    pub kind: &'static str,
    pub button: &'static str,
    pub action: &'static str,
}

/// Stopped, then signed out, then an update to install, then paused.
pub fn banner(snap: &Snapshot) -> Banner {
    let st = &snap.status;
    if let Some(h) = st.halted.as_deref().filter(|h| !h.is_empty()) {
        return Banner { text: h.into(), kind: "bad", button: "Resume", action: "clear-halt" };
    }
    if st.logged_in == Some(false) {
        let text = st.login_note.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "Sign in to Wuxiaworld to start checking in.".into());
        return Banner { text, kind: "warn", button: "Sign in", action: "sign-in" };
    }
    if let Some(v) = st.update_available.as_deref().filter(|_| snap.settings.manual_updates) {
        return Banner { text: format!("Version {v} is ready."), kind: "warn", button: "Install", action: "install-update" };
    }
    if snap.settings.paused {
        return Banner { text: "Paused. No check-ins or reward checks until you resume.".into(), kind: "warn", ..Default::default() };
    }
    Banner::default()
}

pub fn who(st: &Status) -> String {
    match (st.logged_in, st.user_name.as_deref().filter(|n| !n.is_empty())) {
        (Some(true), Some(n)) => format!("Signed in as {n}"),
        (Some(true), None) => "Signed in".into(),
        (Some(false), _) => "Not signed in".into(),
        (None, _) => "Waiting for first check".into(),
    }
}

/// The line in Settings about syncing.
pub fn sync_text(s: &Sync, now: i64) -> String {
    if s.connecting {
        return "Approve it in your browser…".into();
    }
    if let Some(p) = &s.problem {
        return p.clone();
    }
    match (s.connected, s.last_ms) {
        (false, _) if s.available => "Not connected".into(),
        (false, _) => "Not set up in this version yet".into(),
        (true, None) => "Syncing…".into(),
        (true, Some(t)) if s.others.is_empty() => format!("Synced {}. Connect your other computer too", fmt::ago(t, now)),
        (true, Some(t)) => format!("Synced {} with your {}", fmt::ago(t, now), s.others.join(" and ")),
    }
}

// --------------------------------------------------------------- activity --

pub fn log_rows(st: &Status, open: &[i64], now: i64) -> Vec<crate::LogRow> {
    let mut out = Vec::new();
    let mut day = String::new();
    let mut odd = false;
    for it in log::items(&st.log, st.running) {
        let label = fmt::day_label(it.at, now);
        if label != day {
            out.push(crate::LogRow { day: true, text: label.to_uppercase().into(), ..Default::default() });
            day = label;
            odd = false;
        }
        let opened = it.run.is_some_and(|r| open.contains(&r));
        let mut lines = Vec::new();
        if !opened && it.more > 0 {
            lines.push(crate::LogLine { text: plural(it.more as u64, "earlier warning").into(), level: "warn".into(), tip: SharedString::new() });
        }
        for e in if opened { &it.lines } else { &it.alerts } {
            lines.push(crate::LogLine { text: e.msg.as_str().into(), level: e.level.as_str().into(), tip: fmt::time_s(e.at).into() });
        }
        out.push(crate::LogRow {
            day: false,
            stamp: fmt::stamp(it.at).into(),
            stamp_tip: fmt::full(it.at).into(),
            kind: it.kind.as_str().into(),
            text: it.text.as_str().into(),
            tip: it.title.as_str().into(),
            level: it.level.as_str().into(),
            run: it.run.map(|r| r.to_string()).unwrap_or_default().into(),
            can_open: !it.lines.is_empty(),
            open: opened,
            lines: list(lines),
            odd,
        });
        odd = !odd;
    }
    out
}

// ------------------------------------------------------------ chapter list --

fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r.find('/').map_or("", |i| &r[i..]));
    rest.split(['?', '#']).next().unwrap_or("").trim_end_matches('/')
}

/// Is this the chapter the novel is at?
pub fn is_current(s: &Story, c: &Chapter) -> bool {
    match path_of(s.chapter_url.as_deref().unwrap_or("")) {
        "" => !s.chapter_name.label.is_empty() && c.label() == s.chapter_name.label,
        cur => c.p.trim_end_matches('/') == cur,
    }
}

pub struct GridHead {
    pub count: String,
    pub free: String,
    pub owned: String,
    pub locked: String,
    pub free_share: f32,
    pub owned_share: f32,
    pub pct: String,
    pub pct_sub: String,
    pub locked_pct: String,
}

pub fn grid_head(map: &ChapterMap) -> Option<GridHead> {
    let all = map.groups.iter().flat_map(|g| &g.chapters);
    let (mut f, mut o, mut l) = (0u32, 0u32, 0u32);
    for c in all {
        match c.s.as_str() {
            "f" => f += 1,
            "o" => o += 1,
            _ => l += 1,
        }
    }
    let total = f + o + l;
    if total == 0 {
        return None;
    }
    let n = total as f32;
    Some(GridHead {
        count: format!("{} chapters · {} groups", num(total), map.groups.len()),
        free: format!("{} free", num(f)),
        owned: format!("{} owned", num(o)),
        locked: format!("{} locked", num(l)),
        free_share: f as f32 / n,
        owned_share: o as f32 / n,
        pct: format!("{}%", percent(f + o, n)),
        pct_sub: format!("yours · {}% free + {}% owned", percent(f, n), percent(o, n)),
        locked_pct: format!("{}%", percent(l, n)),
    })
}

/// "Reading Ch. 512 · next free in 3:12:09"
pub fn grid_reading(s: &Story, now: i64) -> String {
    let at = Some(s.chapter_name.label.as_str()).filter(|l| !l.is_empty()).or(s.chapter_label.as_deref()).filter(|l| !l.is_empty());
    let free = s.free_at_ms.filter(|&t| t > now).map(|t| format!(" · next free in {}", fmt::dur(t - now)));
    format!("Reading {}{}", at.unwrap_or("–"), free.unwrap_or_default())
}

fn state_name(s: &str) -> &'static str {
    match s {
        "o" => "Owned",
        "f" => "Free",
        _ => "Locked",
    }
}

pub fn chapter_tip(c: &Chapter) -> String {
    let label = c.label();
    format!("{} · {}", if label.is_empty() { &c.t } else { &label }, state_name(&c.s))
}

pub const SQUARE: u32 = 9;
pub const GAP: u32 = 2;

pub fn squares_per_line(width: f32) -> usize {
    (((width + GAP as f32) / (SQUARE + GAP) as f32) as usize).max(1)
}

/// A closed group's chapters as small squares, drawn at the screen's scale.
fn squares(chapters: &[&Chapter], gold: impl Fn(&Chapter) -> bool, marks: impl Fn(&Chapter) -> Option<[u8; 3]>, cols: usize, scale: f32) -> (slint::Image, f32, f32) {
    let lines = chapters.len().div_ceil(cols).max(1);
    let px = |v: usize| (v as f32 * scale).round() as usize;
    let step = (SQUARE + GAP) as usize;
    let (lw, lh) = (cols * step - GAP as usize, lines * step - GAP as usize);
    let (w, h) = (px(lw).max(1), px(lh).max(1));
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w as u32, h as u32);
    let data = buf.make_mut_slice();
    for (i, c) in chapters.iter().enumerate() {
        let (x, y) = (i % cols * step, i / cols * step);
        let (r, g, b, a) = match c.s.as_str() {
            "o" => (62, 224, 161, 140),
            "f" => (255, 255, 255, 217),
            _ if gold(c) => (252, 211, 77, 235),
            _ => (255, 122, 69, 115),
        };
        let ring = marks(c);
        let (x0, x1, y0, y1) = (px(x), px(x + SQUARE as usize).min(w), px(y), px(y + SQUARE as usize).min(h));
        let edge = if ring.is_some() { (2.0 * scale).round() as usize } else { 0 };
        for yy in y0..y1 {
            for xx in x0..x1 {
                let corner = (xx == x0 || xx == x1 - 1) && (yy == y0 || yy == y1 - 1);
                let on_ring = xx < x0 + edge || xx >= x1 - edge || yy < y0 + edge || yy >= y1 - edge;
                data[yy * w + xx] = match ring {
                    Some([r, g, b]) if on_ring => slint::Rgba8Pixel { r, g, b, a: if corner { 100 } else { 255 } },
                    _ => slint::Rgba8Pixel { r, g, b, a: if corner { a / 3 } else { a } },
                };
            }
        }
    }
    (slint::Image::from_rgba8(buf), w as f32 / scale, h as f32 / scale)
}

pub struct GridLook<'a> {
    pub newest: bool,
    pub open: &'a [String],
    pub width: f32,
    pub scale: f32,
    /// Chapters chosen or being unlocked, by path.
    pub marks: &'a HashMap<String, Mark>,
    /// The groups' squares as last drawn.
    pub drawn: &'a RefCell<HashMap<usize, (String, (slint::Image, f32, f32))>>,
}

/// How a chapter is shown while it's chosen for unlocking, and after.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mark {
    /// Gold; it gets or loses that after `delay` ms.
    pub gold: bool,
    pub delay: i32,
    /// The site didn't unlock it.
    pub bad: bool,
    /// Drawn on its own right now, so its place is empty.
    pub gone: bool,
    /// The green wave passes it after this many ms.
    pub wave: Option<i32>,
}

/// Tiles in a line, and how wide each is.
fn columns(width: f32) -> (usize, f32) {
    let cols = (((width + 5.0) / 195.0) as usize).max(2);
    (cols, ((width + 2.0 - 5.0 * (cols - 1) as f32) / cols as f32).max(1.0))
}

pub fn tile_width(width: f32) -> f32 {
    columns(width).1
}

/// Where a chapter is in the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// The line of the list it's in, and about how far down that is.
    pub line: usize,
    pub top: f32,
    /// Its place in that line.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// A square of a closed group.
    pub small: bool,
    pub text: String,
    pub sub: String,
}

/// Its place, given the lines' looks.
pub fn spot(map: &ChapterMap, look: &GridLook, path: &str) -> Option<Spot> {
    let (cols, w) = columns(look.width);
    let per = squares_per_line(look.width);
    let (mut line, mut top) = (0, 0.0);
    let order: Vec<&crate::model::Group> = if look.newest { map.groups.iter().rev().collect() } else { map.groups.iter().collect() };
    for g in order {
        let (n, open) = (g.chapters.len(), look.open.contains(&g.name));
        let at = g.chapters.iter().position(|c| c.p == path).map(|i| if look.newest { n - 1 - i } else { i });
        (line, top) = (line + 1, top + 36.0);
        if let Some(i) = at {
            let c = g.chapters.iter().find(|c| c.p == path)?;
            if !open {
                let step = (SQUARE + GAP) as f32;
                let (x, y) = (10.0 + (i % per) as f32 * step, (i / per) as f32 * step);
                return Some(Spot { line, top, x, y, w: SQUARE as f32, h: SQUARE as f32, small: true, text: String::new(), sub: String::new() });
            }
            let (text, sub) = names(c);
            return Some(Spot { line: line + i / cols, top: top + (i / cols) as f32 * 43.0, x: 10.0 + (i % cols) as f32 * (w + 5.0), y: 0.0, w, h: 38.0, small: false, text, sub });
        }
        if n == 0 {
            top += 11.0;
        } else if open {
            line += n.div_ceil(cols);
            top += n.div_ceil(cols) as f32 * 43.0 + 12.0;
        } else {
            line += 1;
            top += (n.div_ceil(per) as u32 * (SQUARE + GAP) - GAP) as f32 + 17.0;
        }
    }
    None
}

/// A tile's two lines.
fn names(c: &Chapter) -> (String, String) {
    let label = c.label();
    let text = if label.is_empty() { c.t.clone() } else { label.clone() };
    let sub = if c.sp == Some(true) { "(Spoiler Title)".into() } else if label.is_empty() { String::new() } else { c.t.clone() };
    (text, sub)
}

/// The locked chapters from this one on, in story order.
pub fn locked_from<'a>(map: &'a ChapterMap, path: &str) -> Vec<&'a Chapter> {
    let all = map.groups.iter().flat_map(|g| &g.chapters);
    all.skip_while(|c| c.p != path).filter(|c| is_locked(c)).collect()
}

pub fn is_locked(c: &Chapter) -> bool {
    !matches!(c.s.as_str(), "o" | "f")
}

/// "Ch. 31 to 42" and "2 owned skipped", for the chapters chosen.
pub fn chosen(map: &ChapterMap, list: &[&Chapter]) -> (String, String) {
    let (Some(a), Some(b)) = (list.first(), list.last()) else { return Default::default() };
    let name = |c: &Chapter| names(c).0;
    let range = match a.p == b.p {
        true => name(a),
        false if name(a).starts_with("Ch. ") && name(b).starts_with("Ch. ") => format!("{} to {}", name(a), b.n),
        false => format!("{} to {}", name(a), name(b)),
    };
    let all = map.groups.iter().flat_map(|g| &g.chapters);
    let between: Vec<&Chapter> = all.skip_while(|c| c.p != a.p).take_while(|c| c.p != b.p).filter(|c| !is_locked(c)).collect();
    let word = if between.iter().all(|c| c.s == "o") { "owned" } else { "open" };
    (range, if between.is_empty() { String::new() } else { format!("{} {word} skipped", between.len()) })
}

pub fn label_of(map: &ChapterMap, path: &str) -> String {
    map.groups.iter().flat_map(|g| &g.chapters).find(|c| c.p == path).map(|c| names(c).0).unwrap_or_default()
}

/// The chapter list as lines: a heading per group, then one image of squares
/// (closed) or lines of tiles (open). Also how far down the first open group is.
pub fn grid_lines(snap: &Snapshot, s: &Story, map: &ChapterMap, look: &GridLook) -> (Vec<crate::GridLine>, f32) {
    // The next gap: the oldest locked chapter, when gap filling is on.
    let gap = match fill_on(snap, s) && s.gap_paused.is_none() && !s.complete {
        true => map.groups.iter().flat_map(|g| &g.chapters).find(|c| c.s == "l"),
        false => None,
    };
    let is_gap = |c: &Chapter| gap.is_some_and(|g| std::ptr::eq(g, c));
    let mut out = Vec::new();
    let (mut y, mut at) = (0.0, None);
    let mut order: Vec<usize> = (0..map.groups.len()).collect();
    if look.newest {
        order.reverse();
    }
    for i in order {
        let g = &map.groups[i];
        let mut chapters: Vec<&Chapter> = g.chapters.iter().collect();
        if look.newest {
            chapters.reverse();
        }
        let count = |k: &str| g.chapters.iter().filter(|c| c.s == k).count() as u32;
        let (f, o) = (count("f"), count("o"));
        let l = g.chapters.len() as u32 - f - o;
        let n = g.chapters.len().max(1) as f32;
        let open = look.open.contains(&g.name);
        let range = match (g.chapters.first(), g.chapters.last()) {
            (Some(a), Some(b)) if !a.n.is_empty() && !b.n.is_empty() => format!("Ch. {}–{} · ", a.n, b.n),
            (Some(a), Some(b)) if !a.label().is_empty() && !b.label().is_empty() => format!("{} – {} · ", a.label(), b.label()),
            _ => String::new(),
        };
        let part = |n: u32, word: &str| if n > 0 { format!("{n} {word} · ") } else { String::new() };
        let pct = percent(f + o, n);
        if open && at.is_none() {
            at = Some(y);
        }
        out.push(crate::GridLine {
            kind: "head".into(),
            last: chapters.is_empty(),
            group: i as i32,
            index: g.index.to_string().into(),
            name: g.name.as_str().into(),
            open,
            info: if g.unread { "not read yet".into() } else { format!("{range}{}{}{l} locked", part(f, "free"), part(o, "owned")) }.into(),
            share: format!("{pct}% owned").into(),
            none: pct == 0,
            free_share: f as f32 / n,
            owned_share: o as f32 / n,
            ..Default::default()
        });
        y += 36.0;
        if chapters.is_empty() {
            y += 11.0;
            continue;
        }
        if !open {
            let ring = |c: &Chapter| {
                if is_gap(c) {
                    Some([59, 156, 255])
                } else if is_current(s, c) {
                    Some([255, 255, 255])
                } else {
                    None
                }
            };
            let gold = |c: &Chapter| look.marks.get(&c.p).is_some_and(|m| m.gold);
            let per = squares_per_line(look.width);
            // Drawn again only if one of them looks different now.
            let mut as_is = format!("{per} {} ", look.scale);
            for c in &chapters {
                as_is.push(match c.s.as_str() { "o" => 'o', "f" => 'f', _ if gold(c) => 'g', _ => 'l' });
                as_is.push_str(ring(c).map_or("", |r| if r[0] == 255 { "!" } else { "?" }));
            }
            let mut drawn = look.drawn.borrow_mut();
            if drawn.get(&i).is_none_or(|d| d.0 != as_is) {
                drawn.insert(i, (as_is, squares(&chapters, gold, ring, per, look.scale)));
            }
            let (img, w, h) = drawn[&i].1.clone();
            out.push(crate::GridLine { kind: "squares".into(), last: true, group: i as i32, squares: img, squares_w: w, squares_h: h, ..Default::default() });
            y += h + 17.0;
            continue;
        }
        let cols = columns(look.width).0;
        let lines = chapters.chunks(cols).count();
        for (j, chunk) in chapters.chunks(cols).enumerate() {
            let mut tiles: Vec<crate::Tile> = chunk
                .iter()
                .map(|c| {
                    let long = match (&c.h, c.n.as_str()) {
                        (Some(h), _) if !h.is_empty() => h.clone(),
                        (_, "") => String::new(),
                        (_, n) => format!("Chapter {n}"),
                    };
                    let sep = if !long.is_empty() && !c.t.is_empty() { ": " } else { "" };
                    let (text, sub) = names(c);
                    let m = look.marks.get(&c.p).copied().unwrap_or_default();
                    crate::Tile {
                        text: text.into(),
                        sub: sub.into(),
                        state: if !is_locked(c) { c.s.as_str() } else if m.bad { "b" } else { "l" }.into(),
                        path: c.p.as_str().into(),
                        gold: m.gold,
                        delay: m.delay,
                        gone: m.gone,
                        wave: m.wave.is_some(),
                        wait: m.wave.unwrap_or(0),
                        cur: is_current(s, c),
                        gap: is_gap(c),
                        spoiler: c.sp == Some(true),
                        tip: format!("{long}{sep}{} · {}", c.t, state_name(&c.s)).into(),
                    }
                })
                .collect();
            // Empty places keep the last line's tiles the same width.
            tiles.resize(cols, crate::Tile::default());
            let last = j + 1 == lines;
            out.push(crate::GridLine { kind: "tiles".into(), last, group: i as i32, tiles: list(tiles), ..Default::default() });
            y += if last { 55.0 } else { 43.0 };
        }
    }
    (out, at.unwrap_or(0.0))
}

/// The chapter under a point in a closed group's squares.
pub fn square_at<'a>(map: &'a ChapterMap, group: usize, newest: bool, width: f32, x: f32, y: f32) -> Option<&'a Chapter> {
    let ch = &map.groups.get(group)?.chapters;
    let step = (SQUARE + GAP) as f32;
    let cols = squares_per_line(width);
    let (col, line) = ((x / step) as usize, (y / step) as usize);
    if x < 0.0 || y < 0.0 || col >= cols {
        return None;
    }
    let i = line * cols + col;
    if newest { ch.len().checked_sub(i + 1).map(|i| &ch[i]) } else { ch.get(i) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> ChapterMap {
        let chapters = |from: u32, states: &str| -> Vec<serde_json::Value> {
            states.chars().enumerate().map(|(i, s)| json!({ "n": (from + i as u32).to_string(), "t": "Cats", "s": s.to_string(), "p": format!("/{}", from + i as u32) })).collect()
        };
        serde_json::from_value(json!({ "groups": [
            { "name": "A", "index": 1, "chapters": chapters(1, "ffolllolll") },
            { "name": "None", "index": 2, "chapters": [] },
            { "name": "B", "index": 3, "chapters": chapters(11, &"l".repeat(130)) },
            { "name": "C", "index": 4, "chapters": chapters(141, "lll") },
        ] })).unwrap()
    }

    #[test]
    fn sync_line_says_where_it_stands() {
        let now = 10 * 60_000;
        let mut s = Sync { available: true, ..Default::default() };
        assert_eq!(sync_text(&s, now), "Not connected");
        s.connecting = true;
        assert_eq!(sync_text(&s, now), "Approve it in your browser…");
        s = Sync { available: true, connected: true, ..Default::default() };
        assert_eq!(sync_text(&s, now), "Syncing…");
        s.last_ms = Some(now - 2 * 60_000);
        assert_eq!(sync_text(&s, now), "Synced 2 min ago. Connect your other computer too");
        s.others = vec!["Mac".into()];
        assert_eq!(sync_text(&s, now), "Synced 2 min ago with your Mac");
        s.problem = Some("Your Dropbox is full".into());
        assert_eq!(sync_text(&s, now), "Your Dropbox is full");
    }

    #[test]
    fn the_next_locked_chapters_skip_open_ones() {
        let m = grid();
        let l = locked_from(&m, "/5");
        assert_eq!(l.iter().take(4).map(|c| c.n.as_str()).collect::<Vec<_>>(), ["5", "6", "8", "9"]);
        assert_eq!(l.len(), 5 + 130 + 3);
        assert_eq!(chosen(&m, &l[..3]), ("Ch. 5 to 8".into(), "1 owned skipped".into()));
        assert_eq!(chosen(&m, &l[..1]), ("Ch. 5".into(), String::new()));
        assert!(locked_from(&m, "/nowhere").is_empty());
    }

    #[test]
    fn a_chapters_place_agrees_with_the_lines() {
        let m = grid();
        let s = snap(json!([{ "slug": "a" }]), json!({}), json!({}));
        for newest in [true, false] {
            for open in [vec!["B".to_string()], vec!["A".into(), "C".into()]] {
                let (marks, drawn) = Default::default();
                let look = GridLook { newest, open: &open, width: 800.0, scale: 1.0, marks: &marks, drawn: &drawn };
                let (lines, at) = grid_lines(&s, &s.stories[0], &m, &look);
                for c in m.groups.iter().flat_map(|g| &g.chapters) {
                    let p = spot(&m, &look, &c.p).unwrap();
                    let l = &lines[p.line];
                    assert_eq!(l.kind, if p.small { "squares" } else { "tiles" });
                    if p.small {
                        let found = square_at(&m, l.group as usize, newest, 800.0, p.x - 10.0 + 1.0, p.y + 1.0);
                        assert_eq!(found.map(|f| f.p.as_str()), Some(c.p.as_str()));
                    } else {
                        let col = ((p.x - 10.0) / (p.w + 5.0)).round() as usize;
                        assert_eq!(slint::Model::row_data(&l.tiles, col).unwrap().path, c.p);
                    }
                }
                // The first open group's first tile is right under its heading.
                let g = if newest { m.groups.iter().rev().find(|g| open.contains(&g.name)) } else { m.groups.iter().find(|g| open.contains(&g.name)) }.unwrap();
                let c = if newest { g.chapters.last() } else { g.chapters.first() }.unwrap();
                assert_eq!(spot(&m, &look, &c.p).unwrap().top, at + 36.0);
            }
        }
    }
    use serde_json::json;

    fn snap(stories: serde_json::Value, settings: serde_json::Value, status: serde_json::Value) -> Snapshot {
        Snapshot::parse(json!({ "stories": stories, "settings": settings, "status": status, "now": 1000 })).unwrap()
    }

    #[test]
    fn rows_say_what_the_web_rows_said() {
        let s = snap(
            json!([
                {"slug":"a","title":"Alpha Beta","enabled":true,"favorite":true,"chapterStatus":"owned","chapterLabel":"Chapter 5: Dawn","chapterName":{"label":"Ch. 5","title":"Dawn"},
                 "nextStatus":"o","nextLabel":"Ch. 6","ownedAhead":3,"chaptersFree":50,"chaptersOwned":25,"chaptersLocked":25,"totalChapters":1234,"freePerPeriod":2,"place":50},
                {"slug":"b","enabled":true,"nextLocked":true,"freeAtMs":61_000,"note":"Ch. 9: waiting for the free chapter countdown","gaps":1,"firstLocked":"Ch. 3"},
                {"slug":"c","enabled":true,"freeReady":true,"freeAvailable":2,"note":"Ch. 9: waiting for the free chapter countdown"}
            ]),
            json!({"fillGaps":true}),
            json!({}),
        );
        let r = rows(&s, &View::default(), 1000).rows;
        assert_eq!((r[0].total.as_str(), r[0].pct.as_str(), r[0].place), ("1,234 chapters", "75%", 0.5));
        assert_eq!((r[0].next_ahead.as_str(), r[0].per.as_str(), r[0].initials.as_str()), ("3 ahead", "2 free / 23h", "AB"));
        assert_eq!((r[1].ch_title.as_str(), r[1].gaps_b.as_str(), r[1].gaps_c.as_str()), ("Continue Reading", "1 gap", "· next Ch. 3"));
        assert!(r[1].note.contains("waiting") && r[2].note.is_empty(), "the note goes once a chapter is ready");
        // The first after the favorites can't move up; the next one can.
        assert_eq!((r[0].can_up, r[1].can_up, r[2].can_up), (false, false, true));
        let t: Vec<_> = s.stories.iter().map(|x| ticks(x, 1000)).collect();
        assert_eq!(t[0].next, "Ch. 6 · owned");
        assert_eq!((t[1].next.as_str(), t[1].free.as_str()), ("Next chapter · 0:01:00", "Next free in 0:01:00"));
        assert_eq!((t[2].free.as_str(), t[2].free_bar), ("2 free ready", 1.0));
        // Not while sorted or searched.
        let v = View { sort: "title".into(), ..Default::default() };
        assert!(rows(&s, &v, 1000).rows.iter().all(|r| !r.can_up));
    }

    #[test]
    fn missions_streak_and_banner() {
        let s = snap(
            json!([]),
            json!({"paused":true}),
            json!({"missions":[{"target":2,"total":2,"progress":2,"redeemed":true,"reward":1},{"target":5,"total":5,"progress":5,"canRedeem":true},{"target":10,"total":10,"progress":7}],
                   "streak":"8/28","streakRewards":[{"day":8,"keys":5,"label":"TODAY"},{"day":14,"keys":20,"label":"BONUS"}],"loggedIn":true}),
        );
        let t = today(&s.status, None);
        assert_eq!((t.prog, t.goal, t.all_done), (7, 10, false));
        assert_eq!(t.missions.iter().map(|m| m.state.to_string()).collect::<Vec<_>>(), ["Redeemed", "Ready to redeem", "3 to go"]);
        let k = streak(&s.status).unwrap();
        assert_eq!((k.day.as_str(), k.of.as_str(), k.sub.as_str()), ("8", "28", "20 days to finish · bonus on day 14"));
        assert!(banner(&s).text.starts_with("Paused"));
        assert_eq!(streak(&Status::default()).map(|s| s.day), None);
    }

    #[test]
    fn grid_marks_the_place_and_the_next_gap() {
        let s = snap(json!([{"slug":"a","enabled":true,"chapterUrl":"https://www.wuxiaworld.com/novel/a/a-3/"}]), json!({}), json!({}));
        let map: ChapterMap = serde_json::from_value(json!({"groups":[
            {"name":"One","index":1,"chapters":[{"n":"1","s":"f","p":"/novel/a/a-1"},{"n":"2","s":"l","p":"/novel/a/a-2"},{"n":"3","s":"o","p":"/novel/a/a-3"}]},
            {"name":"Two","index":2,"chapters":[{"n":"4","s":"l","p":"/novel/a/a-4"}]}]}))
        .unwrap();
        let open = ["One".to_string()];
        let (marks, drawn) = Default::default();
        let look = GridLook { newest: false, open: &open, width: 400.0, scale: 1.0, marks: &marks, drawn: &drawn };
        let (lines, at) = grid_lines(&s, &s.stories[0], &map, &look);
        assert_eq!(lines.iter().map(|l| l.kind.to_string()).collect::<Vec<_>>(), ["head", "tiles", "tiles", "head", "squares"]);
        assert_eq!((lines[0].share.as_str(), lines[0].info.as_str(), at), ("67% owned", "Ch. 1–3 · 1 free · 1 owned · 1 locked", 0.0));
        use slint::Model;
        let t: Vec<_> = lines[1].tiles.iter().chain(lines[2].tiles.iter()).collect();
        assert!(t[1].gap && t[2].cur && !t[0].gap && t[3].state.is_empty());
        // Newest first turns the squares round too.
        assert_eq!(square_at(&map, 0, true, 400.0, 1.0, 1.0).unwrap().n, "3");
        assert_eq!(square_at(&map, 0, false, 400.0, 12.0, 1.0).unwrap().n, "2");
        assert!(square_at(&map, 0, true, 400.0, 100.0, 1.0).is_none());
        assert_eq!(grid_head(&map).unwrap().pct, "50%");
    }
}
