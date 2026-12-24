//! Which novels a run unlocks chapters in, so that none is left with only some
//! of its free chapters used. The site starts a novel's countdown again only
//! once every free chapter of the period is used, so one left over holds up
//! the rest. The preview beside Run now (native/src/plan.rs) follows the same rules:
//! change both together.

use crate::state::Story;

/// Open chapters one run reads in a novel to reach a locked one.
pub const PASS_LIMIT: u32 = 10;

/// How many locked chapters reading on from the current one can open.
fn forward(s: &Story, unlocks: u32) -> u32 {
    let cur = match s.chapter_status.as_str() {
        "locked" => "l",
        "owned" => "o",
        _ => s.map_status.as_deref().unwrap_or(""),
    };
    // The current chapter was read already, unless it's still locked or the
    // user just picked it as the place to start.
    let first = if !s.parked && (cur == "l" || s.pinned_start) { cur } else { "" };
    let (mut n, mut open) = (0, 0);
    for c in first.chars().chain(s.upcoming.as_deref().unwrap_or("").chars()) {
        if n >= unlocks {
            break;
        }
        if c == 'l' {
            n += 1;
        } else {
            open += 1;
            if open > PASS_LIMIT {
                break;
            }
        }
    }
    n
}

/// How many chapters this novel can unlock now, from what was last read of
/// it. 0 also when that isn't known yet.
pub fn capacity(s: &Story, now: i64, global_fill: bool) -> u32 {
    if s.complete {
        return 0;
    }
    let filling = global_fill && s.fill_gaps != Some(false);
    if filling && s.gap_paused.is_some() {
        return 0;
    }
    let unlocks = s.free_waiting(now);
    let gaps = s.gaps.unwrap_or(0);
    let locked = s.chapters_locked.unwrap_or(0);
    if filling && s.fill_gaps == Some(true) && locked > 0 {
        return unlocks.min(locked);
    }
    if !filling || gaps == 0 {
        return forward(s, unlocks);
    }
    // Once the last gap is filled, the run goes back to reading on.
    let n = unlocks.min(gaps);
    if n < gaps { n } else { n + forward(s, unlocks - n) }
}

/// The first novels, in list order, whose free chapters add up to `need`
/// exactly, or else to as little over it as possible. All of them when they
/// don't reach it.
fn fit(caps: &[u32], need: u32) -> Vec<usize> {
    if need == 0 {
        return Vec::new();
    }
    let sum: u32 = caps.iter().sum();
    if sum <= need {
        return (0..caps.len()).filter(|&i| caps[i] > 0).collect();
    }
    // can[i][t]: some of the novels from i on add up to t.
    let mut can = vec![vec![false; sum as usize + 1]; caps.len() + 1];
    can[caps.len()][0] = true;
    for i in (0..caps.len()).rev() {
        for t in 0..=sum as usize {
            can[i][t] = can[i + 1][t] || t.checked_sub(caps[i] as usize).is_some_and(|r| can[i + 1][r]);
        }
    }
    let mut left = (need as usize..=sum as usize).find(|&t| can[0][t]).unwrap_or(0);
    let mut picked = Vec::new();
    for (i, &c) in caps.iter().enumerate() {
        let c = c as usize;
        if c > 0 && c <= left && can[i + 1][left - c] {
            picked.push(i);
            left -= c;
        }
    }
    picked
}

/// The novels to unlock chapters in, in order, each until its free chapters
/// are used up: the partly used ones first, then the ones that fit `need`.
/// `stories` is in reading order.
pub fn choose(stories: &[Story], need: u32, now: i64, global_fill: bool) -> Vec<usize> {
    let pick = |partly: bool, need: u32| -> (Vec<usize>, u32) {
        let all: Vec<(usize, u32)> = stories
            .iter()
            .enumerate()
            .filter(|(_, s)| s.partly_used() == partly)
            .map(|(i, s)| (i, capacity(s, now, global_fill)))
            .collect();
        let caps: Vec<u32> = all.iter().map(|a| a.1).collect();
        let picked = fit(&caps, need);
        (picked.iter().map(|&k| all[k].0).collect(), picked.iter().map(|&k| caps[k]).sum())
    };
    let (mut order, got) = pick(true, need);
    order.extend(pick(false, need.saturating_sub(got)).0);
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A novel with `left` of its `per` free chapters ready.
    fn novel(left: u32, per: u32) -> Story {
        Story {
            enabled: true,
            parked: true,
            chapter_status: "owned".into(),
            upcoming: Some("l".repeat(10)),
            free_ready: left > 0,
            free_available: Some(left),
            free_per_period: Some(per),
            ..Default::default()
        }
    }
    fn picks(novels: &[(u32, u32)], need: u32) -> Vec<usize> {
        let v: Vec<Story> = novels.iter().map(|&(l, p)| novel(l, p)).collect();
        choose(&v, need, 0, true)
    }

    #[test]
    fn partly_used_novels_come_first() {
        // The user's list on 2026-12-23: one of four left over, the rest 2 each.
        // An odd count can't be made exactly, so one more is unlocked.
        assert_eq!(picks(&[(2, 2), (2, 2), (2, 2), (1, 4), (2, 2), (2, 2), (2, 2)], 10), [3, 0, 1, 2, 4, 5]);
        // A novel with one free chapter a period makes it exact.
        assert_eq!(picks(&[(2, 2), (2, 2), (2, 2), (1, 4), (2, 2), (2, 2), (1, 1)], 10), [3, 0, 1, 2, 4, 6]);
        // Leftovers alone reach the goal: nothing else is started.
        assert_eq!(picks(&[(2, 2), (1, 2), (1, 4)], 2), [1, 2]);
    }

    #[test]
    fn novels_are_chosen_to_fit_the_goal() {
        // 2+2+2 and then 4, not 2+2+2+2 and half of the 4.
        assert_eq!(picks(&[(2, 2), (2, 2), (2, 2), (2, 2), (4, 4), (2, 2)], 10), [0, 1, 2, 3, 5]);
        assert_eq!(picks(&[(4, 4), (4, 4), (4, 4), (2, 2)], 10), [0, 1, 3]);
        // No exact fit: as little over as possible, and never a novel more.
        assert_eq!(picks(&[(4, 4), (4, 4), (4, 4)], 10), [0, 1, 2]);
        assert_eq!(picks(&[(4, 4), (3, 3)], 2), [1]);
        // Not enough for the goal: all of them.
        assert_eq!(picks(&[(2, 2), (0, 2), (1, 1)], 10), [0, 2]);
        assert!(picks(&[(2, 2)], 0).is_empty());
    }

    #[test]
    fn the_total_is_the_smallest_that_reaches_the_goal() {
        // Every mix of five novels, against trying all subsets.
        for code in 0..4u32.pow(5) {
            let caps: Vec<u32> = (0..5).map(|i| code / 4u32.pow(i) % 4 + (i == 4) as u32).collect();
            for need in [2, 5, 10] {
                let got: u32 = fit(&caps, need).iter().map(|&i| caps[i]).sum();
                let sums = (0..32u32).map(|m| (0..5).filter(|i| m >> i & 1 == 1).map(|i| caps[i]).sum::<u32>());
                let best = sums.filter(|&t| t >= need).min().unwrap_or(caps.iter().sum());
                assert_eq!(got, best, "{caps:?} for {need}");
            }
        }
    }

    #[test]
    fn capacity_follows_the_reading_rules() {
        let cap = |s: Story| capacity(&s, 1000, true);
        assert_eq!(cap(novel(2, 2)), 2);
        // Only one locked chapter left, or none known.
        assert_eq!(cap(Story { upcoming: Some("ool".into()), ..novel(2, 2) }), 1);
        assert_eq!(cap(Story { upcoming: None, ..novel(2, 2) }), 0);
        // Ten open chapters are read on the way, not more.
        assert_eq!(cap(Story { upcoming: Some("o".repeat(9) + "l"), ..novel(2, 2) }), 1);
        // The current chapter counts while it's locked.
        assert_eq!(cap(Story { parked: false, chapter_status: "locked".into(), upcoming: Some("l".into()), ..novel(2, 2) }), 2);
        // Gaps first, then on from the current chapter.
        assert_eq!(cap(Story { gaps: Some(1), ..novel(2, 2) }), 2);
        assert_eq!(cap(Story { gaps: Some(9), upcoming: None, ..novel(2, 2) }), 2);
        assert_eq!(cap(Story { gaps: Some(9), gap_paused: Some("x".into()), ..novel(2, 2) }), 0);
        // Auto Unlock, complete, and a countdown that has run out.
        assert_eq!(cap(Story { auto_unlock_on: true, ..novel(2, 2) }), 0);
        assert_eq!(cap(Story { complete: true, ..novel(2, 2) }), 0);
        assert_eq!(cap(Story { free_at_ms: Some(900), ..novel(0, 2) }), 2);
        assert_eq!(cap(Story { free_at_ms: Some(1100), ..novel(0, 2) }), 0);
    }
}
