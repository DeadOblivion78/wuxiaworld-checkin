//! Direct mode: talks to Wuxiaworld's own API
//! (gRPC-web at api2.wuxiaworld.com) instead of loading pages in a window.
//! Since v0.2.28 the rewards check and since v0.2.29 the full reading run
//! use it, and since v0.2.30 the three refresh options (see `light`, `full`
//! and `scan`); the test below came first (v0.2.24).
//!
//! The site is a single-page app and gets everything from this API. The
//! request and field numbers below come from the site's own scripts. This
//! test checks, on the real account:
//!   1. that the login token can be taken from the signed-in reader window,
//!   2. the read-only calls: account, check-in streak, missions, keys, karma,
//!      a novel's free-chapter timer and its chapter list,
//!   3. whether reading one owned or free chapter through the API counts
//!      toward the daily "read chapters" missions.
//!
//! SAFETY (hard rule: never spend keys or karma). The one exception is
//! direct/spend.rs, which unlocks the chapters the user chose in the grid when
//! they click Unlock there. Nothing in this file calls it.
//!   - Only the requests in `ALLOWED` can be sent. Unlocks, purchases,
//!     subscriptions, settings changes and mission redeems are not in it.
//!   - Opening a locked chapter can make the server unlock it, and it picks
//!     how (free timer, key or karma). So the chapter read here must be
//!     owned, unlocked or free in the chapter list, or (v0.2.26) the locked
//!     chapter right after the story's position when the API says that
//!     novel's free chapter is ready, the same thing the reader window does.
//!     The account's auto-unlock setting must be off, and an unlock by
//!     anything but the free timer halts automation.
//!   - Keys and karma are read before and after; any drop halts automation.
//!   - The token stays in memory for this test only. It's never logged or saved.

use crate::bridge::{self, open_site_window, Site};
use crate::automation::TitleOr;
use crate::state::{self, now_ms};
use serde_json::json;
use tauri::Manager;
use std::time::Duration;
use tauri::AppHandle;

pub mod spend;

/// The API's address. Debug builds can point at e2e/mock-api.mjs with `WW_API`,
/// which needs no login; release builds always use the real one.
fn mock_api() -> Option<String> {
    if cfg!(debug_assertions) { std::env::var("WW_API").ok() } else { None }
}
static API: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| mock_api().unwrap_or_else(|| "https://api2.wuxiaworld.com".into()));
const SVC: &str = "wuxiaworld.api.v2";

/// The only requests this module can send. All read-only except GetChapter,
/// which is only used on a chapter the account already has (see above).
const ALLOWED: &[&str] = &[
    "Users/GetMyUser",
    "UserStreaks/GetUserStreaks",
    "Missions/GetMyMissionProgress",
    "Vouchers/GetVoucherCounts",
    // The rewards page's list of awarded keys.
    "Vouchers/GetVoucherHistory",
    "Karma/GetMyKarmaTotals",
    "Novels/GetNovel",
    "Chapters/GetChapterList",
    "Chapters/GetChapter",
    // Where Continue Reading goes.
    "Bookmarks/GetBookmarks",
    // What the site's reader sends when a chapter has been read ("Chapter
    // marked as read!"). Moves your reading bookmark forward. Always sent
    // with ReverseAction=Fail, so it never moves the bookmark backward.
    "Bookmarks/AddBookmark",
    // Claims a reward: the daily check-in, or a finished mission's keys
    // (the Redeem button). Only sent for the check-in or for a mission the
    // API itself reports as finished and not yet redeemed. Can't spend.
    "Missions/CompleteMission",
];

// Enum values from the site's scripts.
const STREAK_CHECK_IN: u64 = 1;
const MISSION_CHECK_IN: u64 = 1;
const REWARD_KARMA: u64 = 1;
const STREAK_ACTIVE: u64 = 1;
const MISSION_READ: u64 = 3;
const VOUCHER_CHAPTERS: u64 = 3;
const UNLOCK_WTU: u64 = 4;
const LIST_CURRENT: u64 = 0;
const REVERSE_FAIL: u64 = 1;
const SORT_LAST_READ: u64 = 2;
const SORT_DESC: u64 = 1;

// ------------------------------------------------------------- protobuf --

#[derive(Clone, Debug)]
enum Val {
    Varint(u64),
    Bytes(Vec<u8>),
    Fixed,
}

/// A decoded message: (field number, value) in wire order.
#[derive(Clone, Debug, Default)]
pub struct Msg(Vec<(u32, Val)>);

fn read_varint(b: &[u8], i: &mut usize) -> Result<u64, String> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*i).ok_or("truncated varint")?;
        *i += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err("varint too long".into())
}

impl Msg {
    pub fn parse(b: &[u8]) -> Result<Msg, String> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let key = read_varint(b, &mut i)?;
            let (field, wire) = ((key >> 3) as u32, key & 7);
            let v = match wire {
                0 => Val::Varint(read_varint(b, &mut i)?),
                1 => {
                    let s = b.get(i..i + 8).ok_or("truncated fixed64")?;
                    i += 8;
                    let _ = s;
                    Val::Fixed
                }
                2 => {
                    let n = read_varint(b, &mut i)? as usize;
                    let s = b.get(i..i.checked_add(n).ok_or("bad length")?).ok_or("truncated bytes")?;
                    i += n;
                    Val::Bytes(s.to_vec())
                }
                5 => {
                    let s = b.get(i..i + 4).ok_or("truncated fixed32")?;
                    i += 4;
                    let _ = s;
                    Val::Fixed
                }
                w => return Err(format!("unsupported wire type {w}")),
            };
            out.push((field, v));
        }
        Ok(Msg(out))
    }
    fn varint(&self, f: u32) -> Option<u64> {
        self.0.iter().rev().find_map(|(n, v)| match v {
            Val::Varint(x) if *n == f => Some(*x),
            _ => None,
        })
    }
    fn uint(&self, f: u32) -> u64 {
        self.varint(f).unwrap_or(0)
    }
    fn bool(&self, f: u32) -> bool {
        self.uint(f) != 0
    }
    fn bytes(&self, f: u32) -> Option<&[u8]> {
        self.0.iter().rev().find_map(|(n, v)| match v {
            Val::Bytes(x) if *n == f => Some(x.as_slice()),
            _ => None,
        })
    }
    fn str(&self, f: u32) -> String {
        self.bytes(f).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
    }
    fn msg(&self, f: u32) -> Option<Msg> {
        self.bytes(f).and_then(|b| Msg::parse(b).ok())
    }
    fn msgs(&self, f: u32) -> Vec<Msg> {
        self.0
            .iter()
            .filter_map(|(n, v)| match v {
                Val::Bytes(x) if *n == f => Msg::parse(x).ok(),
                _ => None,
            })
            .collect()
    }
    /// google.protobuf.BoolValue / Int32Value / StringValue wrappers.
    fn wrapped_bool(&self, f: u32) -> Option<bool> {
        self.msg(f).map(|m| m.bool(1))
    }
    fn wrapped_str(&self, f: u32) -> Option<String> {
        self.msg(f).map(|m| m.str(1))
    }
    /// map<int32, int32> fields: entries are messages {1: key, 2: value}.
    fn int_map(&self, f: u32) -> Vec<(u64, i64)> {
        self.msgs(f).iter().map(|e| (e.uint(1), e.uint(2) as i64)).collect()
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}
fn enc_varint(out: &mut Vec<u8>, field: u32, v: u64) {
    put_varint(out, (field as u64) << 3);
    put_varint(out, v);
}
fn enc_bytes(out: &mut Vec<u8>, field: u32, b: &[u8]) {
    put_varint(out, ((field as u64) << 3) | 2);
    put_varint(out, b.len() as u64);
    out.extend_from_slice(b);
}

// ------------------------------------------------------------- gRPC-web --

/// A gRPC-web request body: one uncompressed data frame.
fn frame(req: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(req.len() + 5);
    body.push(0);
    body.extend_from_slice(&(req.len() as u32).to_be_bytes());
    body.extend_from_slice(req);
    body
}

/// Splits a gRPC-web response into its data and its grpc-status (from the
/// trailer frame, if it has one).
type Status = Option<(u32, String)>;

fn unframe(b: &[u8]) -> Result<(Vec<u8>, Status), String> {
    let (mut data, mut status) = (Vec::new(), None);
    let mut i = 0;
    while i + 5 <= b.len() {
        let flag = b[i];
        let n = u32::from_be_bytes(b[i + 1..i + 5].try_into().unwrap()) as usize;
        let part = b.get(i + 5..i + 5 + n).ok_or("truncated gRPC frame")?;
        i += 5 + n;
        if flag & 0x80 != 0 {
            let text = String::from_utf8_lossy(part);
            let mut code = None;
            let mut message = String::new();
            let mut extra = Vec::new();
            for line in text.split("\r\n") {
                if let Some((k, v)) = line.split_once(':') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "grpc-status" => code = v.trim().parse().ok(),
                        "grpc-message" => message = v.trim().to_string(),
                        k => extra.push(format!("{k}={}", v.trim())),
                    }
                }
            }
            if !extra.is_empty() {
                message = format!("{message} [{}]", extra.join(", "));
            }
            if let Some(c) = code {
                status = Some((c, message));
            }
        } else if flag == 0 {
            data.extend_from_slice(part);
        } else {
            return Err("compressed gRPC frame".into());
        }
    }
    Ok((data, status))
}

pub struct Api {
    token: String,
    agent: ureq::Agent,
}

impl Api {
    fn new(token: String) -> Self {
        let agent = crate::updater::http_agent(
            Duration::from_secs(30),
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
        );
        Api { token, agent }
    }

    fn call(&self, method: &str, req: &[u8]) -> Result<Msg, String> {
        if !ALLOWED.contains(&method) {
            return Err(format!("{method} is not an allowed request"));
        }
        self.send(method, req)
    }

    /// Sends any request. Only for `call`, and for the unlock in spend.rs.
    fn send(&self, method: &str, req: &[u8]) -> Result<Msg, String> {
        let url = format!("{}/{SVC}.{method}", *API);
        let site = bridge::SITE.as_str();
        let mut req_b = self.agent.post(&url);
        if !self.token.is_empty() {
            req_b = req_b.header("authorization", format!("Bearer {}", self.token));
        }
        let mut res = req_b
            .header("content-type", "application/grpc-web+proto")
            .header("accept", "application/grpc-web+proto")
            .header("x-grpc-web", "1")
            .header("origin", site)
            .header("referer", format!("{site}/"))
            .send(&frame(req)[..])
            .map_err(|e| format!("{method}: {e}"))?;
        // A "trailers-only" answer puts the status in the headers.
        let head = |k: &str| res.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
        let head_status: Option<(u32, String)> = head("grpc-status").and_then(|s| s.parse().ok()).map(|c| {
            let reason = head("reason").map(|r| format!(" [reason={r}]")).unwrap_or_default();
            (c, format!("{}{reason}", head("grpc-message").unwrap_or_default()))
        });
        let body = res.body_mut().with_config().limit(32 * 1024 * 1024).read_to_vec().map_err(|e| format!("{method}: {e}"))?;
        let (data, trailer) = unframe(&body)?;
        match trailer.or(head_status) {
            Some((0, _)) | None => Msg::parse(&data).map_err(|e| format!("{method}: {e}")),
            Some((16, _)) => Err(format!("{method}: not signed in (the token was refused)")),
            Some((c, m)) => Err(format!("{method}: error {c} {}", url_decode(&m))),
        }
    }
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ------------------------------------------------------------ the calls --

#[derive(Debug, Clone)]
pub struct MissionRow {
    pub spec_id: String,
    pub reward_type: u64,
    pub reward: u64,
    pub required: u64,
    pub count: u64,
    pub redeemed: bool,
}

#[derive(Debug, Clone)]
pub struct ChapterRow {
    pub id: u64,
    pub slug: String,
    pub name: String,
    pub free: bool,
    pub owned: bool,
    pub unlocked: bool,
    /// The site hides this title; `name` is only its label ("Chapter 498.1") then.
    pub spoiler: bool,
}

fn chapter_row(c: &Msg) -> ChapterRow {
    let user = c.msg(16).unwrap_or_default();
    let (name, spoiler) = (c.str(2), c.bool(10));
    ChapterRow {
        id: c.uint(1),
        slug: c.str(3),
        name: if spoiler {
            Some(crate::chapter_name::split(&name).full()).filter(|l| !l.is_empty()).unwrap_or_else(|| "(Spoiler Title)".into())
        } else {
            crate::chapter_name::clean(&name)
        },
        free: c.msg(20).is_some_and(|p| p.bool(1)),
        owned: user.wrapped_bool(5).unwrap_or(false),
        unlocked: user.wrapped_bool(1).unwrap_or(false),
        spoiler,
    }
}

impl ChapterRow {
    /// Safe to open: the account already has it, or it's free for everyone.
    pub fn safe(&self) -> bool {
        self.free || self.owned || self.unlocked
    }
}

pub struct FreeTimer {
    pub unlocks_left: u64,
    pub wait_completed: bool,
    pub time_left_secs: Option<i64>,
}

impl Api {
    /// (user name, account auto-unlock setting)
    fn my_user(&self) -> Result<(String, bool), String> {
        let r = self.call("Users/GetMyUser", &[])?;
        let u = r.msg(1).ok_or("GetMyUser: no user (not signed in?)")?;
        let auto = u.msg(9).map(|s| s.bool(1)).unwrap_or(false);
        Ok((u.str(2), auto))
    }

    /// (streak count, checked in today)
    fn check_in_streak(&self) -> Result<Option<(u64, bool)>, String> {
        Ok(self.streak()?.map(|(n, today, _)| (n, today)))
    }

    /// (streak count, checked in today, last check-in time in unix ms)
    fn streak(&self) -> Result<Option<(u64, bool, Option<i64>)>, String> {
        Ok(self.streak_item()?.as_ref().map(streak_tuple))
    }

    /// The daily check-in, exactly as the site sends it on any page load.
    fn check_in(&self) -> Result<bool, String> {
        let mut req = Vec::new();
        enc_varint(&mut req, 1, MISSION_CHECK_IN);
        enc_varint(&mut req, 2, REWARD_KARMA);
        let r = self.call("Missions/CompleteMission", &req)?;
        Ok(r.msg(1).is_some_and(|m| m.bool(1)))
    }

    /// The Redeem button for one finished read mission.
    fn redeem(&self, m: &MissionRow) -> Result<bool, String> {
        if m.redeemed || m.count < m.required || m.spec_id.is_empty() {
            return Err("internal check: that mission isn't ready to redeem".into());
        }
        let mut id = Vec::new();
        enc_bytes(&mut id, 1, m.spec_id.as_bytes());
        let mut req = Vec::new();
        enc_varint(&mut req, 1, MISSION_READ);
        enc_varint(&mut req, 2, m.reward_type);
        enc_bytes(&mut req, 3, &id);
        let r = self.call("Missions/CompleteMission", &req)?;
        Ok(r.msg(1).is_some_and(|m| m.bool(1)))
    }

    fn read_missions(&self) -> Result<Vec<MissionRow>, String> {
        let mut req = Vec::new();
        enc_varint(&mut req, 1, MISSION_READ);
        let r = self.call("Missions/GetMyMissionProgress", &req)?;
        let mut rows: Vec<MissionRow> = r
            .msgs(1)
            .into_iter()
            .filter_map(|p| {
                let spec = p.msg(1)?;
                (spec.uint(2) == MISSION_READ).then(|| MissionRow {
                    spec_id: spec.str(1),
                    reward_type: spec.uint(3),
                    reward: spec.uint(5),
                    required: spec.uint(4),
                    count: p.uint(2),
                    redeemed: p.bool(3),
                })
            })
            .collect();
        rows.sort_by_key(|m| m.required);
        Ok(rows)
    }

    fn keys(&self) -> Result<i64, String> {
        let r = self.call("Vouchers/GetVoucherCounts", &[])?;
        Ok(r.int_map(1).into_iter().find(|(k, _)| *k == VOUCHER_CHAPTERS).map(|(_, v)| v).unwrap_or(0))
    }

    /// Every karma total the account has (golden, earned, ...).
    fn karma(&self) -> Result<Vec<(u64, i64)>, String> {
        let r = self.call("Karma/GetMyKarmaTotals", &[])?;
        let mut t = r.int_map(1);
        t.sort();
        Ok(t)
    }

    /// (novel id, name, free-chapter timer)
    fn novel(&self, slug: &str) -> Result<(u64, String, Option<FreeTimer>), String> {
        self.novel_info(slug).map(|n| (n.id, n.name, n.timer))
    }

    /// Every chapter in reading order, without early-access ones.
    fn chapter_list(&self, novel_id: u64) -> Result<Vec<ChapterRow>, String> {
        Ok(self.chapter_groups(novel_id)?.into_iter().flat_map(|g| g.chapters).collect())
    }

    fn chapter_groups(&self, novel_id: u64) -> Result<Vec<ChapterGroup>, String> {
        let mut req = Vec::new();
        enc_varint(&mut req, 1, novel_id);
        let r = self.call("Chapters/GetChapterList", &req)?;
        let mut groups = r.msgs(1);
        groups.sort_by_key(|g| g.uint(3) as i64);
        Ok(groups
            .iter()
            .map(|g| {
                // Visible, and not early access (sponsorInfo.advanceChapter):
                // free chapters can't open those.
                let mut ch: Vec<Msg> = g.msgs(6).into_iter().filter(|c| c.bool(7) && !c.msg(15).is_some_and(|s| s.bool(1))).collect();
                ch.sort_by_key(|c| c.uint(17));
                ChapterGroup { title: g.str(2), chapters: ch.iter().map(chapter_row).collect() }
            })
            .filter(|g| !g.chapters.is_empty())
            .collect())
    }

    /// Opens one chapter. Returns (has text, unlocked-now method if the server
    /// unlocked it during this request).
    fn open_chapter(&self, id: u64) -> Result<(bool, Option<u64>), String> {
        let mut by = Vec::new();
        enc_varint(&mut by, 1, id);
        let mut req = Vec::new();
        enc_bytes(&mut req, 1, &by);
        let r = self.call("Chapters/GetChapter", &req)?;
        let c = r.msg(1).ok_or("GetChapter: no chapter")?;
        let text = c.wrapped_str(5).is_some_and(|t| t.len() > 200);
        let unlock = c.msg(16).and_then(|u| u.msg(6)).filter(|i| i.bool(1)).map(|i| i.uint(2));
        Ok((text, unlock))
    }
}

/// What the reader's "mark as read" answered.
#[derive(Debug, PartialEq)]
pub enum Marked {
    /// The bookmark moved to this chapter.
    Read,
    /// The bookmark was already on this chapter.
    Already,
    /// The novel's bookmark is pinned to another chapter.
    Pinned,
    /// The bookmark is past this chapter (reading an older one).
    Behind,
}

impl Api {
    fn mark_read(&self, chapter_id: u64) -> Result<Marked, String> {
        let mut req = Vec::new();
        enc_varint(&mut req, 1, chapter_id);
        enc_varint(&mut req, 2, LIST_CURRENT);
        enc_varint(&mut req, 3, REVERSE_FAIL);
        let r = match self.call("Bookmarks/AddBookmark", &req) {
            Ok(r) => r,
            Err(e) if e.contains("reverse_action") || e.contains("older than the latest bookmarked") => return Ok(Marked::Behind),
            Err(e) => return Err(e),
        };
        if !r.bool(1) {
            return Ok(Marked::Pinned);
        }
        let prev = r.msg(2).and_then(|b| b.msg(2)).map(|c| c.uint(1));
        Ok(if prev == Some(chapter_id) { Marked::Already } else { Marked::Read })
    }
}

// ------------------------------------------------------- window-free mode --

/// The login for window-free runs: an access token in memory, renewed from
/// the refresh token in the keychain. Only when neither works is the reader
/// window opened (off-screen) to take the login from the site once.
static TOKEN: std::sync::Mutex<Option<(String, i64)>> = std::sync::Mutex::new(None);

/// Callers hold the reader lock (WORKER_LOCK): the hand-off opens the window.
async fn access_token(app: &AppHandle) -> Result<String, String> {
    if mock_api().is_some() {
        return Ok("mock".into());
    }
    let now = now_ms();
    if let Some((t, exp)) = TOKEN.lock().unwrap().clone() {
        if exp > now + 10 * 60_000 {
            return Ok(t);
        }
    }
    if let Some(rt) = crate::creds::get_session() {
        let res = tauri::async_runtime::spawn_blocking(move || renew(&rt).map(|a| (a, rt))).await.map_err(|e| e.to_string())?;
        match res {
            Ok((a, rt)) => {
                if let Some(new) = a.refresh_token.as_deref().filter(|n| *n != rt) {
                    let _ = crate::creds::set_session(new);
                }
                let exp = now + a.expires_in.unwrap_or(3600) as i64 * 1000;
                *TOKEN.lock().unwrap() = Some((a.access_token.clone(), exp));
                return Ok(a.access_token);
            }
            // Refused (expired or revoked): take a fresh login below.
            Err(e) if e.contains("400") || e.contains("401") => crate::creds::clear_session(),
            Err(e) => return Err(e),
        }
    }
    state::log(app, "info", "Taking your login from the reader window once, for runs without a window");
    let (t, r) = take_token(app).await?;
    let lasts = if r.renewed { r.lasts_secs.max(600) } else { 600 };
    *TOKEN.lock().unwrap() = Some((t.clone(), now + lasts as i64 * 1000));
    Ok(t)
}

/// Forget the in-memory login (Sign out).
pub fn forget_login() {
    *TOKEN.lock().unwrap() = None;
}

/// After a failed try, window-free runs wait this long (unix ms) before
/// trying again, so a signed-out app doesn't open the window twice per check.
static PAUSED_UNTIL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Window-free mode is on (Settings, on by default). Off against the e2e
/// mock site, unless the mock API runs too.
pub fn enabled(app: &AppHandle) -> bool {
    (bridge::SITE.as_str() == "https://www.wuxiaworld.com" || mock_api().is_some())
        && state::snapshot(app)["settings"]["directMode"] != false
        && PAUSED_UNTIL.load(std::sync::atomic::Ordering::SeqCst) <= now_ms()
}

pub enum LightResult {
    Done(String),
    Halted(String),
}

/// The rewards check without a window: the daily check-in, then every
/// finished read mission is redeemed. Errors send the caller back to the
/// window.
pub async fn light(app: &AppHandle) -> Result<LightResult, String> {
    let res = async {
        let token = access_token(app).await?;
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || light_calls(&app2, &Api::new(token)))
            .await
            .map_err(|e| e.to_string())?
    }
    .await;
    if let Err(e) = &res {
        pause_after(e);
    }
    res
}

/// The novels on the site's Bookmarks page (the Current list), most recently
/// read first.
pub async fn bookmarks(app: &AppHandle) -> Result<Vec<crate::automation::BookmarkItem>, String> {
    let res = async {
        let token = access_token(app).await?;
        tauri::async_runtime::spawn_blocking(move || Api::new(token).bookmarked_novels())
            .await
            .map_err(|e| e.to_string())?
    }
    .await;
    if let Err(e) = &res {
        pause_after(e);
    }
    res
}

/// One page of GetBookmarks: the bookmarks in their order, each joined with
/// its novel's name. Also how many bookmarks the page held.
fn bookmark_page(r: &Msg) -> (Vec<crate::automation::BookmarkItem>, usize) {
    let novels: std::collections::HashMap<u64, Msg> = r.msgs(2).into_iter().map(|n| (n.uint(1), n)).collect();
    let marks = r.msgs(1);
    let items = marks
        .iter()
        .filter_map(|b| novels.get(&b.uint(1)))
        .map(|n| crate::automation::BookmarkItem { slug: n.str(3), title: n.str(2) })
        .filter(|b| !b.slug.is_empty())
        .collect();
    (items, marks.len())
}

/// The API failed: leave it alone for half an hour and use the window.
fn pause_after(e: &str) {
    if e.contains("not signed in") {
        // The token was refused: take a fresh one next time.
        forget_login();
    }
    PAUSED_UNTIL.store(now_ms() + 30 * 60_000, std::sync::atomic::Ordering::SeqCst);
}

fn next_reset(now: i64) -> i64 {
    let day = 86_400_000;
    (now / day + 1) * day
}

fn light_calls(app: &AppHandle, api: &Api) -> Result<LightResult, String> {
    let now = now_ms();
    let (user, _) = api.my_user()?;
    let keys0 = api.keys()?;
    let karma0 = api.karma()?;
    let mut parts = Vec::new();
    // Check-in.
    let (_, mut today, mut at) = api.streak()?.unwrap_or((0, false, None));
    if !today {
        if api.check_in()? {
            parts.push("Checked in".to_string());
            today = true;
            at = Some(now_ms());
        } else if let Some((_, t, a)) = api.streak()? {
            today = t;
            at = a.or(at);
        }
    }
    // Redeem finished read missions.
    let mut missions = api.read_missions()?;
    let mut redeemed = 0;
    for m in missions.iter().filter(|m| !m.redeemed && m.count >= m.required) {
        if api.redeem(m)? {
            redeemed += 1;
        }
    }
    if redeemed > 0 {
        missions = api.read_missions()?;
    }
    let keys1 = api.keys()?;
    let karma1 = api.karma()?;
    if keys1 < keys0 || karma1.iter().any(|(g, v)| karma0.iter().any(|(g0, v0)| g0 == g && v < v0)) {
        return Ok(LightResult::Halted(format!(
            "Key balance went from {keys0} to {keys1} (or karma dropped) during a rewards check. Automation is halted so you can check."
        )));
    }
    let keys_before = state::snapshot(app)["status"]["keys"].as_u64();
    show_missions(app, &missions, keys1);
    state::update(app, |d| {
        let s = &mut d.status;
        s.logged_in = Some(true);
        s.user_name = Some(user.clone());
        let reset = s.reset_at_ms.filter(|&r| r > now).unwrap_or_else(|| next_reset(now));
        s.reset_at_ms = Some(reset);
        if today {
            s.checkin_for_reset = Some(reset);
            if let Some(a) = at {
                s.checkin_at_ms = Some(a);
            }
        }
    });
    if !parts.is_empty() || redeemed > 0 || keys_before != Some(keys1 as u64) {
        show_rewards(app, api);
    }
    if redeemed > 0 {
        let progress = missions.iter().map(|m| m.count).max().unwrap_or(0);
        let total = missions.iter().map(|m| m.required).max().unwrap_or(10);
        parts.push(format!("redeemed {redeemed} · {progress}/{total} chapters"));
    }
    Ok(LightResult::Done(if parts.is_empty() { String::new() } else { format!("Rewards check: {}", parts.join(" · ")) }))
}

// ---------------------------------------------- reading without a window --
//
// v0.2.29: the Full run (check in, read chapters for the missions, redeem)
// through the API. It follows the same rules as the reader window:
//   - stories are read in order from the app's own place; a chapter is
//     opened only if it's owned or free, or it's the locked chapter right
//     after the story's place and the API says the novel's free chapter is
//     ready right now (the site then opens it with the free timer). Owned
//     and free ones are only read on the way to such a locked chapter;
//   - fill-the-gaps stories open their oldest locked chapter the same way;
//   - nothing is read once every mission is redeemed;
//   - keys and karma are read after every free-timer unlock and at the end,
//     and any drop halts automation; an unlock by anything but the free
//     timer halts too. Account auto-unlock on means no locked chapter is
//     ever opened.
// Only a chapter opened with a free unlock counts toward the missions (seen
// live 2026-12-22: 10 unlocks, 14 chapters read, count 10). The mission count
// is read back from the API after each novel, so the run never unlocks past
// what the missions need.

enum Stop {
    Halt(String),
    Fail(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Fail(e)
    }
}

/// The last part of a chapter address: its slug.
fn chapter_slug(url: &str) -> Option<String> {
    let s = url.split(['#', '?']).next()?.trim_end_matches('/').rsplit('/').next()?;
    (!s.is_empty()).then(|| s.to_string())
}

/// The oldest locked chapter with an owned one after it. When the user
/// switched gap filling on for this novel, the oldest locked chapter even
/// without an owned one after it.
fn oldest_gap(list: &[ChapterRow], explicit: bool) -> Option<usize> {
    let k = list.iter().position(|c| !c.safe())?;
    let last_owned = list.iter().rposition(|c| !c.free && (c.owned || c.unlocked));
    (explicit || last_owned.is_some_and(|o| o > k)).then_some(k)
}

/// What to do at chapter `j` of a story that reads in order.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Step {
    /// Locked, and a free chapter is ready: open it. Counts for the missions.
    Unlock,
    /// Already open, with a locked chapter further on that can be opened now.
    Pass,
    /// Locked, and no free chapter is ready.
    Wait,
    /// Already open and nothing to unlock: reading it would earn nothing.
    /// Also at the end of the list.
    Stay,
}

fn next_step(list: &[ChapterRow], j: usize, ready: bool) -> Step {
    match list.get(j) {
        Some(c) if !c.safe() => if ready { Step::Unlock } else { Step::Wait },
        Some(_) if ready && list[j..].iter().any(|c| !c.safe()) => Step::Pass,
        _ => Step::Stay,
    }
}

/// Whether the API says the novel's free chapter can be used right now.
fn timer_ready(t: Option<&FreeTimer>) -> bool {
    t.is_some_and(|t| t.wait_completed && t.unlocks_left > 0)
}

/// The most chapters to unlock in one visit to a novel: every free chapter it
/// has ready, since its countdown starts again only once they're all used. At
/// least 1, so a novel with none ready still gets its place and note updated.
fn all_free(t: Option<&FreeTimer>) -> u32 {
    t.map_or(1, |t| t.unlocks_left.clamp(1, 20) as u32)
}

/// The full run without a window. Errors send the caller back to the window,
/// which carries on from the stories' updated places.
pub async fn full(app: &AppHandle) -> Result<LightResult, String> {
    let res = async {
        let token = access_token(app).await?;
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let dwell = state::snapshot(&app2)["settings"]["dwellSeconds"].as_u64().unwrap_or(6).clamp(1, 120);
            let mut r = Reader { app: &app2, api: Api::new(token), dwell: Duration::from_secs(dwell), auto_unlock: true, freed: 0, parked: Default::default() };
            match r.run() {
                Ok(m) => Ok(LightResult::Done(m)),
                Err(Stop::Halt(m)) => Ok(LightResult::Halted(m)),
                Err(Stop::Fail(e)) => Err(e),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }
    .await;
    crate::ui::step(json!({ "do": "end", "ok": matches!(res, Ok(LightResult::Done(_))) }));
    if let Err(e) = &res {
        pause_after(e);
    }
    res
}

/// Show the API's free timer on the story's row.
fn apply_timer(app: &AppHandle, slug: &str, title: &str, t: Option<&FreeTimer>) {
    let now = now_ms();
    state::update(app, |d| {
        let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) else { return };
        if !title.is_empty() {
            s.title = title.to_string();
        }
        s.checked_at_ms = Some(now);
        let Some(t) = t else { return };
        s.free_ready = timer_ready(Some(t));
        s.free_available = Some(if s.free_ready { t.unlocks_left as u32 } else { 0 });
        let at = t.time_left_secs.map(|x| x * 1000).filter(|&ms| ms > now);
        if s.free_ready {
            // The API's own count is the truth: forget the app's tally.
            s.free_at_ms = None;
            s.free_used = None;
            s.free_used_at_ms = None;
        } else if at.is_some() {
            s.free_at_ms = at;
            if s.note.as_deref().is_some_and(|n| n.starts_with("Free chapter didn't unlock")) {
                s.note = None;
            }
        }
    });
}

struct Reader<'a> {
    app: &'a AppHandle,
    api: Api,
    dwell: Duration,
    /// The account's auto-unlock setting (on: no locked chapter is opened).
    auto_unlock: bool,
    /// Chapters the free timer opened this run.
    freed: u32,
    /// Stories whose wait at a locked chapter is already in Activity.
    parked: std::collections::HashSet<String>,
}

impl Reader<'_> {
    fn log(&self, m: impl Into<String>) {
        state::log(self.app, "info", m);
    }
    fn warn(&self, m: impl Into<String>) {
        state::log(self.app, "warn", m);
    }

    fn set_story(&self, slug: &str, f: impl FnOnce(&mut state::Story)) {
        state::update(self.app, |d| {
            if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
                f(s);
                s.checked_at_ms = Some(now_ms());
            }
        });
    }

    fn url(slug: &str, c: &ChapterRow) -> String {
        format!("{}/novel/{}/{}", *bridge::SITE, slug, c.slug)
    }

    /// Keys and karma may only go up.
    fn guard(&self, keys0: i64, karma0: &[(u64, i64)], context: &str) -> Result<i64, Stop> {
        let keys = self.api.keys()?;
        let karma = self.api.karma()?;
        if keys < keys0 || karma.iter().any(|(g, v)| karma0.iter().any(|(g0, v0)| g0 == g && v < v0)) {
            return Err(Stop::Halt(format!(
                "Key balance went from {keys0} to {keys} (or karma dropped) after {context}. Automation is halted so you can check."
            )));
        }
        Ok(keys)
    }

    fn apply_timer(&self, slug: &str, title: &str, t: Option<&FreeTimer>) {
        apply_timer(self.app, slug, title, t);
    }

    /// A fresh look at the novel's free timer, right before opening a locked
    /// chapter with it.
    fn free_ready(&self, slug: &str) -> Result<bool, Stop> {
        if self.auto_unlock {
            return Ok(false);
        }
        let (_, title, timer) = self.api.novel(slug)?;
        self.apply_timer(slug, &title, timer.as_ref());
        Ok(timer_ready(timer.as_ref()))
    }

    /// Redeem every finished read mission. Returns the fresh missions and how
    /// many were redeemed.
    /// Returns the missions, how many were redeemed now, and their keys.
    fn redeem_ready(&self) -> Result<(Vec<MissionRow>, u32, i64), Stop> {
        let mut missions = self.api.read_missions()?;
        let (mut n, mut keys) = (0, 0);
        for m in missions.iter().filter(|m| !m.redeemed && m.count >= m.required) {
            if self.api.redeem(m)? {
                n += 1;
                keys += m.reward as i64;
                crate::ui::step(json!({ "do": "paid", "goal": m.required, "keys": m.reward }));
                self.log(format!("Redeemed the {}-chapter mission", m.required));
            }
        }
        if n > 0 {
            missions = self.api.read_missions()?;
            state::update(&self.app, |d| d.status.add_keys_today(keys as u64));
        }
        Ok((missions, n, keys))
    }

    /// Open one chapter and mark it read. `by_timer`: it's locked and the
    /// novel's free chapter was just confirmed ready. None when it came back
    /// without its text (still locked).
    fn read_one(&mut self, slug: &str, name: &str, c: &ChapterRow, by_timer: bool, keys0: i64, karma0: &[(u64, i64)]) -> Result<Option<Marked>, Stop> {
        if !c.safe() && !by_timer {
            return Err(Stop::Fail(format!("internal check: {} isn't owned, free or free-timer ready", c.name)));
        }
        if by_timer {
            crate::ui::step(json!({ "do": "unlock", "slug": slug }));
        }
        let (has_text, unlocked_now) = self.api.open_chapter(c.id)?;
        if let Some(m) = unlocked_now {
            if m != UNLOCK_WTU {
                return Err(Stop::Halt(format!(
                    "{name}: {} was unlocked with something other than the free chapter timer (method {m}). Automation is halted so you can check.",
                    c.name
                )));
            }
        }
        if unlocked_now.is_some() || (by_timer && has_text) {
            self.freed += 1;
            self.guard(keys0, karma0, &format!("opening a free chapter of {name}"))?;
        }
        if by_timer {
            crate::ui::step(json!({ "do": "opened", "ok": has_text, "ms": self.dwell.as_millis() as u64 }));
        }
        if !has_text {
            return Ok(None);
        }
        // Give the chapter a moment, as a reader would, then mark it read.
        std::thread::sleep(self.dwell);
        let marked = self.api.mark_read(c.id)?;
        if by_timer {
            crate::ui::step(json!({ "do": "read" }));
        }
        Ok(Some(marked))
    }

    fn run(&mut self) -> Result<String, Stop> {
        let app = self.app;
        let now = now_ms();
        state::set_phase(app, Some("Checking in"));
        let (user, auto) = self.api.my_user()?;
        self.auto_unlock = auto;
        let keys0 = self.api.keys()?;
        let karma0 = self.api.karma()?;
        let (_, mut today, mut at) = self.api.streak()?.unwrap_or((0, false, None));
        if !today {
            if self.api.check_in()? {
                today = true;
                at = Some(now_ms());
            } else if let Some((_, t, a)) = self.api.streak()? {
                today = t;
                at = a.or(at);
            }
        }
        state::update(app, |d| {
            let s = &mut d.status;
            s.logged_in = Some(true);
            s.user_name = Some(user.clone());
            let reset = s.reset_at_ms.filter(|&r| r > now).unwrap_or_else(|| next_reset(now));
            s.reset_at_ms = Some(reset);
            if today {
                s.checkin_for_reset = Some(reset);
                if let Some(a) = at {
                    s.checkin_at_ms = Some(a);
                }
            }
        });
        if auto {
            self.warn("Your account's Auto Unlock is on, so locked chapters are skipped to protect your keys");
        }

        state::set_phase(app, Some("Redeeming rewards"));
        let (mut missions, mut redeemed, mut won) = self.redeem_ready()?;
        if missions.is_empty() {
            return Err(Stop::Fail("the API returned no read missions".into()));
        }
        show_missions(app, &missions, keys0 + won);
        let goal = state::picked_goal(app, missions.iter().map(|m| m.required as u32));
        let progress = |m: &[MissionRow]| m.iter().map(|m| m.count).max().unwrap_or(0) as u32;
        let all_redeemed = |m: &[MissionRow]| !m.is_empty() && m.iter().all(|m| m.redeemed);

        if !all_redeemed(&missions) && progress(&missions) < goal {
            state::set_phase(app, Some("Checking free chapters"));
            let slugs = self.timed();
            let paid: Vec<u64> = missions.iter().filter(|m| m.redeemed).map(|m| m.required).collect();
            let st = state::snapshot(app)["status"].take();
            crate::ui::step(json!({
                "do": "run", "goal": goal, "read": progress(&missions), "paid": paid, "novels": slugs,
                "keys": st["keys"], "today": st["keysToday"], "week": st["keysWeek"],
            }));
            self.check_timers(&slugs)?;
        }
        let snap = state::snapshot(app);
        let mut stories: Vec<state::Story> = serde_json::from_value::<Vec<state::Story>>(snap["stories"].clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.enabled)
            .collect();
        let fill_gaps = snap["settings"]["fillGaps"] != false;
        // Novels with a free chapter left over from last time come first:
        // their countdown starts again only once it's used.
        stories.sort_by_key(|s| !s.partly_used());
        if snap["settings"]["shuffle"] == true {
            if let Some(note) = crate::automation::shuffle_stories(&mut stories) {
                self.log(note);
            }
        }
        let mut total_read = 0;
        if all_redeemed(&missions) {
            self.log("Missions already redeemed for today; no chapters read and free chapters saved until the reset");
        } else if progress(&missions) >= goal {
            self.log(state::already_there(progress(&missions), goal));
        } else {
            for _round in 0..3 {
                let p = progress(&missions);
                if p >= goal || stories.is_empty() {
                    break;
                }
                let mut need = goal - p;
                let mut read_round = 0;
                let mut left: Vec<String> = stories.iter().map(|s| s.slug.clone()).collect();
                let mut told = false;
                while need > 0 {
                    // Chosen again after every novel, in case one had fewer
                    // free chapters than expected.
                    let now: Vec<state::Story> = left.iter().filter_map(|s| self.story_now(s)).filter(|s| s.enabled).collect();
                    let picks = crate::plan::choose(&now, need, now_ms(), fill_gaps);
                    let cards: Vec<&str> = picks
                        .iter()
                        .flat_map(|&i| std::iter::repeat_n(now[i].slug.as_str(), crate::plan::capacity(&now[i], now_ms(), fill_gaps) as usize))
                        .collect();
                    crate::ui::step(json!({ "do": "plan", "cards": cards }));
                    if !told && !picks.is_empty() {
                        told = true;
                        let list: Vec<String> = picks
                            .iter()
                            .map(|&i| {
                                let s = &now[i];
                                let n = crate::plan::capacity(s, now_ms(), fill_gaps);
                                format!("{} ({n}{})", s.title_or_slug(), if s.partly_used() { " left over" } else { "" })
                            })
                            .collect();
                        self.log(format!("Using up the free chapters of {}", list.join(", ")));
                    }
                    // Nothing known to be ready: ask the others one by one.
                    let Some(st) = now.get(picks.first().copied().unwrap_or(0)).cloned() else { break };
                    left.retain(|s| *s != st.slug);
                    let map = crate::chapters::load(app, &st.slug);
                    if map.as_ref().is_some_and(|m| crate::chapters::gaps(m).complete) {
                        if !st.complete {
                            self.log(format!("{} is complete: every chapter is owned. Replace or remove it in the list.", st.title_or_slug()));
                            self.set_story(&st.slug, |s| s.complete = true);
                        }
                        continue;
                    }
                    if fill_gaps && st.gap_paused.is_some() && st.fill_gaps != Some(false) {
                        continue;
                    }
                    let gaps = crate::automation::gap_mode(fill_gaps, &st, map.as_ref());
                    let n = if gaps {
                        state::set_phase(app, Some(&format!("Filling gaps in {}", st.title_or_slug())));
                        let mut n = self.fill_gaps(&st, keys0, &karma0)?;
                        // The last gap is filled and a free chapter is left:
                        // use it on the next chapter from the story's place.
                        if let Some(st) = self.story_now(&st.slug).filter(|s| n > 0 && s.free_ready && s.gap_paused.is_none()) {
                            let map = crate::chapters::load(app, &st.slug);
                            if !crate::automation::gap_mode(fill_gaps, &st, map.as_ref()) {
                                n += self.read_story(&st, keys0, &karma0)?;
                            }
                        }
                        n
                    } else {
                        state::set_phase(app, Some(&format!("Reading {}", st.title_or_slug())));
                        self.read_story(&st, keys0, &karma0)?
                    };
                    if n == 0 {
                        continue;
                    }
                    crate::chapters::resummarize(app, &st.slug);
                    read_round += n;
                    need = need.saturating_sub(n);
                    // Check the missions right away and redeem what's done.
                    state::set_phase(app, Some("Checking missions"));
                    let before = progress(&missions);
                    let (m, k, w) = self.redeem_ready()?;
                    missions = m;
                    redeemed += k;
                    won += w;
                    // Every window shows it now, not only at the end.
                    show_missions(app, &missions, keys0 + won);
                    let after = progress(&missions);
                    if after <= before {
                        self.warn(format!(
                            "{}: unlocked {n} chapter(s) but the mission count stayed at {after}",
                            st.title_or_slug()
                        ));
                    }
                    need = need.min(goal.saturating_sub(after));
                    if all_redeemed(&missions) {
                        self.log("All missions redeemed; the rest of the free chapters are saved for after the reset");
                        need = 0;
                    }
                }
                total_read += read_round;
                if read_round == 0 {
                    break;
                }
            }
        }

        let keys1 = self.guard(keys0, &karma0, "this run")?;
        show_missions(app, &missions, keys1);
        show_rewards(app, &self.api);
        let total = missions.iter().map(|m| m.required).max().unwrap_or(goal as u64);
        Ok(format!(
            "{} · {}/{total} chapters{}{}{}{} · without a window",
            if today { "Checked in" } else { "Check-in not confirmed yet" },
            progress(&missions).min(total as u32),
            if total_read > 0 { format!(" (read {total_read})") } else { String::new() },
            if self.freed > 0 { format!(" · {} free unlocked", self.freed) } else { String::new() },
            if redeemed > 0 { format!(" · redeemed {redeemed}") } else { String::new() },
            if keys1 > keys0 { format!(" · +{} keys", keys1 - keys0) } else { String::new() },
        ))
    }

    /// The story as it is right now.
    fn story_now(&self, slug: &str) -> Option<state::Story> {
        let s = self.app.state::<state::AppState>();
        let d = s.data.lock().unwrap();
        d.stories.iter().find(|s| s.slug == slug).cloned()
    }

    /// The novels whose free timers a run asks.
    fn timed(&self) -> Vec<String> {
        let s = self.app.state::<state::AppState>();
        let d = s.data.lock().unwrap();
        d.stories.iter().filter(|s| s.enabled && !s.complete).map(|s| s.slug.clone()).collect()
    }

    /// Ask every switched-on novel's free timer, so the run chooses novels by
    /// what is ready now and not by the last refresh. One that can't be read
    /// keeps what was last seen; its turn in the run asks again.
    fn check_timers(&self, slugs: &[String]) -> Result<(), Stop> {
        run_pool(slugs.len(), SCAN_WORKERS, SCAN_SLOW, |i| {
            let (_, title, timer) = self.api.novel(&slugs[i])?;
            let free = if timer_ready(timer.as_ref()) { all_free(timer.as_ref()) } else { 0 };
            crate::ui::step(json!({ "do": "asked", "slug": slugs[i], "free": free }));
            // Without a time, the countdown hasn't started yet (see scan_story).
            if timer.as_ref().is_some_and(|t| t.time_left_secs.is_some()) {
                self.apply_timer(&slugs[i], &title, timer.as_ref());
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Use up one story's free unlocks on its next locked chapters, in order
    /// from its place. Only those count toward the missions, so chapters that
    /// are already open (owned, or free for everyone) are read only on the way
    /// to a locked one that can be opened now. At a locked chapter with no
    /// free chapter ready, it waits on the owned chapter just before it, as
    /// the reader window does. Returns how many it unlocked.
    fn read_story(&mut self, st: &state::Story, keys0: i64, karma0: &[(u64, i64)]) -> Result<u32, Stop> {
        let (slug, name) = (st.slug.clone(), st.title_or_slug());
        let (id, title, timer) = self.api.novel(&slug)?;
        self.apply_timer(&slug, &title, timer.as_ref());
        let need = all_free(timer.as_ref());
        let mut list = self.api.chapter_list(id)?;
        let Some(cur) = st.chapter_url.as_deref().and_then(chapter_slug) else {
            self.warn(format!("{name}: no current chapter yet; Refresh finds where to continue"));
            return Ok(0);
        };
        let Some(i) = list.iter().position(|c| c.slug == cur) else {
            self.warn(format!("{name}: couldn't find {} in the chapter list; Refresh finds where to continue", st.chapter_label.as_deref().unwrap_or(&cur)));
            return Ok(0);
        };
        let mut j = if st.parked { i + 1 } else { i };
        let mut last_owned = if st.parked { Some(i) } else { i.checked_sub(1).filter(|&k| list[k].safe()) };
        let (mut read, mut passed) = (0u32, 0u32);
        let no_unlocks = self.auto_unlock || st.auto_unlock_on;
        let mut ready = !no_unlocks && timer_ready(timer.as_ref());
        // Whether `ready` was asked just now. Always so before an unlock.
        let mut fresh = true;
        while read < need {
            if ready && !fresh && list.get(j).is_some_and(|c| !c.safe()) {
                ready = self.free_ready(&slug)?;
            }
            let step = next_step(&list, j, ready);
            let Some(c) = list.get(j).cloned() else {
                self.set_story(&slug, |s| s.note = Some("Caught up: no next chapter yet".into()));
                break;
            };
            match step {
                Step::Wait => {
                    self.park(&slug, &name, &list, last_owned, &c, false);
                    break;
                }
                Step::Stay => break,
                Step::Pass if passed >= crate::plan::PASS_LIMIT => {
                    self.log(format!("{name}: more open chapters to go before the next locked one; the next run reads on"));
                    break;
                }
                Step::Pass | Step::Unlock => {}
            }
            let by_timer = step == Step::Unlock;
            let marked = match self.read_one(&slug, &name, &c, by_timer, keys0, karma0)? {
                Some(m) => m,
                None if by_timer => {
                    self.set_story(&slug, |s| s.note = Some("Free chapter didn't unlock; the next run tries again".into()));
                    self.park(&slug, &name, &list, last_owned, &c, true);
                    break;
                }
                None => {
                    self.warn(format!("{name}: {} came back without its text", c.name));
                    break;
                }
            };
            list[j].owned = true;
            let url = Self::url(&slug, &c);
            crate::chapters::mark_owned(self.app, &slug, &url);
            let label = c.name.clone();
            self.set_story(&slug, |s| {
                if by_timer {
                    s.note_free_use(now_ms());
                }
                if by_timer || marked == Marked::Read {
                    s.read_today += 1;
                    s.last_read_ms = Some(now_ms());
                }
                s.chapter_label = Some(label);
                s.chapter_url = Some(url);
                s.chapter_status = "owned".into();
                s.parked = true;
                s.next_locked = false;
                s.note = None;
            });
            if by_timer {
                read += 1;
                self.log(format!("Read {name} · {} (opened with the free chapter timer)", c.name));
                ready = self.free_ready(&slug)?;
                fresh = true;
            } else {
                passed += 1;
                self.log(format!("Read {name} · {} (already open, so it doesn't count toward the missions)", c.name));
                fresh = false;
            }
            last_owned = Some(j);
            j += 1;
        }
        if passed > 0 && read == 0 {
            crate::chapters::resummarize(self.app, &slug);
        }
        Ok(read)
    }

    /// Wait on the owned chapter just before the locked one `c`.
    fn park(&mut self, slug: &str, name: &str, list: &[ChapterRow], last_owned: Option<usize>, c: &ChapterRow, tried: bool) {
        match last_owned.and_then(|k| list.get(k)) {
            Some(p) => {
                let (label, url) = (p.name.clone(), Self::url(slug, p));
                // Later rounds of the same run stop at the same place.
                if self.parked.insert(slug.to_string()) {
                    self.log(format!(
                        "{name}: {} is locked{}; waiting on {} for the free chapter countdown",
                        c.name,
                        if tried { "" } else { " and no free chapter is ready" },
                        p.name
                    ));
                }
                self.set_story(slug, |s| {
                    s.chapter_label = Some(label);
                    s.chapter_url = Some(url);
                    s.chapter_status = "owned".into();
                    s.parked = true;
                    s.next_locked = true;
                });
            }
            None => {
                let (label, url) = (c.name.clone(), Self::url(slug, c));
                self.set_story(slug, |s| {
                    s.chapter_label = Some(label);
                    s.chapter_url = Some(url);
                    s.chapter_status = "locked".into();
                    s.parked = false;
                    s.next_locked = false;
                });
            }
        }
    }

    /// Fill the gaps: open the novel's oldest locked chapter with its free
    /// chapter, while the API says one is ready, and confirm in a fresh
    /// chapter list that it's now owned. The story's own place stays.
    fn fill_gaps(&mut self, st: &state::Story, keys0: i64, karma0: &[(u64, i64)]) -> Result<u32, Stop> {
        let (slug, name) = (st.slug.clone(), st.title_or_slug());
        if self.auto_unlock || st.auto_unlock_on {
            return Ok(0);
        }
        let (id, title, timer) = self.api.novel(&slug)?;
        self.apply_timer(&slug, &title, timer.as_ref());
        let mut list = self.api.chapter_list(id)?;
        let need = all_free(timer.as_ref());
        let mut done = 0u32;
        let mut ready = timer_ready(timer.as_ref());
        for _ in 0..need {
            let Some(k) = oldest_gap(&list, st.fill_gaps == Some(true)) else { break };
            let c = list[k].clone();
            if done > 0 {
                ready = self.free_ready(&slug)?;
            }
            if !ready {
                let label = c.name.clone();
                self.set_story(&slug, |s| s.note = Some(format!("Next gap: {label}, waiting for the free chapter countdown")));
                break;
            }
            if self.read_one(&slug, &name, &c, true, keys0, karma0)?.is_none() {
                self.pause_gaps(&slug, &name, &format!("the free unlock on {} didn't go through", c.name));
                break;
            }
            done += 1;
            crate::chapters::mark_owned(self.app, &slug, &Self::url(&slug, &c));
            self.log(format!("Filled a gap in {name}: unlocked and read {}", c.name));
            self.set_story(&slug, |s| {
                s.note_free_use(now_ms());
                s.read_today += 1;
                s.last_read_ms = Some(now_ms());
                s.note = None;
            });
            list = self.api.chapter_list(id)?;
            if !list.iter().find(|x| x.id == c.id).is_some_and(|x| x.safe()) {
                self.pause_gaps(&slug, &name, &format!("{} was unlocked but the chapter list doesn't show it as owned", c.name));
                break;
            }
        }
        if done > 0 {
            let _ = self.free_ready(&slug);
        }
        Ok(done)
    }

    fn pause_gaps(&self, slug: &str, name: &str, why: &str) {
        self.warn(format!("{name}: gap filling stopped because {why}. Turn Fill gaps back on for this novel to try again."));
        let why = why.to_string();
        self.set_story(slug, |s| {
            s.gap_paused = Some(why);
            s.note = None;
        });
    }
}

// ----------------------------------------------- refresh without a window --
//
// v0.2.30: Refresh, Full scan and Deep scan through the API. Read only,
// apart from the daily check-in, which the site also does on any page load.
// For each novel: title, cover, free timer, Continue Reading (the site's
// bookmark) and the whole chapter list. The API sends the whole list in one
// answer, so here a Refresh reads as much as a Full scan does. Early-access
// chapters are left out, as in the site's own list.

/// A novel as GetNovel describes it.
pub struct NovelInfo {
    id: u64,
    name: String,
    cover: Option<String>,
    /// Free chapters per period, and the period in hours. None when the
    /// novel has no free timer.
    per_period: Option<u32>,
    period_hours: Option<u32>,
    timer: Option<FreeTimer>,
}

/// One group of the chapter list, without early-access chapters.
struct ChapterGroup {
    title: String,
    chapters: Vec<ChapterRow>,
}

/// The check-in streak as the rewards page shows it.
struct Streak {
    /// "16/28": day of the tier, and its length. None on the last tier.
    days: Option<String>,
    tier: String,
    badge: String,
    rewards: Vec<state::StreakReward>,
}

/// Day, tier and next rewards from a UserStreakItem, worked out the way the
/// site's rewards page does it: a base reward per day of the tier, plus
/// bonuses on fixed days of each 7-day week.
fn streak_view(s: &Msg) -> Option<Streak> {
    let level = s.msg(5)?;
    let range = level.msg(3)?;
    let (count, min, base) = (s.uint(2).max(1), range.uint(1), range.uint(3).max(1));
    let max = range.msg(2).map(|m| m.uint(1)).filter(|&m| m >= min);
    let day = |y: u64| (y + 1).saturating_sub(min) as u32;
    let bonus: Vec<(u64, Msg)> = s.msgs(6).into_iter().filter_map(|e| Some((e.uint(1), e.msg(2)?))).collect();
    let rewards = (count..count + 5)
        .take_while(|&y| max.is_none_or(|m| y <= m))
        .map(|y| {
            let b = bonus.iter().find(|(d, _)| *d == (y - 1) % 7 + 1).map(|(_, b)| b);
            let mut keys = base;
            if let Some(b) = b {
                if let Some(n) = b.msg(2) {
                    keys += n.uint(1).max(1);
                } else if let Some(n) = b.msg(3) {
                    keys *= n.uint(1).max(1);
                }
            }
            let label = if y == count { "TODAY" } else if b.is_some() { "BONUS" } else { "KEYS" };
            state::StreakReward { day: day(y), keys: keys as u32, label: label.into() }
        })
        .collect();
    Some(Streak {
        days: max.map(|m| format!("{}/{}", day(count), day(m))),
        tier: level.str(2),
        badge: format!("{}/images/user-streaks/level-{}.png", *bridge::SITE, level.uint(1)),
        rewards,
    })
}

impl Api {
    fn novel_info(&self, slug: &str) -> Result<NovelInfo, String> {
        let mut req = Vec::new();
        enc_bytes(&mut req, 2, slug.as_bytes());
        let r = self.call("Novels/GetNovel", &req)?;
        let n = r.msg(1).ok_or("GetNovel: no novel")?;
        let series = n.msg(25);
        // SeriesItem.pricingModel (if active) -> waitToUnlock
        let model = series.as_ref().and_then(|s| s.msg(2)).filter(|m| m.bool(3)).and_then(|m| m.msg(6)).filter(|m| m.uint(4) > 0);
        // SeriesItem.relatedUserInfo -> pricingInfo -> waitToUnlock
        let wtu = series.and_then(|s| s.msg(3)).and_then(|u| u.msg(1)).and_then(|p| p.msg(1));
        let timer = wtu.map(|w| FreeTimer {
            unlocks_left: w.uint(4),
            wait_completed: w.bool(3),
            time_left_secs: w.msg(2).map(|t| t.uint(1) as i64),
        });
        Ok(NovelInfo {
            id: n.uint(1),
            name: n.str(2),
            cover: n.wrapped_str(10).filter(|u| u.starts_with("https://")),
            per_period: model.as_ref().map(|m| m.uint(4) as u32),
            period_hours: model.as_ref().and_then(|m| m.msg(1)).map(|d| (d.uint(1) / 3600) as u32).filter(|&h| h > 0),
            timer,
        })
    }

    /// Where the site's Continue Reading button goes: the novel's bookmarked
    /// chapter, as (slug, name). None when nothing is bookmarked yet.
    fn continue_reading(&self, slug: &str) -> Result<Option<(String, String)>, String> {
        let mut page = Vec::new();
        enc_varint(&mut page, 1, 1);
        enc_varint(&mut page, 2, 1);
        let mut req = Vec::new();
        enc_bytes(&mut req, 3, slug.as_bytes());
        enc_bytes(&mut req, 4, &page);
        let r = self.call("Bookmarks/GetBookmarks", &req)?;
        Ok(r.msgs(1).into_iter().next().and_then(|b| b.msg(2)).map(|c| {
            let row = chapter_row(&c);
            (row.slug, row.name)
        }))
    }

    fn bookmarked_novels(&self) -> Result<Vec<crate::automation::BookmarkItem>, String> {
        const PER_PAGE: u64 = 50;
        let mut out = Vec::new();
        for page in 1..=20 {
            let mut info = Vec::new();
            enc_varint(&mut info, 1, page);
            enc_varint(&mut info, 2, PER_PAGE);
            let mut req = Vec::new();
            enc_varint(&mut req, 1, LIST_CURRENT);
            enc_bytes(&mut req, 4, &info);
            enc_varint(&mut req, 6, SORT_LAST_READ);
            enc_varint(&mut req, 7, SORT_DESC);
            let r = self.call("Bookmarks/GetBookmarks", &req)?;
            let (items, marks) = bookmark_page(&r);
            if marks > 0 && items.is_empty() {
                return Err("the bookmark list came without novel names".into());
            }
            out.extend(items);
            // The server may cap the page size, so go by its total.
            let total = r.msg(3).map(|p| p.uint(2)).unwrap_or(0);
            if marks == 0 || out.len() as u64 >= total {
                break;
            }
        }
        Ok(out)
    }

    fn streak_item(&self) -> Result<Option<Msg>, String> {
        let mut req = Vec::new();
        enc_varint(&mut req, 1, STREAK_CHECK_IN);
        let r = self.call("UserStreaks/GetUserStreaks", &req)?;
        Ok(r.msgs(1).into_iter().find(|s| s.uint(1) == STREAK_CHECK_IN))
    }

    /// Keys awarded since `since` (unix ms), as (time, how many).
    fn key_awards(&self, since: i64) -> Result<Vec<(i64, u64)>, String> {
        let mut out = Vec::new();
        // The site's own page size. A week is at most a few dozen entries.
        for page in 1..=10 {
            let mut info = Vec::new();
            enc_varint(&mut info, 1, page);
            enc_varint(&mut info, 2, 10);
            let mut filter = Vec::new();
            enc_varint(&mut filter, 1, VOUCHER_CHAPTERS);
            let mut req = Vec::new();
            enc_bytes(&mut req, 1, &info);
            enc_bytes(&mut req, 2, &filter);
            let entries = self.call("Vouchers/GetVoucherHistory", &req)?.msgs(2);
            let mut oldest = i64::MAX;
            for items in entries.iter().map(|e| e.msgs(3)) {
                let Some(at) = items.first().and_then(|i| i.msg(5)).map(|t| t.uint(1) as i64 * 1000) else { continue };
                oldest = oldest.min(at);
                if at >= since {
                    out.push((at, items.len() as u64));
                }
            }
            if entries.len() < 10 || oldest < since {
                break;
            }
        }
        Ok(out)
    }
}

/// Bring the header's streak and "Keys earned today" up to date. Only for
/// show, so a failed read is left for the next time.
fn show_rewards(app: &AppHandle, api: &Api) {
    show_rewards_from(app, api, api.streak_item().ok().flatten().as_ref());
}

/// `show_rewards` with a streak already read.
fn show_rewards_from(app: &AppHandle, api: &Api, item: Option<&Msg>) {
    if let Some(v) = item.filter(|s| s.uint(4) == STREAK_ACTIVE).and_then(streak_view) {
        crate::chapters::cache_badge(app, &v.badge);
        state::update(app, |d| {
            if v.days.is_some() {
                d.status.streak = v.days;
            }
            d.status.streak_tier = Some(v.tier);
            d.status.streak_rewards = v.rewards;
        });
    }
    let reset = next_reset(now_ms());
    if let Ok(awards) = api.key_awards(reset - 7 * 86_400_000 - 120_000) {
        state::update(app, |d| d.status.set_key_awards(reset, &awards));
    }
}

/// The three refresh options without a window. Errors send the caller back
/// to the window.
pub async fn scan(app: &AppHandle) -> Result<LightResult, String> {
    let res = async {
        let token = access_token(app).await?;
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || scan_calls(&app2, &Api::new(token)))
            .await
            .map_err(|e| e.to_string())?
    }
    .await;
    crate::ui::step(json!({ "do": "end", "ok": matches!(res, Ok(LightResult::Done(_))) }));
    if let Err(e) = &res {
        pause_after(e);
    }
    res
}

/// Novels read at the same time by a scan. Each novel sends up to three
/// requests at once, so at most about ten are in flight: fewer than one
/// novel page in a browser sends.
const SCAN_WORKERS: usize = 3;
/// A novel taking this long means the site is struggling (normally it takes
/// a second or two); the rest are then read one at a time.
const SCAN_SLOW: Duration = Duration::from_secs(10);

fn scan_calls(app: &AppHandle, api: &Api) -> Result<LightResult, String> {
    let stories = crate::automation::scan_list(app);
    let (_, auto_unlock) = api.my_user()?;
    let status_only = crate::automation::scan_status_only(app, &stories);
    let total = stories.len();
    let started = std::sync::atomic::AtomicUsize::new(0);
    crate::automation::scan_begins(&stories);
    let (novels, rewards) = std::thread::scope(|sc| {
        // The rewards part doesn't depend on the novels, so it runs alongside.
        let rewards = sc.spawn(|| scan_rewards(app, api));
        let novels = run_pool(total, SCAN_WORKERS, SCAN_SLOW, |i| {
            let n = started.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            state::set_phase(app, Some(&format!("Refreshing {}/{total}", n.min(total))));
            let st = &stories[i];
            crate::ui::step(json!({ "do": "start", "slug": st.slug }));
            let res = scan_story(app, api, st, auto_unlock, status_only.contains(&st.slug));
            crate::automation::scanned(app, &st.slug, res.is_ok());
            res
        });
        (novels, rewards.join().unwrap_or_else(|_| Err("the rewards check stopped unexpectedly".into())))
    });
    let failed = match novels {
        Ok(f) => f,
        Err(e) => return Err(e),
    };
    for (i, e) in &failed {
        state::log(app, "warn", format!("{}: {e}", stories[*i].title_or_slug()));
    }
    if total > 0 && failed.len() == total {
        return Err("none of the novels could be read".into());
    }
    rewards?;
    let what = if app.state::<state::AppState>().scan_now.lock().unwrap().is_some() {
        format!("{} novel{} and rewards refreshed", total, if total == 1 { "" } else { "s" })
    } else {
        "Stories and rewards refreshed".into()
    };
    Ok(LightResult::Done(format!("{what} · without a window")))
}

/// Check-in, streak, missions and keys for the header. The streak is read
/// once, and again only after a check-in.
fn scan_rewards(app: &AppHandle, api: &Api) -> Result<(), String> {
    let mut item = api.streak_item()?;
    // Loading any page checks in; the API needs to be asked.
    if item.as_ref().is_some_and(|s| !streak_tuple(s).1) {
        api.check_in()?;
        item = api.streak_item()?;
    }
    note_check_in_from(app, item.as_ref().map(streak_tuple));
    show_missions(app, &api.read_missions()?, api.keys()?);
    show_rewards_from(app, api, item.as_ref());
    Ok(())
}

/// Runs `job` for items 0..n, `workers` at a time. Items failing while more
/// than one worker runs switch the pool to one worker and are tried again
/// at the end, one at a time. An item taking `slow` or longer also switches
/// to one worker. A "not signed in" error stops everything.
/// Returns the items that still failed, with their errors.
fn run_pool(n: usize, workers: usize, slow: Duration, job: impl Fn(usize) -> Result<(), String> + Sync) -> Result<Vec<(usize, String)>, String> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::sync::Mutex;
    let next = AtomicUsize::new(0);
    let solo = AtomicBool::new(workers <= 1);
    let stop: Mutex<Option<String>> = Mutex::new(None);
    let retry: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let failed: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
    let work = |w: usize| loop {
        if stop.lock().unwrap().is_some() || (w > 0 && solo.load(SeqCst)) {
            return;
        }
        let i = next.fetch_add(1, SeqCst);
        if i >= n {
            return;
        }
        let t0 = std::time::Instant::now();
        let res = job(i);
        match res {
            Ok(()) if t0.elapsed() >= slow => solo.store(true, SeqCst),
            Ok(()) => {}
            Err(e) if e.contains("not signed in") => {
                stop.lock().unwrap().get_or_insert(e);
            }
            Err(_) if !solo.swap(true, SeqCst) || w > 0 => retry.lock().unwrap().push(i),
            Err(e) => failed.lock().unwrap().push((i, e)),
        }
    };
    std::thread::scope(|sc| {
        for w in 1..workers.clamp(1, n.max(1)) {
            let work = &work;
            sc.spawn(move || work(w));
        }
        work(0);
    });
    if let Some(e) = stop.into_inner().unwrap() {
        return Err(e);
    }
    let mut failed = failed.into_inner().unwrap();
    let mut retry = retry.into_inner().unwrap();
    retry.sort_unstable();
    for i in retry {
        match job(i) {
            Ok(()) => {}
            Err(e) if e.contains("not signed in") => return Err(e),
            Err(e) => failed.push((i, e)),
        }
    }
    failed.sort_by_key(|f| f.0);
    Ok(failed)
}

/// (streak count, checked in today, last check-in time in unix ms)
fn streak_tuple(s: &Msg) -> (u64, bool, Option<i64>) {
    let at = s.msg(7).map(|t| t.uint(1) as i64 * 1000).filter(|&t| t > 0);
    (s.uint(2), s.uint(4) == STREAK_ACTIVE, at)
}

/// Record today's check-in if the site has it.
fn note_check_in_from(app: &AppHandle, streak: Option<(u64, bool, Option<i64>)>) {
    let now = now_ms();
    let (_, today, at) = streak.unwrap_or((0, false, None));
    state::update(app, |d| {
        let s = &mut d.status;
        s.logged_in = Some(true);
        let reset = s.reset_at_ms.filter(|&r| r > now).unwrap_or_else(|| next_reset(now));
        s.reset_at_ms = Some(reset);
        if today {
            s.checkin_for_reset = Some(reset);
            s.checkin_at_ms = at.or(s.checkin_at_ms);
        }
    });
}

fn scan_story(app: &AppHandle, api: &Api, st: &state::Story, auto_unlock: bool, status_only: bool) -> Result<(), String> {
    let slug = st.slug.as_str();
    let (n, groups, place) = fetch_story(api, slug, st.novel_id, status_only)?;
    // Continue Reading; a novel with no bookmark starts at its first chapter.
    let place = place.or_else(|| groups.iter().flat_map(|g| &g.chapters).next().map(|c| (c.slug.clone(), c.name.clone())));
    apply_timer(app, slug, &n.name, n.timer.as_ref());
    state::update(app, |d| {
        let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) else { return };
        s.auto_unlock_on = auto_unlock;
        s.novel_id = Some(n.id);
        s.free_info = Some(match (n.per_period, n.period_hours) {
            (Some(c), Some(h)) => format!("{c} free every {h}h"),
            _ => "No free timer".into(),
        });
        s.free_per_period = n.per_period.or(s.free_per_period);
        s.free_period_hours = n.period_hours.or(s.free_period_hours);
        s.free_status = None;
        if n.timer.as_ref().is_none_or(|t| t.time_left_secs.is_none()) {
            // The countdown only starts once a chapter has been read.
            s.free_ready = false;
            s.free_available = Some(0);
            s.free_at_ms = None;
        }
        // The app's own place (a chapter it waits on, or a start chapter the
        // user picked) stays; otherwise follow Continue Reading.
        if !(s.pinned_start || (s.parked && s.next_locked)) {
            if let Some((ch, label)) = place {
                if s.chapter_url.as_deref().and_then(chapter_slug).as_deref() != Some(ch.as_str()) {
                    s.chapter_url = Some(format!("{}/novel/{slug}/{ch}", *bridge::SITE));
                    s.chapter_status = "unknown".into();
                    s.parked = false;
                    s.next_locked = false;
                }
                s.chapter_label = Some(label);
            }
        }
        // The app's own place gets the site's current name for it too.
        let here = s.chapter_url.as_deref().and_then(chapter_slug);
        if let Some(c) = groups.iter().flat_map(|g| &g.chapters).find(|c| Some(&c.slug) == here.as_ref()) {
            s.chapter_label = Some(c.name.clone());
        }
        s.checked_at_ms = Some(now_ms());
    });
    if let Some(url) = n.cover.as_deref() {
        crate::chapters::cache_cover(app, st, url);
    }
    if groups.is_empty() {
        crate::chapters::resummarize(app, slug); // the place may have moved
    } else {
        crate::chapters::apply(app, slug, list_probe(slug, &groups), true);
    }
    Ok(())
}

/// One novel's requests, sent together: the novel (free timer), Continue
/// Reading, and the chapter list. The chapter list needs the novel's id; with
/// the id saved from the last scan it goes out at once, and if the novel
/// answers with a different id it is asked again with the right one.
fn fetch_story(api: &Api, slug: &str, known_id: Option<u64>, status_only: bool) -> Result<Fetched, String> {
    fetch_together(known_id, status_only, || api.novel_info(slug), |n| n.id, |id| api.chapter_groups(id), || api.continue_reading(slug))
}

type Fetched = (NovelInfo, Vec<ChapterGroup>, Option<(String, String)>);

fn fetch_together<N, G: Send, P: Send>(
    known_id: Option<u64>,
    status_only: bool,
    novel: impl FnOnce() -> Result<N, String>,
    id_of: impl Fn(&N) -> u64,
    list: impl Fn(u64) -> Result<Vec<G>, String> + Sync,
    place: impl FnOnce() -> Result<P, String> + Send,
) -> Result<(N, Vec<G>, P), String> {
    let gone = |_| "a request stopped unexpectedly".to_string();
    let list = &list;
    std::thread::scope(|sc| {
        let place = sc.spawn(place);
        let early = known_id.filter(|_| !status_only).map(|id| (id, sc.spawn(move || list(id))));
        let n = novel()?;
        let groups = match early {
            _ if status_only => Vec::new(),
            Some((id, h)) if id == id_of(&n) => h.join().map_err(gone)??,
            _ => list(id_of(&n))?,
        };
        let place = place.join().map_err(gone)??;
        Ok((n, groups, place))
    })
}

/// The chapter list in the form the chapter map stores.
fn list_probe(slug: &str, groups: &[ChapterGroup]) -> crate::chapters::ListProbe {
    use crate::chapters::{Entry, Group, ListProbe};
    let groups: Vec<Group> = groups
        .iter()
        .enumerate()
        .map(|(i, g)| Group {
            name: g.title.clone(),
            index: i as u32 + 1,
            chapters: Some(
                g.chapters
                    .iter()
                    .map(|c| {
                        let mut e = Entry {
                            sp: c.spoiler.then_some(true),
                            s: if c.free { "f" } else if c.owned || c.unlocked { "o" } else { "l" }.into(),
                            p: format!("/novel/{slug}/{}", c.slug),
                            ..Default::default()
                        };
                        e.set_name(&c.name);
                        e
                    })
                    .collect(),
            ),
        })
        .collect();
    let total = groups.iter().filter_map(|g| g.chapters.as_ref()).map(|c| c.len() as u32).sum();
    ListProbe { groups, total_chapters: Some(total) }
}

// -------------------------------------------------------------- the test --

const IDENTITY: &str = "https://identity.wuxiaworld.com";
const CLIENT_ID: &str = "wuxiaworld_spa";
const USER_KEY: &str = "oidc.user:https://identity.wuxiaworld.com:wuxiaworld_spa";

/// What renewing the login showed (v0.2.27 test).
#[derive(Debug, Default)]
pub struct Renewal {
    /// The identity server gave a new access token for the saved refresh token.
    pub renewed: bool,
    /// It also gave a different refresh token (the old one is then spent).
    pub rotated: bool,
    /// Seconds the new access token lasts.
    pub lasts_secs: u64,
    /// After the new tokens were written back, the reader window still
    /// showed you signed in.
    pub window_still_signed_in: bool,
    pub error: Option<String>,
}

#[derive(serde::Deserialize)]
struct TokenAnswer {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// Renews the login with a refresh token, the way the site does
/// (oidc-client-ts: grant_type=refresh_token for the public SPA client).
fn renew(refresh_token: &str) -> Result<TokenAnswer, String> {
    let agent = crate::updater::http_agent(Duration::from_secs(30), "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0 Safari/537.36");
    let site = bridge::SITE.as_str();
    let mut res = agent
        .post(&format!("{IDENTITY}/connect/token"))
        .header("origin", site)
        .header("referer", format!("{site}/"))
        .send_form([("grant_type", "refresh_token"), ("client_id", CLIENT_ID), ("refresh_token", refresh_token)])
        .map_err(|e| format!("renewing the login: {e}"))?;
    res.body_mut().read_json::<TokenAnswer>().map_err(|e| format!("renewing the login: {e}"))
}

/// Signs in through the reader window (off-screen, as usual) and takes the
/// site's login from it. Then it renews that login once without the window
/// and writes the new tokens back into the window, so the window and the app
/// keep the same login (a renewed refresh token can retire the old one). The
/// tokens never leave memory and are never logged.
async fn take_token(app: &AppHandle) -> Result<(String, Renewal), String> {
    let url = bridge::rewards_url();
    let win = open_site_window(app, "worker", &url, "Wuxiaworld reader", false, true, true)
        .await
        .map_err(|e| format!("Couldn't open the reader: {e}"))?;
    let mut site = Site::new(win);
    site.wait_load(Duration::from_secs(45)).await;
    let read_js = format!(
        r#"
const want = {key};
for (let i = 0; i < 40; i++) {{
  const keys = [want, ...Object.keys(localStorage).filter(k => k.startsWith('oidc.user:'))];
  for (const k of keys) {{
    try {{
      const raw = localStorage.getItem(k);
      const u = JSON.parse(raw || 'null');
      if (u && u.access_token && (!u.expires_at || u.expires_at * 1000 > Date.now() + 120000)) return {{ key: k, raw }};
    }} catch (_) {{}}
  }}
  await new Promise(r => setTimeout(r, 500));
}}
return null;"#,
        key = bridge::js_str(USER_KEY)
    );
    #[derive(serde::Deserialize)]
    struct Stored {
        key: String,
        raw: String,
    }
    let stored: Option<Stored> = site.call(&read_js, Duration::from_secs(40)).await.unwrap_or(None);
    let Some(stored) = stored else {
        site.close();
        return Err("No login token found. Sign in first, then run the test again.".into());
    };
    let mut user: serde_json::Value = serde_json::from_str(&stored.raw).map_err(|e| {
        format!("the saved login isn't readable ({e})")
    })?;
    let access = user["access_token"].as_str().unwrap_or_default().to_string();
    let mut out = Renewal::default();
    let Some(rt0) = user["refresh_token"].as_str().map(str::to_string) else {
        out.error = Some("the site keeps no refresh token, so the login can't be renewed without the window".into());
        site.close();
        return Ok((access, out));
    };
    let answer = tauri::async_runtime::spawn_blocking(move || renew(&rt0).map(|a| (a, rt0)))
        .await
        .map_err(|e| e.to_string())?;
    let (a, rt0) = match answer {
        Ok(x) => x,
        Err(e) => {
            out.error = Some(e);
            site.close();
            return Ok((access, out));
        }
    };
    out.renewed = true;
    out.lasts_secs = a.expires_in.unwrap_or(0);
    out.rotated = a.refresh_token.as_deref().is_some_and(|r| r != rt0);
    // Write the new tokens back where the site keeps them, then reload and
    // check the window is still signed in.
    user["access_token"] = a.access_token.clone().into();
    if let Some(r) = &a.refresh_token {
        user["refresh_token"] = r.clone().into();
    }
    if let Some(i) = &a.id_token {
        user["id_token"] = i.clone().into();
    }
    if let Some(e) = a.expires_in {
        user["expires_at"] = ((now_ms() / 1000) as u64 + e).into();
    }
    let write_js = format!(
        "localStorage.setItem({}, {}); return true;",
        bridge::js_str(&stored.key),
        bridge::js_str(&user.to_string())
    );
    let wrote: bool = site.call(&write_js, Duration::from_secs(10)).await.unwrap_or(false);
    if wrote {
        let _ = site.goto(&url).await;
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Login {
            logged_in: bool,
        }
        let st: Option<Login> = site.call("return await __ww.waitLogin(10000)", Duration::from_secs(25)).await.ok();
        out.window_still_signed_in = st.is_some_and(|l| l.logged_in);
    } else {
        out.error = Some("couldn't write the renewed login back to the window".into());
    }
    if let Some(r) = &a.refresh_token {
        // Kept for the window-free mode. Only in the system keychain.
        let _ = crate::creds::set_session(r);
    }
    site.close();
    Ok((a.access_token, out))
}

/// The test. Writes each finding to the activity log and returns a summary.
pub async fn run_test(app: &AppHandle) -> Result<String, String> {
    let _guard = crate::automation::WORKER_LOCK.lock().await;
    let log = |level: &str, m: String| state::log(app, level, format!("Direct test: {m}"));
    log("info", "taking the login from the reader window and renewing it once without the window".into());
    let (token, r) = take_token(app).await?;
    match &r.error {
        Some(e) => log("warn", format!("login renewal: {e}")),
        None => log(
            if r.window_still_signed_in { "info" } else { "warn" },
            format!(
                "login renewal WORKS (new login lasts {} min); refresh token {}; the reader window {} after the renewed login was written back",
                r.lasts_secs / 60,
                if r.rotated { "changes on each renewal" } else { "stays the same" },
                if r.window_still_signed_in { "is still signed in" } else { "was SIGNED OUT" }
            ),
        ),
    }
    let api = Api::new(token);
    let stories: Vec<state::Story> = {
        let s = state::snapshot(app);
        serde_json::from_value(s["stories"].clone()).unwrap_or_default()
    };
    let app2 = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || test_calls(&app2, &api, &stories))
        .await
        .map_err(|e| e.to_string())?;
    match &result {
        Ok(s) => log("info", format!("done. {s}")),
        Err(e) => log("warn", format!("stopped: {e}")),
    }
    result
}

fn test_calls(app: &AppHandle, api: &Api, stories: &[state::Story]) -> Result<String, String> {
    let log = |level: &str, m: String| state::log(app, level, format!("Direct test: {m}"));

    // 1. Read-only pass.
    let (user, auto_unlock) = api.my_user()?;
    log("info", format!("signed in as {user}; account auto-unlock is {}", if auto_unlock { "ON" } else { "off" }));
    match api.check_in_streak()? {
        Some((n, today)) => log("info", format!("check-in streak {n}, today's check-in {}", if today { "done" } else { "not done yet" })),
        None => log("info", "no check-in streak yet".into()),
    }
    let missions = api.read_missions()?;
    let show = |m: &[MissionRow]| {
        m.iter()
            .map(|r| format!("{}/{}{}", r.count.min(r.required), r.required, if r.redeemed { " redeemed" } else { "" }))
            .collect::<Vec<_>>()
            .join(", ")
    };
    log("info", format!("read missions: {}", show(&missions)));
    let keys0 = api.keys()?;
    let karma0 = api.karma()?;
    log("info", format!("keys {keys0}, karma {:?}", karma0.iter().map(|(_, v)| v).collect::<Vec<_>>()));
    show_missions(app, &missions, keys0);

    // 2. Each enabled novel: free timer and chapter list.
    let enabled: Vec<&state::Story> = stories.iter().filter(|s| s.enabled).collect();
    let global_gaps = state::snapshot(app)["settings"]["fillGaps"] == true;
    // Candidates for the read test: stories that read in order first, then
    // ones filling gaps (their site bookmark is often past the next chapter).
    // Candidates: (order, story, chapter, uses the free timer).
    let mut picks: Vec<(u8, String, ChapterRow, bool)> = Vec::new();
    for s in &enabled {
        let (id, name, timer) = match api.novel(&s.slug) {
            Ok(n) => n,
            Err(e) => {
                log("warn", format!("{}: {e}", s.slug));
                continue;
            }
        };
        let timer_txt = match &timer {
            Some(t) => format!(
                "{} free left, wait {}{}",
                t.unlocks_left,
                if t.wait_completed { "done" } else { "running" },
                t.time_left_secs.map(|x| format!(", time left field {x}")).unwrap_or_default()
            ),
            None => "no free timer in the answer".into(),
        };
        let list = match api.chapter_list(id) {
            Ok(l) => l,
            Err(e) => {
                log("warn", format!("{name}: {e}"));
                continue;
            }
        };
        let (free, owned) = (list.iter().filter(|c| c.free).count(), list.iter().filter(|c| !c.free && (c.owned || c.unlocked)).count());
        log(
            "info",
            format!("{name}: {} chapters ({free} free, {owned} owned, {} locked); {timer_txt}", list.len(), list.len() - free - owned),
        );
        let free_ready = timer.as_ref().is_some_and(|t| t.wait_completed && t.unlocks_left > 0);
        if let Some((c, by_timer)) = next_chapter(s, &list, free_ready) {
            let gaps = crate::automation::gap_mode(global_gaps, s, crate::chapters::load(app, &s.slug).as_ref());
            let order = if gaps { 2 } else if by_timer { 1 } else { 0 };
            picks.push((order, s.slug.clone(), c, by_timer));
        }
    }

    // 3. One chapter read through the API, if it's safe and useful.
    let open: Vec<&MissionRow> = missions.iter().filter(|m| !m.redeemed && m.count < m.required).collect();
    if open.is_empty() {
        return Ok("Read-only checks passed. The read missions are already done today, so the read test waits for the next reset.".into());
    }
    if auto_unlock {
        return Ok("Read-only checks passed. Skipped the read test because your account's auto-unlock is on (it could spend keys).".into());
    }
    picks.sort_by_key(|p| p.0);
    if picks.is_empty() {
        return Ok("Read-only checks passed. No owned or free next chapter was found, so the read test was skipped.".into());
    }
    let before = missions.iter().map(|m| m.count).max().unwrap_or(0);
    let mut done: Option<(String, ChapterRow, bool)> = None;
    // At most 3 tries: a story whose site bookmark is already past its next
    // chapter can't move it, so the next story is tried.
    for (_, slug, ch, by_timer) in picks.into_iter().take(3) {
        if !ch.safe() && !by_timer {
            return Err("internal check: picked a chapter that isn't owned, free or free-timer ready".into());
        }
        let how = if by_timer { "locked, novel's free chapter is ready" } else if ch.free { "free" } else { "owned" };
        log("info", format!("opening {} through the API ({how})", ch.name));
        let (has_text, unlocked_now) = api.open_chapter(ch.id)?;
        if let Some(m) = unlocked_now {
            let how = if m == UNLOCK_WTU { "the free timer" } else { "a paid method" };
            log(if m == UNLOCK_WTU { "info" } else { "warn" }, format!("the server unlocked {} just now with {how} (method {m})", ch.name));
            if m != UNLOCK_WTU {
                let msg = format!("{} was unlocked with something other than the free timer during the direct test. Automation is halted so you can check.", ch.name);
                state::update(app, |d| d.status.halted = Some(msg.clone()));
                return Err(msg);
            }
        }
        if !has_text {
            log("warn", format!("{}: the chapter came back without its text, so it wasn't marked read", ch.name));
            continue;
        }
        let marked = api.mark_read(ch.id)?;
        let what = match marked {
            Marked::Read => "marked as read (bookmark moved to it)",
            Marked::Already => "was already the bookmarked chapter",
            Marked::Pinned => "not marked: this novel's bookmark is pinned to another chapter",
            Marked::Behind => "not marked: the site's bookmark is already past this chapter",
        };
        log("info", format!("{}: {what}", ch.name));
        if matches!(marked, Marked::Read | Marked::Already) {
            done = Some((slug, ch, by_timer));
            break;
        }
    }
    // Wait a little for the count, then check balances and the missions.
    let mut after = before;
    for _ in 0..4 {
        std::thread::sleep(Duration::from_secs(4));
        after = api.read_missions()?.iter().map(|m| m.count).max().unwrap_or(0);
        if after > before {
            break;
        }
    }
    let keys1 = api.keys()?;
    let karma1 = api.karma()?;
    // Show the fresh mission counts and keys on the dashboard.
    if let Ok(now) = api.read_missions() {
        show_missions(app, &now, keys1);
    }
    let dropped = keys1 < keys0 || karma1.iter().any(|(g, v)| karma0.iter().any(|(g0, v0)| g0 == g && v < v0));
    if dropped {
        let msg = format!("Keys or karma dropped during the direct test (keys {keys0} → {keys1}). Automation is halted so you can check.");
        state::update(app, |d| d.status.halted = Some(msg.clone()));
        return Err(msg);
    }
    let Some((slug, ch, by_timer)) = done else {
        return Ok(format!(
            "Read-only checks passed. No chapter could be marked as read (see Activity), so read counting is still untested. Mission count {before} → {after}."
        ));
    };
    let counted = after > before;
    let url = format!("{}/novel/{}/{}", *bridge::SITE, slug, ch.slug);
    crate::chapters::mark_owned(app, &slug, &url);
    state::update(app, |d| {
        if let Some(s) = d.stories.iter_mut().find(|s| s.slug == slug) {
            if counted {
                s.read_today += 1;
            }
            s.last_read_ms = Some(now_ms());
            if by_timer {
                s.note_free_use(now_ms());
            }
            s.chapter_label = Some(ch.name.clone());
            s.chapter_url = Some(url.clone());
            s.chapter_status = "owned".into();
            s.parked = true;
            s.next_locked = false;
            s.note = None;
        }
    });
    log(
        if counted { "info" } else { "warn" },
        format!(
            "read mission count {before} → {after}: {}",
            if counted { "an API read COUNTS" } else { "the API read did NOT count" }
        ),
    );
    Ok(format!(
        "Read-only checks passed. Reading {} through the API {} toward the missions. Keys and karma unchanged.",
        ch.name,
        if counted { "counted" } else { "did not count" }
    ))
}

fn show_missions(app: &AppHandle, rows: &[MissionRow], keys: i64) {
    if rows.is_empty() {
        return;
    }
    state::update(app, |d| {
        d.status.missions = rows
            .iter()
            .map(|m| state::Mission {
                target: m.required as u32,
                progress: m.count.min(m.required) as u32,
                total: m.required as u32,
                redeemed: m.redeemed,
                can_redeem: !m.redeemed && m.count >= m.required,
                reward: m.reward as u32,
            })
            .collect();
        if keys >= 0 {
            d.status.keys = Some(keys as u64);
        }
    });
}

/// The chapter the app would read next for this story: owned or free, or
/// (when `free_ready`) the locked chapter right after it, which the site
/// opens with the novel's free chapter timer. Returns (chapter, uses timer).
fn next_chapter(s: &state::Story, list: &[ChapterRow], free_ready: bool) -> Option<(ChapterRow, bool)> {
    if s.auto_unlock_on {
        return None;
    }
    let cur = chapter_slug(s.chapter_url.as_deref()?)?;
    let i = list.iter().position(|c| c.slug == cur)?;
    let j = if s.parked { i + 1 } else { i };
    let c = list.get(j)?;
    if c.safe() {
        Some((c.clone(), false))
    } else if free_ready {
        Some((c.clone(), true))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_runs_everything_once_and_retries_alone() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::sync::Mutex;
        // All good: every item once, at most 3 at a time.
        let (now, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let seen = Mutex::new(Vec::new());
        let failed = run_pool(9, 3, SCAN_SLOW, |i| {
            let c = now.fetch_add(1, SeqCst) + 1;
            peak.fetch_max(c, SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            seen.lock().unwrap().push(i);
            now.fetch_sub(1, SeqCst);
            Ok(())
        })
        .unwrap();
        let mut seen = seen.into_inner().unwrap();
        seen.sort();
        assert!(failed.is_empty());
        assert_eq!(seen, (0..9).collect::<Vec<_>>());
        assert!(peak.load(SeqCst) > 1 && peak.load(SeqCst) <= 3);

        // Item 2 fails once: it's tried again alone and passes; nothing lost.
        let tries = Mutex::new(vec![0; 9]);
        let failed = run_pool(9, 3, SCAN_SLOW, |i| {
            let t = {
                let mut v = tries.lock().unwrap();
                v[i] += 1;
                v[i]
            };
            if i == 2 && t == 1 { Err("busy".into()) } else { Ok(()) }
        })
        .unwrap();
        assert!(failed.is_empty());
        let tries = tries.into_inner().unwrap();
        assert_eq!(tries[2], 2);
        assert!(tries.iter().enumerate().all(|(i, &t)| i == 2 || t == 1));

        // Always failing: reported once each, with its error.
        let failed = run_pool(4, 3, SCAN_SLOW, |i| if i == 1 { Err("gone".into()) } else { Ok(()) }).unwrap();
        assert_eq!(failed, vec![(1, "gone".to_string())]);

        // Signed out: the whole scan stops.
        let r = run_pool(5, 3, SCAN_SLOW, |_| Err("GetNovel: not signed in (the token was refused)".into()));
        assert!(r.unwrap_err().contains("not signed in"));

        // Nothing to do.
        assert!(run_pool(0, 3, SCAN_SLOW, |_| Ok(())).unwrap().is_empty());
    }

    #[test]
    fn pool_goes_to_one_worker_when_slow() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        // Every item counts as slow, so after the first round (one item per
        // worker at most) only one runs at a time, and none is skipped.
        let (now, late_peak, done) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        let failed = run_pool(9, 3, Duration::ZERO, |i| {
            let c = now.fetch_add(1, SeqCst) + 1;
            if i >= 5 {
                late_peak.fetch_max(c, SeqCst);
            }
            std::thread::sleep(Duration::from_millis(20));
            now.fetch_sub(1, SeqCst);
            done.fetch_add(1, SeqCst);
            Ok(())
        })
        .unwrap();
        assert!(failed.is_empty());
        assert_eq!((done.load(SeqCst), late_peak.load(SeqCst)), (9, 1));
    }

    #[test]
    fn chapter_list_always_belongs_to_the_novel() {
        let get = |known, status_only, real: u64| {
            let asked = std::sync::Mutex::new(Vec::new());
            let r = fetch_together(
                known,
                status_only,
                || Ok(real),
                |n| *n,
                |id| {
                    asked.lock().unwrap().push(id);
                    if id == 99 { Err("no such novel".into()) } else { Ok(vec![id]) }
                },
                || Ok("place"),
            )
            .unwrap();
            (r.1, asked.into_inner().unwrap().len())
        };
        assert_eq!(get(None, false, 7), (vec![7], 1)); // first scan
        assert_eq!(get(Some(7), false, 7), (vec![7], 1)); // remembered, one request
        assert_eq!(get(Some(3), false, 7), (vec![7], 2)); // wrong id: asked again
        assert_eq!(get(Some(99), false, 7), (vec![7], 2)); // wrong id that fails
        assert_eq!(get(Some(7), true, 7), (vec![], 0)); // timer check only
        // A failed part fails the novel, so nothing half-read is saved.
        let r = fetch_together(Some(7), false, || Ok(7u64), |n| *n, |_| Ok(vec![1]), || Err::<(), _>("busy".to_string()));
        assert!(r.is_err());
    }

    /// Live, public requests only: novels read 3 at a time give the same
    /// answers as one at a time. `cargo test -- --ignored live_parallel`.
    #[test]
    #[ignore]
    fn live_parallel_matches_sequential() {
        let api = Api::new(String::new());
        let slugs = ["overgeared", "new-ability-every-ten-days", "realm-walker", "immortality-simulator", "martial-world", "coiling-dragon"];
        let one = |slug: &str| -> Result<(u64, usize), String> {
            let n = api.novel_info(slug)?;
            let g = api.chapter_groups(n.id)?;
            Ok((n.id, g.iter().map(|g| g.chapters.len()).sum()))
        };
        let t = std::time::Instant::now();
        let seq: Vec<_> = slugs.iter().map(|s| one(s).unwrap()).collect();
        let t_seq = t.elapsed();
        let par = std::sync::Mutex::new(vec![(0, 0); slugs.len()]);
        let t = std::time::Instant::now();
        let failed = run_pool(slugs.len(), SCAN_WORKERS, SCAN_SLOW, |i| {
            let r = one(slugs[i])?;
            par.lock().unwrap()[i] = r;
            Ok(())
        })
        .unwrap();
        eprintln!("one at a time {t_seq:?}, {SCAN_WORKERS} at a time {:?}", t.elapsed());
        assert!(failed.is_empty());
        assert_eq!(seq, par.into_inner().unwrap());
    }

    #[test]
    fn protobuf_round_trip_and_wrappers() {
        let mut inner = Vec::new();
        enc_varint(&mut inner, 1, 1); // BoolValue { value: true }
        let mut m = Vec::new();
        enc_varint(&mut m, 1, 300);
        enc_bytes(&mut m, 3, b"slug-1");
        enc_bytes(&mut m, 5, &inner);
        let p = Msg::parse(&m).unwrap();
        assert_eq!(p.uint(1), 300);
        assert_eq!(p.str(3), "slug-1");
        assert_eq!(p.wrapped_bool(5), Some(true));
        assert_eq!(p.wrapped_bool(6), None);
    }

    #[test]
    fn grpc_web_frames() {
        let mut b = frame(&[8, 1]);
        let t = b"grpc-status:0\r\ngrpc-message:\r\n";
        b.push(0x80);
        b.extend_from_slice(&(t.len() as u32).to_be_bytes());
        b.extend_from_slice(t);
        let (data, st) = unframe(&b).unwrap();
        assert_eq!(data, vec![8, 1]);
        assert_eq!(st, Some((0, String::new())));
        let mut b = Vec::new();
        let t = b"grpc-status:9\r\ngrpc-message:x\r\nreason:reverse_action\r\n";
        b.push(0x80);
        b.extend_from_slice(&(t.len() as u32).to_be_bytes());
        b.extend_from_slice(t);
        let (_, st) = unframe(&b).unwrap();
        assert!(st.unwrap().1.contains("reason=reverse_action"));
    }

    #[test]
    fn only_allowed_requests_are_sent() {
        let api = Api::new("x".into());
        for m in ["Unlocks/UnlockItem", "Unlocks/BatchUnlockChapters", "Unlocks/UnlockNovelChapters", "Products/PurchaseProduct", "Users/UpdateUserSettings", "Subscriptions/CreateSubscription"] {
            assert!(api.call(m, &[]).unwrap_err().contains("not an allowed request"), "{m}");
        }
        for m in ALLOWED {
            assert!(!m.contains("Unlock") && !m.contains("Purchase") && !m.contains("Update"), "{m}");
        }
    }

    #[test]
    fn redeem_only_finished_missions_and_reset_time() {
        let api = Api::new("x".into());
        let m = MissionRow { spec_id: "abc".into(), reward_type: 2, reward: 2, required: 2, count: 1, redeemed: false };
        assert!(api.redeem(&m).unwrap_err().contains("isn't ready"));
        let done = MissionRow { redeemed: true, count: 2, ..m.clone() };
        assert!(api.redeem(&done).unwrap_err().contains("isn't ready"));
        // 2026-12-20 23:59 UTC -> next reset 2026-12-21 00:00 UTC
        assert_eq!(next_reset(1_797_811_140_000), 1_797_811_200_000);
        assert_eq!(next_reset(1_797_811_200_000), 1_797_897_600_000);
    }

    fn row(slug: &str, free: bool, owned: bool) -> ChapterRow {
        ChapterRow { id: 1, slug: slug.into(), name: slug.into(), free, owned, unlocked: false, spoiler: false }
    }

    /// Live check against the real site, public calls only (no login):
    /// cargo test live_public -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_public() {
        let api = Api::new(String::new());
        let (id, name, timer) = api.novel("overgeared").unwrap();
        let list = api.chapter_list(id).unwrap();
        let free = list.iter().filter(|c| c.free).count();
        println!("{name} (id {id}): {} chapters, {free} free, timer present: {}", list.len(), timer.is_some());
        println!("first: {:?}", list.first());
        assert!(id > 0 && list.len() > 100 && free > 0);
        let n = api.novel_info("realm-walker").unwrap();
        assert_eq!((n.per_period, n.period_hours), (Some(2), Some(23)));
        assert!(n.cover.is_some());
        let groups = api.chapter_groups(n.id).unwrap();
        let probe = list_probe("realm-walker", &groups);
        println!("{}: {:?} chapters in {} groups", n.name, probe.total_chapters, probe.groups.len());
        let first = &probe.groups[0].chapters.as_ref().unwrap()[0];
        assert_eq!((first.n.as_str(), first.t.as_str(), first.s.as_str(), first.p.as_str()), ("1", "The Gift", "f", "/novel/realm-walker/rw-chapter-1"));
        assert!(api.keys().unwrap_err().contains("not signed in"));
        let e = renew("not-a-real-token").err().unwrap();
        println!("renew with a bad token: {e}");
        assert!(e.contains("400"), "the identity server refuses a bad refresh token");
    }

    /// Every chapter of the novels in tests/chapter-names.tsv (the whole site),
    /// read live and compared with the name the site shows. About a minute:
    /// cargo test live_names -- --ignored --nocapture
    /// NOVELS=slug,slug checks only those.
    #[test]
    #[ignore]
    fn live_names() {
        let slugs: Vec<String> = match std::env::var("NOVELS") {
            Ok(v) => v.split(',').map(str::to_string).collect(),
            Err(_) => {
                let mut v: Vec<String> = include_str!("../tests/chapter-names.tsv").lines().filter_map(|l| Some(l.split_once('\t')?.0.to_string())).collect();
                v.dedup();
                v
            }
        };
        let (next, seen) = (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));
        let bad = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|sc| {
            for _ in 0..3 {
                sc.spawn(|| {
                    let api = Api::new(String::new());
                    while let Some(slug) = slugs.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)) {
                        let groups = match api.novel_info(slug).and_then(|n| api.chapter_groups(n.id)) {
                            Ok(g) => g,
                            Err(e) => {
                                bad.lock().unwrap().push(format!("{slug}: {e}"));
                                continue;
                            }
                        };
                        let map = crate::chapters::merge(None, list_probe(slug, &groups), true);
                        for (g, shown) in groups.iter().zip(&map.groups) {
                            seen.fetch_add(g.chapters.len(), std::sync::atomic::Ordering::SeqCst);
                            let same_order = g.chapters.iter().map(|c| c.slug.as_str()).eq(shown.chapters.iter().filter_map(|e| e.p.rsplit('/').next()));
                            if !same_order {
                                bad.lock().unwrap().push(format!("{slug}: {:?} is in a different order", g.title));
                            }
                            for c in &g.chapters {
                                if let Some(p) = crate::chapter_name::problem(&c.name).filter(|_| !c.spoiler) {
                                    bad.lock().unwrap().push(format!("{slug}: {:?}: {p}", c.name));
                                }
                            }
                        }
                    }
                });
            }
        });
        let bad = bad.into_inner().unwrap();
        println!("{} chapters of {} novels, {} differ from the site", seen.into_inner(), slugs.len(), bad.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn bookmarks_take_their_novels_names() {
        let novel = |id: u64, name: &str, slug: &str| {
            let mut n = Vec::new();
            enc_varint(&mut n, 1, id);
            enc_bytes(&mut n, 2, name.as_bytes());
            enc_bytes(&mut n, 3, slug.as_bytes());
            n
        };
        let mut r = Vec::new();
        for id in [7, 5, 9] {
            let mut b = Vec::new();
            enc_varint(&mut b, 1, id);
            enc_bytes(&mut r, 1, &b);
        }
        enc_bytes(&mut r, 2, &novel(5, "Overgeared", "overgeared"));
        enc_bytes(&mut r, 2, &novel(7, "Star Gate", "star-gate"));
        // In bookmark order; one whose novel is missing is left out.
        let (items, marks) = bookmark_page(&Msg::parse(&r).unwrap());
        let got: Vec<_> = items.iter().map(|b| (b.slug.as_str(), b.title.as_str())).collect();
        assert_eq!(got, [("star-gate", "Star Gate"), ("overgeared", "Overgeared")]);
        assert_eq!(marks, 3);
    }

    #[test]
    fn streak_matches_the_rewards_page() {
        // Day 72 of the streak, tier days 57-84, 5 keys a day, and 2 more on
        // the 4th day of each week: the page shows day 16 of 28, bonus on 18.
        let msg = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut v = Vec::new();
            f(&mut v);
            v
        };
        let n = |x| msg(&|v| enc_varint(v, 1, x));
        let range = msg(&|v| {
            enc_varint(v, 1, 57);
            enc_bytes(v, 2, &n(84));
            enc_varint(v, 3, 5);
        });
        let level = msg(&|v| {
            enc_varint(v, 1, 4);
            enc_bytes(v, 2, b"Immersed Reader");
            enc_bytes(v, 3, &range);
        });
        let bonus = msg(&|v| {
            enc_varint(v, 1, 4);
            enc_bytes(v, 2, &msg(&|b| enc_bytes(b, 2, &n(2))));
        });
        let item = |count| {
            Msg::parse(&msg(&|v| {
                enc_varint(v, 2, count);
                enc_bytes(v, 5, &level);
                enc_bytes(v, 6, &bonus);
            }))
            .unwrap()
        };
        let s = streak_view(&item(72)).unwrap();
        assert_eq!((s.days.as_deref(), s.tier.as_str()), (Some("16/28"), "Immersed Reader"));
        let r: Vec<_> = s.rewards.iter().map(|r| (r.day, r.keys, r.label.as_str())).collect();
        assert_eq!(r, [(16, 5, "TODAY"), (17, 5, "KEYS"), (18, 7, "BONUS"), (19, 5, "KEYS"), (20, 5, "KEYS")]);
        // The list stops with the tier.
        assert_eq!(streak_view(&item(83)).unwrap().rewards.len(), 2);
    }

    #[test]
    fn open_chapters_are_read_only_on_the_way_to_an_unlock() {
        let (open, free, locked) = (row("o", false, true), row("f", true, false), row("l", false, false));
        // The last free chapter with no unlock ready (Lich for Hire, ch. 50).
        let l = vec![free.clone(), locked.clone()];
        assert_eq!(next_step(&l, 0, false), Step::Stay);
        assert_eq!(next_step(&l, 1, false), Step::Wait);
        assert_eq!(next_step(&l, 0, true), Step::Pass);
        assert_eq!(next_step(&l, 1, true), Step::Unlock);
        // Nothing locked further on: nothing to earn.
        let l = vec![locked, open.clone(), open];
        assert_eq!(next_step(&l, 1, true), Step::Stay);
        assert_eq!(next_step(&l, 3, true), Step::Stay);
    }

    #[test]
    fn gaps_and_timer_and_slugs() {
        // owned, locked, owned, locked: the gap is index 1.
        let l = vec![row("a", false, true), row("b", false, false), row("c", false, true), row("d", false, false)];
        assert_eq!(oldest_gap(&l, false), Some(1));
        // No owned chapter after the first locked one: no gap unless asked.
        let l = vec![row("a", true, false), row("b", false, true), row("c", false, false), row("d", false, false)];
        assert_eq!(oldest_gap(&l, false), None);
        assert_eq!(oldest_gap(&l, true), Some(2));
        // Free chapters don't make a gap behind them.
        let l = vec![row("a", false, false), row("b", true, false)];
        assert_eq!(oldest_gap(&l, false), None);
        let t = |done, left| FreeTimer { unlocks_left: left, wait_completed: done, time_left_secs: None };
        assert!(timer_ready(Some(&t(true, 1))));
        assert!(!timer_ready(Some(&t(true, 0))));
        assert!(!timer_ready(Some(&t(false, 2))));
        assert!(!timer_ready(None));
        assert_eq!(chapter_slug("https://www.wuxiaworld.com/novel/x/x-chapter-5/#top").as_deref(), Some("x-chapter-5"));
        assert_eq!(chapter_slug("/novel/x/c-1?a=1").as_deref(), Some("c-1"));
    }

    #[test]
    fn next_chapter_only_picks_owned_or_free() {
        let list = vec![row("c-1", true, false), row("c-2", false, true), row("c-3", false, false)];
        let mut s: state::Story = serde_json::from_value(serde_json::json!({"slug": "n"})).unwrap();
        s.chapter_url = Some("https://www.wuxiaworld.com/novel/n/c-1".into());
        s.parked = true;
        assert_eq!(next_chapter(&s, &list, false).map(|(c, t)| (c.slug, t)), Some(("c-2".into(), false)));
        s.chapter_url = Some("https://www.wuxiaworld.com/novel/n/c-2".into());
        assert!(next_chapter(&s, &list, false).is_none(), "c-3 is locked and no free chapter is ready");
        assert_eq!(next_chapter(&s, &list, true).map(|(c, t)| (c.slug, t)), Some(("c-3".into(), true)));
        s.auto_unlock_on = true;
        assert!(next_chapter(&s, &list, true).is_none(), "never with auto-unlock on");
        s.auto_unlock_on = false;
        s.parked = false;
        assert_eq!(next_chapter(&s, &list, false).map(|(c, t)| (c.slug, t)), Some(("c-2".into(), false)));
    }
}
