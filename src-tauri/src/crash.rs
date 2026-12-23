//! Names the program at fault when WebView2 crashes.
//!
//! WebView2 writes a crash file (a Windows minidump) into its data folder.
//! It lists every module (.dll) loaded in the process and the address of the
//! crash, which together tell whose code it was. Overlays, window managers
//! and security tools load their own code into other programs' processes, so
//! that is often not WebView2's. Only module names are read, on this PC; the
//! files hold browser memory and are never copied or sent.

use crate::state::{self, now_ms, AppState};
use std::path::Path;
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Debug, PartialEq)]
struct Crash {
    code: u32,
    /// "ntdll.dll 10.0.26100.1"; None if the address is in no module.
    module: Option<String>,
    /// Code from neither Windows nor WebView2: "DisplayTool\hook.dll".
    others: Vec<String>,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// Reads MINIDUMP_HEADER, its exception stream (6) and module list (4).
fn parse(b: &[u8]) -> Option<Crash> {
    if b.get(..4)? != b"MDMP" {
        return None;
    }
    let (count, dir) = (u32_at(b, 8)? as usize, u32_at(b, 12)? as usize);
    let stream = |kind: u32| {
        (0..count.min(256)).map(|i| dir + i * 12).find(|&d| u32_at(b, d) == Some(kind)).and_then(|d| u32_at(b, d + 8)).map(|r| r as usize)
    };
    let exception = stream(6)?;
    let (code, address) = (u32_at(b, exception + 8)?, u64_at(b, exception + 24)?);
    let (mut module, mut others) = (None, Vec::new());
    let list = stream(4)?;
    for i in 0..(u32_at(b, list)? as usize).min(4096) {
        let m = list + 4 + i * 108;
        let (base, size, name) = (u64_at(b, m)?, u32_at(b, m + 8)? as u64, u32_at(b, m + 20)? as usize);
        let len = u32_at(b, name)? as usize;
        let wide: Vec<u16> = b.get(name + 4..name.checked_add(4 + len)?)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let path = String::from_utf16_lossy(&wide);
        let short = short_name(&path);
        if address >= base && address - base < size {
            let (hi, lo) = (u32_at(b, m + 32)?, u32_at(b, m + 36)?);
            module = Some(format!("{short} {}.{}.{}.{}", hi >> 16, hi & 0xFFFF, lo >> 16, lo & 0xFFFF));
        }
        if !is_expected(&path) && !others.contains(&short) {
            others.push(short);
        }
    }
    Some(Crash { code, module, others })
}

/// Part of Windows or of WebView2 itself.
fn is_expected(path: &str) -> bool {
    let p = path.to_lowercase();
    p.contains(r":\windows\") || p.contains(r"\microsoft\edgewebview\")
}

/// The file, with its folder (usually the program's name) unless expected.
fn short_name(path: &str) -> String {
    let mut parts = path.rsplit('\\');
    let file = parts.next().unwrap_or(path);
    match parts.next() {
        Some(folder) if !is_expected(path) && !folder.ends_with(':') => format!("{folder}\\{file}"),
        _ => file.to_string(),
    }
}

fn describe(c: &Crash, ago_ms: i64) -> String {
    let when = match ago_ms / 60_000 {
        0..=1 => String::new(),
        m @ 2..=119 => format!(" {m} minutes ago"),
        m => format!(" {} hours ago", m / 60),
    };
    let place = c.module.as_deref().unwrap_or("code that belongs to no file");
    let others = if c.others.is_empty() {
        "No other program's code was loaded in it".to_string()
    } else {
        format!("Other programs' code loaded in it: {}", c.others.join(", "))
    };
    format!("WebView2 crashed{when} in {place}, code 0x{:X}. {others}", c.code)
}

static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Notes the crashes since the last look in Activity (the first time, those
/// of the last 2 days). True if there were any.
fn report_new(app: &AppHandle, folder: &Path) -> bool {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_ms();
    let seen = app.state::<AppState>().data.lock().unwrap().status.crash_seen_ms.unwrap_or(now - 2 * 86_400_000);
    let modified = |e: &std::fs::DirEntry| {
        let t = e.metadata().ok()?.modified().ok()?;
        Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
    };
    let mut new: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "dmp"))
        .filter_map(|e| Some((modified(&e)?, e.path())))
        .filter(|(t, _)| *t > seen)
        .collect();
    new.sort();
    let Some(&(newest, _)) = new.last() else { return false };
    for (t, path) in new.iter().rev().take(3).rev() {
        if let Some(c) = std::fs::read(path).ok().and_then(|b| parse(&b)) {
            state::log(app, "warn", describe(&c, now - t));
        }
    }
    state::update(app, |d| d.status.crash_seen_ms = Some(newest));
    true
}

/// Looks for a crash file every second for up to `secs`: WebView2 takes a
/// moment to write it.
pub fn look(app: &AppHandle, secs: u64) {
    if !cfg!(target_os = "windows") {
        return;
    }
    let Ok(dir) = app.path().app_local_data_dir() else { return };
    let folder = dir.join("EBWebView").join("Crashpad").join("reports");
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for _ in 0..secs {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let (app, folder) = (app.clone(), folder.clone());
            if tauri::async_runtime::spawn_blocking(move || report_new(&app, &folder)).await.unwrap_or(true) {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minidump with the given crash address and (path, base) modules of
    /// 0x1000 bytes, version 1.2.3.4.
    fn dump(address: u64, modules: &[(&str, u64)]) -> Vec<u8> {
        let mut b = vec![0u8; 32 + 24];
        b[..4].copy_from_slice(b"MDMP");
        let put = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut b, 8, 2);
        put(&mut b, 12, 32);
        let ex = b.len();
        b.resize(ex + 168, 0);
        put(&mut b, ex + 8, 0xC000_0005);
        b[ex + 24..ex + 32].copy_from_slice(&address.to_le_bytes());
        let list = b.len();
        b.resize(list + 4 + modules.len() * 108, 0);
        put(&mut b, list, modules.len() as u32);
        for (i, (path, base)) in modules.iter().enumerate() {
            let m = list + 4 + i * 108;
            b[m..m + 8].copy_from_slice(&base.to_le_bytes());
            put(&mut b, m + 8, 0x1000);
            let name = b.len() as u32;
            put(&mut b, m + 20, name);
            put(&mut b, m + 32, 1 << 16 | 2);
            put(&mut b, m + 36, 3 << 16 | 4);
            let wide: Vec<u8> = path.encode_utf16().flat_map(u16::to_le_bytes).collect();
            b.extend((wide.len() as u32).to_le_bytes());
            b.extend(wide);
        }
        for (i, (kind, at)) in [(6, ex), (4, list)].into_iter().enumerate() {
            put(&mut b, 32 + i * 12, kind);
            put(&mut b, 32 + i * 12 + 8, at as u32);
        }
        b
    }

    const NTDLL: (&str, u64) = (r"C:\Windows\System32\ntdll.dll", 0x10_000);
    const EDGE: (&str, u64) = (r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application\159.0\msedge.dll", 0x20_000);
    const HOOK: (&str, u64) = (r"C:\Program Files\DisplayTool\hook.dll", 0x30_000);

    #[test]
    fn names_the_module_that_crashed() {
        let c = parse(&dump(0x30_010, &[NTDLL, EDGE, HOOK])).unwrap();
        assert_eq!(c.module.as_deref(), Some(r"DisplayTool\hook.dll 1.2.3.4"));
        assert_eq!(c.others, [r"DisplayTool\hook.dll"]);
        assert_eq!(
            describe(&c, 3 * 3_600_000),
            r"WebView2 crashed 3 hours ago in DisplayTool\hook.dll 1.2.3.4, code 0xC0000005. Other programs' code loaded in it: DisplayTool\hook.dll"
        );
        let c = parse(&dump(0x20_FFF, &[NTDLL, EDGE])).unwrap();
        assert_eq!((c.module.as_deref(), c.others.len()), (Some("msedge.dll 1.2.3.4"), 0));
        assert_eq!(parse(&dump(0x21_000, &[EDGE])).unwrap().module, None);
    }

    #[test]
    fn a_broken_file_is_ignored() {
        let d = dump(0x10_010, &[NTDLL, EDGE]);
        assert_eq!(parse(b"not a dump"), None);
        for cut in 0..d.len() {
            let _ = parse(&d[..cut]);
        }
        let mut wild = d;
        for b in &mut wild[8..] {
            *b = 0xFF;
        }
        assert_eq!(parse(&wild), None);
    }
}
