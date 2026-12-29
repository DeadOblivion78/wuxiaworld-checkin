// The Mac installer on a real Mac (GitHub's): the .dmg holds a signed Apple
// Silicon app, it starts from Applications, opens its window, saves its
// state, and follows Command+W and Command+Q. Prints small screenshots as base64 ("SHOT name data").
// It replaces the app's saved state, so don't run it on a Mac that uses the app.
// Run: node e2e/mac-app.mjs path/to/app.dmg [the same app for an Intel Mac, to open there]
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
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
// GitHub's Macs have "Reduce motion" on, and the app then shows no animation.
if (process.env.CI) run('defaults', 'write', 'com.apple.universalaccess', 'reduceMotion', '-bool', 'false');
const still = run('osascript', '-l', 'JavaScript', '-e', "ObjC.import('AppKit'); $.NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion").trim();
console.log('Reduce motion:', still);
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
run('pkill', '-f', exe);
for (let i = 0; i < 20 && running(exe); i++) await wait(500);

// Command+W closes the window and leaves the app in the menu bar; Command+Q
// ends all of it, the menu bar icon too.
state.settings.appMode = 'window';
writeFileSync(join(data, 'state.json'), JSON.stringify(state));
const windows = () => Number(run('osascript', '-e', `tell application "System Events"
  set n to 0
  repeat with p in (every process whose bundle identifier is "com.deadoblivion78.wuxiaworld-checkin")
    set n to n + (count windows of p)
  end repeat
  return n
end tell`));
const press = (key) => run('osascript', '-e', `tell application "System Events" to keystroke "${key}" using command down`);
const until = async (what, test) => {
  for (let i = 0; i < 40; i++) { if (test()) return; await wait(500); }
  run('screencapture', '-x', join(tmp, 'stuck.png')); show(join(tmp, 'stuck.png'), 'stuck');
  throw new Error(`waited in vain for ${what}: ${windows()} windows, ${running(exe)} processes`);
};
run('open', app);
await until('the window', () => running(window) && windows() === 1);
await wait(8000);
run('screencapture', '-x', join(tmp, 'before.png')); show(join(tmp, 'before.png'), 'before-keys');
press('w');
await until('Command+W to close the window', () => windows() === 0);
await wait(3000);
assert.ok(running(exe) >= 2, 'Command+W leaves the app running');
console.log('ok   Command+W closes the window, and the app stays');
// Then it opens again, from Applications and with its icon in the Dock.
const dock = (what) => run('osascript', '-e', `tell application "System Events" to tell process "Dock" to ${what}`).trim();
const icons = () => dock('get name of every UI element of list 1').split(', ').filter((n) => n === NAME).length;
const front = () => run('osascript', '-e', 'tell application "System Events" to get {bundle identifier, count menu bars} of (first process whose frontmost is true)').trim();
const ours = 'com.deadoblivion78.wuxiaworld-checkin, 1';
run('open', app);
await until('the window to open again', () => windows() === 1);
await wait(3000);
assert.equal(icons(), 1, 'one icon in the Dock');
await until('the app to be in front with its menus', () => front() === ours);
press('w');
await until('Command+W to close it again', () => windows() === 0);
await wait(1000);
dock(`click UI element "${NAME}" of list 1`);
await until('the Dock icon to open the window', () => windows() === 1);
await until('the app to be in front again', () => front() === ours);
await wait(5000);
assert.equal(icons(), 1, 'still one icon in the Dock');
assert.ok(running(exe) >= 2);
run('screencapture', '-x', join(tmp, 'again.png')); show(join(tmp, 'again.png'), 'opened-again');
console.log('ok   opening the app again and its Dock icon bring the window back');
press('q');
await until('Command+Q to quit the app', () => !running(exe));
await wait(5000);
assert.equal(running(exe), 0, 'and it stays that way');
console.log('ok   Command+Q quits the whole app');
rmSync(app, { recursive: true, force: true });
console.log('PASS (the Mac app installs, opens and runs)');
