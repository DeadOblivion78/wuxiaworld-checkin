//! The tray icon's status marks, drawn onto the normal icon:
//!   - a red dot (top right): the daily reset has passed since you last
//!     opened the app;
//!   - three small dots along the bottom: the 2 / 5 / 10 chapter missions,
//!     green when done and grey when not. All grey right after the reset.
//!
//! Redrawn only when what it shows changes.

use crate::state::{now_ms, AppState, Persisted};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::Notify;
use tauri::{AppHandle, Manager};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Look {
    pub badge: bool,
    /// Missions in order (2, 5, 10): true when done. None before the
    /// missions have ever been read.
    pub dots: Option<[bool; 3]>,
}

static SHOWN: Mutex<Option<Look>> = Mutex::new(None);

pub fn look(d: &Persisted, now: i64) -> Look {
    let s = &d.status;
    let badge = s.reset_badge.is_some();
    let new_day = s.reset_at_ms.is_some_and(|r| now >= r);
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
    Look { badge, dots }
}

const RED: [u8; 3] = [0xef, 0x44, 0x44];
const GREEN: [u8; 3] = [0x3e, 0xe0, 0xa1];
const GREY: [u8; 3] = [0x8a, 0x93, 0xa6];

/// A filled dot with a soft edge, and a clear ring around it so it stands
/// apart from the icon under it.
fn dot(px: &mut [u8], (w, h): (u32, u32), (cx, cy): (f32, f32), r: f32, ring: f32, rgb: [u8; 3]) {
    for y in 0..h {
        for x in 0..w {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let i = ((y * w + x) * 4) as usize;
            if d <= r {
                let a = (r - d).clamp(0.0, 1.0);
                for k in 0..3 {
                    px[i + k] = (px[i + k] as f32 * (1.0 - a) + rgb[k] as f32 * a) as u8;
                }
                px[i + 3] = px[i + 3].max((a * 255.0) as u8);
            } else if d <= r + ring {
                px[i + 3] = 0;
            }
        }
    }
}

/// The icon pixels with the marks for `look`.
pub fn draw(base: &[u8], w: u32, h: u32, look: Look) -> Vec<u8> {
    let mut px = base.to_vec();
    let s = w.min(h) as f32 / 64.0;
    if let Some(dots) = look.dots {
        let r = 7.0 * s;
        let cy = h as f32 - r - 1.0;
        let gap = (w as f32 - 2.0 * r - 2.0) / 2.0;
        for (k, on) in dots.iter().enumerate() {
            let cx = r + 1.0 + gap * k as f32;
            dot(&mut px, (w, h), (cx, cy), r, 2.0 * s, if *on { GREEN } else { GREY });
        }
    }
    if look.badge {
        let r = 13.0 * s;
        dot(&mut px, (w, h), (w as f32 - r - 1.0, r + 1.0), r, 2.5 * s, RED);
    }
    px
}

/// Bring the tray icon in line with the current state.
///
/// Called from many tasks at once (runs, the scheduler, the UI, window
/// events on the main thread). All drawing happens in one background task,
/// one look at a time, so an older look can never be drawn after a newer
/// one and then stick: each mission dot shows as soon as it's done, red
/// badge or not. Requests that come in while it draws fold into one more
/// redraw. The caller never waits, so the main thread can't block on it.
pub fn refresh(app: &AppHandle) {
    static WAKE: OnceLock<Arc<Notify>> = OnceLock::new();
    WAKE.get_or_init(|| {
        let n = Arc::new(Notify::new());
        let (n2, app) = (n.clone(), app.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                n2.notified().await;
                redraw(&app);
            }
        });
        n
    })
    .notify_one();
}

fn redraw(app: &AppHandle) {
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let lk = {
        let st = app.state::<AppState>();
        let d = st.data.lock().unwrap();
        look(&d, now_ms())
    };
    if *shown == Some(lk) {
        return;
    }
    let Some(tray) = app.tray_by_id("main") else {
        // Not built yet: draw it on the next change.
        *shown = None;
        return;
    };
    *shown = Some(lk);
    let plain = lk == Look::default();
    let tip = match (lk.badge, lk.dots) {
        (true, Some(d)) => format!(
            "Wuxiaworld Check-In · new day · {}/3 missions done",
            d.iter().filter(|x| **x).count()
        ),
        (true, None) => "Wuxiaworld Check-In · new day: check-in and missions reset".to_string(),
        (false, Some(d)) => format!("Wuxiaworld Check-In · {}/3 missions done", d.iter().filter(|x| **x).count()),
        _ => "Wuxiaworld Check-In".to_string(),
    };
    let _ = tray.set_tooltip(Some(tip));
    #[cfg(target_os = "macos")]
    if plain {
        // The menu bar's own one-color icon when there's nothing to show.
        if let Ok(t) = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png")) {
            let _ = tray.set_icon(Some(t));
        }
        let _ = tray.set_icon_as_template(true);
        return;
    }
    let Ok(img) = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png")) else { return };
    if plain {
        let _ = tray.set_icon(Some(img));
        return;
    }
    let px = draw(img.rgba(), img.width(), img.height(), lk);
    let _ = tray.set_icon(Some(tauri::image::Image::new_owned(px, img.width(), img.height())));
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
        assert_eq!(look(&d, 0), Look::default(), "never ran: plain icon");
        let m = |t: u32, p: u32, r: bool| Mission { target: t, total: t, progress: p, redeemed: r, can_redeem: false, reward: 0 };
        d.status.reset_at_ms = Some(1_000);
        d.status.missions = vec![m(10, 3, false), m(2, 2, true), m(5, 3, false)];
        assert_eq!(look(&d, 0).dots, Some([true, false, false]));
        d.status.missions = vec![m(2, 2, true), m(5, 5, true), m(10, 10, true)];
        assert_eq!(look(&d, 0).dots, Some([true, true, true]));
        assert_eq!(look(&d, 2_000).dots, Some([false; 3]), "reset passed: all grey until the next run");
        d.status.reset_badge = Some(1_000);
        assert!(look(&d, 2_000).badge);
        // The new day's missions get read while the red dot is still up:
        // each one turns green right away, badge or not.
        d.status.reset_at_ms = Some(90_000);
        d.status.missions = vec![m(2, 2, false), m(5, 3, false), m(10, 3, false)];
        assert_eq!(look(&d, 2_000), Look { badge: true, dots: Some([true, false, false]) });
        d.status.missions = vec![m(2, 2, true), m(5, 5, false), m(10, 5, false)];
        assert_eq!(look(&d, 2_000), Look { badge: true, dots: Some([true, true, false]) });
    }

    #[test]
    fn draws_dots_and_badge() {
        let (w, h) = (64u32, 64u32);
        let base = vec![255u8; (w * h * 4) as usize];
        let px = draw(&base, w, h, Look { badge: true, dots: Some([true, false, false]) });
        let at = |x: u32, y: u32| px[((y * w + x) * 4) as usize..((y * w + x) * 4 + 4) as usize].to_vec();
        assert_eq!(at(w - 14, 14), vec![RED[0], RED[1], RED[2], 255], "red badge top right");
        assert_eq!(at(8, h - 8), vec![GREEN[0], GREEN[1], GREEN[2], 255], "first mission green");
        assert_eq!(at(w - 8, h - 8), vec![GREY[0], GREY[1], GREY[2], 255], "last mission grey");
        assert_eq!(at(20, 30), vec![255, 255, 255, 255], "icon middle untouched");
    }
}
