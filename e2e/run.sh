#!/usr/bin/env bash
# End-to-end test on Linux against the mock site (needs xvfb + webkit2gtk).
# Builds a debug binary that may talk to http://127.0.0.1:4599, seeds three
# stories, lets the app run, then checks that it checked in, read 10 chapters,
# redeemed all three missions, forwarded waiting free chapters, and never spent
# a key or karma.
set -euo pipefail
cd "$(dirname "$0")/.."
APP_ID=com.deadoblivion78.wuxiaworld-checkin
DATA="${XDG_DATA_HOME:-$HOME/.local/share}/$APP_ID"
WAIT="${WAIT:-300}"

(cd src-tauri && TAURI_CONFIG="$(cat ../e2e/tauri.e2e.json)" cargo build --quiet)
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"freeSweepAt":4},
 "stories":[{"slug":"evil","enabled":true},{"slug":"overgeared","enabled":true},
  {"slug":"realm-walker","enabled":true,"pinnedStart":true,"chapterUrl":"http://127.0.0.1:4599/novel/realm-walker/ch-3","freeReady":true,"freeAvailable":2},
  {"slug":"immortality-simulator","enabled":true,"freeReady":true,"freeAvailable":2}]}
JSON
node e2e/mock-site.mjs > /tmp/ww-mock.log 2>&1 & MOCK=$!
WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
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
  if (s.readSet.includes("realm-walker/1") || !s.readSet.includes("realm-walker/3")) fail.push("pinned start chapter ignored");
  // 4 free chapters were waiting (sweep threshold 4), but once the missions
  // are redeemed extra chapters earn nothing: the last story is left alone.
  const im = "immortality-simulator";
  if (s.events.some((e) => e.includes(im))) fail.push("used free chapters after the missions were done");
  if (!/free unlocked/.test(d.status.lastResult || "")) fail.push("result does not mention free unlocks");
  const evil = d.stories.find((x) => x.slug === "evil");
  if (!evil.autoUnlockOn) fail.push("auto-unlock novel not flagged");
  console.log("app:", d.status.lastResult, "| keys", s.keys);
  if (fail.length) { console.error("FAIL:", fail.join("; ")); process.exit(1); }
  console.log("PASS");
}); });
' "$DATA/state.json"

# Second run: missions already redeemed today. Nothing may be read or unlocked.
kill $APP $MOCK 2>/dev/null; pkill -f target/debug/wuxiaworld-checkin || true; sleep 1
rm -rf "$DATA" && mkdir -p "$DATA"
cat > "$DATA/state.json" <<'JSON'
{"settings":{"intervalValue":20,"intervalUnit":"seconds","dwellSeconds":1,"notifications":false,"freeSweepAt":2},
 "stories":[{"slug":"overgeared","enabled":true,"freeReady":true,"freeAvailable":1},
  {"slug":"immortality-simulator","enabled":true,"freeReady":true,"freeAvailable":2}]}
JSON
MOCK_DONE=1 node e2e/mock-site.mjs > /tmp/ww-mock2.log 2>&1 & MOCK=$!
WW_SITE=http://127.0.0.1:4599 dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" \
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
