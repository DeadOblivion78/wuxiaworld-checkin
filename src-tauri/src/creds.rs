//! Optional saved login for automatic re-login, kept in the OS keychain
//! (Windows Credential Manager / macOS Keychain). Never written to disk by us.

const SERVICE: &str = "com.deadoblivion78.wuxiaworld-checkin";
const ACCOUNT: &str = "wuxiaworld-login";

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

fn entry() -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, ACCOUNT).ok()
}

pub fn get() -> Option<Credentials> {
    let s = entry()?.get_password().ok()?;
    serde_json::from_str(&s).ok()
}

static HAS: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Cached so the popup can ask often without touching the keychain each time.
pub fn has() -> bool {
    let mut h = HAS.lock().unwrap();
    *h.get_or_insert_with(|| get().is_some())
}

pub fn set(c: &Credentials) -> Result<(), String> {
    let json = serde_json::to_string(c).map_err(|e| e.to_string())?;
    entry()
        .ok_or("Keychain unavailable")?
        .set_password(&json)
        .map_err(|e| e.to_string())?;
    *HAS.lock().unwrap() = Some(true);
    Ok(())
}

pub fn clear() {
    if let Some(e) = entry() {
        let _ = e.delete_credential();
    }
    *HAS.lock().unwrap() = Some(false);
}

/// The site login's refresh token, for runs without a window (v0.2.27).
/// Only in the keychain, never on disk or in logs.
const SESSION: &str = "wuxiaworld-session";

fn session_entry() -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, SESSION).ok()
}

pub fn set_session(refresh_token: &str) -> Result<(), String> {
    session_entry().ok_or("Keychain unavailable")?.set_password(refresh_token).map_err(|e| e.to_string())
}

#[allow(dead_code)]
pub fn get_session() -> Option<String> {
    session_entry()?.get_password().ok()
}

pub fn clear_session() {
    if let Some(e) = session_entry() {
        let _ = e.delete_credential();
    }
}

/// The Dropbox sign-in, for syncing (dropbox.rs).
const DROPBOX: &str = "dropbox-sync";

fn dropbox_entry() -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, DROPBOX).ok()
}

pub fn set_dropbox(refresh_token: &str) -> Result<(), String> {
    dropbox_entry().ok_or("Keychain unavailable")?.set_password(refresh_token).map_err(|e| e.to_string())
}

pub fn get_dropbox() -> Option<String> {
    dropbox_entry()?.get_password().ok()
}

pub fn clear_dropbox() {
    if let Some(e) = dropbox_entry() {
        let _ = e.delete_credential();
    }
}
