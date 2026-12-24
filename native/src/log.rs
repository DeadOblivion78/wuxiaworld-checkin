//! Activity: one line per run, scan or rewards check, opened to see what it did.

use crate::model::LogEntry;

#[derive(Debug, Clone, Default)]
pub struct Item {
    pub at: i64,
    pub level: String,
    pub text: String,
    pub title: String,
    pub kind: String,
    pub run: Option<i64>,
    pub running: bool,
    pub lines: Vec<LogEntry>,
    pub alerts: Vec<LogEntry>,
    pub more: usize,
}

/// Lines of one run become one item, newest first. Lines from before v0.2.38
/// (and ones outside a run, such as updates) stay on their own.
pub fn items(log: &[LogEntry], running: bool) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for e in log {
        let Some(run) = e.run else {
            items.push(Item { at: e.at, level: e.level.clone(), text: e.msg.clone(), ..Default::default() });
            continue;
        };
        // Placed by its latest line.
        let mut item = match items.iter().rposition(|i| i.run == Some(run)) {
            Some(i) => items.remove(i),
            None => Item { run: Some(run), kind: e.kind.clone().unwrap_or_else(|| "Run".into()), ..Default::default() },
        };
        item.lines.push(e.clone());
        items.push(item);
    }
    let live = if running { items.iter().filter_map(|i| i.run).max() } else { None };
    for r in items.iter_mut().filter(|i| i.run.is_some()) {
        let end = r.lines.iter().find(|e| e.end).cloned();
        let last = r.lines[r.lines.len() - 1].clone();
        r.at = end.as_ref().unwrap_or(&last).at;
        r.level = end.as_ref().map_or("info".into(), |e| e.level.clone());
        r.running = end.is_none() && r.run == live;
        r.text = match &end {
            Some(e) => short_result(&r.kind, &e.msg),
            None if r.running => last.msg,
            None => "stopped before it finished".into(),
        };
        r.title = end.as_ref().map(|e| e.msg.clone()).unwrap_or_default();
        // Problems stay in view while the run is closed: the last three,
        // since a run usually stops over the latest one.
        let alerts: Vec<LogEntry> = r.lines.iter().filter(|e| !e.end && e.level != "info").cloned().collect();
        r.more = alerts.len().saturating_sub(3);
        r.alerts = alerts[r.more..].to_vec();
        // A run that wrote only its result has nothing to open.
        if r.lines.len() == 1 && end.is_some() {
            r.lines.clear();
        }
    }
    items.reverse();
    items
}

/// Cuts "<before>N<after>" out of `t`.
fn cut_number(t: &str, before: &str, after: &str) -> Option<(usize, String, usize)> {
    let mut from = 0;
    while let Some(i) = t[from..].find(before).map(|i| i + from) {
        let rest = &t[i + before.len()..];
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && rest[digits..].starts_with(after) {
            return Some((i, rest[..digits].into(), i + before.len() + digits + after.len()));
        }
        from = i + before.len();
    }
    None
}

/// "Checked in · 10/10 chapters (read 10) · 4 free unlocked · redeemed 3 ·
/// +9 keys · without a window" → "10/10 chapters · 4 free unlocks · +9 keys"
pub fn short_result(kind: &str, msg: &str) -> String {
    let mut t = msg.strip_suffix(" · without a window").unwrap_or(msg).to_string();
    if kind == "Run" {
        t = t.strip_prefix("Checked in · ").unwrap_or(&t).to_string();
        if let Some((a, _, b)) = cut_number(&t, " (read ", ")") {
            t.replace_range(a..b, "");
        }
        if let Some((a, n, b)) = cut_number(&t, "· ", " free unlocked") {
            t.replace_range(a..b, &format!("· {n} free unlock{}", if n == "1" { "" } else { "s" }));
        }
        if let Some((a, _, b)) = cut_number(&t, " · redeemed ", "") {
            t.replace_range(a..b, "");
        }
    }
    let t = t.strip_prefix("Rewards check: ").unwrap_or(&t);
    if t == "Stories and rewards refreshed" {
        return "all novels and rewards".into();
    }
    match t.strip_suffix(" refreshed") {
        Some(rest) if rest.ends_with(" and rewards") && rest.starts_with(|c: char| c.is_ascii_digit()) => rest.into(),
        _ => t.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = "Checked in · 10/10 chapters (read 10) · 4 free unlocked · redeemed 3 · +9 keys · without a window";

    fn line(at: i64, msg: &str, run: Option<(i64, &str)>, level: &str, end: bool) -> LogEntry {
        LogEntry { at, level: level.into(), msg: msg.into(), run: run.map(|r| r.0), kind: run.map(|r| r.1.into()), end }
    }

    #[test]
    fn one_line_per_run() {
        let r = Some((10, "Run"));
        let log = [
            line(1, "Old line, saved before runs were grouped", None, "info", false),
            line(10, "Shuffle on: this run…", r, "info", false),
            line(11, "Read A · Chapter 1", r, "info", false),
            line(12, "A: something odd", r, "warn", false),
            line(13, "Downloading update v9", None, "info", false),
            line(14, FULL, r, "info", true),
            line(20, "Stories and rewards refreshed · without a window", Some((19, "Refresh")), "info", true),
            line(30, "Read B · Chapter 7", Some((30, "Run")), "info", false),
        ];
        let got = items(&log, true);
        let show: Vec<String> = got.iter().map(|i| format!("{}|{}|{}|{}", i.kind, i.text, i.lines.len(), i.alerts.len())).collect();
        assert_eq!(
            show,
            [
                "Run|Read B · Chapter 7|1|0",
                "Refresh|all novels and rewards|0|0",
                "Run|10/10 chapters · 4 free unlocks · +9 keys|4|1",
                "|Downloading update v9|0|0",
                "|Old line, saved before runs were grouped|0|0",
            ]
        );
        assert_eq!((got[2].at, got[2].title.as_str()), (14, FULL));
        // Closed mid-run: not shown as running after a restart.
        assert_eq!(items(&log, false)[0].text, "stopped before it finished");
        // Only the newest run can be the running one.
        let two = [line(1, "x", Some((1, "Run")), "info", false), line(2, "y", Some((2, "Run")), "info", false)];
        assert_eq!(items(&two, true).iter().map(|i| i.running).collect::<Vec<_>>(), [true, false]);
        assert!(items(&[], false).is_empty());
    }

    #[test]
    fn problems_stay_in_view() {
        let r = Some((1, "Run"));
        let mut log: Vec<LogEntry> = (1..=5).map(|n| line(n, &format!("w{n}"), r, "warn", false)).collect();
        log.push(line(6, "Key balance dropped", r, "error", true));
        let b = &items(&log, false)[0];
        assert_eq!(b.alerts.iter().map(|e| e.msg.as_str()).collect::<Vec<_>>(), ["w3", "w4", "w5"]);
        assert_eq!((b.more, b.level.as_str(), b.text.as_str()), (2, "error", "Key balance dropped"));
    }

    #[test]
    fn shortens_results() {
        for (kind, msg, want) in [
            ("Run", "Checked in · 1/10 chapters (read 1) · 1 free unlocked", "1/10 chapters · 1 free unlock"),
            ("Run", "Check-in not confirmed yet · 5/10 chapters", "Check-in not confirmed yet · 5/10 chapters"),
            ("Rewards check", "Rewards check: Checked in · redeemed 1 · 2/10 chapters", "Checked in · redeemed 1 · 2/10 chapters"),
            ("Deep scan", "1 novel and rewards refreshed · without a window", "1 novel and rewards"),
        ] {
            assert_eq!(short_result(kind, msg), want);
        }
    }
}
