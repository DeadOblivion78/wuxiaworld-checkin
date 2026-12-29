//! Self-update from the public download repo.
//!
//! The release workflow publishes `latest.json` next to the installers in
//! DeadOblivion78/wuxiaworld-checkin-releases. The app reads it, downloads the
//! installer for this OS over HTTPS, checks its SHA-256 against latest.json,
//! then swaps itself and restarts. Your data lives in the app's data folder,
//! which updates never touch (and state.rs keeps a backup per version).

use crate::state::{self, AppState};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Manager};

pub const FEED: &str =
    "https://github.com/DeadOblivion78/wuxiaworld-checkin-releases/releases/latest/download/latest.json";

#[derive(Deserialize, Debug, Clone)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Feed {
    pub version: String,
    pub windows: Option<Asset>,
    pub macos: Option<Asset>,
}

fn parse_ver(v: &str) -> Vec<u64> {
    v.trim_start_matches('v')
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

pub fn newer(candidate: &str, current: &str) -> bool {
    parse_ver(candidate) > parse_ver(current)
}

fn agent() -> ureq::Agent {
    http_agent(Duration::from_secs(300), "wuxiaworld-checkin-updater")
}

/// Every HTTP client in the app must come from here: ureq is built without
/// rustls, and an agent that doesn't name the OS's TLS panics on its first
/// https request (v0.2.0's cover download crashed the app that way).
pub fn http_agent(timeout: Duration, user_agent: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .user_agent(user_agent)
        // The OS's own TLS (SChannel / Security.framework): nothing extra bundled.
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                // Trust the OS's own root store. ureq's default (WebPki) turns the
                // built-in roots off, and SChannel then rejects some CDNs (v0.2.1 covers).
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn fetch_feed() -> Result<Feed, String> {
    let mut res = agent().get(FEED).call().map_err(|e| format!("update check failed: {e}"))?;
    res.body_mut().read_json::<Feed>().map_err(|e| format!("bad update feed: {e}"))
}

fn asset_for_this_os(feed: &Feed) -> Option<Asset> {
    if cfg!(target_os = "windows") {
        feed.windows.clone()
    // The Mac build is for Apple Silicon only since v0.3.11.
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        feed.macos.clone()
    } else {
        None
    }
}

fn download(asset: &Asset, version: &str) -> Result<PathBuf, String> {
    let mut res = agent().get(&asset.url).call().map_err(|e| format!("download failed: {e}"))?;
    let bytes = res
        .body_mut()
        .with_config()
        .limit(300 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("download failed: {e}"))?;
    let hash = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
    if !hash.eq_ignore_ascii_case(asset.sha256.trim()) {
        return Err("downloaded update didn't match its checksum; skipped".into());
    }
    let name = asset.url.rsplit('/').next().unwrap_or("update.bin");
    let dir = std::env::temp_dir().join(format!("wuxiaworld-checkin-update-{version}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

/// The Windows update steps: wait until this app (process `pid`) has really
/// quit, up to about a minute, install silently, give its webview helpers a
/// moment to close, then start the app again. Starting while the old
/// webview was still shutting down could leave the new window blank.
/// Part of the path of this app's webview data folder (under %LOCALAPPDATA%):
/// the app's identifier in tauri.conf.json.
pub const WEBVIEW_DIR_MARK: &str = "com.deadoblivion78.wuxiaworld-checkin";

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn windows_script(installer: &std::path::Path, exe: &std::path::Path, pid: u32) -> String {
    [
        "@echo off".to_string(),
        "chcp 65001 >NUL".into(),
        "ping -n 3 127.0.0.1 >NUL".into(),
        "set n=0".into(),
        ":wait".into(),
        "set /a n+=1".into(),
        "if %n% gtr 30 goto install".into(),
        format!("tasklist /FI \"PID eq {pid}\" /NH 2>NUL | find \" {pid} \" >NUL"),
        "if not errorlevel 1 (ping -n 3 127.0.0.1 >NUL & goto wait)".into(),
        ":install".into(),
        // Its webview helpers (msedgewebview2.exe, using this app's data
        // folder) can outlive it by a few seconds, and the new copy's
        // windows can't start while they hold the folder: wait up to 20s more.
        format!(
            "powershell -NoProfile -NonInteractive -Command \"$n=0; while ($n -lt 20 -and (Get-CimInstance Win32_Process -Filter 'Name=''msedgewebview2.exe''' | Where-Object {{ $_.CommandLine -like '*{WEBVIEW_DIR_MARK}*' }})) {{ Start-Sleep 1; $n++ }}\" >NUL 2>&1"
        ),
        format!("\"{}\" /S", installer.display()),
        "ping -n 4 127.0.0.1 >NUL".into(),
        format!("start \"\" \"{}\"", exe.display()),
        String::new(),
    ]
    .join("\r\n")
}

/// Start the swap in a helper process that waits for this app to exit.
fn launch_installer(file: &PathBuf) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Silent per-user install over the current one, then start the app
        // again. The steps go in a small batch file next to the installer:
        // passing them to cmd as one argument let Rust's quoting turn every
        // `"` into `\"`, which cmd can't read ("Windows cannot find '\\'").
        let bat = file.with_file_name("install-update.cmd");
        std::fs::write(&bat, windows_script(file, &exe, std::process::id())).map_err(|e| e.to_string())?;
        std::process::Command::new("cmd")
            .raw_arg(format!("/C call \"{}\"", bat.display()))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        // exe = .../Wuxiaworld Check-In.app/Contents/MacOS/<bin>
        let app = exe
            .ancestors()
            .nth(3)
            .filter(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or("can't find the app bundle to update")?
            .to_path_buf();
        let dir = file.parent().unwrap().join("unpacked");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let ok = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(file)
            .arg("-C")
            .arg(&dir)
            .status()
            .map_err(|e| e.to_string())?
            .success();
        let new_app = std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app"));
        let Some(new_app) = new_app.filter(|_| ok) else {
            return Err("update package was empty".into());
        };
        let script = r#"sleep 2; rm -rf "$1" && mv "$2" "$1" && xattr -dr com.apple.quarantine "$1" 2>/dev/null; open "$1""#;
        std::process::Command::new("/bin/sh")
            .args(["-c", script, "sh"])
            .arg(&app)
            .arg(&new_app)
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        let _ = (file, exe);
        Err("self-update isn't supported on this OS".into())
    }
}

fn current(app: &AppHandle) -> String {
    app.package_info().version.to_string()
}

/// Check the feed. Records an available update in the status.
pub async fn check(app: &AppHandle) -> Result<Option<String>, String> {
    let feed = tauri::async_runtime::spawn_blocking(fetch_feed).await.map_err(|e| e.to_string())??;
    let cur = current(app);
    let avail = (newer(&feed.version, &cur) && asset_for_this_os(&feed).is_some()).then(|| feed.version.clone());
    state::update(app, |d| d.status.update_available = avail.clone());
    Ok(avail)
}

/// Download, verify and install the latest version, then restart.
pub async fn install(app: &AppHandle) -> Result<(), String> {
    let feed = tauri::async_runtime::spawn_blocking(fetch_feed).await.map_err(|e| e.to_string())??;
    if !newer(&feed.version, &current(app)) {
        state::update(app, |d| d.status.update_available = None);
        return Ok(());
    }
    let asset = asset_for_this_os(&feed).ok_or("no update for this OS")?;
    // Never in the middle of a reading run.
    let _guard = crate::automation::WORKER_LOCK.lock().await;
    state::log(app, "info", format!("Downloading update v{}", feed.version));
    let v = feed.version.clone();
    let file = tauri::async_runtime::spawn_blocking(move || download(&asset, &v))
        .await
        .map_err(|e| e.to_string())??;
    // The restart must not put a window over whatever the user is doing: it
    // opens again only if it was the window in use.
    let in_use = crate::ui::in_use();
    state::update(app, |d| d.status.reopen_after_update = Some(in_use));
    app.state::<AppState>().save();
    if let Err(e) = launch_installer(&file) {
        state::update(app, |d| d.status.reopen_after_update = None);
        return Err(e);
    }
    state::log(app, "info", format!("Installing v{} and restarting", feed.version));
    app.state::<AppState>().save();
    tokio::time::sleep(Duration::from_millis(400)).await;
    app.exit(0);
    Ok(())
}

/// How long an update waits for the user to be done with the window.
const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);

/// Background loop: shortly after start, then every 6 hours.
pub async fn run_loop(app: AppHandle) {
    // Check first, before any run starts: a fixed version can replace one
    // that has trouble during its runs.
    tokio::time::sleep(Duration::from_secs(8)).await;
    loop {
        match check(&app).await {
            Ok(Some(v)) => {
                let manual = app.state::<AppState>().data.lock().unwrap().settings.manual_updates;
                if manual {
                    state::log(&app, "info", format!("Update v{v} is available"));
                } else {
                    // It ends the app for a moment. Right after the user closed
                    // the window that looks as if closing it quit the app.
                    let start = std::time::Instant::now();
                    while crate::ui::busy() && start.elapsed() < LONGEST_WAIT {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    if let Err(e) = install(&app).await {
                        state::log(&app, "warn", format!("Update v{v} didn't install: {e}"));
                    }
                }
            }
            Ok(None) => {}
            Err(e) => {
                // Quiet: offline or feed not published yet.
                let _ = e;
            }
        }
        tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serve(body: &'static [u8]) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().take(2) {
                use std::io::{Read, Write};
                let mut s = s.unwrap();
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(body);
            }
        });
        format!("http://127.0.0.1:{port}/Wuxiaworld-Check-In_9.9.9_x64-setup.exe")
    }

    #[test]
    fn windows_update_script() {
        let s = windows_script(
            std::path::Path::new(r"C:\Users\A B\AppData\Local\Temp\x\setup.exe"),
            std::path::Path::new(r"C:\Users\A B\AppData\Local\Wuxiaworld Check-In\app.exe"),
            4321,
        );
        // Waits for the old app to quit before installing.
        let wait = s.find("PID eq 4321").unwrap();
        assert!(wait < s.find("setup.exe\" /S").unwrap());
        assert!(s.contains("goto wait") && s.contains(":install"));
        // Then for its webview helpers, still before installing.
        let helpers = s.find("msedgewebview2.exe").unwrap();
        assert!(wait < helpers && helpers < s.find("setup.exe\" /S").unwrap());
        assert!(s.contains("*com.deadoblivion78.wuxiaworld-checkin*"));
        assert!(s.contains("\r\n\"C:\\Users\\A B\\AppData\\Local\\Temp\\x\\setup.exe\" /S\r\n"));
        assert!(s.contains("start \"\" \"C:\\Users\\A B\\AppData\\Local\\Wuxiaworld Check-In\\app.exe\""));
        assert!(!s.contains("\\\""), "no backslash-escaped quotes");
    }

    #[test]
    fn verifies_checksum() {
        let body: &'static [u8] = b"installer bytes";
        let good = Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let url = serve(body);
        let p = download(&Asset { url: url.clone(), sha256: good }, "9.9.9-test").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), body);
        let err = download(&Asset { url, sha256: "00".repeat(32) }, "9.9.9-test").unwrap_err();
        assert!(err.contains("checksum"));
    }

    #[test]
    fn compares_versions() {
        assert!(super::newer("0.1.3", "0.1.2"));
        assert!(super::newer("v1.0.0", "0.9.9"));
        assert!(!super::newer("0.1.2", "0.1.2"));
        assert!(!super::newer("0.1.1", "0.1.2"));
    }
}
