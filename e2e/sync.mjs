#!/usr/bin/env node
// Syncing through Dropbox: two copies of the real app, each with its own data
// folder, and a mock Dropbox. This file stands in for their window processes
// (like unlock.mjs) and for the browser that approves the sign-in.
// Run: xvfb-run -a node e2e/sync.mjs [path to the debug exe]
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createInterface } from 'node:readline';
import { createServer as createHttp } from 'node:http';
import { createConnection, createServer } from 'node:net';
import { chmodSync, existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import assert from 'node:assert/strict';

if (process.argv[2] === '--ui') {
  const to = createConnection(process.env.WW_UI_SOCKET);
  process.stdin.pipe(to);
  to.pipe(process.stdout);
  to.on('close', () => process.exit(0));
} else await main();

/** Dropbox, as far as the app uses it: PKCE sign-in, tokens that run out, and one folder. */
function dropbox() {
  const files = new Map(); const log = []; const codes = new Map(); const grants = new Map(); const tokens = new Map();
  let n = 0; const box = { files, log, grants, tokens, deny: false, down: false, scope: true };
  box.server = createHttp(async (req, res) => {
    const url = new URL(req.url, 'http://x'); const body = await new Promise((ok) => { let b = ''; req.on('data', (d) => { b += d; }).on('end', () => ok(b)); });
    const say = (status, v, head = {}) => { res.writeHead(status, head); res.end(typeof v === 'string' ? v : JSON.stringify(v)); };
    log.push(url.pathname);
    if (box.down) return say(503, 'down');
    if (url.pathname === '/oauth2/authorize') {
      const q = Object.fromEntries(url.searchParams);
      assert.equal(q.redirect_uri, 'http://localhost:47653/'); assert.equal(q.code_challenge_method, 'S256');
      assert.equal(q.token_access_type, 'offline'); assert.equal(q.response_type, 'code');
      const back = new URL(q.redirect_uri); back.searchParams.set('state', q.state);
      if (box.deny) back.searchParams.set('error', 'access_denied');
      else { const code = `code+${++n}`; codes.set(code, q.code_challenge); back.searchParams.set('code', code); }
      return say(302, '', { location: back.href });
    }
    if (url.pathname === '/oauth2/token') {
      const f = Object.fromEntries(new URLSearchParams(body));
      assert.equal(f.client_id, 'test-key'); assert.equal(f.client_secret, undefined);
      const access_token = `access-${++n}`;
      if (f.grant_type === 'authorization_code') {
        const want = codes.get(f.code); codes.delete(f.code);
        if (!want || createHash('sha256').update(f.code_verifier).digest('base64url') !== want) return say(400, { error: 'invalid_grant' });
        const refresh_token = `refresh-${n}`; grants.set(refresh_token, true); tokens.set(access_token, refresh_token);
        return say(200, { access_token, refresh_token, expires_in: 14400 });
      }
      if (!grants.has(f.refresh_token)) return say(400, { error: 'invalid_grant' });
      tokens.set(access_token, f.refresh_token);
      return say(200, { access_token, expires_in: 14400 });
    }
    const token = (req.headers.authorization || '').replace('Bearer ', '');
    if (!grants.has(tokens.get(token))) return say(401, { error_summary: 'expired_access_token/' });
    if (!box.scope) return say(401, { error_summary: 'missing_scope/', error: { required_scope: 'files.metadata.read' } });
    const arg = JSON.parse(req.headers['dropbox-api-arg'] || 'null');
    if (url.pathname === '/2/auth/token/revoke') { grants.delete(tokens.get(token)); return say(200, 'null'); }
    if (url.pathname.startsWith('/2/files/list_folder')) {
      // One file per page, to have pages.
      const at = url.pathname.endsWith('/continue') ? JSON.parse(body).cursor : (assert.equal(JSON.parse(body).path, ''), 0);
      const all = [...files]; const page = all.slice(at, at + 1).map(([name, f]) => ({ '.tag': 'file', name, rev: f.rev }));
      return say(200, { entries: page, cursor: at + 1, has_more: at + 1 < all.length });
    }
    if (url.pathname === '/2/files/download') { const f = files.get(arg.path.slice(1)); return f ? say(200, f.text) : say(409, { error_summary: 'path/not_found/' }); }
    if (url.pathname === '/2/files/upload') { assert.equal(arg.mode, 'overwrite'); files.set(arg.path.slice(1), { text: body, rev: `r${++n}` }); return say(200, {}); }
    say(404, 'no such thing');
  });
  return box;
}

async function main() {
  const exe = resolve(process.argv[2] || 'src-tauri/target/debug/wuxiaworld-checkin');
  const root = mkdtempSync(join(tmpdir(), 'ww-sync-'));
  const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const until = async (what, test, s = 40) => {
    for (let i = 0; i < s * 20; i++) { const v = await test(); if (v) return v; await wait(50); }
    throw new Error(`waited in vain for ${what}: ${JSON.stringify(pcs.map((p) => [p.snap?.sync, p.snap?.settings, p.novels(), p.snap?.status?.log?.map((l) => l.msg)]), null, 1)}`);
  };
  const box = dropbox(); await new Promise((ok) => box.server.listen(0, '127.0.0.1', ok));
  const at = `http://127.0.0.1:${box.server.address().port}`;
  // The browser: goes where it's sent, like the user clicking Allow.
  const bin = join(root, 'bin'); mkdirSync(bin);
  writeFileSync(join(bin, 'xdg-open'), `#!${process.execPath}\nfetch(process.argv[2]).then((r) => r.text()).then((t) => require('fs').appendFileSync(${JSON.stringify(join(root, 'pages'))}, t));\n`);
  chmodSync(join(bin, 'xdg-open'), 0o755);

  const mockEnv = { ...process.env, NO_PROXY: '*', no_proxy: '*', WW_API: 'http://127.0.0.1:4598', WW_SITE: 'http://127.0.0.1:4599', NOVELS: JSON.stringify(['a', 'b', 'c', 'd'].map((slug) => ({ slug, left: 1, per: 1, states: 'ffoolll' }))) };
  const mock = spawn('node', [join(import.meta.dirname, 'mock-api.mjs')], { env: mockEnv, stdio: 'ignore' });

  class Pc {
    constructor(name, state) {
      this.home = join(root, name); this.data = join(this.home, 'com.deadoblivion78.wuxiaworld-checkin');
      mkdirSync(this.data, { recursive: true }); this.file = join(this.data, 'state.json');
      if (state) writeFileSync(this.file, JSON.stringify(state));
      this.answers = new Map(); this.next = 1;
      this.server = createServer((s) => {
        this.line = s; s.on('error', () => {});
        createInterface({ input: s }).on('line', (l) => { const m = JSON.parse(l); if (m.t === 'state') this.snap = m.snap; if (m.t === 'res') this.answers.get(m.id)?.(m); });
      }).listen(join(this.home, 'ui.sock'));
    }
    async start(more = {}) {
      this.snap = null; this.line = null;
      const env = { ...mockEnv, PATH: `${bin}:${process.env.PATH}`, XDG_DATA_HOME: this.home, WW_DROPBOX: at, WW_UI_EXE: resolve(process.argv[1]), WW_UI_SOCKET: join(this.home, 'ui.sock'), ...more };
      this.app = spawn('dbus-run-session', ['--', exe], { env, stdio: 'ignore', detached: true });
      await until('the window', () => this.snap && this.line);
    }
    async stop() { const gone = new Promise((ok) => this.app.on('exit', ok)); process.kill(-this.app.pid); await gone; this.app = null; }
    ask(cmd, args = {}) { return new Promise((ok) => { const id = this.next++; this.answers.set(id, ok); this.line.write(`${JSON.stringify({ id, cmd, args })}\n`); }); }
    async ok(cmd, args) { const r = await this.ask(cmd, args); assert.equal(r.err, undefined, `${cmd}: ${r.err}`); return r.ok; }
    set(over) { return this.ok('save_settings', { settings: { ...this.snap.settings, ...over } }); }
    // While the app is busy with its own check-in or refresh, nothing comes in.
    async sync() { for (let i = 0; ; i++) { const r = await this.ask('sync_now'); if (!/^Sent/.test(r.ok) || i > 20) return r; await wait(250); } }
    novels() { return (this.snap?.stories || []).map((s) => s.slug); }
    story(slug) { return this.snap.stories.find((s) => s.slug === slug); }
  }
  // Signed out of Wuxiaworld: nothing here needs the site.
  const settings = { appMode: 'window', intervalValue: 1, intervalUnit: 'hours', notifications: false, refreshOnStart: false, manualUpdates: true, resetCheck: false };
  const pcs = [];
  const one = new Pc('one', { settings: { ...settings, readUpTo: 5 }, status: { loggedIn: false }, stories: [{ slug: 'a', title: 'Novel A', enabled: true, favorite: true }, { slug: 'b', title: 'Novel B', enabled: true }] });
  const two = new Pc('two', { settings: { ...settings, startMinimized: false }, status: { loggedIn: false }, stories: [{ slug: 'c', title: 'Novel C', enabled: true }] });
  pcs.push(one, two);

  try {
    await one.start(); await two.start();
    // The first state may be sent before syncing has started.
    await until('syncing to be offered', () => one.snap.sync.available);
    await wait(1500);
    assert.deepEqual(box.log, [], 'nothing goes to Dropbox before the user connects it');

    // Cancel in the browser, then approve.
    box.deny = true;
    assert.match((await one.ask('sync_connect')).err, /you chose Cancel/);
    box.deny = false;
    assert.equal(await one.ok('sync_connect'), 'Dropbox connected');
    await until('the first file', () => box.files.size === 1);
    await until('synced', () => one.snap.sync.lastMs);
    assert.match(readFileSync(join(root, 'pages'), 'utf8'), /You can close this tab/);

    // The second computer: both lists together, the first one's settings.
    await two.ok('sync_connect');
    await until('both lists', () => two.novels().join() === 'a,b,c');
    assert.equal(two.snap.settings.readUpTo, 5);
    assert.equal(two.story('a').title, 'Novel A'); assert.equal(two.story('a').favorite, true);
    assert.deepEqual(two.snap.sync.others, ['Linux computer']);
    await until('the second file', () => box.files.size === 2);
    assert.equal((await one.sync()).err, undefined);
    await until('both lists on the first', () => one.novels().join() === 'a,b,c');
    assert.ok(one.snap.status.log.some((l) => /^Synced from your Linux computer: 1 novel added$/.test(l.msg)));

    // A change goes up by itself; the other takes it.
    await one.set({ shuffle: true, startMinimized: true }); await one.ok('remove_story', { slug: 'b' });
    const mine = () => [...box.files.values()].some((f) => { const e = JSON.parse(f.text).entries; return e['s/shuffle'].v && e['n/b/in'].v === false; });
    await until('the change in Dropbox', mine);
    await two.sync();
    await until('the change', () => two.snap.settings.shuffle && two.novels().join() === 'a,c');
    assert.equal(two.snap.settings.startMinimized, false, 'belongs to one computer');

    // Quiet once both agree.
    await two.sync(); await one.sync(); await two.sync(); await wait(3000); box.log.length = 0;
    await wait(3000);
    assert.deepEqual(box.log, [], 'nothing goes back and forth by itself');
    // Still, every click on Sync now sends and fetches, and takes long enough to be seen.
    for (const p of [one, one, two]) {
      box.log.length = 0; const t = Date.now(); const last = p.snap.sync.lastMs;
      assert.deepEqual([(await p.sync()).err, p.snap.sync.problem], [undefined, null]);
      assert.deepEqual(box.log.filter((x) => /load$/.test(x)), ['/2/files/download', '/2/files/upload']);
      assert.ok(Date.now() - t >= 700); assert.ok(p.snap.sync.lastMs > last);
    }

    // Also during a run: its changes go up at once, and the others' come in after.
    await two.set({ dwellSeconds: 9 }); await two.sync();
    assert.equal(await one.ok('debug_hold', { ms: 7000 }), null);
    await one.set({ keyGoal: 77 });
    const t = Date.now(); assert.match((await one.ask('sync_now')).ok, /^Sent to Dropbox/); assert.ok(Date.now() - t < 5000);
    assert.ok([...box.files.values()].some((f) => JSON.parse(f.text).entries['s/keyGoal'].v === 77));
    assert.notEqual(one.snap.settings.dwellSeconds, 9);
    await until('the rest after it', () => one.snap.settings.dwellSeconds === 9, 15);
    await two.sync(); await until('the goal', () => two.snap.settings.keyGoal === 77);

    // Dropbox out of reach: changes wait, and an older one doesn't undo a newer one.
    box.down = true;
    await two.set({ readUpTo: 2, shuffle: false });
    await wait(2500);
    assert.match((await two.sync()).err, /Dropbox answered with an error \(503\)/);
    await until('the problem', () => two.snap.sync.problem);
    await one.set({ readUpTo: 10 }); await wait(2600);
    box.down = false;
    assert.equal((await one.sync()).err, undefined);
    assert.equal((await two.sync()).err, undefined);
    await until('the newer one', () => two.snap.settings.readUpTo === 10);
    assert.equal(two.snap.sync.problem, null); assert.equal(two.snap.settings.shuffle, false);
    await one.sync(); await until('the older change', () => one.snap.settings.shuffle === false);

    // Files that aren't whole, or aren't the app's, are left alone.
    box.files.set('device-00000000000000000000000000000000.json', { text: '{"format":1,"entr', rev: 'x1' });
    box.files.set('device-1 (conflicted copy).json', { text: '{"format":1,"entries":{"n/a/in":{"v":false,"t":9999999999999}}}', rev: 'x2' });
    assert.equal((await one.sync()).err, undefined); assert.equal(one.novels().join(), 'a,c');
    box.files.delete('device-00000000000000000000000000000000.json');

    // An access key that ran out is renewed; a restart keeps it connected, and
    // what changed on the other meanwhile comes in.
    box.tokens.clear(); assert.equal((await one.sync()).err, undefined);
    const grant = [...box.grants.keys()][1];
    await two.stop();
    await one.ok('move_story', { slug: 'c', up: false }); await one.ok('set_story_favorite', { slug: 'a', on: false }); await one.ok('move_story', { slug: 'c', up: true });
    await wait(2600); await one.sync();
    await two.start({ WW_DROPBOX_TOKEN: grant });
    await until('the new order', () => two.novels().join() === 'c,a');

    // Lost data: the list comes back, and nothing is removed elsewhere.
    await two.stop(); rmSync(two.file); await two.start({ WW_DROPBOX_TOKEN: grant });
    await until('the list back', () => two.novels().join() === 'c,a');
    await two.sync(); await one.sync(); assert.equal(one.novels().join(), 'c,a');

    // A permission missing in the console is named.
    box.scope = false; assert.match((await one.sync()).err, /missing a permission/); box.scope = true;

    // Access taken away on dropbox.com: says so, and stops asking.
    box.grants.delete(grant); assert.match((await two.sync()).err, /isn't connected anymore/);
    await until('off', () => !two.snap.sync.connected && two.snap.sync.problem);

    // Disconnect: gives the access back, keeps everything here.
    const last = box.grants.size; await one.ok('sync_disconnect');
    assert.equal(box.grants.size, last - 1); assert.equal(one.novels().join(), 'c,a');
    await until('off', () => !one.snap.sync.connected); box.log.length = 0;
    await one.set({ shuffle: true }); await wait(3000); assert.deepEqual(box.log, []);

    // No run was started by any of it, and no sign-in is in the files.
    for (const p of pcs) assert.ok(!p.snap.status.log.some((l) => l.kind === 'Run'));
    for (const f of box.files.values()) assert.ok(!/refresh-|access-|loggedIn|userName|password/.test(f.text));
    assert.ok(existsSync(join(one.data, 'sync.json')) && !/refresh-|access-/.test(readFileSync(join(one.data, 'sync.json'), 'utf8')));
    console.log('PASS (two computers stay the same through Dropbox, and nothing is lost)');
  } finally {
    for (const p of pcs) { if (p.app) try { process.kill(-p.app.pid); } catch { /* gone */ } p.server.close(); p.line?.destroy(); }
    mock.kill(); box.server.close(); box.server.closeAllConnections();
    await wait(300);
    rmSync(root, { recursive: true, force: true });
  }
}
