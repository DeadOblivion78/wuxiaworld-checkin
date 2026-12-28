// The Mac installer on a real Mac (GitHub's): the .dmg holds a signed Apple
// Silicon app, it starts from Applications, opens its window and saves its
// state. Prints small screenshots as base64 ("SHOT name data").
// It replaces the app's saved state, so don't run it on a Mac that uses the app.
// Run: node e2e/mac-app.mjs path/to/app.dmg [the same app for an Intel Mac, to open there]
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const NAME = 'Wuxiaworld Check-In';
const run = (cmd, ...args) => execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));
const tmp = mkdtempSync(join(tmpdir(), 'ww-mac-'));
const show = (file, name) => {
  try {
    const small = join(tmp, `${name}.jpg`);
    run('sips', '-Z', '1000', '-s', 'format', 'jpeg', '-s', 'formatOptions', '55', file, '--out', small);
    console.log(`SHOT ${name} ${readFileSync(small, 'base64')}`);
  } catch (e) { console.log(`no picture of ${name}: ${e.message}`); }
};

const mount = join(tmp, 'dmg');
run('hdiutil', 'attach', process.argv[2], '-nobrowse', '-mountpoint', mount);
const app = `/Applications/${NAME}.app`;
rmSync(app, { recursive: true, force: true });
run('ditto', join(mount, `${NAME}.app`), app);
run('hdiutil', 'detach', mount);

// Without a whole signature macOS calls a downloaded app damaged, with no way
// to open it anyway.
run('codesign', '--verify', '--deep', '--strict', app);
const exe = join(app, 'Contents/MacOS', readdirSync(join(app, 'Contents/MacOS'))[0]);
assert.equal(run('lipo', '-archs', exe).trim(), 'arm64');
console.log('ok   the .dmg holds a signed Apple Silicon app');
if (process.arch !== 'arm64') {
  rmSync(app, { recursive: true, force: true });
  run('ditto', process.argv[3], app);
}

// Its window process alone.
const shots = mkdtempSync(join(tmp, 'shots-'));
process.env.WW_UI_RELEASE = '1';
console.log(run('node', join(import.meta.dirname, 'ui.mjs'), exe, shots));
for (const f of readdirSync(shots)) show(join(shots, f), f.replace('.png', ''));

// The app as a user opens it. The first start shows the popup.
const data = join(homedir(), 'Library/Application Support/com.deadoblivion78.wuxiaworld-checkin');
rmSync(data, { recursive: true, force: true });
run('open', app);
const running = (what) => { try { return run('pgrep', '-f', what).trim().split('\n').length; } catch { return 0; } };
const window = `${exe} --ui`;
for (let i = 0; i < 60 && !(existsSync(join(data, 'state.json')) && running(window)); i++) await wait(500);
await wait(15000);
run('screencapture', '-x', join(tmp, 'app.png'));
show(join(tmp, 'app.png'), 'first-start');
const state = JSON.parse(readFileSync(join(data, 'state.json')));
console.log('version', state.appVersion, 'log', JSON.stringify(state.status.log.map((l) => l.msg)));
assert.ok(running(window), 'the window is open');
assert.ok(running(exe) >= 2, 'the app runs behind it');
assert.ok(!state.status.log.some((l) => /window (stopped|keeps)|Couldn't open/.test(l.msg)));
assert.ok(existsSync(join(data, 'sync.json')), 'ready to sync');
run('pkill', '-f', exe);
rmSync(app, { recursive: true, force: true });
console.log('PASS (the Mac app installs, opens and runs)');
