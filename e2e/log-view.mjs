// Unit check for Activity's one line per run (ui/log.js).
// Run: node e2e/log-view.mjs
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const src = readFileSync(new URL('../ui/log.js', import.meta.url), 'utf8');
const { logItems, shortResult } = new Function(`${src}; return { logItems, shortResult };`)();

const line = (at, msg, x) => ({ at, level: 'info', msg, ...x });
const run = (id, kind = 'Run') => ({ run: id, kind });
const FULL = 'Checked in · 10/10 chapters (read 10) · 4 free unlocked · redeemed 3 · +9 keys · without a window';
const log = [
  line(1, 'Old line, saved before runs were grouped'),
  line(10, 'Shuffle on: this run…', run(10)),
  line(11, 'Read A · Chapter 1', run(10)),
  line(12, 'A: something odd', { ...run(10), level: 'warn' }),
  line(13, 'Downloading update v9'),
  line(14, FULL, { ...run(10), end: true }),
  line(20, 'Stories and rewards refreshed · without a window', { ...run(19, 'Refresh'), end: true }),
  line(30, 'Read B · Chapter 7', run(30)),
];
const show = (l, running) => logItems(l, { running }).map((i) => `${i.kind || '-'}|${i.text}|${i.lines.length}|${i.alerts.length}`);
assert.deepEqual(show(log, true), [
  'Run|Read B · Chapter 7|1|0',
  'Refresh|all novels and rewards|0|0',
  'Run|10/10 chapters · 4 free unlocks · +9 keys|4|1',
  '-|Downloading update v9|0|0',
  '-|Old line, saved before runs were grouped|0|0',
]);
assert.equal(logItems(log, { running: true })[2].at, 14);
assert.equal(logItems(log, { running: true })[2].title, FULL);
// Closed mid-run: not shown as running after a restart.
assert.equal(logItems(log, { running: false })[0].text, 'stopped before it finished');
// Only the newest run can be the running one.
assert.deepEqual(logItems([line(1, 'x', run(1)), line(2, 'y', run(2))], { running: true }).map((i) => i.running), [true, false]);
// Problems: the last three stay visible, and a failed run is marked.
const bad = [1, 2, 3, 4, 5].map((n) => line(n, `w${n}`, { ...run(1), level: 'warn' }));
const b = logItems([...bad, line(6, 'Key balance dropped', { ...run(1), level: 'error', end: true })], {})[0];
assert.deepEqual([b.alerts.map((e) => e.msg), b.more, b.level, b.text], [['w3', 'w4', 'w5'], 2, 'error', 'Key balance dropped']);
assert.deepEqual(logItems([], {}), []);
assert.equal(shortResult('Run', 'Checked in · 1/10 chapters (read 1) · 1 free unlocked'), '1/10 chapters · 1 free unlock');
assert.equal(shortResult('Run', 'Check-in not confirmed yet · 5/10 chapters'), 'Check-in not confirmed yet · 5/10 chapters');
assert.equal(shortResult('Rewards check', 'Rewards check: Checked in · redeemed 1 · 2/10 chapters'), 'Checked in · redeemed 1 · 2/10 chapters');
assert.equal(shortResult('Deep scan', '1 novel and rewards refreshed · without a window'), '1 novel and rewards');
console.log('PASS (Activity lines)');
