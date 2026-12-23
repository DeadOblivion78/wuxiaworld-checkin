//! Splits a chapter's name, as the site writes it, into the part that numbers
//! it and its title: "Chapter 829.2: The Emperor" → "829.2", "The Emperor".
//!
//! This is the only place that does so. The API, the reader page, the saved
//! chapter lists and the UI all use its result, so they can't disagree.
//!
//! Two rules keep the app's text the same as the site's:
//! - Nothing is dropped or moved. Label and title are cut straight out of the
//!   name, and only a separator (": ", " – ", ". ") may be left between them.
//! - If what follows the number isn't understood, the name isn't split at all
//!   and is shown whole.
//!
//! `site_names_are_kept` checks this on real names from every novel on the
//! site (tests/chapter-names.tsv); `live_names` in direct.rs checks all of the
//! site's chapters.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    /// What follows "Chapter" when the name starts with it: "829.2", "118 (II)".
    pub n: String,
    /// The whole label when it isn't just "Chapter N": "Book 6, Chapter 7",
    /// "Side Story 12", "Episode 230".
    pub h: Option<String>,
    /// The title after the label; the whole name if it has no label.
    pub t: String,
}

impl Head {
    /// As the site writes it: "Chapter 829.2". Empty if there's no label.
    pub fn full(&self) -> String {
        full_label(&self.n, self.h.as_deref())
    }

    /// As the app's lists show it: "Ch. 829.2".
    pub fn short(&self) -> String {
        short_label(&self.n, self.h.as_deref())
    }
}

pub fn full_label(n: &str, h: Option<&str>) -> String {
    match h {
        Some(h) => h.to_string(),
        None if n.is_empty() => String::new(),
        None => format!("Chapter {n}"),
    }
}

pub fn short_label(n: &str, h: Option<&str>) -> String {
    match h {
        Some(h) => h.to_string(),
        None if n.is_empty() => String::new(),
        None => format!("Ch. {n}"),
    }
}

/// Runs of whitespace as one space, as a browser shows them.
pub fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn split(name: &str) -> Head {
    let name = clean(name);
    let whole = || Head { t: name.clone(), ..Default::default() };
    let Some(start) = number_start(&name) else { return whole() };
    let end = start + number_len(&name[start..]);
    let Some(title) = after_label(&name[end..]) else { return whole() };
    let title = title.to_string();
    if name[..start].eq_ignore_ascii_case("chapter ") {
        Head { n: name[start..end].to_string(), h: None, t: title }
    } else {
        Head { n: String::new(), h: Some(name[..end].to_string()), t: title }
    }
}

/// Where the number of the label starts: after the "Chapter" near the front of
/// the name ("Book 6, Chapter 7"), or else after a few leading words
/// ("Episode 230", "After Story 9", "869 - …").
fn number_start(name: &str) -> Option<usize> {
    // ASCII lowercase keeps every byte position.
    let lower = name.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("chapter").map(|i| i + from) {
        // Further in than this it's part of a title.
        if i > 40 {
            break;
        }
        from = i + 7;
        if lower[..i].ends_with(|c: char| c.is_alphanumeric()) {
            continue;
        }
        let rest = &lower[from..];
        let rest = rest.strip_prefix('s').unwrap_or(rest);
        let digits = rest.trim_start_matches([' ', ':', '-', '–', '#']);
        if digits.len() < rest.len() && digits.starts_with(|c: char| c.is_ascii_digit()) {
            return Some(name.len() - digits.len());
        }
    }
    let i = name.find(|c: char| c.is_ascii_digit())?;
    let words = &name[..i];
    let plain = words.chars().all(|c| c.is_alphabetic() || c == ' ') && (words.is_empty() || words.ends_with(' '));
    (plain && words.split(' ').filter(|w| !w.is_empty()).count() <= 3).then_some(i)
}

fn digits(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

fn word_ends(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_alphanumeric())
}

/// Length of the number at the start of `s`, with its part: "829.2", "28-1",
/// "829A", "118 (II)", "812, Part 2", "27 & 28".
fn number_len(s: &str) -> usize {
    let mut end = digits(s);
    // ".2", and "-1" with no space around it.
    while let Some(c) = s[end..].chars().next().filter(|c| ".-–".contains(*c)) {
        let from = end + c.len_utf8();
        let d = digits(&s[from..]);
        // "Chapter 250.1Huo Yuhao" keeps its ".1" (and is then shown whole).
        if d == 0 || (c != '.' && !word_ends(&s[from + d..])) {
            break;
        }
        end = from + d;
    }
    // "829A"
    if s[end..].starts_with(|c: char| c.is_ascii_alphabetic()) && word_ends(&s[end + 1..]) {
        end += 1;
    }
    // "(2)", "(II)", "(B)", "(Part 2)"
    let rest = s[end..].trim_start();
    if let Some(close) = rest.strip_prefix('(').and_then(|r| r.find(')')) {
        let inner = &rest[1..close + 1];
        let inner = strip_part(inner).unwrap_or(inner);
        let numeral = inner.len() == digits(inner) || inner.chars().all(|c| "IVXivx".contains(c));
        let letter = inner.len() == 1 && inner.as_bytes()[0].is_ascii_alphabetic();
        if !inner.is_empty() && (numeral || letter) {
            end = s.len() - rest.len() + close + 2;
        }
    }
    // ", Part 2" or " Part 2"
    let rest = s[end..].strip_prefix(',').unwrap_or(&s[end..]);
    if let Some(r) = rest.strip_prefix(' ').and_then(strip_part) {
        let d = digits(r);
        if d > 0 && word_ends(&r[d..]) {
            end = s.len() - r.len() + d;
        }
    }
    // "27 & 28"
    if let Some(r) = s[end..].strip_prefix(" & ").filter(|r| digits(r) > 0) {
        end = s.len() - r.len() + number_len(r);
    }
    end
}

fn strip_part(s: &str) -> Option<&str> {
    s.get(..5).filter(|p| p.eq_ignore_ascii_case("part ")).map(|_| &s[5..])
}

/// The title: what follows the number, without the one separator between them.
/// None if the number runs on into something this doesn't know.
fn after_label(rest: &str) -> Option<&str> {
    if !(rest.is_empty() || rest.starts_with([' ', ':', '-', '–', '—', '.', ',', ';', '(', '[', '!', '?', '…', '~'])) {
        return None;
    }
    let r = rest.trim_start();
    // A title can start with "..." or "…"; only a single dot separates.
    let sep = r.chars().next().filter(|&c| ":;-–—,".contains(c) || (c == '.' && !r[1..].starts_with('.')));
    Some(match sep {
        Some(c) => r[c.len_utf8()..].trim_start(),
        None => r,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(name: &str) -> (String, String) {
        let h = split(name);
        (h.short(), h.t)
    }

    #[test]
    fn splits_real_names() {
        for (name, label, title) in [
            ("Chapter 829.2: The \"Emperor\"", "Ch. 829.2", "The \"Emperor\""),
            ("Chapter 811: Day In A Life…", "Ch. 811", "Day In A Life…"),
            ("Chapter 493.2 Li Liu (2)", "Ch. 493.2", "Li Liu (2)"),
            ("Chapter 498.1", "Ch. 498.1", ""),
            ("Chapter 1391.2", "Ch. 1391.2", ""),
            ("Chapter 217 (II): Craft Bordering on the Divine", "Ch. 217 (II)", "Craft Bordering on the Divine"),
            ("Chapter 854 (1): How Dare You Nearly Break It!", "Ch. 854 (1)", "How Dare You Nearly Break It!"),
            ("Chapter 924(B) - Settling the Cycle of Karma 2", "Ch. 924(B)", "Settling the Cycle of Karma 2"),
            ("Chapter 363 (Part 2)", "Ch. 363 (Part 2)", ""),
            ("Chapter 332 (Epilogue 15). The Ghost Butcher", "Ch. 332", "(Epilogue 15). The Ghost Butcher"),
            ("Chapter 322 [Illustration]", "Ch. 322", "[Illustration]"),
            ("Chapter 325. The Hero of Laios (4)", "Ch. 325", "The Hero of Laios (4)"),
            ("Chapter 829A – Changing Fate II", "Ch. 829A", "Changing Fate II"),
            ("Chapter 578a", "Ch. 578a", ""),
            ("Chapter 812, Part 2: Who Will You Choose?", "Ch. 812, Part 2", "Who Will You Choose?"),
            ("Chapter 241 Part 2: Chen Xiaolian’s Army", "Ch. 241 Part 2", "Chen Xiaolian’s Army"),
            ("Chapter 28-1: Kingdom-wide Conscription (1)", "Ch. 28-1", "Kingdom-wide Conscription (1)"),
            ("Chapter 643- Sudden Upheaval", "Ch. 643", "Sudden Upheaval"),
            ("Chapter 27 & 28 – Off to the 1,000,000 Li Mountains", "Ch. 27 & 28", "Off to the 1,000,000 Li Mountains"),
            ("  Chapter 153:  Poison Fiend ", "Ch. 153", "Poison Fiend"),
            ("Chapter 5: ...Ellipsis", "Ch. 5", "...Ellipsis"),
            ("Chapter 5 ...Ellipsis", "Ch. 5", "...Ellipsis"),
            ("Chapter 88: 3.5 Seconds", "Ch. 88", "3.5 Seconds"),
            ("Chapter 916 - Eight Chapters from the Book of Order", "Ch. 916", "Eight Chapters from the Book of Order"),
            ("Book 6, Chapter 7: On the Verge", "Book 6, Chapter 7", "On the Verge"),
            ("Volume 30, Chapter 382.2: All Sides Exploding Out!", "Volume 30, Chapter 382.2", "All Sides Exploding Out!"),
            ("Vol 17 Chapter 13-2", "Vol 17 Chapter 13-2", ""),
            ("Side Story Chapter 138", "Side Story Chapter 138", ""),
            ("MW Chapter 2245B", "MW Chapter 2245B", ""),
            ("Episode 153. The Sacred Relic", "Episode 153", "The Sacred Relic"),
            ("After Story 139", "After Story 139", ""),
            ("869 - Deteriorating domain", "869", "Deteriorating domain"),
            ("Chapter - 1820 - The Final Fragment", "Chapter - 1820", "The Final Fragment"),
            ("Chapter 271; Known Truth", "Ch. 271", "Known Truth"),
            ("Volume 26, Chapter 250.1Huo Yuhao VS Wang Qiu'er", "", "Volume 26, Chapter 250.1Huo Yuhao VS Wang Qiu'er"),
            ("Afterword", "", "Afterword"),
            ("Chapter 12th of Never", "", "Chapter 12th of Never"),
            ("", "", ""),
        ] {
            assert_eq!(parts(name), (label.to_string(), title.to_string()), "{name}");
        }
    }

    /// What must hold for any name, whatever its style. Returns the problem.
    pub fn problem(name: &str) -> Option<String> {
        let (name, h) = (clean(name), split(name));
        let label = h.full();
        // Rebuilding the name from its parts gives the name.
        let gap = if name.get(..label.len()).is_some_and(|l| l.eq_ignore_ascii_case(&label)) && name.ends_with(&h.t) && label.len() + h.t.len() <= name.len() {
            &name[label.len()..name.len() - h.t.len()]
        } else {
            return Some("text was lost or changed".into());
        };
        if gap.chars().filter(|c| *c != ' ').count() > 1 || !gap.chars().all(|c| " :;-–—,.".contains(c)) {
            return Some(format!("{gap:?} was dropped"));
        }
        // The title doesn't start with a leftover piece of the number.
        let after = &name[label.len()..];
        let glued = after.starts_with(['.', '-', '–']) && after.chars().nth(1).is_some_and(|c| c.is_ascii_digit());
        let paren = after.trim_start().starts_with('(') && after.trim_start()[1..].starts_with(|c: char| c.is_ascii_digit());
        if !label.is_empty() && (glued || paren || after.starts_with(|c: char| c.is_alphanumeric())) {
            return Some("part of the number was left in the title".into());
        }
        let lower = name.to_ascii_lowercase();
        if label.is_empty() && lower.strip_prefix("chapter ").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
            return Some("the number wasn't recognized".into());
        }
        None
    }

    /// Real names from every novel on the site, one of each style per novel.
    #[test]
    fn site_names_are_kept() {
        let file = include_str!("../tests/chapter-names.tsv");
        let mut bad = Vec::new();
        let mut seen = 0;
        for line in file.lines() {
            let (novel, name) = line.split_once('\t').unwrap();
            seen += 1;
            bad.extend(problem(name).map(|p| format!("{novel}: {name:?}: {p}")));
        }
        assert!(seen > 500, "the list of names is missing");
        assert!(bad.is_empty(), "{} of {seen} names differ from the site:\n{}", bad.len(), bad.join("\n"));
    }
}

#[cfg(test)]
pub use tests::problem;
