//! The user's own Dropbox, for sync.rs: signing in with their browser, and
//! reading and writing small files in this app's folder (Apps/<app name>).
//! Dropbox lets the app see only that folder.
//!
//! Signing in is OAuth with PKCE, which needs no secret in the app: the app
//! key below is public. What Dropbox gives back is kept in the keychain.

use crate::creds;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The app key from the Dropbox developer console (public, not the secret).
const APP_KEY: &str = "gdp89m6gen1557r";
/// Dropbox sends the browser back here; the console lists this same address.
const PORT: u16 = 47653;
/// How long the user has to approve it in the browser.
const APPROVE_WITHIN: Duration = Duration::from_secs(10 * 60);
/// Far more than a list of novels takes.
const MAX_FILE: u64 = 8 * 1024 * 1024;

#[derive(Debug)]
pub enum Fail {
    /// The user took the app's access away, or it was never given.
    SignedOut,
    Other(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Fail::SignedOut => "Dropbox isn't connected anymore",
            Fail::Other(e) => e,
        })
    }
}

/// e2e: debug builds can talk to a mock Dropbox.
fn test_env(name: &str) -> Option<String> {
    cfg!(debug_assertions).then(|| std::env::var(name).ok()).flatten()
}

fn app_key() -> String {
    test_env("WW_DROPBOX").map_or(APP_KEY.into(), |_| "test-key".into())
}

pub fn available() -> bool {
    !app_key().is_empty()
}

fn host(name: &str) -> String {
    test_env("WW_DROPBOX").unwrap_or_else(|| format!("https://{name}"))
}

fn redirect_uri() -> String {
    format!("http://localhost:{PORT}/")
}

fn random() -> [u8; 32] {
    let mut b = [0; 32];
    // Only fails on a system without any source of randomness.
    getrandom::fill(&mut b).expect("the system's random numbers");
    b
}

pub fn random_hex() -> String {
    random()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// base64url without padding, as PKCE wants it.
fn base64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | *b as u32) << (8 * (3 - c.len()));
        out.extend((0..=c.len()).map(|i| ABC[(n >> (18 - 6 * i) & 63) as usize] as char));
    }
    out
}

fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

// ---------------------------------------------------------------- sign-in --

static TURN: AtomicU64 = AtomicU64::new(0);

/// Each click on Connect takes over from the one before.
pub fn new_turn() -> u64 {
    TURN.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn is_turn(turn: u64) -> bool {
    TURN.load(Ordering::SeqCst) == turn
}

/// The code in the request the browser comes back with. None: some other
/// request, like the tab's icon.
fn code_in(request: &str, state: &str) -> Option<Result<String, String>> {
    let target = request.strip_prefix("GET ")?.split(' ').next()?;
    let url = url::Url::parse("http://localhost").ok()?.join(target).ok()?;
    let get = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    if get("state")? != state {
        return None;
    }
    match (get("code"), get("error")) {
        (Some(code), _) => Some(Ok(code)),
        (None, Some(e)) if e == "access_denied" => Some(Err("Dropbox wasn't connected: you chose Cancel".into())),
        (None, e) => Some(Err(format!("Dropbox didn't connect ({})", e.unwrap_or_else(|| "no answer".into())))),
    }
}

/// Waits for the browser to come back with Dropbox's answer.
fn wait_for_code(listeners: &[TcpListener], state: &str, turn: u64) -> Result<String, String> {
    let end = Instant::now() + APPROVE_WITHIN;
    while Instant::now() < end {
        if !is_turn(turn) {
            return Err("Connecting was stopped".into());
        }
        for l in listeners {
            let Ok((mut s, _)) = l.accept() else { continue };
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
            let (mut got, mut buf) = (Vec::new(), [0; 2048]);
            while got.len() < 16 * 1024 && !got.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let answer = code_in(&String::from_utf8_lossy(&got), state);
            let (status, text) = match &answer {
                None => ("404 Not Found", "Nothing here."),
                Some(Ok(_)) => ("200 OK", "Almost done. You can close this tab and go back to Wuxiaworld Check-In."),
                Some(Err(_)) => ("200 OK", "Dropbox wasn't connected. You can close this tab."),
            };
            let page = format!("<!doctype html><meta charset=utf-8><title>Wuxiaworld Check-In</title><body style=\"font:18px system-ui;background:#14121f;color:#eee;display:grid;place-items:center;height:90vh\"><p>{text}");
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
            if let Some(a) = answer {
                return a;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("Dropbox wasn't approved in time. Click Connect Dropbox to try again".into())
}

fn listen() -> Result<Vec<TcpListener>, String> {
    // "localhost" can mean either of these to the browser. The first may
    // still be held for a moment by the click before this one.
    for _ in 0..20 {
        if let Ok(v4) = TcpListener::bind(("127.0.0.1", PORT)) {
            let all: Vec<TcpListener> = [Some(v4), TcpListener::bind(("::1", PORT)).ok()].into_iter().flatten().collect();
            if all.iter().all(|l| l.set_nonblocking(true).is_ok()) {
                return Ok(all);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("Another program is using port {PORT}, which Dropbox needs to answer. Restart the computer and try again"))
}

pub async fn sign_in(turn: u64) -> Result<(), String> {
    blocking(move || {
        let (verifier, state) = (base64url(&random()), random_hex());
        let listeners = listen()?;
        let mut url = url::Url::parse(&format!("{}/oauth2/authorize", host("www.dropbox.com"))).map_err(|e| e.to_string())?;
        url.query_pairs_mut()
            .append_pair("client_id", &app_key())
            .append_pair("response_type", "code")
            .append_pair("code_challenge", &challenge(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("token_access_type", "offline")
            .append_pair("redirect_uri", &redirect_uri())
            .append_pair("state", &state);
        crate::open_in_browser(url.as_str()).map_err(|e| format!("Couldn't open your browser: {e}"))?;
        let code = wait_for_code(&listeners, &state, turn)?;
        let v = token(&[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &verifier), ("redirect_uri", &redirect_uri())])
            .map_err(|e| match e {
                Fail::SignedOut => "Dropbox didn't accept the sign-in. Click Connect Dropbox to try again".to_string(),
                e => e.to_string(),
            })?;
        let refresh = v["refresh_token"].as_str().ok_or("Dropbox didn't answer as expected")?;
        if !is_turn(turn) {
            return Err("Connecting was stopped".into());
        }
        creds::set_dropbox(refresh).map_err(|e| format!("Couldn't save the Dropbox sign-in in your keychain: {e}"))?;
        *TOKEN.lock().unwrap() = Tokens { refresh: Some(refresh.into()), access: access_in(&v) };
        Ok(())
    })
    .await
}

/// Gives the access back and forgets it. Without a connection it's only
/// forgotten here.
pub async fn sign_out() {
    let _ = blocking(|| {
        let _ = Client.call("api.dropboxapi.com", "/2/auth/token/revoke", None, b"null", Some("application/json"));
        creds::clear_dropbox();
        *TOKEN.lock().unwrap() = Tokens::default();
        Ok::<_, String>(())
    })
    .await;
}

// --------------------------------------------------------------- requests --

#[derive(Default)]
struct Tokens {
    refresh: Option<String>,
    /// Good for a few hours, and until when.
    access: Option<(String, Instant)>,
}

static TOKEN: Mutex<Tokens> = Mutex::new(Tokens { refresh: None, access: None });

fn access_in(v: &Value) -> Option<(String, Instant)> {
    let secs = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300);
    Some((v["access_token"].as_str()?.into(), Instant::now() + Duration::from_secs(secs)))
}

fn agent() -> ureq::Agent {
    crate::updater::http_agent(Duration::from_secs(60), "wuxiaworld-checkin")
}

fn unreachable(e: ureq::Error) -> Fail {
    Fail::Other(format!("Can't reach Dropbox right now; it tries again on its own ({e})"))
}

fn token(form: &[(&str, &str)]) -> Result<Value, Fail> {
    let key = app_key();
    let form = form.iter().copied().chain([("client_id", key.as_str())]);
    let mut res = agent()
        .post(format!("{}/oauth2/token", host("api.dropboxapi.com")))
        .config()
        .http_status_as_error(false)
        .build()
        .send_form(form)
        .map_err(unreachable)?;
    let status = res.status().as_u16();
    let text = res.body_mut().read_to_string().unwrap_or_default();
    match status {
        200 => serde_json::from_str(&text).map_err(|_| Fail::Other("Dropbox didn't answer as expected".into())),
        400 | 401 if text.contains("invalid_grant") => Err(Fail::SignedOut),
        _ => Err(Fail::Other(format!("Dropbox answered with an error ({status})"))),
    }
}

/// The key for the next requests, renewed when it ran out.
fn access(renew: bool) -> Result<String, Fail> {
    let mut t = TOKEN.lock().unwrap();
    if let Some((a, until)) = t.access.as_ref().filter(|_| !renew) {
        if Instant::now() < *until {
            return Ok(a.clone());
        }
    }
    if t.refresh.is_none() {
        t.refresh = test_env("WW_DROPBOX_TOKEN").or_else(creds::get_dropbox);
    }
    let refresh = t.refresh.clone().ok_or(Fail::SignedOut)?;
    let v = token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh)])?;
    t.access = access_in(&v);
    t.access.as_ref().map(|(a, _)| a.clone()).ok_or(Fail::Other("Dropbox didn't answer as expected".into()))
}

/// Runs off the async threads: ureq waits.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.unwrap_or_else(|_| Err("Something went wrong with Dropbox".into()))
}

pub async fn run<T: Send + 'static>(f: impl FnOnce(&Client) -> Result<T, Fail> + Send + 'static) -> Result<T, Fail> {
    let done = tauri::async_runtime::spawn_blocking(move || f(&Client)).await;
    done.unwrap_or_else(|_| Err(Fail::Other("Something went wrong with Dropbox".into())))
}

pub struct FileInfo {
    pub name: String,
    /// Changes with every new version of the file.
    pub rev: String,
}

pub struct Client;

impl Client {
    /// The answer's body; Ok(None) for "there's no such file".
    fn call(&self, at: &str, path: &str, arg: Option<Value>, body: &[u8], kind: Option<&str>) -> Result<Option<Vec<u8>>, Fail> {
        let mut renew = false;
        loop {
            let mut req = agent()
                .post(format!("{}{path}", host(at)))
                .header("Authorization", format!("Bearer {}", access(renew)?))
                .header("Content-Type", kind.unwrap_or("application/octet-stream"));
            if let Some(a) = &arg {
                req = req.header("Dropbox-API-Arg", a.to_string());
            }
            let mut res = req.config().http_status_as_error(false).build().send(body).map_err(unreachable)?;
            let status = res.status().as_u16();
            let read = res.body_mut().with_config().limit(MAX_FILE).read_to_vec();
            if status == 200 {
                return read.map(Some).map_err(unreachable);
            }
            let text = String::from_utf8_lossy(&read.unwrap_or_default()).into_owned();
            return match status {
                401 if text.contains("missing_scope") => Err(Fail::Other(
                    "The Dropbox app is missing a permission. Tick files.metadata.read, files.content.read and files.content.write in its Permissions tab, then connect again".into(),
                )),
                401 if !renew => {
                    renew = true;
                    continue;
                }
                401 => Err(Fail::SignedOut),
                409 if text.contains("not_found") => Ok(None),
                409 if text.contains("insufficient_space") => Err(Fail::Other("Your Dropbox is full".into())),
                429 => Err(Fail::Other("Dropbox asks to wait a moment; it tries again on its own".into())),
                _ => Err(Fail::Other(format!("Dropbox answered with an error ({status})"))),
            };
        }
    }

    pub fn list(&self) -> Result<Vec<FileInfo>, Fail> {
        let mut out = Vec::new();
        let (mut path, mut ask) = ("/2/files/list_folder", json!({ "path": "" }));
        loop {
            let Some(body) = self.call("api.dropboxapi.com", path, None, ask.to_string().as_bytes(), Some("application/json"))? else { return Ok(out) };
            let v: Value = serde_json::from_slice(&body).map_err(|_| Fail::Other("Dropbox didn't answer as expected".into()))?;
            for e in v["entries"].as_array().into_iter().flatten().filter(|e| e[".tag"] == "file") {
                if let (Some(name), Some(rev)) = (e["name"].as_str(), e["rev"].as_str()) {
                    out.push(FileInfo { name: name.into(), rev: rev.into() });
                }
            }
            if v["has_more"] != true {
                return Ok(out);
            }
            (path, ask) = ("/2/files/list_folder/continue", json!({ "cursor": v["cursor"] }));
        }
    }

    pub fn download(&self, name: &str) -> Result<Option<Vec<u8>>, Fail> {
        self.call("content.dropboxapi.com", "/2/files/download", Some(json!({ "path": format!("/{name}") })), b"", None)
    }

    pub fn upload(&self, name: &str, text: &[u8]) -> Result<(), Fail> {
        let arg = json!({ "path": format!("/{name}"), "mode": "overwrite", "mute": true });
        self.call("content.dropboxapi.com", "/2/files/upload", Some(arg), text, None).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_as_the_standard_says() {
        // The example in RFC 7636, appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!((base64url(b"f"), base64url(b"fo"), base64url(b"foo")), ("Zg".into(), "Zm8".into(), "Zm9v".into()));
        assert_eq!(base64url(&random()).len(), 43);
    }

    #[test]
    fn only_dropboxs_own_answer_counts() {
        let ask = |s: &str| code_in(&format!("GET {s} HTTP/1.1\r\nHost: localhost\r\n\r\n"), "abc");
        assert_eq!(ask("/?code=x%2By&state=abc"), Some(Ok("x+y".into())));
        assert_eq!(ask("/?code=x&state=other"), None);
        assert_eq!(ask("/favicon.ico"), None);
        assert!(ask("/?error=access_denied&state=abc").unwrap().unwrap_err().contains("Cancel"));
        assert_eq!(code_in("POST /?code=x&state=abc HTTP/1.1", "abc"), None);
        assert_eq!(code_in("", "abc"), None);
    }
}
