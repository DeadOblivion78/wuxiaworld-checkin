//! The tray icon's status marks (tray_art.rs draws them):
//!   - a diamond inside the key's ring: today's check-in, green when done and
//!     grey when not (or not known);
//!   - a red diamond (top right): the daily reset has passed since you last
//!     opened the app;
//!   - three small dots along the bottom: the 2 / 5 / 10 chapter missions,
//!     green when done and grey when not.
//! The check-in and the missions all go grey at the reset.
//!
//! Redrawn only when what it shows changes.

use crate::state::{now_ms, AppState, Persisted};
use crate::tray_art;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;
use tauri::{AppHandle, Manager};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Look {
    pub badge: bool,
    /// Today's check-in is confirmed. False when it isn't known.
    pub checked_in: bool,
    /// Missions in order (2, 5, 10): true when done. None before the
    /// missions have ever been read.
    pub dots: Option<[bool; 3]>,
}

/// The look on the icon now, and the size it was drawn at.
static SHOWN: Mutex<Option<(Look, u32)>> = Mutex::new(None);

pub fn look(d: &Persisted, now: i64) -> Look {
    let s = &d.status;
    let badge = s.reset_badge.is_some();
    let new_day = s.reset_at_ms.is_some_and(|r| now >= r);
    let checked_in = !new_day && s.reset_at_ms.is_some() && s.checkin_for_reset == s.reset_at_ms;
    let dots = if new_day {
        // The missions shown are yesterday's until the next run reads them.
        Some([false; 3])
    } else if s.missions.is_empty() {
        None
    } else {
        let mut m = s.missions.clone();
        m.sort_by_key(|m| m.target.max(m.total));
        let done = |i: usize| m.get(i).is_some_and(|m| m.redeemed || (m.total > 0 && m.progress >= m.total));
        Some([done(0), done(1), done(2)])
    };
    Look { badge, checked_in, dots }
}

/// The picture for `look`, at the size the tray shows it.
pub fn image(look: Look, size: u32) -> tauri::image::Image<'static> {
    tauri::image::Image::new_owned(tray_art::draw(size, look), size, size)
}

/// How many pixels wide the tray shows the icon. Drawing at exactly that size
/// keeps the small marks sharp; otherwise Windows would shrink the picture.
#[cfg(windows)]
pub fn icon_size() -> u32 {
    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
    }
    const SM_CXSMICON: i32 = 49;
    // SAFETY: takes a plain number and only reads a system setting.
    let n = unsafe { GetSystemMetrics(SM_CXSMICON) };
    if n <= 0 { 32 } else { (n as u32).clamp(16, 64) }
}

#[cfg(not(windows))]
pub fn icon_size() -> u32 {
    64
}

fn tooltip(look: Look) -> String {
    let mut parts = vec!["Wuxiaworld Check-In".to_string()];
    if look.badge {
        parts.push("new day".into());
    }
    if look != Look::default() {
        parts.push(if look.checked_in { "checked in" } else { "not checked in yet" }.into());
    }
    if let Some(d) = look.dots {
        parts.push(format!("{}/3 missions done", d.iter().filter(|x| **x).count()));
    }
    parts.join(" · ")
}

/// Bring the tray icon in line with the current state.
///
/// Called from many tasks at once (runs, the scheduler, the UI, window
/// events on the main thread). All drawing happens in one background task,
/// one look at a time, so an older look can never be drawn after a newer
/// one and then stick: each mission dot shows as soon as it's done, red
/// badge or not. Requests that come in while it draws fold into one more
/// redraw. The caller never waits, so the main thread can't block on it.
///
/// The task also looks once a minute by itself, so the marks go grey at the
/// reset without waiting for the next check, even if the computer slept
/// through it.
pub fn refresh(app: &AppHandle) {
    static WAKE: OnceLock<Arc<Notify>> = OnceLock::new();
    WAKE.get_or_init(|| {
        let n = Arc::new(Notify::new());
        let (n2, app) = (n.clone(), app.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                let _ = tokio::time::timeout(LOOK_EVERY, n2.notified()).await;
                redraw(&app);
            }
        });
        n
    })
    .notify_one();
}

const LOOK_EVERY: Duration = Duration::from_secs(60);

fn redraw(app: &AppHandle) {
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let lk = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        look(&d, now_ms())
    };
    let size = icon_size();
    if *shown == Some((lk, size)) {
        return;
    }
    let Some(tray) = app.tray_by_id("main") else {
        // Not built yet: draw it on the next change.
        *shown = None;
        return;
    };
    *shown = Some((lk, size));
    let _ = tray.set_tooltip(Some(tooltip(lk)));
    #[cfg(target_os = "macos")]
    if lk == Look::default() {
        // The menu bar's own one-color icon when there's nothing to show.
        if let Ok(t) = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png")) {
            let _ = tray.set_icon(Some(t));
        }
        let _ = tray.set_icon_as_template(true);
        return;
    }
    let _ = tray.set_icon(Some(image(lk, size)));
    // A template icon is drawn in one color by macOS, which would hide the marks.
    #[cfg(target_os = "macos")]
    let _ = tray.set_icon_as_template(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Mission;

    #[test]
    fn marks_follow_the_missions_and_the_reset() {
        let mut d = Persisted::default();
        assert_eq!(look(&d, 0), Look::default(), "never ran: nothing is green");
        let m = |t: u32, p: u32, r: bool| Mission { target: t, total: t, progress: p, redeemed: r, can_redeem: false, reward: 0 };
        d.status.reset_at_ms = Some(1_000);
        d.status.missions = vec![m(10, 3, false), m(2, 2, true), m(5, 3, false)];
        assert_eq!(look(&d, 0).dots, Some([true, false, false]));
        d.status.missions = vec![m(2, 2, true), m(5, 5, true), m(10, 10, true)];
        assert_eq!(look(&d, 0).dots, Some([true, true, true]));
        assert_eq!(look(&d, 2_000).dots, Some([false; 3]), "reset passed: all grey until the next run");
        d.status.reset_badge = Some(1_000);
        assert!(look(&d, 2_000).badge);
        // The new day's missions get read while the red mark is still up:
        // each one turns green right away, badge or not.
        d.status.reset_at_ms = Some(90_000);
        d.status.missions = vec![m(2, 2, false), m(5, 3, false), m(10, 3, false)];
        assert_eq!(look(&d, 2_000), Look { badge: true, checked_in: false, dots: Some([true, false, false]) });
        d.status.missions = vec![m(2, 2, true), m(5, 5, false), m(10, 5, false)];
        assert_eq!(look(&d, 2_000), Look { badge: true, checked_in: false, dots: Some([true, true, false]) });
    }

    #[test]
    fn check_in_mark_follows_the_check_in() {
        let mut d = Persisted::default();
        d.status.reset_at_ms = Some(1_000);
        assert!(!look(&d, 0).checked_in, "not seen yet");
        d.status.checkin_for_reset = Some(1_000);
        assert!(look(&d, 0).checked_in);
        assert!(!look(&d, 1_000).checked_in, "grey right at the reset, before anything is read");
        d.status.reset_at_ms = Some(90_000);
        assert!(!look(&d, 2_000).checked_in, "yesterday's check-in doesn't count today");
        // Missions done don't make it green, and it can be green without them.
        d.status.missions = vec![Mission { target: 2, total: 2, progress: 2, redeemed: true, can_redeem: false, reward: 0 }];
        assert!(!look(&d, 2_000).checked_in);
        d.status.checkin_for_reset = Some(90_000);
        d.status.missions.clear();
        assert_eq!(look(&d, 2_000), Look { badge: false, checked_in: true, dots: None });
    }

    #[test]
    fn tooltip_names_the_marks() {
        assert_eq!(tooltip(Look::default()), "Wuxiaworld Check-In");
        let l = Look { badge: true, checked_in: false, dots: Some([false; 3]) };
        assert_eq!(tooltip(l), "Wuxiaworld Check-In · new day · not checked in yet · 0/3 missions done");
        let l = Look { badge: false, checked_in: true, dots: Some([true, false, false]) };
        assert_eq!(tooltip(l), "Wuxiaworld Check-In · checked in · 1/3 missions done");
    }
}
