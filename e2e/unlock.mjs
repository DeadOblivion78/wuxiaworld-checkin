#!/usr/bin/env node
// Unlocking chapters with keys: the real app against the mock API, with this
// file standing in for the window process, so it clicks "Unlock" and hears
// what the grid would.
// Run: xvfb-run -a node e2e/unlock.mjs [path to the debug exe]
// (started by the app as `unlock.mjs --ui`, it only passes lines on)
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { createConnection, createServer } from 'node:net';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import assert from 'node:assert/strict';

if (process.argv[2] === '--ui') {
  const to = createConnection(process.env.WW_UI_SOCKET);
  process.stdin.pipe(to);
  to.pipe(process.stdout);
  to.on('close', () => process.exit(0));
} else await main();

async function main() {
  const exe = resolve(process.argv[2] || 'src-tauri/target/debug/wuxiaworld-checkin');
  const home = mkdtempSync(join(tmpdir(), 'ww-unlock-'));
  const data = join(home, 'com.deadoblivion78.wuxiaworld-checkin');
  const file = join(data, 'state.json');
  mkdirSync(data);
  writeFileSync(file, JSON.stringify({
    settings: { appMode: 'window', intervalValue: 1, intervalUnit: 'hours', notifications: false, refreshOnStart: false, manualUpdates: true },
    stories: [{ slug: 'big', title: 'Big', enabled: true }, { slug: 'long', title: 'Long', enabled: true }],
    status: { loggedIn: true, keys: 100 },
  }));

  const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const heard = []; let snap = null; let app; let line; let next = 1; const answers = new Map();
  const server = createServer((s) => {
    line = s;
    createInterface({ input: s }).on('line', (l) => {
      const m = JSON.parse(l);
      if (m.t === 'unlock') heard.push(m.step);
      if (m.t === 'state') snap = m.snap;
      if (m.t === 'res') answers.get(m.id)?.(m);
    });
  }).listen(join(home, 'ui.sock'));
  const env = {
    ...process.env, XDG_DATA_HOME: home, NO_PROXY: '127.0.0.1', no_proxy: '127.0.0.1',
    WW_API: 'http://127.0.0.1:4598', WW_SITE: 'http://127.0.0.1:4599', WW_UI_EXE: resolve(process.argv[1]), WW_UI_SOCKET: join(home, 'ui.sock'),
    NOVELS: JSON.stringify([{ slug: 'big', left: 2, per: 2, states: 'ffoollolllllllll' }, { slug: 'long', left: 0, per: 2, states: `ff${'l'.repeat(120)}` }]),
    UNLOCKS: 'ok,ok,ok,no,lost,ok,ok,ok,ok,greedy',
  };
  const mock = spawn('node', [join(import.meta.dirname, 'mock-api.mjs')], { env, stdio: 'ignore' });
  const until = async (what, test, s = 60) => {
    for (let i = 0; i < s * 20; i++) { const v = test(); if (v) return v; await wait(50); }
    throw new Error(`waited in vain for ${what}: ${JSON.stringify(heard)} ${JSON.stringify(snap?.status)}`);
  };
  const site = async () => (await fetch('http://127.0.0.1:4598/__state')).json();
  const ask = (cmd, args = {}) => new Promise((ok) => { const id = next++; answers.set(id, ok); line.write(`${JSON.stringify({ id, cmd, args })}\n`); });
  const paths = (slug, ns) => ns.map((n) => `/novel/${slug}/${slug}-chapter-${n}`);
  const click = (slug, ps) => ask('unlock_with_keys', { slug, paths: ps });
  // The check-in and the daily refresh may come in between.
  const unlock = async (slug, ns, ps = paths(slug, ns)) => {
    for (let i = 0; ; i++) {
      const r = await click(slug, ps);
      if (i > 60 || !/busy/.test(r.err)) return r;
      await wait(250);
    }
  };
  const end = async () => { const e = await until('the end', () => heard.find((s) => s.do === 'end')); await until('rest', () => snap && !snap.status.running); return e; };
  // What the grid was told, in short.
  const told = () => heard.splice(0).map((s) => (s.path ? `${s.do} ${s.path.split('-').pop()}` : s.do === 'keys' ? `keys ${s.keys}` : s.do)).join(', ');

  try {
    await wait(500);
    app = spawn('dbus-run-session', ['--', exe], { env, stdio: 'ignore', detached: true });
    await until('the window', () => snap && line);

    // Never without having been asked: not at the start either.
    assert.match((await unlock('big', [])).err, /can't be unlocked together/);
    assert.match((await unlock('big', [5, 5])).err, /can't be unlocked together/);
    assert.match((await click('big', paths('long', [3]))).err, /can't be unlocked together/);
    assert.deepEqual((await site()).events, []);

    // Three locked ones and one that's open: that one takes no key.
    assert.equal((await unlock('big', [5, 6, 7, 8])).err, undefined);
    assert.match((await click('big', paths('big', [9]))).err, /busy/);
    assert.deepEqual(await end(), { do: 'end', stopped: false, why: null });
    assert.equal(told(), 'begin, keys 100, try 5, open 5, keys 99, try 6, open 6, keys 98, had 7, try 8, open 8, keys 97, end');
    assert.equal(snap.status.keys, 97);
    assert.match(snap.status.log.at(-1).msg, /^Unlocked 3 chapters of Big with 3 keys, 97 left$/);
    assert.equal(snap.status.log.filter((l) => /^Unlocked Chapter \d+ with 1 key$/.test(l.msg)).length, 3);

    // The site says no: nothing more is tried, and no key is gone.
    await unlock('big', [9, 10]);
    assert.match((await end()).why, /^Chapter 9 didn't open/);
    assert.equal(told(), 'begin, keys 97, try 9, keys 97, end');

    // The answer to 9 gets lost, but it went through: never asked for twice.
    await unlock('big', [9, 10]);
    assert.equal((await end()).why, null);
    assert.equal(told(), 'begin, keys 97, try 9, open 9, keys 96, try 10, open 10, keys 95, end');

    // Stop, while the first one is being unlocked.
    await unlock('big', [11, 12, 13]);
    await until('the first', () => heard.some((s) => s.do === 'try'));
    await ask('stop_unlocking');
    assert.equal((await end()).stopped, true);
    assert.equal(told(), 'begin, keys 95, try 11, open 11, keys 94, end');

    // More chapters than keys, and one the site doesn't list: none is tried.
    await unlock('long', Array.from({ length: 95 }, (_, i) => i + 3));
    assert.match((await end()).why, /^That takes 95 keys and you have 94/);
    told();
    await unlock('big', [], [...paths('big', [12]), '/novel/big/big-chapter-99']);
    assert.match((await end()).why, /list has changed/);
    told();

    // Three keys gone for one chapter: automation halts, and says so.
    await unlock('big', [12, 13]);
    await end(); told();
    await unlock('big', [14, 15]);
    assert.match((await end()).why, /Keys went from 92 to 89/);
    assert.equal(told(), 'begin, keys 92, try 14, open 14, keys 89, end');
    assert.match(await until('the halt', () => snap.status.halted), /Automation is halted/);
    assert.match((await unlock('big', [15])).err, /halted/);

    const s = await site();
    assert.deepEqual(s.events.filter((e) => /big|long|unlock/.test(e)), ['key big 5', 'key big 6', 'key big 8', 'refused big 9', 'key big 9', 'key big 10', 'key big 11', 'key big 12', 'key big 13', 'key big 14']);
    const saved = JSON.parse(readFileSync(join(data, 'state.json')));
    assert.equal(saved.status.keys, 89);
    console.log('PASS (keys are spent only on the chapters asked for, one at a time)');
  } finally {
    if (app) try { process.kill(-app.pid); } catch { /* gone */ }
    mock.kill(); server.close(); line?.destroy();
    await wait(300);
    rmSync(home, { recursive: true, force: true });
  }
}
