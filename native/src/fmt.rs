//! Times, durations and counts as the window writes them.

use chrono::{DateTime, Datelike, Local, TimeZone};

pub const DAY: i64 = 86_400_000;

fn local(ms: i64) -> DateTime<Local> {
    Local.timestamp_millis_opt(ms).single().unwrap_or_default()
}

/// "1:05:09"
pub fn dur(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

/// "4:58 PM"
pub fn time(ms: i64) -> String {
    local(ms).format("%-I:%M %p").to_string()
}

/// "4:58:07 PM"
pub fn time_s(ms: i64) -> String {
    local(ms).format("%-I:%M:%S %p").to_string()
}

/// "12/22 4:58 PM"
pub fn stamp(ms: i64) -> String {
    local(ms).format("%-m/%-d %-I:%M %p").to_string()
}

pub fn full(ms: i64) -> String {
    local(ms).format("%-m/%-d/%Y, %-I:%M:%S %p").to_string()
}

pub fn month_year(ms: i64) -> String {
    local(ms).format("%B %Y").to_string()
}

/// "Jan 29", with the year when it's far away.
pub fn short_date(ms: i64, with_year: bool) -> String {
    local(ms).format(if with_year { "%b %-d, %Y" } else { "%b %-d" }).to_string()
}

pub fn ago(ms: i64, now: i64) -> String {
    let m = ((now - ms) as f64 / 60_000.0).round() as i64;
    let h = (m as f64 / 60.0).round() as i64;
    match m {
        ..=0 => "just now".into(),
        1..=59 => format!("{m} min ago"),
        _ if h < 24 => format!("{h} h ago"),
        _ => local(ms).format("%-m/%-d/%Y").to_string(),
    }
}

/// "Today · Tuesday, December 22, 2026"
pub fn day_label(ms: i64, now: i64) -> String {
    let (d, today) = (local(ms).date_naive(), local(now).date_naive());
    let date = format!("{}, {} {}, {}", d.format("%A"), d.format("%B"), d.day(), d.year());
    if d == today {
        format!("Today · {date}")
    } else if Some(d) == today.pred_opt() {
        format!("Yesterday · {date}")
    } else {
        date
    }
}

/// 9536 → "9,536"
pub fn num(n: impl Into<u64>) -> String {
    let s = n.into().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1 novel", "2 novels"
pub fn plural(n: impl Into<u64>, word: &str) -> String {
    let n = n.into();
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers_and_durations() {
        assert_eq!([num(5u32), num(9536u32), num(1234567u32)], ["5", "9,536", "1,234,567"]);
        assert_eq!([dur(-5), dur(3_909_000), dur(71_999_999)], ["0:00:00", "1:05:09", "19:59:59"]);
        let now = 1_000 * DAY;
        assert_eq!(ago(now - 20_000, now), "just now");
        assert_eq!(ago(now - 5 * 60_000, now), "5 min ago");
        assert_eq!(ago(now - 2 * 3_600_000, now), "2 h ago");
        assert!(day_label(now, now).starts_with("Today · "));
        assert!(day_label(now - DAY, now).starts_with("Yesterday · "));
    }
}
