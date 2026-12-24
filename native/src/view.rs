//! How the Stories list is shown: search, filter and sort. Display only: the
//! saved order (which runs read in) and the scan ticks are never changed here.

use crate::model::Story;
use std::cmp::Ordering;
use unicode_normalization::UnicodeNormalization;

pub struct Sort {
    pub key: &'static str,
    pub label: &'static str,
    /// The direction it starts in: 1 up, -1 down.
    pub dir: i32,
}

pub const SORTS: &[Sort] = &[
    Sort { key: "order", label: "Reading order", dir: 1 },
    Sort { key: "title", label: "Title", dir: 1 },
    Sort { key: "chapters", label: "Chapter count", dir: -1 },
    Sort { key: "owned", label: "Owned chapters", dir: -1 },
    Sort { key: "locked", label: "Locked chapters", dir: -1 },
    Sort { key: "next", label: "Next free chapter", dir: 1 },
    Sort { key: "read", label: "Last read", dir: -1 },
];

pub struct Filter {
    pub key: &'static str,
    pub label: &'static str,
    pub test: fn(&Story, i64) -> bool,
    pub group: &'static str,
}

pub const FILTERS: &[Filter] = &[
    Filter { key: "all", label: "All novels", test: |_, _| true, group: "" },
    Filter { key: "fav", label: "Favorites", test: |s, _| s.favorite, group: "Status" },
    Filter { key: "ready", label: "Free chapter ready", test: free_now, group: "Status" },
    Filter { key: "waiting", label: "Waiting for free chapter", test: |s, now| !free_now(s, now) && s.free_at_ms.is_some(), group: "Status" },
    Filter { key: "gaps", label: "Has gaps", test: |s, _| s.gap_count() > 0, group: "Status" },
    Filter { key: "complete", label: "Complete", test: |s, _| s.complete, group: "Status" },
    Filter { key: "on", label: "Switched on", test: |s, _| s.enabled, group: "Status" },
    Filter { key: "off", label: "Switched off", test: |s, _| !s.enabled, group: "Status" },
    Filter { key: "ticked", label: "Ticked for scans", test: |s, _| s.scan_pick, group: "Status" },
    Filter { key: "short", label: "Under 500 chapters", test: |s, _| s.total().is_some_and(|n| n < 500), group: "Length" },
    Filter { key: "medium", label: "500 to 1,500 chapters", test: |s, _| s.total().is_some_and(|n| (500..=1500).contains(&n)), group: "Length" },
    Filter { key: "long", label: "Over 1,500 chapters", test: |s, _| s.total().is_some_and(|n| n > 1500), group: "Length" },
];

/// Ready now, including a countdown that has just ended.
pub fn free_now(s: &Story, now: i64) -> bool {
    s.free_ready || s.free_at_ms.is_some_and(|t| t > 0 && t <= now)
}

/// Ignores case, accents and punctuation, so "alchemists" finds "Alchemist's".
pub fn search_text(v: &str) -> String {
    let mut out = String::new();
    for c in v.nfd() {
        if unicode_normalization::char::is_combining_mark(c) || "'’‘`".contains(c) {
            continue;
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub query: String,
    pub filter: String,
    pub sort: String,
    pub dir: i32,
}

impl Default for View {
    fn default() -> Self {
        Self { query: String::new(), filter: "all".into(), sort: "order".into(), dir: 1 }
    }
}

enum Value {
    Text(String),
    Num(i64),
}

/// None = unknown, always listed last.
fn value(s: &Story, sort: &str, now: i64) -> Option<Value> {
    let n = |v: Option<u32>| v.map(|v| Value::Num(v as i64));
    match sort {
        "title" => Some(Value::Text(s.name().nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect::<String>().to_lowercase())),
        "chapters" => n(s.total()),
        "owned" => n(s.chapters_owned),
        "locked" => n(s.chapters_locked),
        "next" if free_now(s, now) => Some(Value::Num(0)),
        "next" => s.free_at_ms.map(Value::Num),
        "read" => s.last_read_ms.map(Value::Num),
        _ => None,
    }
}

/// Every word typed must be in the title.
pub fn view_stories<'a>(stories: &'a [Story], view: &View, now: i64) -> Vec<&'a Story> {
    let query = search_text(&view.query);
    let words: Vec<&str> = query.split(' ').filter(|w| !w.is_empty()).collect();
    let test = FILTERS.iter().find(|f| f.key == view.filter).unwrap_or(&FILTERS[0]).test;
    let mut list: Vec<&Story> = stories
        .iter()
        .filter(|s| {
            let text = search_text(&format!("{} {}", s.title, s.slug));
            test(s, now) && words.iter().all(|w| text.contains(w))
        })
        .collect();
    if view.sort != "order" && SORTS.iter().any(|s| s.key == view.sort) {
        // Stable: ties stay in reading order.
        list.sort_by(|a, b| match (value(a, &view.sort, now), value(b, &view.sort, now)) {
            (None, None) => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(a), Some(b)) => {
                let o = match (a, b) {
                    (Value::Text(a), Value::Text(b)) => a.cmp(&b),
                    (Value::Num(a), Value::Num(b)) => a.cmp(&b),
                    _ => Ordering::Equal,
                };
                if view.dir < 0 { o.reverse() } else { o }
            }
        });
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn searches_filters_and_sorts() {
        let stories: Vec<Story> = serde_json::from_value(json!([
            { "slug": "overgeared", "title": "Overgeared", "totalChapters": 2059, "chaptersOwned": 587, "chaptersLocked": 1452, "freeReady": true, "gaps": 1452, "enabled": true, "lastReadMs": 5 },
            { "slug": "alchemist", "title": "An Alchemist’s Path to Eternity", "totalChapters": 1332, "chaptersOwned": 0, "chaptersLocked": 1282, "freeAtMs": 9000, "enabled": true, "scanPick": true },
            { "slug": "new-novel", "title": "", "enabled": false },
            { "slug": "day-of-ascension", "title": "Day of Ascension", "totalChapters": 267, "chaptersOwned": 4, "chaptersLocked": 213, "freeAtMs": 900, "enabled": true, "lastReadMs": 7 },
            { "slug": "star-gate", "title": "Star Gate", "totalChapters": 500, "chaptersOwned": 0, "chaptersLocked": 450, "freeAtMs": 5000, "enabled": true },
        ]))
        .unwrap();
        let show = |query: &str, filter: &str, sort: &str, dir: i32| {
            let v = View { query: query.into(), filter: filter.into(), sort: sort.into(), dir };
            view_stories(&stories, &v, 1000).iter().map(|s| s.slug.split('-').next().unwrap()).collect::<Vec<_>>().join(" ")
        };
        let all = "overgeared alchemist new day star";
        for (q, f, s, d, want) in [
            ("", "all", "order", 1, all),
            ("ALCHEMISTS path", "all", "order", 1, "alchemist"),
            ("alchemist's", "all", "order", 1, "alchemist"),
            ("eternity an", "all", "order", 1, "alchemist"),
            ("new novel", "all", "order", 1, "new"),
            ("  ", "all", "order", 1, all),
            ("zzz", "all", "order", 1, ""),
            // Unknown values last both ways, ties in reading order.
            ("", "all", "chapters", -1, "overgeared alchemist star day new"),
            ("", "all", "chapters", 1, "day star alchemist overgeared new"),
            ("", "all", "owned", 1, "alchemist star day overgeared new"),
            ("", "all", "next", 1, "overgeared day star alchemist new"),
            ("", "all", "read", -1, "day overgeared alchemist new star"),
            ("", "all", "title", 1, "alchemist day new overgeared star"),
            ("", "ready", "order", 1, "overgeared day"),
            ("", "waiting", "order", 1, "alchemist star"),
            ("", "off", "order", 1, "new"),
            ("", "ticked", "order", 1, "alchemist"),
            ("", "short", "order", 1, "day"),
            ("", "medium", "order", 1, "alchemist star"),
            ("", "long", "order", 1, "overgeared"),
            ("", "no-such-filter", "order", 1, all),
            ("gate", "waiting", "chapters", -1, "star"),
        ] {
            assert_eq!(show(q, f, s, d), want, "{q:?} {f} {s} {d}");
        }
        assert_eq!(search_text("Café  d’Or — Vol. 2"), "cafe dor vol 2");
    }
}
