// The window process on its own (needs a display): what the app sends it down
// stdin, and what it answers. Opens and closes the window, the popup and the
// right-click menu, then checks that it ends by itself when nothing is open,
// and with the app.
// Run: xvfb-run -a node e2e/ui.mjs [path to the debug exe] [folder for screenshots]
import { spawn, execFileSync } from 'node:child_process';
import { createInterface } from 'node:readline';
import assert from 'node:assert/strict';

const exe = process.argv[2] || 'src-tauri/target/debug/wuxiaworld-checkin';
const shots = process.argv[3];
const now = Date.now();
const snap = (over = {}) => ({
  now,
  settings: { appMode: 'window', intervalValue: 5, intervalUnit: 'hours', dwellSeconds: 6 },
  stories: Array.from({ length: 12 }, (_, i) => ({
    slug: `novel-${i}`, title: `Novel number ${i}`, enabled: true, totalChapters: 100, chaptersFree: 10,
    chaptersOwned: 20, chaptersLocked: 70, chapterStatus: 'owned', chapterLabel: `Chapter ${i + 10}`, chapterUrl: `https://www.wuxiaworld.com/novel/novel-${i}/ch-${i + 10}`, freeAtMs: now + 3.6e6 * (i + 1),
  })),
  status: { loggedIn: true, keys: 1234, resetAtMs: now + 5e7, missions: [2, 5, 10].map((target) => ({ target, progress: 3, total: target, redeemed: target < 3 })), log: [{ atMs: now, level: 'info', msg: 'Checked in' }] },
  ...over,
});

function start(env = {}) {
  const p = spawn(exe, ['--ui'], { env: { ...process.env, ...env }, stdio: ['pipe', 'pipe', 'pipe'] });
  const heard = []; let err = ''; let wake = () => {};
  p.stderr.on('data', (d) => { err += d; });
  createInterface({ input: p.stdout }).on('line', (l) => { heard.push(JSON.parse(l)); wake(); });
  const ended = new Promise((ok) => p.on('exit', (code, sig) => ok(code ?? sig)));
  const send = (m) => p.stdin.write(`${JSON.stringify(m)}\n`);
  // The next `event` for that window not waited for yet.
  const until = async (event, win) => {
    const t = Date.now() + 15000;
    for (;;) {
      const i = heard.findIndex((h) => h.event === event && (!win || h.args.win === win));
      if (i >= 0) return heard.splice(i, 1)[0];
      if (Date.now() > t) throw new Error(`no "${event}" from the ${win} (heard ${JSON.stringify(heard)}) ${err}`);
      await new Promise((ok) => { wake = ok; setTimeout(ok, 200); });
    }
  };
  send({ t: 'init', covers: '/nonexistent' });
  send({ t: 'state', snap: snap() });
  return { p, send, until, ended, heard, err: () => err };
}
const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));
const main = (window, over = {}) => ({ t: 'main', window, toggle: false, focus: true, anchor: { x: 1200, y: 960, w: 24, h: 24 }, geom: null, ...over });
const menu = { t: 'menu', anchor: { x: 1200, y: 960, w: 24, h: 24 } };
const shot = async (name) => {
  if (!shots) return;
  // GitHub's Macs are slow to open the first windows.
  await wait(process.platform === 'darwin' ? 3500 : 1500);
  if (process.platform === 'darwin') execFileSync('screencapture', ['-x', `${shots}/${name}.png`]);
  else execFileSync('import', ['-window', 'root', `${shots}/${name}.png`]);
};

const ui = start({ WW_UI_IDLE_MS: '1500' });
for (let i = 0; i < 3; i++) {
  ui.send(main(true)); await ui.until('shown', 'main');
  if (!i) await shot('window');
  ui.send({ t: 'state', snap: snap() });
  ui.send({ t: 'close-main' }); await ui.until('closed', 'main');
}
// The animation of a scan and a run, in a window opened halfway and closed
// before the end. Steps out of order or unknown are no trouble.
const slugs = snap().stories.map((x) => x.slug);
const step = (step, ago = 0) => ui.send({ t: 'step', ago, step });
step({ do: 'read' }); step({ do: 'dance' });
step({ do: 'scan', novels: slugs }, 400); step({ do: 'done', slug: slugs[0], ok: true, free: 2 }, 100);
ui.send(main(true)); await ui.until('shown', 'main');
for (const slug of slugs.slice(1)) { step({ do: 'start', slug }); step({ do: 'done', slug, ok: slug !== slugs[3], free: 0 }); await wait(40); }
step({ do: 'end', ok: true });
await shot('scan');
step({ do: 'run', goal: 10, read: 1, paid: [], novels: slugs, keys: 1234, today: null, week: [] }); step({ do: 'asked', slug: slugs[1], free: 1 });
step({ do: 'plan', cards: [slugs[1]] }); step({ do: 'unlock', slug: slugs[1] }); step({ do: 'opened', ok: true, ms: 1000 });
await wait(1200);
step({ do: 'read' }); step({ do: 'paid', goal: 2, keys: 2 });
await shot('run');
ui.send({ t: 'close-main' }); await ui.until('closed', 'main');
step({ do: 'end', ok: true });
// Unlocking with keys while no grid is open, in any order.
const unlock = (step) => ui.send({ t: 'unlock', ago: 0, step });
unlock({ do: 'open', path: '/novel/novel-0/ch-1', keys: 3 }); unlock({ do: 'dance' });
unlock({ do: 'begin', slug: slugs[0], paths: ['/novel/novel-0/ch-1'] }); unlock({ do: 'keys', keys: 4 });
unlock({ do: 'try', path: '/novel/novel-0/ch-1' }); unlock({ do: 'end', stopped: false, why: 'no' });
// Closed before it was even drawn, and a change of app style while open.
ui.send(main(true)); ui.send({ t: 'close-main' }); await ui.until('closed', 'main');
ui.heard.length = 0;
ui.send(main(true)); await ui.until('shown', 'main');
ui.send(main(false)); await ui.until('closed', 'main'); await ui.until('shown', 'main');
await shot('popup');
ui.send(main(false, { toggle: true })); await ui.until('closed', 'main');
for (let i = 0; i < 2; i++) {
  ui.send(menu); await ui.until('shown', 'menu');
  if (!i) await shot('menu');
  ui.send(menu); await ui.until('closed', 'menu');
}
// A state it can't read is reported, not fatal.
ui.send({ t: 'state', snap: 5 }); await ui.until('problem');
// A release build waits five minutes for that.
if (process.env.WW_UI_RELEASE) ui.p.stdin.end();
assert.equal(await Promise.race([ui.ended, wait(8000).then(() => 'still running')]), 0, 'ends by itself once idle');
assert.doesNotMatch(ui.err(), /panicked/);

// It goes when the app does.
const two = start();
two.send(main(true)); await two.until('shown', 'main');
two.p.stdin.end();
assert.equal(await Promise.race([two.ended, wait(5000).then(() => 'still running')]), 0, 'ends with the app');
assert.doesNotMatch(two.err(), /panicked/);
console.log('PASS (the window process opens, closes and ends)');
