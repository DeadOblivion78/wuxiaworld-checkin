import { spawn, execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
const exe = process.argv[2]; const now = Date.now(); const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));
try { execFileSync('defaults', ['write', 'com.apple.universalaccess', 'reduceMotion', '-bool', 'false']); } catch (e) { console.log(e.message); }
const snap = { now, settings: { appMode: 'window', intervalValue: 5, intervalUnit: 'hours', dwellSeconds: 6 },
  stories: Array.from({ length: 12 }, (_, i) => ({ slug: `novel-${i}`, title: `Novel number ${i}`, enabled: true, totalChapters: 100, chaptersFree: 10, chaptersOwned: 20, chaptersLocked: 70, chapterStatus: 'owned', chapterLabel: `Chapter ${i + 10}`, freeAtMs: now + 3.6e6 * (i + 1) })),
  status: { loggedIn: true, keys: 1234, resetAtMs: now + 5e7, missions: [2, 5, 10].map((target) => ({ target, progress: 3, total: target, redeemed: target < 3 })), log: [] } };
const slugs = snap.stories.map((x) => x.slug);
const p = spawn(exe, ['--ui'], { stdio: ['pipe', 'pipe', 'pipe'] }); const t0 = Date.now(); const t = () => ((Date.now() - t0) / 1000).toFixed(2);
p.stderr.on('data', (d) => { for (const l of String(d).split('\n')) if (l) console.log('E', t(), l.slice(0, 160)); }); p.stdout.on('data', (d) => console.log('O', t(), String(d).trim().slice(0, 200))); p.on('exit', (c, s) => console.log('EXIT', c, s));
const send = (m) => p.stdin.write(`${JSON.stringify(m)}\n`); const step = (s, ago = 0) => send({ t: 'step', ago, step: s });
const main = { t: 'main', window: true, toggle: false, focus: true, anchor: null, geom: null };
let n = 0; const shot = () => { const f = `/tmp/d${n}.png`; const a = t(); execFileSync('screencapture', ['-x', f]); execFileSync('sips', ['-Z', '260', '-s', 'format', 'jpeg', f, '--out', `/tmp/d${n}.jpg`], { stdio: 'ignore' }); console.log(`SHOT ${String(n++).padStart(2, '0')}-${a}-${t()} ${readFileSync(`/tmp/d${n - 1}.jpg`, 'base64')}`); };
send({ t: 'init', covers: '/none' }); send({ t: 'state', snap });
console.log('== first', t()); send(main); await wait(2500); shot(); send({ t: 'close-main' }); await wait(300);
for (const round of ['scan', 'scan without steps', 'nothing']) {
  console.log('==', round, t());
  if (round !== 'nothing') step({ do: 'scan', novels: slugs }, 400);
  send(main); await wait(150);
  if (round === 'scan') { for (const slug of slugs) { step({ do: 'start', slug }); step({ do: 'done', slug, ok: true, free: 0 }); await wait(40); } step({ do: 'end', ok: true }); }
  for (let i = 0; i < 6; i++) { shot(); await wait(250); }
  if (round !== 'scan') step({ do: 'end', ok: true });
  send({ t: 'close-main' }); await wait(500);
}
p.stdin.end(); await wait(1500); process.exit(0);
