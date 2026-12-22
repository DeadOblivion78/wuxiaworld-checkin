//! Hears from WebView2 when a process behind one of our windows dies.
//!
//! WebView2 draws a window from separate processes: one browser process for
//! the whole app and a page (renderer) process. When one dies (a crash, out
//! of memory, a runtime update), the window stays open with nothing in it,
//! and it stays that way until someone acts on WebView2's ProcessFailed
//! event. Neither Tauri nor wry listens to it. e2e/windows-blank.py kills
//! each process on real Windows and checks the window comes back.

use tauri::{AppHandle, WebviewWindow};

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub enum Failure {
    /// The browser process is gone: every window's webview is dead for good
    /// and only a new window helps.
    Browser,
    /// The page's process is gone: a reload starts a new one.
    Page,
    /// The page hasn't reacted for a while; it may still recover.
    Hung,
}

/// Calls `on_failure` with what died and why, for Activity. The callback runs
/// inside a WebView2 event, so it must only start a task (building a window
/// there deadlocks).
#[cfg(target_os = "windows")]
pub fn watch(app: &AppHandle, win: &WebviewWindow, on_failure: impl Fn(Failure, String) + Send + 'static) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::ProcessFailedEventHandler;
    use windows_core::Interface;

    let log_app = app.clone();
    let res = win.with_webview(move |view| unsafe {
        let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            args.ProcessFailedKind(&mut kind)?;
            let failure = match kind {
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => Failure::Browser,
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => Failure::Page,
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => Failure::Hung,
                // Graphics, sound and other helpers: WebView2 restarts them.
                _ => return Ok(()),
            };
            let (mut reason, mut code) = (COREWEBVIEW2_PROCESS_FAILED_REASON::default(), 0);
            if let Ok(more) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                let _ = more.Reason(&mut reason);
                let _ = more.ExitCode(&mut code);
            }
            on_failure(failure, describe(failure, reason.0, code));
            Ok(())
        }));
        let mut token = 0;
        if let Err(e) = view.controller().CoreWebView2().and_then(|w| w.add_ProcessFailed(&handler, &mut token)) {
            // Not from here: this is the UI thread, and logging updates windows.
            tauri::async_runtime::spawn(async move {
                crate::state::log(&log_app, "warn", format!("Can't watch the window for crashes: {e}"));
            });
        }
    });
    if let Err(e) = res {
        crate::state::log(app, "warn", format!("Can't watch the window for crashes: {e}"));
    }
}

#[cfg(not(target_os = "windows"))]
pub fn watch(_: &AppHandle, _: &WebviewWindow, _: impl Fn(Failure, String) + Send + 'static) {}

/// e.g. "WebView2's browser process ran out of memory, code 0xE0000008".
/// `reason` is a COREWEBVIEW2_PROCESS_FAILED_REASON.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn describe(failure: Failure, reason: i32, code: i32) -> String {
    let what = if failure == Failure::Browser { "browser" } else { "page" };
    let why = match reason {
        1 => "stopped responding",
        2 => "was ended by something else",
        3 => "crashed",
        4 => "couldn't start",
        5 => "ran out of memory",
        6 => "lost its data folder",
        _ => "stopped unexpectedly",
    };
    format!("WebView2's {what} process {why}, code 0x{code:X}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_died_and_why() {
        assert_eq!(
            describe(Failure::Browser, 5, 0xE000_0008_u32 as i32),
            "WebView2's browser process ran out of memory, code 0xE0000008"
        );
        assert_eq!(describe(Failure::Page, 3, 1), "WebView2's page process crashed, code 0x1");
    }
}
