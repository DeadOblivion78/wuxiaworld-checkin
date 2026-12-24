//! The 2 / 5 / 10 picker and the line beside Run now that says what a run
//! would do. It follows the reading rules in src-tauri/src/direct.rs and the
//! choice of novels in src-tauri/src/plan.rs (change them together), using
//! the data from the last refresh, so it's an estimate: the run itself asks
//! the site again before it opens anything.

use crate::fmt::plural;
use crate::model::{Snapshot, Status, Story};
use std::collections::BTreeSet;

pub fn mission_targets(st: &Status) -> Vec<u32> {
    let mut t: Vec<u32> = st.missions.iter().map(|m| m.goal()).filter(|&n| n > 0).collect();
    t.sort_unstable();
    if t.is_empty() { vec![2, 5, 10] } else { t }
}

/// The same rule as run_goal in state.rs.
pub fn run_goal(snap: &Snapshot) -> u32 {
    let t = mission_targets(&snap.status);
    t.iter().copied().find(|&n| n >= snap.settings.read_up_to).unwrap_or(t[t.len() - 1])
}

/// Free unlocks this novel has right now (Story::free_waiting in state.rs).
fn free_now_count(s: &Story, now: i64) -> u32 {
    if s.auto_unlock_on {
        return 0;
    }
    if s.free_ready {
        return s.free_available.filter(|&n| n > 0).or(s.per()).unwrap_or(1);
    }
    if s.free_at_ms.is_some_and(|t| t > 0 && t <= now) { s.per().unwrap_or(1) } else { 0 }
}

/// Some of this period's free chapters are used and some are left (same as
/// Story::partly_used). The next countdown waits for the leftover.
fn partly_used(s: &Story) -> bool {
    s.free_ready && s.free_available.zip(s.free_per_period).is_some_and(|(left, per)| left > 0 && left < per)
}

/// Which novels to use up for `need` chapters: the first ones that add up to
/// it exactly, or else to as little over it as possible (fit in plan.rs).
fn fit(caps: &[u32], need: u32) -> Vec<usize> {
    if need == 0 {
        return Vec::new();
    }
    let all = (0..caps.len()).filter(|&i| caps[i] > 0);
    if caps.iter().sum::<u32>() <= need {
        return all.collect();
    }
    // can[i]: every total some of the novels from i on add up to.
    let mut can = vec![BTreeSet::from([0u32]); caps.len() + 1];
    for i in (0..caps.len()).rev() {
        can[i] = can[i + 1].iter().flat_map(|&t| [t, t + caps[i]]).collect();
    }
    let mut left = can[0].range(need..).next().copied().unwrap_or(0);
    all.filter(|&i| {
        let take = left >= caps[i] && can[i + 1].contains(&(left - caps[i]));
        if take {
            left -= caps[i];
        }
        take
    })
    .collect()
}

/// Reading on from the current chapter. Only a locked chapter opened with a
/// free unlock counts. Open ones on the way are read too (at most 10 a run,
/// PASS_LIMIT in direct.rs), but add nothing.
fn forward(s: &Story, max: u32, unlocks: u32) -> u32 {
    let map = s.map_status.as_deref().unwrap_or("");
    let cur = match s.chapter_status.as_str() {
        "locked" => "l",
        "owned" => "o",
        _ => map,
    };
    // The current chapter was read already, unless it's still locked or the
    // user just picked it as the place to start.
    let first = if s.parked {
        ""
    } else if cur == "l" {
        "l"
    } else if s.pinned_start {
        cur
    } else {
        ""
    };
    let (mut n, mut open) = (0, 0);
    for c in first.chars().chain(s.upcoming.as_deref().unwrap_or("").chars()) {
        if n >= max || n >= unlocks {
            break;
        }
        if c == 'l' {
            n += 1;
        } else {
            open += 1;
            if open > 10 {
                break;
            }
        }
    }
    n
}

/// How many chapters one novel can unlock now.
fn novel_plan(s: &Story, now: i64, global_fill: bool) -> u32 {
    let max = u32::MAX;
    if !s.enabled || s.complete {
        return 0;
    }
    let filling = global_fill && s.fill_gaps != Some(false);
    if filling && s.gap_paused.is_some() {
        return 0;
    }
    let unlocks = free_now_count(s, now);
    let locked = s.chapters_locked.unwrap_or(0);
    let explicit = s.fill_gaps == Some(true) && locked > 0;
    if !filling || !(s.gap_count() > 0 || explicit) {
        return forward(s, max, unlocks);
    }
    // Once the last gap is filled, the run goes back to reading on.
    let n = unlocks.min(if explicit { locked } else { s.gap_count() });
    if explicit || n < s.gap_count() { n } else { n + forward(s, max - n, unlocks - n) }
}

#[derive(Debug, Default)]
pub struct Pick {
    pub title: String,
    pub unlocked: u32,
    pub left_over: bool,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub goal: u32,
    pub progress: u32,
    pub done: bool,
    pub none: bool,
    pub unlocked: u32,
    pub reach: u32,
    pub novels: Vec<Pick>,
    pub unknown: u32,
    pub next: Option<i64>,
    pub next_today: bool,
    pub exact: bool,
    pub from_started: u32,
    pub from_favorites: u32,
}

pub fn run_plan(snap: &Snapshot, now: i64) -> Plan {
    let (st, se) = (&snap.status, &snap.settings);
    let goal = run_goal(snap);
    // Past the reset, the saved missions are yesterday's.
    let new_day = st.reset_at_ms.is_some_and(|r| now >= r);
    let missions = if new_day { &[][..] } else { &st.missions[..] };
    let progress = missions.iter().map(|m| m.done()).max().unwrap_or(0);
    let need = goal.saturating_sub(progress);
    let on: Vec<&Story> = snap.stories.iter().filter(|s| s.enabled).collect();
    // Every novel the run opens is used up, so its countdown starts again.
    // Partly used novels come first; the snapshot lists favorites next.
    let can: Vec<(&Story, u32)> =
        on.iter().map(|s| (*s, novel_plan(s, now, se.fill_gaps))).filter(|x| x.1 > 0).collect();
    let (started, fresh): (Vec<_>, Vec<_>) = can.into_iter().partition(|x| partly_used(x.0));
    let pick = |list: &[(&'_ Story, u32)], want: u32| -> Vec<usize> { fit(&list.iter().map(|x| x.1).collect::<Vec<_>>(), want) };
    let started: Vec<_> = pick(&started, need).into_iter().map(|i| started[i]).collect();
    let from_started = started.iter().map(|x| x.1).sum::<u32>();
    let picked: Vec<_> = pick(&fresh, need.saturating_sub(from_started)).into_iter().map(|i| fresh[i]).collect();
    let unlocked = from_started + picked.iter().map(|x| x.1).sum::<u32>();
    // Shuffled, and only some of the other novels are needed: which ones it
    // takes is chance.
    let others = picked.iter().filter(|x| !x.0.favorite).count();
    let exact = !(se.shuffle && others > 0 && others < fresh.iter().filter(|x| !x.0.favorite).count());
    let next = if unlocked < need {
        on.iter()
            .filter(|s| {
                let stopped = se.fill_gaps && s.fill_gaps != Some(false) && s.gap_paused.is_some();
                !s.complete && !s.auto_unlock_on && free_now_count(s, now) == 0 && !stopped
            })
            .filter_map(|s| s.free_at_ms.filter(|&t| t > now))
            .min()
    } else {
        None
    };
    Plan {
        goal,
        progress,
        done: !missions.is_empty() && missions.iter().all(|m| m.redeemed),
        none: on.is_empty(),
        unlocked,
        reach: goal.min(progress + unlocked),
        unknown: on.iter().filter(|s| s.upcoming.is_none() && !s.complete).count() as u32,
        next,
        next_today: next.is_some_and(|n| new_day || st.reset_at_ms.is_none_or(|r| n < r)),
        exact,
        from_started,
        from_favorites: picked.iter().filter(|x| x.0.favorite).map(|x| x.1).sum(),
        novels: started
            .iter()
            .chain(&picked)
            .map(|(s, n)| Pick { title: s.name().into(), unlocked: *n, left_over: partly_used(s) })
            .collect(),
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Line {
    pub text: String,
    pub title: String,
    /// "ok", "short", "done" or "".
    pub kind: &'static str,
}

/// The line itself.
pub fn plan_text(snap: &Snapshot, now: i64, time: impl Fn(i64) -> String) -> Line {
    let st = &snap.status;
    if st.running || st.halted.is_some() || st.logged_in == Some(false) {
        return Line::default();
    }
    let line = |text: String, kind| Line { text, title: String::new(), kind };
    let p = run_plan(snap, now);
    if p.done {
        return line("All missions done. Nothing to read until the reset.".into(), "done");
    }
    if p.progress >= p.goal {
        let more = p.goal < mission_targets(st).into_iter().max().unwrap_or(0);
        return line(
            if more {
                format!("Already at {} today. Pick a higher number to read more.", p.progress)
            } else {
                "All chapters read for today. The rewards are redeemed on the next check.".into()
            },
            "done",
        );
    }
    if p.none {
        return line("No novels are switched on.".into(), "short");
    }
    let mut bits = Vec::new();
    if p.progress > 0 {
        bits.push(format!("{} read", p.progress));
    }
    if p.exact {
        if p.unlocked > 0 {
            bits.push(plural(p.unlocked, "free unlock"));
        }
    } else {
        let before = bits.len();
        if p.from_started > 0 {
            bits.push(format!("{} left over from last time", p.from_started));
        }
        if p.from_favorites > 0 {
            bits.push(format!("{} from favorites", p.from_favorites));
        }
        bits.push(if bits.len() > before { "the rest picked by Shuffle" } else { "novels picked by Shuffle" }.into());
    }
    let mut text = format!("{} of {} possible", p.reach, p.goal);
    if !bits.is_empty() {
        text += &format!(": {}", bits.join(", "));
    }
    if p.reach < p.goal {
        if let Some(n) = p.next {
            text += &format!(" · next free {}", if p.next_today { time(n) } else { "after the reset".into() });
        }
        if p.unknown > 0 {
            text += &format!(" · {} not read yet, click Refresh", plural(p.unknown, "novel"));
        }
    }
    let mut title: Vec<String> = if p.exact {
        p.novels
            .iter()
            .map(|n| {
                format!("{}: {}{}", n.title, plural(n.unlocked, "free unlock"), if n.left_over { " (left over from last time)" } else { "" })
            })
            .collect()
    } else {
        vec!["Shuffle is on and there is more to read than needed, so the novels differ each run.".into()]
    };
    title.extend([
        "Each novel's free chapters are all used, so its countdown starts again. That can go slightly past the goal.".into(),
        "Only chapters opened with a free unlock count toward the missions.".into(),
        "Estimated from the last refresh. The run checks each novel again.".into(),
    ]);
    Line { text, title: title.join("\n"), kind: if p.reach >= p.goal { "ok" } else { "short" } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const NOW: i64 = 1000;

    fn merge(mut a: Value, b: &Value) -> Value {
        for (k, v) in b.as_object().unwrap() {
            a[k] = v.clone();
        }
        a
    }

    /// `opts`: pick, done (chapters read today), se (settings), st (status).
    fn snap(stories: Vec<Value>, opts: Value) -> Snapshot {
        let done = opts["done"].as_u64().unwrap_or(0);
        let missions: Vec<Value> = [2, 5, 10]
            .iter()
            .map(|&t: &u64| json!({ "target": t, "total": t, "progress": done.min(t), "redeemed": done >= t }))
            .collect();
        let or = |k: &str| if opts[k].is_object() { opts[k].clone() } else { json!({}) };
        let stories: Vec<Value> = stories
            .iter()
            .enumerate()
            .map(|(i, s)| {
                merge(json!({ "slug": format!("n{i}"), "enabled": true, "parked": true, "chapterStatus": "owned", "gaps": 0, "chaptersLocked": 100 }), s)
            })
            .collect();
        Snapshot::parse(json!({
            "settings": merge(json!({ "readUpTo": opts["pick"].as_u64().unwrap_or(10), "fillGaps": true }), &or("se")),
            "status": merge(json!({ "loggedIn": true, "resetAtMs": 9000, "missions": missions }), &or("st")),
            "stories": stories,
        }))
        .unwrap()
    }

    fn owned(n: usize) -> Value {
        json!({ "upcoming": "o".repeat(n) + &"l".repeat(10 - n) })
    }
    fn free(n: u32) -> Value {
        json!({ "freeReady": true, "freeAvailable": n, "freePerPeriod": n })
    }
    fn of(n: usize, f: u32) -> Value {
        merge(owned(n), &free(f))
    }
    fn with(a: Value, b: Value) -> Value {
        merge(a, &b)
    }

    #[test]
    fn says_what_a_run_would_do() {
        let j = |v: Value| v;
        let none = json!({});
        let sh = json!({ "se": { "shuffle": true } });
        let mut partly = vec![with(of(0, 2), json!({ "favorite": true })), with(of(0, 1), json!({ "freePerPeriod": 4 }))];
        partly.extend(vec![of(0, 2); 5]);
        let cases: Vec<(Vec<Value>, Value, &str)> = vec![
            // The pick decides where it stops, counting what's read today.
            // The novel it's in is still used up.
            (vec![of(0, 10)], none.clone(), "10 of 10 possible: 10 free unlocks"),
            (vec![of(0, 10)], j(json!({ "pick": 5 })), "5 of 5 possible: 10 free unlocks"),
            (vec![of(0, 10)], j(json!({ "done": 5 })), "10 of 10 possible: 5 read, 10 free unlocks"),
            // Open chapters don't count. They are only read on the way to a lock.
            (vec![of(6, 4)], none.clone(), "4 of 10 possible: 4 free unlocks"),
            (vec![owned(6)], none.clone(), "0 of 10 possible"),
            (vec![of(10, 2)], none.clone(), "0 of 10 possible"),
            (vec![owned(6)], j(json!({ "pick": 5, "done": 5 })), "Already at 5 today. Pick a higher number to read more."),
            (vec![owned(6)], j(json!({ "done": 10 })), "All missions done. Nothing to read until the reset."),
            (
                vec![owned(6)],
                j(json!({ "st": { "missions": [{ "target": 10, "total": 10, "progress": 10, "canRedeem": true }] } })),
                "All chapters read for today. The rewards are redeemed on the next check.",
            ),
            // Yesterday's missions don't count after the reset.
            (vec![of(0, 2)], j(json!({ "done": 10, "st": { "resetAtMs": 500 } })), "2 of 10 possible: 2 free unlocks"),
            // Owned chapters behind a lock need the unlock first.
            (vec![with(free(1), json!({ "upcoming": "olooo" }))], none.clone(), "1 of 10 possible: 1 free unlock"),
            (vec![j(json!({ "upcoming": "olooo" }))], none.clone(), "0 of 10 possible"),
            (vec![with(free(2), json!({ "upcoming": "olool" }))], none.clone(), "2 of 10 possible: 2 free unlocks"),
            // Caught up: a free unlock with nothing to use it on.
            (vec![with(free(2), json!({ "upcoming": "" }))], none.clone(), "0 of 10 possible"),
            // The current chapter counts only when it's locked.
            (
                vec![with(free(2), json!({ "parked": false, "chapterStatus": "unknown", "mapStatus": "l", "upcoming": "l" }))],
                none.clone(),
                "2 of 10 possible: 2 free unlocks",
            ),
            (
                vec![with(of(1, 2), json!({ "parked": false, "chapterStatus": "unknown", "mapStatus": "o", "pinnedStart": true }))],
                none.clone(),
                "2 of 10 possible: 2 free unlocks",
            ),
            (vec![with(of(0, 2), json!({ "parked": false, "chapterStatus": "locked" }))], none.clone(), "2 of 10 possible: 2 free unlocks"),
            // Filling gaps: only unlocks count, until the last gap is filled.
            (vec![with(of(8, 2), json!({ "gaps": 50 }))], none.clone(), "2 of 10 possible: 2 free unlocks"),
            (vec![with(of(8, 2), json!({ "gaps": 50 }))], j(json!({ "se": { "fillGaps": false } })), "2 of 10 possible: 2 free unlocks"),
            (vec![with(of(8, 1), json!({ "gaps": 50, "fillGaps": false }))], none.clone(), "1 of 10 possible: 1 free unlock"),
            (vec![with(of(3, 2), json!({ "gaps": 1 }))], none.clone(), "2 of 10 possible: 2 free unlocks"),
            (vec![with(of(3, 1), json!({ "fillGaps": true }))], none.clone(), "1 of 10 possible: 1 free unlock"),
            // Left out: switched off, complete, stopped, Auto Unlock.
            (
                vec![
                    with(owned(5), json!({ "enabled": false })),
                    with(owned(5), json!({ "complete": true })),
                    with(of(5, 1), json!({ "gaps": 3, "gapPaused": "x" })),
                    with(of(1, 2), json!({ "autoUnlockOn": true })),
                ],
                none.clone(),
                "0 of 10 possible",
            ),
            (vec![j(json!({ "enabled": false }))], none.clone(), "No novels are switched on."),
            // Short: when the next one comes, and a countdown that has just ended.
            (
                vec![with(owned(0), json!({ "freeAtMs": 4000 })), with(owned(0), json!({ "freeAtMs": 3000 }))],
                none.clone(),
                "0 of 10 possible · next free @3000",
            ),
            (vec![with(owned(0), json!({ "freeAtMs": 9500 }))], none.clone(), "0 of 10 possible · next free after the reset"),
            (vec![with(owned(0), json!({ "freeAtMs": 900, "freePerPeriod": 2 }))], none.clone(), "2 of 10 possible: 2 free unlocks"),
            (vec![j(json!({}))], none.clone(), "0 of 10 possible · 1 novel not read yet, click Refresh"),
            // Shuffle: the novels are only known when everything gets read anyway.
            (vec![of(0, 6); 2], sh.clone(), "10 of 10 possible: 12 free unlocks"),
            (vec![of(0, 6); 3], sh.clone(), "10 of 10 possible: novels picked by Shuffle"),
            (vec![of(0, 6), of(0, 2)], sh.clone(), "8 of 10 possible: 8 free unlocks"),
            // Favorites come first and aren't shuffled.
            (
                vec![with(of(0, 6), json!({ "favorite": true })), of(0, 6), of(0, 6)],
                sh.clone(),
                "10 of 10 possible: 6 from favorites, the rest picked by Shuffle",
            ),
            (vec![with(of(0, 10), json!({ "favorite": true })), of(0, 6), of(0, 6)], sh.clone(), "10 of 10 possible: 10 free unlocks"),
            (vec![with(of(0, 6), json!({ "favorite": true })), of(0, 6)], sh.clone(), "10 of 10 possible: 12 free unlocks"),
            // Past the goal when it takes that to use a novel up.
            (vec![of(0, 4); 3], none.clone(), "10 of 10 possible: 12 free unlocks"),
            // A partly used novel goes before the favorites.
            (partly, sh, "10 of 10 possible: 1 left over from last time, 2 from favorites, the rest picked by Shuffle"),
            // Nothing while running or signed out.
            (vec![owned(6)], j(json!({ "st": { "running": true } })), ""),
            (vec![owned(6)], j(json!({ "st": { "loggedIn": false } })), ""),
        ];
        for (stories, opts, want) in cases {
            let s = snap(stories, opts);
            assert_eq!(plan_text(&s, NOW, |t| format!("@{t}")).text, want);
        }
    }

    /// Every novel is used up: the first ones that add up to the goal, or to
    /// as little over it as possible. Partly used novels go first. The same
    /// cases are in src-tauri/src/plan.rs.
    #[test]
    fn picks_novels_that_add_up() {
        let picks = |list: &[(u32, u32)], pick: u32| -> Vec<usize> {
            let stories = list.iter().map(|&(left, per)| with(of(0, left), json!({ "freePerPeriod": per }))).collect();
            run_plan(&snap(stories, json!({ "pick": pick })), NOW).novels.iter().map(|n| n.title[1..].parse().unwrap()).collect()
        };
        let t = (2, 2);
        assert_eq!(picks(&[t, t, t, (1, 4), t, t, t], 10), [3, 0, 1, 2, 4, 5]);
        assert_eq!(picks(&[t, t, t, (1, 4), t, t, (1, 1)], 10), [3, 0, 1, 2, 4, 6]);
        assert_eq!(picks(&[t, (1, 2), (1, 4)], 2), [1, 2]);
        assert_eq!(picks(&[t, t, t, t, (4, 4), t], 10), [0, 1, 2, 3, 5]);
        assert_eq!(picks(&[(4, 4), (4, 4), (4, 4), t], 10), [0, 1, 3]);
        assert_eq!(picks(&[(4, 4), (4, 4), (4, 4)], 10), [0, 1, 2]);
        assert_eq!(picks(&[(4, 4), (3, 3)], 2), [1]);
    }

    /// Settings saved before the picker, and odd values.
    #[test]
    fn goal_is_one_of_the_missions() {
        let goal = |se: Value| run_goal(&Snapshot::parse(json!({ "settings": se })).unwrap());
        assert_eq!([goal(json!({})), goal(json!({ "readUpTo": 3 })), goal(json!({ "readUpTo": 99 }))], [10, 5, 10]);
    }
}
