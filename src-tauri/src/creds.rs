//! Optional saved login for automatic re-login, kept in the OS keychain
//! (Windows Credential Manager / macOS Keychain). Never written to disk by us.

#[cfg(target_os = "macos")]
use mac::Entry;
#[cfg(not(target_os = "macos"))]
use other::Entry;

const SERVICE: &str = "com.deadoblivion78.wuxiaworld-checkin";
const ACCOUNT: &str = "wuxiaworld-login";

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

fn entry() -> Entry {
    Entry::new(ACCOUNT)
}

pub fn get() -> Option<Credentials> {
    let s = entry().get()?;
    serde_json::from_str(&s).ok()
}

static HAS: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Cached so the popup can ask often without touching the keychain each time.
pub fn has() -> bool {
    let mut h = HAS.lock().unwrap();
    *h.get_or_insert_with(|| entry().exists())
}

pub fn set(c: &Credentials) -> Result<(), String> {
    let json = serde_json::to_string(c).map_err(|e| e.to_string())?;
    entry().set(&json)?;
    *HAS.lock().unwrap() = Some(true);
    Ok(())
}

pub fn clear() {
    entry().delete();
    *HAS.lock().unwrap() = Some(false);
}

/// The site login's refresh token, for runs without a window (v0.2.27).
/// Only in the keychain, never on disk or in logs.
const SESSION: &str = "wuxiaworld-session";

fn session_entry() -> Entry {
    Entry::new(SESSION)
}

pub fn set_session(refresh_token: &str) -> Result<(), String> {
    session_entry().set(refresh_token)
}

#[allow(dead_code)]
pub fn get_session() -> Option<String> {
    session_entry().get()
}

pub fn clear_session() {
    session_entry().delete();
}

/// The Dropbox sign-in, for syncing (dropbox.rs).
const DROPBOX: &str = "dropbox-sync";

fn dropbox_entry() -> Entry {
    Entry::new(DROPBOX)
}

pub fn set_dropbox(refresh_token: &str) -> Result<(), String> {
    dropbox_entry().set(refresh_token)
}

pub fn get_dropbox() -> Option<String> {
    dropbox_entry().get()
}

pub fn clear_dropbox() {
    dropbox_entry().delete();
}

#[cfg(not(target_os = "macos"))]
mod other {
    pub struct Entry(&'static str);

    impl Entry {
        pub fn new(account: &'static str) -> Self {
            Entry(account)
        }
        fn open(&self) -> Result<keyring::Entry, String> {
            keyring::Entry::new(super::SERVICE, self.0).map_err(|e| e.to_string())
        }
        pub fn get(&self) -> Option<String> {
            self.open().ok()?.get_password().ok()
        }
        pub fn exists(&self) -> bool {
            self.get().is_some()
        }
        pub fn set(&self, secret: &str) -> Result<(), String> {
            self.open()?.set_password(secret).map_err(|e| e.to_string())
        }
        pub fn delete(&self) {
            if let Ok(e) = self.open() {
                let _ = e.delete_credential();
            }
        }
    }
}

/// The Mac's keychain, through Apple's own `security` tool. macOS lets the
/// program that saved something read it without asking, and knows an app that
/// isn't signed with a paid Apple account only by its exact build: after every
/// update it asked for the password again. The tool stays the same. The user
/// chose this (2026-12-29), knowing that other programs of theirs can ask the
/// tool too.
#[cfg(target_os = "macos")]
mod mac {
    use super::SERVICE;
    use std::io::Write;
    use std::process::{Command, Output, Stdio};
    use std::sync::Mutex;

    /// What the app saved itself, before v0.3.13, is under SERVICE.
    const NEW: &str = "com.deadoblivion78.wuxiaworld-checkin.saved";
    /// What the tool reads as one command.
    const LONGEST: usize = 4000;
    /// Moved, or asked for and refused, since the app started.
    static ASKED: Mutex<Vec<&str>> = Mutex::new(Vec::new());

    pub struct Entry(&'static str);

    fn tool(args: &[&str]) -> Option<Output> {
        Command::new("/usr/bin/security").args(args).stdin(Stdio::null()).output().ok()
    }

    /// Only whether it's there. That never asks for a password.
    fn there(service: &str, account: &str) -> bool {
        tool(&["find-generic-password", "-s", service, "-a", account]).is_some_and(|o| o.status.success())
    }

    fn remove(service: &str, account: &str) {
        tool(&["delete-generic-password", "-s", service, "-a", account]);
    }

    fn hex(s: &str) -> String {
        s.bytes().map(|b| format!("{b:02x}")).collect()
    }

    fn unhex(s: &str) -> Option<String> {
        let s = s.trim().as_bytes();
        let all: Option<Vec<u8>> = s.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect();
        String::from_utf8(all.filter(|_| s.len() % 2 == 0)?).ok()
    }

    impl Entry {
        pub fn new(account: &'static str) -> Self {
            Entry(account)
        }

        fn read(&self) -> Option<String> {
            let o = tool(&["find-generic-password", "-s", NEW, "-a", self.0, "-w"])?;
            unhex(std::str::from_utf8(&o.stdout).ok().filter(|_| o.status.success())?)
        }

        pub fn get(&self) -> Option<String> {
            self.read().or_else(|| self.moved())
        }

        /// Takes over what an older version saved. Here macOS asks, one last
        /// time; if the user says no, not again until the next start.
        fn moved(&self) -> Option<String> {
            let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
            if asked.contains(&self.0) {
                // Another task may have just moved it.
                return self.read();
            }
            if there(NEW, self.0) || !there(SERVICE, self.0) {
                return None;
            }
            asked.push(self.0);
            let secret = keyring::Entry::new(SERVICE, self.0).ok()?.get_password().ok()?;
            let _ = self.set(&secret);
            Some(secret)
        }

        pub fn exists(&self) -> bool {
            there(NEW, self.0) || there(SERVICE, self.0)
        }

        pub fn set(&self, secret: &str) -> Result<(), String> {
            // Over its input: other programs can see a command's arguments.
            let line = format!("add-generic-password -U -s \"{NEW}\" -a \"{}\" -w \"{}\"\n", self.0, hex(secret));
            if line.len() > LONGEST {
                return Err("It's too long for the keychain".into());
            }
            let run = || -> std::io::Result<()> {
                let mut p = Command::new("/usr/bin/security").arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
                if let Some(mut to) = p.stdin.take() {
                    to.write_all(line.as_bytes())?;
                }
                p.wait().map(|_| ())
            };
            run().map_err(|e| e.to_string())?;
            if self.read().as_deref() != Some(secret) {
                return Err("The keychain didn't take it".into());
            }
            remove(SERVICE, self.0);
            Ok(())
        }

        pub fn delete(&self) {
            remove(NEW, self.0);
            remove(SERVICE, self.0);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Uses the real keychain, under names of its own.
        #[test]
        fn saves_reads_and_moves() {
            let e = Entry("test-entry");
            e.delete();
            assert!(!e.exists() && e.get().is_none());
            let odd = "{\"p\":\"a \\\"b' $(c) é\n\"}";
            e.set("first").unwrap();
            e.set(odd).unwrap();
            assert_eq!(e.get().as_deref(), Some(odd));
            assert!(e.exists());
            e.delete();
            assert!(!e.exists());
            assert!(e.set(&"x".repeat(3000)).is_err());

            // Saved by an older version (here by this program, so nothing asks).
            keyring::Entry::new(SERVICE, "test-entry").unwrap().set_password("old").unwrap();
            assert!(e.exists());
            assert_eq!(e.get().as_deref(), Some("old"));
            assert!(!there(SERVICE, "test-entry") && there(NEW, "test-entry"));
            assert_eq!(e.get().as_deref(), Some("old"));
            e.delete();
        }
    }
}
