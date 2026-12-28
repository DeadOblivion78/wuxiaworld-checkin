#!/usr/bin/env bash
# End-to-end test on Linux against the mock site (needs xvfb + webkit2gtk).
# Builds a debug binary that may talk to http://127.0.0.1:4599, seeds three
# stories, lets the app run, then checks that it checked in, read 10 chapters,
# redeemed all three missions, forwarded waiting free chapters, filled gaps
# from the chapter grid, and never spent a key or karma.
# Runs 1 and 3 test the forward reader (Next arrow, waiting behind a lock), so
# they switch Fill gaps off: the mock's Overgeared has gaps (2-19 locked).
set -euo pipefail
cd "$(dirname "$0")/.."
APP_ID=com.deadoblivion78.wuxiaworld-checkin
DATA="${XDG_DATA_HOME:-$HOME/.local/share}/$APP_ID"
WAIT="${WAIT:-300}"
# The chapter list format the app writes now (older lists are read again).
MAP_VERSION="$(sed -n 's/^pub const MAP_VERSION: u32 = \([0-9]*\);$/\1/p' src-tauri/src/chapters.rs)"
export MAP_VERSION

node e2e/parse-items.mjs
(cd src-tauri && TAURI_CONFIG="$(cat ../e2e/tauri.e2e.json)" cargo build --quiet)
xvfb-run -a -s "-screen 0 1600x1000x24" node e2e/ui.mjs
xvfb-run -a -s "-screen 0 1600x1000x24" node e2e/unlock.mjs
xvfb-run -a -s "-screen 0 1600x1000x24" node e2e/sync.mjs
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"fillGaps":false},
 "stories":[{"slug":"evil","enabled":true},{"slug":"overgeared","enabled":true},
  {"slug":"realm-walker","enabled":true,"pinnedStart":true,"chapterUrl":"http://127.0.0.1:4599/novel/realm-walker/ch-3","freeReady":true,"freeAvailable":2},
  {"slug":"immortality-simulator","enabled":true,"freeReady":true,"freeAvailable":2}]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app.log 2>&1 & APP=$!
trap 'kill $APP $MOCK 2>/dev/null; pkill -f target/debug/wuxiaworld-checkin || true' EXIT
for _ in $(seq "$WAIT"); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
cat /tmp/ww-mock.log
node -e '
const d = require(process.argv[1]);
const st = require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  if (s.keys < 9414) fail.push("key balance dropped");
  if (!s.checkins.length) fail.push("no check-in");
  if (s.progress < 10) fail.push(`only ${s.progress} chapters read`);
  if (!(s.redeemed[2] && s.redeemed[5] && s.redeemed[10])) fail.push("missions not all redeemed");
  if (!d.status.lastResult || !d.status.lastResult.startsWith("Checked in")) fail.push(`app result: ${d.status.lastResult}`);
  // Missions are redeemed as soon as a novel is done, not all at the end:
  // the 2-chapter mission is redeemed before the last chapter is read.
  const lastRead = s.events.map((e) => /^read /.test(e)).lastIndexOf(true);
  if (!(s.events.indexOf("redeemed 2") >= 0 && s.events.indexOf("redeemed 2") < lastRead)) fail.push("missions only redeemed at the end");
  if (s.readSet.includes("realm-walker/1") || !s.readSet.includes("realm-walker/3")) fail.push("pinned start chapter ignored");
  // Free chapters were still waiting, but once the missions
  // are redeemed extra chapters earn nothing: the last story is left alone.
  const im = "immortality-simulator";
  if (s.events.some((e) => e.includes(im))) fail.push("used free chapters after the missions were done");
  if (!/free unlocked/.test(d.status.lastResult || "")) fail.push("result does not mention free unlocks");
  if (!(s.arrowLoads > 0)) fail.push("never moved with the chapter arrows");
  // Overgeared: 20-23 owned, 24 opened with the free timer, 25 locked with a
  // countdown. The app waits on 24 (owned, just behind the lock).
  const og = d.stories.find((x) => x.slug === "overgeared");
  if (!(og.parked && og.nextLocked && /\/ch-24$/.test(og.chapterUrl || "") && og.chapterStatus === "owned"))
    fail.push(`overgeared not waiting on ch-24: ${og.chapterUrl} ${og.chapterStatus} parked=${og.parked} nextLocked=${og.nextLocked}`);
  if (og.freePerPeriod !== 1 || og.freePeriodHours !== 23) fail.push(`free per countdown not stored: ${og.freePerPeriod}/${og.freePeriodHours}`);
  const evil = d.stories.find((x) => x.slug === "evil");
  if (!evil.autoUnlockOn) fail.push("auto-unlock novel not flagged");
  const sr = (d.status.streakRewards || []).map((r) => `${r.day}:${r.keys}:${r.label}`).join();
  if (!/\/cover\/_badge\.png$/.test(d.status.streakBadgeUrl || "")) fail.push(`streak badge: ${d.status.streakBadgeUrl}`);
  if ((d.status.missions || []).map((m) => m.reward).join() !== "2,2,4") fail.push(`mission rewards: ${(d.status.missions || []).map((m) => m.reward)}`);
  if (d.status.streakTier !== "Immersed Reader" || sr !== "7:5:TODAY,8:5:KEYS,9:5:KEYS,10:7:BONUS,11:5:KEYS") fail.push(`streak box: ${d.status.streakTier} ${sr}`);
  // Daily key totals are kept for the key goal; the last one is today: the
  // day that ends at the midnight nearest the reset. The mock resets 23:40 from
  // now, not at midnight like the site, so in the afternoon (UTC) that is not
  // the calendar day.
  const kd = d.status.keyDays || [];
  const today = Math.round(d.status.resetAtMs / 864e5) - 1;
  if (!kd.length || kd[kd.length - 1].day !== today || kd[kd.length - 1].keys !== d.status.keysToday) fail.push(`key days: ${JSON.stringify(kd)} today ${d.status.keysToday}`);
  console.log("app:", d.status.lastResult, "| keys", s.keys, "| arrow moves", s.arrowLoads);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS");
}); });
' "$DATA/state.json"

# Second run: missions already redeemed today. Nothing may be read or unlocked.
kill $APP $MOCK 2>/dev/null; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false},
 "stories":[{"slug":"overgeared","enabled":true,"freeReady":true,"freeAvailable":1},
  {"slug":"immortality-simulator","enabled":true,"freeReady":true,"freeAvailable":2}]}
JSON
MOCK_DONE=1 node e2e/mock-site.mjs > /tmp/ww-mock2.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app2.log 2>&1 & APP=$!
for _ in $(seq 120); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
sleep 25 # give the scheduler a chance to (wrongly) start another run
node -e '
const d = require(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("read ") || e.startsWith("FREE"))) fail.push("read or unlocked chapters after missions were redeemed");
  if (!d.status.lastResult || !d.status.lastResult.startsWith("Checked in")) fail.push(`app result: ${d.status.lastResult}`);
  if (!d.status.log.some((l) => /already redeemed/.test(l.msg))) fail.push("no already-redeemed note");
  console.log("app (missions done):", d.status.lastResult);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (missions already redeemed)");
}); });
' "$DATA/state.json"

# Third run: a story waiting on its last owned chapter (ch-23) for the free
# timer. It must reopen ch-23 without counting it, click Next, use the free
# chapter on ch-24, read it, then wait on ch-24 because ch-25 is locked.
kill $APP $MOCK 2>/dev/null; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"fillGaps":false},
 "stories":[{"slug":"overgeared","enabled":true,"freeReady":true,"freeAvailable":1,"parked":true,"nextLocked":true,
  "chapterStatus":"owned","chapterLabel":"Chapter 23","chapterUrl":"http://127.0.0.1:4599/novel/overgeared/ch-23"}]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock3.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app3.log 2>&1 & APP=$!
for _ in $(seq 120); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
cat /tmp/ww-mock3.log
node -e '
const d = require(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  if (!s.events.includes("FREE unlock overgeared 24")) fail.push("did not use the free chapter on ch-24");
  if (s.events.some((e) => e.includes("overgeared 2") && /2[0-2]\b/.test(e))) fail.push("went back before the waiting chapter");
  const msgs = d.status.log.map((l) => l.msg);
  if (msgs.some((m) => /Read .*Chapter 23$/.test(m))) fail.push("counted the waiting chapter again");
  if (!msgs.some((m) => /Read .*Chapter 24$/.test(m))) fail.push("did not read ch-24");
  const og = d.stories.find((x) => x.slug === "overgeared");
  if (!(og.parked && og.nextLocked && /\/ch-24$/.test(og.chapterUrl || ""))) fail.push(`not waiting on ch-24: ${og.chapterUrl}`);
  if (!(s.arrowLoads > 0)) fail.push("never moved with the chapter arrows");
  console.log("app (waiting story):", d.status.lastResult, "| arrow moves", s.arrowLoads);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (waiting story resumes with Next)");
}); });
' "$DATA/state.json"

# Fourth run: Refresh only. It opens the novel pages and then the daily
# rewards page (missions, streak, keys), and nothing else: no chapter pages,
# no home page (no check-in). Paused, so no full run follows.
kill $APP $MOCK 2>/dev/null; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"paused":true},
 "stories":[{"slug":"martial-world","enabled":true},{"slug":"overgeared","enabled":true},
  {"slug":"immortality-simulator","enabled":true,"parked":true,"nextLocked":true,"chapterStatus":"owned",
   "chapterLabel":"Chapter 3","chapterUrl":"http://127.0.0.1:4599/novel/immortality-simulator/ch-3"}]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock4.log 2>&1 & MOCK=$!
T0=$(date +%s)
WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app4.log 2>&1 & APP=$!
for _ in $(seq 90); do
  sleep 1
  grep -q '"lastResult": "Stories and rewards refreshed' "$DATA/state.json" 2>/dev/null && break
done
echo "refresh took about $(( $(date +%s) - T0 ))s including app start"
sleep 3 # the cover download finishes in the background
node -e '
const d = require(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (d.status.lastResult !== "Stories and rewards refreshed") fail.push(`app result: ${d.status.lastResult}`);
  if (s.chapterHits) fail.push(`opened ${s.chapterHits} chapter page(s)`);
  if (s.checkins.length) fail.push("opened the home page");
  if (s.rewardsHits !== 1) fail.push(`rewards page opened ${s.rewardsHits || 0} times`);
  if ((d.status.missions || []).length !== 3 || d.status.keys !== 9414) fail.push(`rewards not read: ${JSON.stringify(d.status.missions)} keys=${d.status.keys}`);
  const og = d.stories.find((x) => x.slug === "overgeared");
  if (og.freePerPeriod !== 1 || og.freePeriodHours !== 23 || !og.freeReady) fail.push(`overgeared free info: ${og.freePerPeriod}/${og.freePeriodHours} ready=${og.freeReady}`);
  if (!/ch-20$/.test(og.chapterUrl || "") || !/Chapter 20/.test(og.chapterLabel || "")) fail.push(`overgeared continue: ${og.chapterUrl} ${og.chapterLabel}`);
  const im = d.stories.find((x) => x.slug === "immortality-simulator");
  if (!(im.nextLocked && /ch-3$/.test(im.chapterUrl || ""))) fail.push(`waiting story moved: ${im.chapterUrl}`);
  if (im.freePerPeriod !== 2) fail.push("immortality free count missing");
  // Martial World (first story, cold start: the timer loads after 5 s): the
  // page first shows "2 Free Chapters", then the real 22:33:18 countdown. The app must keep the countdown, not "ready".
  const mw = d.stories.find((x) => x.slug === "martial-world");
  const left = (mw.freeAtMs || 0) - Date.now();
  if (mw.freeReady || !(left > 22 * 3600e3 && left < 23 * 3600e3)) fail.push(`martial world countdown: ready=${mw.freeReady} at=${mw.freeAtMs} status=${mw.freeStatus}`);
  // Chapters tab: every group read on the first refresh, saved per novel.
  const fs = require("fs"), path = require("path"), dir = path.dirname(process.argv[1]);
  let map = null;
  try { map = JSON.parse(fs.readFileSync(path.join(dir, "chapters", "overgeared.json"), "utf8")); } catch (e) { fail.push("no chapter map for overgeared"); }
  if (map) {
    const all = map.groups.flatMap((g) => g.chapters);
    const st = (n) => (all.find((c) => c.n === String(n)) || {}).s;
    if (map.groups.length !== 3 || all.length !== 30) fail.push(`map has ${map.groups.length} groups / ${all.length} chapters`);
    if (all.map((c) => +c.n).join() !== Array.from({ length: 30 }, (_, i) => i + 1).join()) fail.push("map not in reading order");
    if (st(1) !== "f" || st(20) !== "o" || st(23) !== "o" || st(24) !== "l") fail.push(`statuses wrong: 1=${st(1)} 20=${st(20)} 23=${st(23)} 24=${st(24)}`);
    const seven = all.find((c) => c.n === "7") || {};
    if (!seven.sp || seven.t) fail.push("spoiler title shown");
    if (!map.fullAtMs || map.v !== +process.env.MAP_VERSION) fail.push(`full read not recorded (v=${map.v})`);
    const t = (n) => (all.find((c) => c.n === String(n)) || {}).t;
    if (t(5) !== "Title 5" || t(4) !== "" || t(20) !== "") fail.push(`titles wrong: 5=${t(5)} 4=${t(4)} 20=${t(20)}`);
  }
  if (og.totalChapters !== 30 || og.chaptersOwned !== 4 || og.chaptersFree !== 1 || og.chaptersLocked !== 25) fail.push(`counts: ${og.totalChapters} ${og.chaptersFree}/${og.chaptersOwned}/${og.chaptersLocked}`);
  if (og.nextStatus !== "o" || og.ownedAhead !== 3) fail.push(`overgeared next: ${og.nextStatus} ahead ${og.ownedAhead}`);
  if (!og.coverFile || !fs.existsSync(path.join(dir, "covers", og.coverFile))) fail.push(`cover not saved: ${og.coverFile}`);
  if (im.nextStatus !== "l") fail.push(`immortality next should be locked: ${im.nextStatus}`);
  // Two reader windows share the novels; a healthy run never falls back to one.
  if (d.status.log.some((l) => /one novel at a time/.test(l.msg))) fail.push("fell back to one window");
  console.log("app (refresh):", d.status.lastResult);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (refresh reads novel pages and rewards)");
}); });
' "$DATA/state.json"

# Fifth run: fill the gaps. Chapter maps are already saved. Gap Novel owns
# 2,3,5,6,8 of 10 (1 free): the gaps are 4 and 7, and 2 free chapters are
# ready, so it must unlock 4 then 7 (oldest first) with the "Use Free Chapter"
# button, past decoy buttons and a decoy request that would spend a key, read
# only those two (not the owned 5, 6 between them), and leave 9 alone. Stale List Novel unlocks 3 but its list
# never shows it owned: it must stop there after one unlock, not loop.
# Finished Novel owns everything: flagged complete, nothing read.
kill $APP $MOCK 2>/dev/null; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA/chapters"
NOW=$(date +%s000)
node -e '
const [dir, now] = [process.argv[1], +process.argv[2]];
const fs = require("fs");
const mk = (slug, last, owned) => ({ v: +process.env.MAP_VERSION, fullAtMs: now, updatedAtMs: now, groups: [{ name: `Chapters 1-${last}`, index: 1,
  chapters: Array.from({ length: last }, (_, i) => ({ n: String(i + 1), t: "", s: i === 0 ? "f" : owned.includes(i + 1) ? "o" : "l", p: `/novel/${slug}/ch-${i + 1}` })) }] });
fs.writeFileSync(`${dir}/chapters/gappy.json`, JSON.stringify(mk("gappy", 10, [2, 3, 5, 6, 8])));
fs.writeFileSync(`${dir}/chapters/done-novel.json`, JSON.stringify(mk("done-novel", 10, [2, 3, 4, 5, 6, 7, 8, 9, 10])));
fs.writeFileSync(`${dir}/chapters/stale.json`, JSON.stringify(mk("stale", 6, [2, 4])));
const st = (slug) => ({ slug, enabled: true, chapterMapAtMs: now });
fs.writeFileSync(`${dir}/state.json`, JSON.stringify({
  settings: { intervalValue: 20, intervalUnit: "seconds", dwellSeconds: 1, notifications: false },
  stories: [st("done-novel"), st("gappy"), st("stale")] }));
' "$DATA" "$NOW"
node e2e/mock-site.mjs > /tmp/ww-mock5.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app5.log 2>&1 & APP=$!
for _ in $(seq 600); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
cat /tmp/ww-mock5.log
node -e '
const d = require(process.argv[1]);
const fs = require("fs"), path = require("path"), dir = path.dirname(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  if (s.keys < 9414) fail.push("key balance dropped");
  const free = s.events.filter((e) => e.startsWith("FREE unlock"));
  if (free.filter((e) => e.includes("gappy")).join() !== "FREE unlock gappy 4,FREE unlock gappy 7") fail.push(`gappy unlocks: ${free.join(" | ")}`);
  // Gap filling opens only the gaps: never the owned chapters between them.
  // (Once no gaps are left the novel goes back to the normal reader, which
  // may read on from Continue Reading.)
  const gr = s.events.filter((e) => e.startsWith("read gappy")).map((e) => +e.split(" ")[2]);
  if (gr[0] !== 4 || gr[1] !== 7 || gr.some((n) => n === 5 || n === 6)) fail.push(`gappy chapters read: ${gr.join()}`);
  if (free.filter((e) => e.includes("stale")).join() !== "FREE unlock stale 3") fail.push(`stale unlocks: ${free.filter((e) => e.includes("stale")).join(" | ")}`);
  if (s.readSet.some((x) => x.startsWith("done-novel/"))) fail.push("read a complete novel");
  const map = JSON.parse(fs.readFileSync(path.join(dir, "chapters", "gappy.json"), "utf8"));
  const stOf = (n) => map.groups[0].chapters.find((c) => c.n === String(n)).s;
  if (stOf(4) !== "o" || stOf(7) !== "o" || stOf(9) !== "l") fail.push(`gappy map: 4=${stOf(4)} 7=${stOf(7)} 9=${stOf(9)}`);
  const by = (slug) => d.stories.find((x) => x.slug === slug);
  if (!by("done-novel").complete) fail.push("finished novel not flagged complete");
  if (!by("stale").gapPaused) fail.push("stale novel not stopped");
  if (by("gappy").gapPaused) fail.push(`gappy stopped: ${by("gappy").gapPaused}`);
  if (by("gappy").gaps !== 0) fail.push(`gappy gaps left: ${by("gappy").gaps}`);
  const msgs = d.status.log.map((l) => l.msg);
  if (msgs.filter((m) => /Filled a gap in Gap Novel/.test(m)).length !== 2) fail.push("gap fills not logged");
  if (!/^Checked in .*3 free unlocked/.test(d.status.lastResult || "")) fail.push(`app result: ${d.status.lastResult}`);
  console.log("app (fill gaps):", d.status.lastResult);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (fill the gaps)");
}); });
' "$DATA/state.json"

# Sixth run: the site opens locked chapters by itself while the novel's free
# chapters last (as seen live on 2026-12-14), and its novel page keeps showing
# "2 Free Chapters" afterwards. The app must read 4 and 5, mark them owned in
# the grid (no fake gap), see that both free chapters are used, and wait on 5
# without trying a free unlock on 6 (no armed load, no "didn't unlock").
kill $APP $MOCK 2>/dev/null; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA/chapters"
NOW=$(date +%s000)
node -e '
const [dir, now] = [process.argv[1], +process.argv[2]];
const fs = require("fs");
fs.writeFileSync(`${dir}/chapters/site-free.json`, JSON.stringify({ v: +process.env.MAP_VERSION, fullAtMs: now, updatedAtMs: now, groups: [{ name: "Chapters 1-10", index: 1,
  chapters: Array.from({ length: 10 }, (_, i) => ({ n: String(i + 1), t: "", s: i === 0 ? "f" : [2, 3].includes(i + 1) ? "o" : "l", p: `/novel/site-free/ch-${i + 1}` })) }] }));
fs.writeFileSync(`${dir}/state.json`, JSON.stringify({
  settings: { intervalValue: 20, intervalUnit: "seconds", dwellSeconds: 1, notifications: false, refreshOnStart: false },
  stories: [{ slug: "site-free", enabled: true, chapterMapAtMs: now, parked: true, nextLocked: true, chapterStatus: "owned",
    chapterLabel: "Chapter 3", chapterUrl: "http://127.0.0.1:4599/novel/site-free/ch-3", freeReady: true, freeAvailable: 2 }] }));
' "$DATA" "$NOW"
node e2e/mock-site.mjs > /tmp/ww-mock6.log 2>&1 & MOCK=$!
T0=$(date +%s)
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app6.log 2>&1 & APP=$!
for _ in $(seq 240); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
echo "site-free run took about $(( $(date +%s) - T0 ))s including app start"
cat /tmp/ww-mock6.log
node -e '
const d = require(process.argv[1]);
const fs = require("fs"), path = require("path"), dir = path.dirname(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  // (The mock also logs the waiting chapter 3 when it is reopened; the app
  // does not count it.)
  const rd = s.events.filter((e) => e.startsWith("read site-free")).map((e) => +e.split(" ")[2]).filter((n) => n > 3);
  if (rd.join() !== "4,5") fail.push(`chapters read: ${rd.join()}`);
  if (!/\(read 2\)/.test(d.status.lastResult || "")) fail.push(`app counted: ${d.status.lastResult}`);
  const msgs = d.status.log.map((l) => l.msg);
  if (msgs.some((m) => /using the free chapter timer/.test(m))) fail.push("tried a free unlock after the free chapters were used");
  if (msgs.filter((m) => /opened with the free chapter timer/.test(m)).length !== 2) fail.push("free-timer reads not noted");
  const st = d.stories[0];
  if (st.note) fail.push(`note: ${st.note}`);
  if (!(st.parked && st.nextLocked && /\/ch-5$/.test(st.chapterUrl || ""))) fail.push(`not waiting on ch-5: ${st.chapterUrl}`);
  const left = (st.freeAtMs || 0) - Date.now();
  if (st.freeReady || st.freeAvailable !== 0 || !(left > 22.5 * 3600e3 && left <= 23 * 3600e3)) fail.push(`free timer: ready=${st.freeReady} avail=${st.freeAvailable} left=${left}`);
  const map = JSON.parse(fs.readFileSync(path.join(dir, "chapters", "site-free.json"), "utf8"));
  const stOf = (n) => map.groups[0].chapters.find((c) => c.n === String(n)).s;
  if (stOf(4) !== "o" || stOf(5) !== "o" || stOf(6) !== "l") fail.push(`map: 4=${stOf(4)} 5=${stOf(5)} 6=${stOf(6)}`);
  if (st.gaps) fail.push(`fake gaps: ${st.gaps}`);
  console.log("app (site opens free chapters):", d.status.lastResult);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (site opens free chapters itself)");
}); });
' "$DATA/state.json"

# Seventh run: Refresh after today's missions are all redeemed. A novel with
# a free chapter ready that wasn't read today gets only its timer read (no
# Chapters tab); one read today still gets its chapter list. A stale "Free
# chapter didn't unlock" note clears once the page shows a countdown.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
RESET=$(( $(date +%s) * 1000 + 20 * 3600 * 1000 ))
cat > "$DATA/state.json" <<JSON
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"paused":true},
 "status":{"resetAtMs":$RESET,"missions":[{"target":2,"progress":2,"total":2,"redeemed":true},{"target":5,"progress":5,"total":5,"redeemed":true},{"target":10,"progress":10,"total":10,"redeemed":true}]},
 "stories":[{"slug":"realm-walker","enabled":true,"freeReady":true,"freeAvailable":2,"freePerPeriod":2},
  {"slug":"immortality-simulator","enabled":true,"freeReady":true,"freeAvailable":2,"readToday":2},
  {"slug":"martial-world","enabled":true,"freeReady":false,"note":"Free chapter didn't unlock; will retry later"}]}
JSON
MOCK_DONE=1 node e2e/mock-site.mjs > /tmp/ww-mock7.log 2>&1 & MOCK=$!
WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app7.log 2>&1 & APP=$!
for _ in $(seq 120); do
  sleep 1
  grep -q '"lastResult": "Stories and rewards refreshed' "$DATA/state.json" 2>/dev/null && break
done
node -e '
const d = require(process.argv[1]);
const fs = require("fs"), path = require("path"), dir = path.dirname(process.argv[1]);
const fail = [];
const has = (slug) => fs.existsSync(path.join(dir, "chapters", `${slug}.json`));
if (d.status.lastResult !== "Stories and rewards refreshed") fail.push(`app result: ${d.status.lastResult}`);
if (has("realm-walker")) fail.push("read the chapter list of a free-ready novel not read today");
if (!has("immortality-simulator")) fail.push("skipped the chapter list of a novel read today");
const by = (slug) => d.stories.find((x) => x.slug === slug);
if (!by("realm-walker").freeReady || by("realm-walker").freePerPeriod !== 2) fail.push("realm walker timer not read");
if (by("martial-world").note) fail.push(`stale note kept: ${by("martial-world").note}`);
if (!d.status.log.some((l) => /Missions are done for today: 1 novel/.test(l.msg))) fail.push("no status-only note");
console.log("app (refresh after missions):", d.status.lastResult);
if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
console.log("PASS (refresh after missions are done)");
' "$DATA/state.json"

# Eighth run: the same day as run 7, but a Deep scan. It skips nothing, so
# the free-ready novel not read today gets its chapter list too.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
RESET=$(( $(date +%s) * 1000 + 20 * 3600 * 1000 ))
cat > "$DATA/state.json" <<JSON
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"paused":true},
 "status":{"resetAtMs":$RESET,"missions":[{"target":2,"progress":2,"total":2,"redeemed":true},{"target":5,"progress":5,"total":5,"redeemed":true},{"target":10,"progress":10,"total":10,"redeemed":true}]},
 "stories":[{"slug":"realm-walker","enabled":true,"freeReady":true,"freeAvailable":2,"freePerPeriod":2},
  {"slug":"immortality-simulator","enabled":true,"freeReady":true,"freeAvailable":2,"readToday":2}]}
JSON
MOCK_DONE=1 node e2e/mock-site.mjs > /tmp/ww-mock8.log 2>&1 & MOCK=$!
WW_DEEP_SCAN=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app8.log 2>&1 & APP=$!
for _ in $(seq 180); do
  sleep 1
  grep -q '"lastResult": "Stories and rewards refreshed' "$DATA/state.json" 2>/dev/null && break
done
node -e '
const d = require(process.argv[1]);
const fs = require("fs"), path = require("path"), dir = path.dirname(process.argv[1]);
const fail = [];
const has = (slug) => fs.existsSync(path.join(dir, "chapters", `${slug}.json`));
if (d.status.lastResult !== "Stories and rewards refreshed") fail.push(`app result: ${d.status.lastResult}`);
if (!has("realm-walker")) fail.push("deep scan skipped the chapter list of a free-ready novel");
if (!has("immortality-simulator")) fail.push("deep scan skipped the chapter list of a novel read today");
if (!d.status.log.some((l) => /Deep scan: reading every chapter group/.test(l.msg))) fail.push("no deep scan note");
if (d.status.log.some((l) => /Missions are done for today/.test(l.msg))) fail.push("deep scan used the status-only rule");
console.log("app (deep scan):", d.status.lastResult);
if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
console.log("PASS (deep scan skips nothing)");
' "$DATA/state.json"

# Ninth run: Shuffle on. Same novels as run 1; the order is random, but the
# rules hold: check in, 10 chapters, every mission redeemed, nothing spent. The
# last novel is a favorite, so it's read first. Activity ties the run together.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"fillGaps":false,"shuffle":true},
 "stories":[{"slug":"evil","enabled":true},{"slug":"overgeared","enabled":true},
  {"slug":"realm-walker","enabled":true,"pinnedStart":true,"chapterUrl":"http://127.0.0.1:4599/novel/realm-walker/ch-3","freeReady":true,"freeAvailable":2},
  {"slug":"immortality-simulator","enabled":true,"favorite":true,"freeReady":true,"freeAvailable":2}]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock9.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app9.log 2>&1 & APP=$!
for _ in $(seq "$WAIT"); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
node -e '
const d = require(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  if (s.keys < 9414) fail.push("key balance dropped");
  if (!s.checkins.length) fail.push("no check-in");
  if (s.progress < 10) fail.push(`only ${s.progress} chapters read`);
  if (!(s.redeemed[2] && s.redeemed[5] && s.redeemed[10])) fail.push("missions not all redeemed");
  if (!d.status.lastResult || !d.status.lastResult.startsWith("Checked in")) fail.push(`app result: ${d.status.lastResult}`);
  const note = d.status.log.find((l) => /Shuffle on, favorites first: this run.s order is Immortality Simulator, /.test(l.msg));
  if (!note) fail.push("no shuffle note with the favorite first");
  const firstRead = s.events.find((e) => /^read /.test(e));
  if (!/immortality-simulator/.test(firstRead || "")) fail.push(`first read: ${firstRead}`);
  const end = d.status.log.find((l) => l.end && l.kind === "Run");
  if (!end || !note || note.run !== end.run || !d.status.log.some((l) => /^Read /.test(l.msg) && l.run === end.run)) fail.push("the run is not one group in Activity");
  if (d.settings.shuffle !== true) fail.push("shuffle setting not kept");
  console.log("app (shuffle):", d.status.lastResult, "|", note && note.msg);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (shuffle)");
}); });
' "$DATA/state.json"

# Tenth run: fill the gaps when the site opens the gap itself (Overgeared on
# 2026-12-15). Gaps are 4 and 5, 1 free chapter a period, and the novel page
# keeps saying "ready". Opening 4 uses the free chapter: the app must count
# it as read and as the period's free use, then wait for the countdown on 5,
# never press an unlock on 5, and never stop gap filling.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA/chapters"
NOW=$(date +%s000)
node -e '
const [dir, now] = [process.argv[1], +process.argv[2]];
const fs = require("fs");
fs.writeFileSync(`${dir}/chapters/gap-site.json`, JSON.stringify({ v: +process.env.MAP_VERSION, fullAtMs: now, updatedAtMs: now, groups: [{ name: "Chapters 1-10", index: 1,
  chapters: Array.from({ length: 10 }, (_, i) => ({ n: String(i + 1), t: "", s: i === 0 ? "f" : [2, 3, 6].includes(i + 1) ? "o" : "l", p: `/novel/gap-site/ch-${i + 1}` })) }] }));
fs.writeFileSync(`${dir}/state.json`, JSON.stringify({
  settings: { intervalValue: 20, intervalUnit: "seconds", dwellSeconds: 1, notifications: false, refreshOnStart: false },
  stories: [{ slug: "gap-site", enabled: true, chapterMapAtMs: now, freeReady: true, freeAvailable: 1 }] }));
' "$DATA" "$NOW"
node e2e/mock-site.mjs > /tmp/ww-mock10.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app10.log 2>&1 & APP=$!
for _ in $(seq 240); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
cat /tmp/ww-mock10.log
node -e '
const d = require(process.argv[1]);
const fs = require("fs"), path = require("path"), dir = path.dirname(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  if (s.keys < 9414) fail.push("key balance dropped");
  const st = d.stories[0];
  if (st.gapPaused) fail.push(`gap filling stopped: ${st.gapPaused}`);
  const msgs = d.status.log.map((l) => l.msg);
  if (msgs.some((m) => /using the free chapter timer/.test(m))) fail.push("tried a free unlock after the free chapter was used");
  if (!msgs.some((m) => /Filled a gap in (Gap Site Novel|gap-site): .*opened with the free chapter timer/.test(m))) fail.push("site-opened gap not counted");
  if (!/^Next gap: (Chapter|Ch\.) 5, waiting/.test(st.note || "")) fail.push(`note: ${st.note}`);
  const left = (st.freeAtMs || 0) - Date.now();
  if (st.freeReady || st.freeAvailable !== 0 || !(left > 22.5 * 3600e3 && left <= 23 * 3600e3)) fail.push(`free timer: ready=${st.freeReady} avail=${st.freeAvailable} left=${left}`);
  const map = JSON.parse(fs.readFileSync(path.join(dir, "chapters", "gap-site.json"), "utf8"));
  const stOf = (n) => map.groups[0].chapters.find((c) => c.n === String(n)).s;
  if (stOf(4) !== "o" || stOf(5) !== "l") fail.push(`map: 4=${stOf(4)} 5=${stOf(5)}`);
  console.log("app (site opens a gap):", d.status.lastResult, "|", st.note);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (site opens a gap itself)");
}); });
' "$DATA/state.json"

# Run 11: the light check on the "Check every" timer. No novels, so after the
# first run (check-in) every tick only opens the daily rewards page. Chapters
# read elsewhere (progress set to 5) must be redeemed by that check alone.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":12,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"refreshOnStart":false},"stories":[]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock11.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app11.log 2>&1 & APP=$!
for _ in $(seq 180); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
sleep 2
curl -s "http://127.0.0.1:4599/__progress?n=5" > /dev/null
for _ in $(seq 120); do
  sleep 1
  grep -q 'Rewards check: redeemed' "$DATA/state.json" 2>/dev/null && break
done
sleep 15
cat /tmp/ww-mock11.log
node -e '
const d = require(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  if (!(s.redeemed[2] && s.redeemed[5]) || s.redeemed[10]) fail.push(`redeemed: ${JSON.stringify(s.redeemed)}`);
  if (s.chapterHits || s.novelLoads) fail.push(`opened novel/chapter pages: ${s.chapterHits}/${s.novelLoads}`);
  if (!(s.rewardsHits >= 4)) fail.push(`rewards page only opened ${s.rewardsHits} times`);
  const msgs = d.status.log.map((l) => l.msg);
  if (!msgs.some((m) => /^Rewards check: redeemed 2/.test(m))) fail.push("light check did not redeem");
  if (msgs.filter((m) => /^Rewards check/.test(m)).length > 2) fail.push("light check is noisy in Activity");
  if (d.status.running) fail.push("still marked running");
  console.log("app (light check):", msgs.filter((m) => /Rewards check/.test(m)).join(" | "), "| rewards loads", s.rewardsHits);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (light rewards check)");
}); });
' "$DATA/state.json"

# Run 14 (before the other long ones): Run now set to 5. The run stops at 5
# chapters, redeems the 2 and 5 missions and leaves the 10 one open.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"fillGaps":false,"readUpTo":5},
 "stories":[{"slug":"evil","enabled":true},{"slug":"overgeared","enabled":true},
  {"slug":"realm-walker","enabled":true,"pinnedStart":true,"chapterUrl":"http://127.0.0.1:4599/novel/realm-walker/ch-3","freeReady":true,"freeAvailable":2},
  {"slug":"immortality-simulator","enabled":true,"freeReady":true,"freeAvailable":2}]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock14.log 2>&1 & MOCK=$!
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app14.log 2>&1 & APP=$!
for _ in $(seq "$WAIT"); do
  sleep 1
  grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
done
node -e '
const d = require(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  if (s.progress !== 5) fail.push(`${s.progress} chapters read instead of 5`);
  if (!(s.redeemed[2] && s.redeemed[5]) || s.redeemed[10]) fail.push(`redeemed ${JSON.stringify(s.redeemed)}`);
  if (!/5\/10 chapters/.test(d.status.lastResult || "")) fail.push(`app result: ${d.status.lastResult}`);
  if (d.settings.readUpTo !== 5) fail.push("pick not kept");
  // What the run preview needs, from the chapter grid.
  if (d.stories.some((x) => x.chapterMapAtMs && x.upcoming == null)) fail.push("upcoming chapters not saved");
  console.log("app (read up to 5):", d.status.lastResult);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (stops at the picked number)");
}); });
' "$DATA/state.json"

# Run 13 (before the long run 12): nobody clicks Run now. Missions are open and
# free chapters are ready, but the app may only refresh the novels and check
# the rewards page. It must never open a chapter.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":12,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"fillGaps":false},
 "stories":[{"slug":"overgeared","enabled":true},{"slug":"immortality-simulator","enabled":true}]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock13.log 2>&1 & MOCK=$!
WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app13.log 2>&1 & APP=$!
for _ in $(seq 120); do
  sleep 1
  grep -q '"lastResult": "Stories and rewards refreshed' "$DATA/state.json" 2>/dev/null && break
done
sleep 60 # several "Check every" ticks
cat /tmp/ww-mock13.log
node -e '
const d = require(process.argv[1]);
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.chapterHits || s.events.some((e) => /^(read|FREE|!!!)/.test(e))) fail.push(`opened chapters without a click: ${s.chapterHits} ${s.events.join(" | ")}`);
  if (d.status.lastResult !== "Stories and rewards refreshed") fail.push(`app result: ${d.status.lastResult}`);
  if (!d.stories.some((x) => x.freeReady)) fail.push("no free chapter was ready, so the run proves nothing");
  if (!(s.rewardsHits >= 3)) fail.push(`rewards page only opened ${s.rewardsHits} times`);
  console.log("app (no click):", d.status.lastResult, "| rewards loads", s.rewardsHits, "| chapter loads", s.chapterHits || 0);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (never reads without Run now)");
}); });
' "$DATA/state.json"

# Runs 15 and 16: runs without a window, against the mock API. Every novel a
# run opens must have no free chapter left at the end.
# 15: Myriad has 1 of its 4 free chapters left, so it goes first. Then novels
# that add up to 10 exactly: Big (4) doesn't fit and stays whole, as does
# Realm. Gaps fills its one gap and uses the other free chapter reading on.
# 16: two novels with 4 each and a goal of 5: the run finishes the second one
# and stops at 8.
api_run() { # number, novels, settings, expected unlocks per novel, count, redeemed
  kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
  rm -rf "$DATA" && mkdir -p "$DATA"
  NOVELS="$2" node -e '
    const novels = JSON.parse(process.env.NOVELS).map((n) => ({ slug: n.slug, enabled: true, favorite: !!n.favorite }));
    console.log(JSON.stringify({ settings: { intervalValue: 1, intervalUnit: "hours", dwellSeconds: 1, notifications: false, ...JSON.parse(process.argv[1]) }, stories: novels }));
  ' "$3" > "$DATA/state.json"
  NOVELS="$2" node e2e/mock-api.mjs > "/tmp/ww-mock$1.log" 2>&1 & MOCK=$!
  NO_PROXY=127.0.0.1 no_proxy=127.0.0.1 WW_RUN_NOW=1 WW_API=http://127.0.0.1:4598 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
    ./src-tauri/target/debug/wuxiaworld-checkin > "/tmp/ww-app$1.log" 2>&1 & APP=$!
  for _ in $(seq "$WAIT"); do
    sleep 1
    grep -q '"lastResult": "Checked in' "$DATA/state.json" 2>/dev/null && break
  done
  node -e '
const [file, n, unlocks, count, redeemed] = process.argv.slice(1);
const d = require(file);
require("http").get("http://127.0.0.1:4598/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("a request it must never send");
  if (s.events.some((e) => e.startsWith("key "))) fail.push("a run spent a key");
  const got = s.events.filter((e) => e.startsWith("unlock ")).map((e) => e.slice(7)).join(", ");
  if (got !== unlocks) fail.push(`unlocked ${got} instead of ${unlocks}`);
  if (s.count !== +count) fail.push(`count ${s.count} instead of ${count}`);
  if (Object.keys(s.redeemed).join() !== redeemed) fail.push(`redeemed ${Object.keys(s.redeemed)}`);
  for (const x of s.novels) if (x.left && got.includes(`${x.slug} `)) fail.push(`${x.slug} still has ${x.left} free`);
  if (!/without a window/.test(d.status.lastResult || "")) fail.push(`app result: ${d.status.lastResult}`);
  if (!d.status.log.some((l) => /^Using up the free chapters of /.test(l.msg))) fail.push("no line with the chosen novels");
  console.log("app (api):", d.status.lastResult, "|", d.status.log.filter((l) => /^Using up/.test(l.msg)).map((l) => l.msg).join(" | "));
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log(`PASS (free chapters used up, run ${n})`);
}); });
' "$DATA/state.json" "$1" "$4" "$5" "$6"
}
api_run 15 '[
  {"slug":"star","left":2,"per":2,"states":"ffllllllllll"},{"slug":"lich","left":2,"per":2,"states":"ffoollllllll"},
  {"slug":"myriad","left":1,"per":4,"states":"ffooollllllll"},{"slug":"gaps","left":2,"per":2,"states":"ffolollllll","at":5},
  {"slug":"big","left":4,"per":4,"states":"ffllllllllll"},{"slug":"alchemist","left":2,"per":2,"states":"ffllllllllll"},
  {"slug":"one","left":1,"per":1,"states":"ffllllllllll"},{"slug":"realm","left":2,"per":2,"states":"ffllllllllll"}]' '{}' \
  'myriad 6, star 3, star 4, lich 5, lich 6, gaps 4, gaps 6, alchemist 3, alchemist 4, one 3' 10 2,5,10
api_run 16 '[
  {"slug":"one-big","left":4,"per":4,"states":"ffllllllllll"},{"slug":"two-big","left":4,"per":4,"states":"ffllllllllll"},
  {"slug":"three-big","left":4,"per":4,"states":"ffllllllllll"}]' '{"readUpTo":5}' \
  'one-big 3, one-big 4, one-big 5, one-big 6, two-big 3, two-big 4, two-big 5, two-big 6' 8 2,5

# Run 12: the one check right after the daily reset. "Check every" is an
# hour, so only the reset can wake the app: it must open the rewards page
# once, about 90 s after the reset, raise the red mark, and not check again.
# The mock's reset is the next quarter hour at least 3 minutes away, so this
# run can take up to 20 minutes.
kill $APP $MOCK 2>/dev/null || true; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":1,"intervalUnit":"hours","dwellSeconds":1,"notifications":false,"refreshOnStart":false},"stories":[]}
JSON
Q=900000
RESET_AT=$(( ( ($(date +%s) * 1000 + 180000) / Q + 1) * Q ))
node e2e/mock-site.mjs > /tmp/ww-mock12.log 2>&1 & MOCK=$!
sleep 1
curl -s "http://127.0.0.1:4599/__resetAt?ms=$RESET_AT" > /dev/null
WW_RUN_NOW=1 WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
  ./src-tauri/target/debug/wuxiaworld-checkin > /tmp/ww-app12.log 2>&1 & APP=$!
echo "run 12: reset at $(date -d @$((RESET_AT / 1000)))"
while [ $(( $(date +%s) * 1000 )) -lt $(( RESET_AT + 150000 )) ]; do sleep 5; done
for _ in $(seq 60); do
  sleep 1
  grep -q "\"resetCheckFor\": $RESET_AT" "$DATA/state.json" 2>/dev/null && ! grep -q '"running": true' "$DATA/state.json" && break
done
BEFORE=$(curl -s http://127.0.0.1:4599/__state | node -e 'let b="";process.stdin.on("data",c=>b+=c).on("end",()=>console.log(JSON.parse(b).rewardsHits||0))')
sleep 40
cat /tmp/ww-mock12.log
node -e '
const d = require(process.argv[1]); const reset = +process.argv[2]; const before = +process.argv[3];
require("http").get("http://127.0.0.1:4599/__state", (r) => { let b=""; r.on("data", c => b += c); r.on("end", () => {
  const s = JSON.parse(b); const fail = [];
  if (s.events.some((e) => e.startsWith("!!!"))) fail.push("spent keys or karma");
  const msgs = d.status.log.map((l) => l.msg);
  const n = msgs.filter((m) => /^Daily reset: checking the daily rewards page/.test(m)).length;
  if (n !== 1) fail.push(`post-reset check ran ${n} times`);
  if (d.status.resetCheckFor !== reset) fail.push(`resetCheckFor ${d.status.resetCheckFor} != ${reset}`);
  if (d.status.resetBadge !== reset) fail.push(`red dot: ${d.status.resetBadge}`);
  if (!(d.status.resetAtMs > reset)) fail.push(`next reset not read: ${d.status.resetAtMs}`);
  if (s.chapterHits || s.novelLoads) fail.push(`opened novel/chapter pages: ${s.chapterHits}/${s.novelLoads}`);
  if ((s.rewardsHits || 0) !== before) fail.push(`checked again after the reset check: ${before} -> ${s.rewardsHits}`);
  if (d.status.running) fail.push("still marked running");
  console.log("app (reset check):", msgs.slice(-4).join(" | "), "| rewards loads", s.rewardsHits);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS (one check right after the reset)");
}); });
' "$DATA/state.json" "$RESET_AT" "$BEFORE"
