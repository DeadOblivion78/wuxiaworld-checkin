//! Rough forecasts: when a novel could be fully unlocked, and when the key
//! goal could be reached.

use crate::fmt::{plural, DAY};
use crate::model::{Settings, Status, Story};

/// Free unlocks a novel still needs, and how many it can get per day. Runs
/// start with a click, so a 23-hour countdown gives one batch a day. None
/// when the app can't tell (no chapter list yet, no free timer, Auto Unlock).
fn unlocks_left(s: &Story, global_fill: bool) -> Option<(u32, f64)> {
    let locked = s.chapters_locked?;
    if s.complete || locked == 0 {
        return Some((0, 0.0));
    }
    let per = s.per().filter(|_| !s.auto_unlock_on && s.free_info.as_deref() != Some("No free timer"))?;
    // With gap filling off, the gaps stay locked.
    let fill = global_fill && s.fill_gaps != Some(false);
    let left = locked.saturating_sub(if fill { 0 } else { s.gap_count() });
    Some((left, per as f64 / (s.period() as f64 / 24.0).round().max(1.0)))
}

/// Days until one novel is done if it gets every free chapter it can.
pub fn novel_days(s: &Story, global_fill: bool, per_run: u32) -> Option<i64> {
    let (left, per_day) = unlocks_left(s, global_fill)?;
    Some(if left > 0 { (left as f64 / per_day.min(per_run as f64)).ceil() as i64 } else { 0 })
}

#[derive(Debug, PartialEq)]
pub struct ListForecast {
    pub left: u32,
    pub counted: u32,
    pub skipped: u32,
    pub days: i64,
}

/// The whole list: the slowest novel, or all unlocks sharing the daily reads,
/// whichever takes longer. That many days is also enough, so it's the earliest.
pub fn list_forecast(stories: &[Story], global_fill: bool, per_run: u32) -> ListForecast {
    let mut f = ListForecast { left: 0, counted: 0, skipped: 0, days: 0 };
    for s in stories.iter().filter(|s| s.enabled) {
        match unlocks_left(s, global_fill) {
            None => f.skipped += 1,
            Some((left, _)) => {
                f.counted += 1;
                f.left += left;
                f.days = f.days.max(novel_days(s, global_fill, per_run).unwrap_or(0));
            }
        }
    }
    f.days = f.days.max(f.left.div_ceil(per_run.max(1)) as i64);
    f
}

pub fn about(days: i64) -> String {
    if days < 14 {
        return plural(days as u64, "day");
    }
    if days < 60 {
        return plural((days as f64 / 7.0).round() as u64, "week");
    }
    let months = (days as f64 / 30.44).round() as u64;
    if months < 24 {
        return plural(months, "month");
    }
    let years = format!("{:.1}", days as f64 / 365.25);
    format!("{} years", years.strip_suffix(".0").unwrap_or(&years))
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Rate {
    pub rate: f64,
    pub days: usize,
}

/// Keys per day over the last full days, up to 30. Today isn't over yet, so
/// it's left out.
pub fn keys_per_day(st: &Status, now: i64) -> Option<Rate> {
    let today = now.div_euclid(DAY);
    let mut days: Vec<u64> = st.key_days.iter().filter(|d| d.day < today && d.day >= today - 30).map(|d| d.keys).collect();
    if days.is_empty() {
        days = st.keys_week.split_last().map(|(_, rest)| rest.to_vec()).unwrap_or_default();
    }
    (!days.is_empty()).then(|| Rate { rate: days.iter().sum::<u64>() as f64 / days.len() as f64, days: days.len() })
}

#[derive(Debug, PartialEq)]
pub struct Goal {
    pub goal: u64,
    pub left: Option<u64>,
    pub share: f64,
    pub at: Option<i64>,
    pub avg: Option<Rate>,
}

/// The goal counts the keys held now, so spending some moves the date back.
pub fn goal_forecast(se: &Settings, st: &Status, now: i64) -> Option<Goal> {
    let goal = se.key_goal.filter(|&g| g > 0)?;
    let Some(keys) = st.keys else {
        return Some(Goal { goal, left: None, share: 0.0, at: None, avg: None });
    };
    let left = goal.saturating_sub(keys);
    let avg = keys_per_day(st, now);
    let at = avg.filter(|a| left > 0 && a.rate > 0.0).map(|a| now + (left as f64 / a.rate).ceil() as i64 * DAY);
    Some(Goal { goal, left: Some(left), share: (keys as f64 / goal as f64).min(1.0), at, avg })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn novel(locked: Value, x: Value) -> Story {
        let mut v = json!({ "enabled": true, "chaptersLocked": locked, "freePerPeriod": 2, "freePeriodHours": 23, "gaps": 0 });
        for (k, val) in x.as_object().unwrap() {
            v[k] = val.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn estimates_when_a_novel_is_done() {
        let days = |locked: u32, x: Value, fill: bool, n: u32| novel_days(&novel(json!(locked), x), fill, n);
        assert_eq!(days(593, json!({}), true, 10), Some(297)); // My Journey: 2 a day
        assert_eq!(days(100, json!({ "freePerPeriod": 4 }), true, 10), Some(25));
        assert_eq!(days(100, json!({ "freePerPeriod": 4 }), true, 2), Some(50), "set to read 2 a day");
        assert_eq!(days(10, json!({ "freePeriodHours": 47 }), true, 10), Some(10), "every second day");
        assert_eq!(days(0, json!({}), true, 10), Some(0));
        assert_eq!(days(5, json!({ "complete": true }), true, 10), Some(0));
        // Gaps count only while they're being filled.
        assert_eq!(days(100, json!({ "gaps": 60 }), true, 10), Some(50));
        assert_eq!(days(100, json!({ "gaps": 60, "fillGaps": false }), true, 10), Some(20));
        assert_eq!(days(100, json!({ "gaps": 60 }), false, 10), Some(20));
        // Unknown: no list yet, no timer, Auto Unlock.
        for x in [json!({ "chaptersLocked": null }), json!({ "freePerPeriod": null }), json!({ "freeInfo": "No free timer" }), json!({ "autoUnlockOn": true })] {
            assert_eq!(days(9, x, true, 10), None);
        }
    }

    #[test]
    fn the_list_shares_the_daily_reads() {
        let n = |l: u32, x: Value| novel(json!(l), x);
        let many: Vec<Story> = (0..10).map(|_| n(100, json!({}))).collect();
        assert_eq!(list_forecast(&many, true, 10), ListForecast { left: 1000, counted: 10, skipped: 0, days: 100 });
        assert_eq!(list_forecast(&[n(100, json!({})), n(4, json!({}))], true, 10).days, 50);
        let some = [n(100, json!({})), n(500, json!({ "enabled": false })), n(9, json!({ "autoUnlockOn": true }))];
        assert_eq!(list_forecast(&some, true, 10), ListForecast { left: 100, counted: 1, skipped: 1, days: 50 });
        assert_eq!(list_forecast(&[], true, 10).counted, 0);
    }

    #[test]
    fn says_about_how_long() {
        let got: Vec<String> = [1, 13, 14, 59, 61, 297, 700, 740, 1200].map(about).into();
        assert_eq!(got, ["1 day", "13 days", "2 weeks", "8 weeks", "2 months", "10 months", "23 months", "2 years", "3.3 years"]);
    }

    #[test]
    fn dates_the_key_goal() {
        let now = 1000 * DAY + 5000;
        let st = |v: Value| -> Status { serde_json::from_value(v).unwrap() };
        let kd = |v: &[(i64, u64)]| v.iter().map(|(d, k)| json!({ "day": d, "keys": k })).collect::<Vec<_>>();
        // Full days only, the last 30.
        assert_eq!(keys_per_day(&st(json!({ "keyDays": kd(&[(900, 99), (998, 10), (999, 14), (1000, 3)]) })), now), Some(Rate { rate: 12.0, days: 2 }));
        assert_eq!(keys_per_day(&st(json!({ "keysWeek": [13, 13, 9, 13, 13, 13, 5] })), now), Some(Rate { rate: 74.0 / 6.0, days: 6 }));
        assert_eq!(keys_per_day(&Status::default(), now), None);
        let s = st(json!({ "keys": 9536, "keyDays": kd(&[(998, 13), (999, 13)]) }));
        let goal = |g: u64| Settings { key_goal: Some(g), ..Default::default() };
        assert_eq!(goal_forecast(&Settings::default(), &s, now), None);
        let g = goal_forecast(&goal(10_000), &s, now).unwrap();
        assert_eq!((g.left, (g.at.unwrap() - now) / DAY), (Some(464), 36));
        let g = goal_forecast(&goal(9_000), &s, now).unwrap();
        assert_eq!((g.left, g.share), (Some(0), 1.0));
        assert_eq!(goal_forecast(&goal(10_000), &st(json!({ "keys": 5, "keyDays": kd(&[(999, 0)]) })), now).unwrap().at, None);
        assert_eq!(goal_forecast(&goal(10_000), &Status::default(), now).unwrap().left, None);
    }
}
