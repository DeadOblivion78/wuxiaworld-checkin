// Unit check for the run preview beside Run now (ui/plan.js).
// Run: node e2e/run-plan.mjs
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const src = readFileSync(new URL('../ui/plan.js', import.meta.url), 'utf8');
const { planText, runGoal, runPlan } = new Function(`${src}; return { planText, runGoal, runPlan };`)();

const now = 1000;
const read = (n) => [2, 5, 10].map((t) => ({ target: t, total: t, progress: Math.min(n, t), redeemed: n >= t }));
const snap = (stories, { pick = 10, done = 0, se = {}, st = {} } = {}) => ({
  settings: { readUpTo: pick, fillGaps: true, ...se },
  status: { loggedIn: true, resetAtMs: 9000, missions: read(done), ...st },
  stories: stories.map((s, i) => ({ slug: `n${i}`, enabled: true, parked: true, chapterStatus: 'owned', gaps: 0, chaptersLocked: 100, ...s })),
});
const text = (...a) => planText(snap(...a), now, (t) => `@${t}`).text;

const owned = (n) => ({ upcoming: 'o'.repeat(n) + 'l'.repeat(10 - n) });
const free = (n) => ({ freeReady: true, freeAvailable: n, freePerPeriod: n });

const cases = [
  // The pick decides where it stops, counting what's read today. The novel
  // it's in is still used up.
  [[[{ ...owned(0), ...free(10) }]], '10 of 10 possible: 10 free unlocks'],
  [[[{ ...owned(0), ...free(10) }], { pick: 5 }], '5 of 5 possible: 10 free unlocks'],
  [[[{ ...owned(0), ...free(10) }], { done: 5 }], '10 of 10 possible: 5 read, 10 free unlocks'],
  // Open chapters don't count. They are only read on the way to a lock.
  [[[{ ...owned(6), ...free(4) }]], '4 of 10 possible: 4 free unlocks'],
  [[[owned(6)]], '0 of 10 possible'],
  [[[{ ...owned(10), ...free(2) }]], '0 of 10 possible'],
  [[[owned(6)], { pick: 5, done: 5 }], 'Already at 5 today. Pick a higher number to read more.'],
  [[[owned(6)], { done: 10 }], 'All missions done. Nothing to read until the reset.'],
  [[[owned(6)], { st: { missions: [{ target: 10, total: 10, progress: 10, canRedeem: true }] } }], 'All chapters read for today. The rewards are redeemed on the next check.'],
  // Yesterday's missions don't count after the reset.
  [[[{ ...owned(0), ...free(2) }], { done: 10, st: { resetAtMs: 500 } }], '2 of 10 possible: 2 free unlocks'],
  // Owned chapters behind a lock need the unlock first.
  [[[{ upcoming: 'olooo', ...free(1) }]], '1 of 10 possible: 1 free unlock'],
  [[[{ upcoming: 'olooo' }]], '0 of 10 possible'],
  [[[{ upcoming: 'olool', ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  // Caught up: a free unlock with nothing to use it on.
  [[[{ upcoming: '', ...free(2) }]], '0 of 10 possible'],
  // The current chapter counts only when it's locked.
  [[[{ parked: false, chapterStatus: 'unknown', mapStatus: 'l', upcoming: 'l', ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  [[[{ parked: false, chapterStatus: 'unknown', mapStatus: 'o', pinnedStart: true, ...owned(1), ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  [[[{ parked: false, chapterStatus: 'locked', ...owned(0), ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  // Filling gaps: only unlocks count, until the last gap is filled.
  [[[{ gaps: 50, ...owned(8), ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  [[[{ gaps: 50, ...owned(8), ...free(2) }], { se: { fillGaps: false } }], '2 of 10 possible: 2 free unlocks'],
  [[[{ gaps: 50, fillGaps: false, ...owned(8), ...free(1) }]], '1 of 10 possible: 1 free unlock'],
  [[[{ gaps: 1, ...owned(3), ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  [[[{ fillGaps: true, ...owned(3), ...free(1) }]], '1 of 10 possible: 1 free unlock'],
  // Left out: switched off, complete, stopped, Auto Unlock.
  [[[{ enabled: false, ...owned(5) }, { complete: true, ...owned(5) }, { gaps: 3, gapPaused: 'x', ...owned(5), ...free(1) }, { autoUnlockOn: true, ...owned(1), ...free(2) }]], '0 of 10 possible'],
  [[[{ enabled: false }]], 'No novels are switched on.'],
  // Short: when the next one comes, and a countdown that has just ended.
  [[[{ ...owned(0), freeAtMs: 4000 }, { ...owned(0), freeAtMs: 3000 }]], '0 of 10 possible · next free @3000'],
  [[[{ ...owned(0), freeAtMs: 9500 }]], '0 of 10 possible · next free after the reset'],
  [[[{ ...owned(0), freeAtMs: 900, freePerPeriod: 2 }]], '2 of 10 possible: 2 free unlocks'],
  [[[{ upcoming: undefined }]], '0 of 10 possible · 1 novel not read yet, click Refresh'],
  // Shuffle: the novels are only known when everything gets read anyway.
  [[[{ ...owned(0), ...free(6) }, { ...owned(0), ...free(6) }], { se: { shuffle: true } }], '10 of 10 possible: 12 free unlocks'],
  [[[{ ...owned(0), ...free(6) }, { ...owned(0), ...free(6) }, { ...owned(0), ...free(6) }], { se: { shuffle: true } }], '10 of 10 possible: novels picked by Shuffle'],
  [[[{ ...owned(0), ...free(6) }, { ...owned(0), ...free(2) }], { se: { shuffle: true } }], '8 of 10 possible: 8 free unlocks'],
  // Favorites come first and aren't shuffled.
  [[[{ favorite: true, ...owned(0), ...free(6) }, { ...owned(0), ...free(6) }, { ...owned(0), ...free(6) }], { se: { shuffle: true } }], '10 of 10 possible: 6 from favorites, the rest picked by Shuffle'],
  [[[{ favorite: true, ...owned(0), ...free(10) }, { ...owned(0), ...free(6) }, { ...owned(0), ...free(6) }], { se: { shuffle: true } }], '10 of 10 possible: 10 free unlocks'],
  [[[{ favorite: true, ...owned(0), ...free(6) }, { ...owned(0), ...free(6) }], { se: { shuffle: true } }], '10 of 10 possible: 12 free unlocks'],
  // Past the goal when it takes that to use a novel up.
  [[[{ ...owned(0), ...free(4) }, { ...owned(0), ...free(4) }, { ...owned(0), ...free(4) }]], '10 of 10 possible: 12 free unlocks'],
  // A partly used novel goes before the favorites.
  [[[{ favorite: true, ...owned(0), ...free(2) }, { ...owned(0), ...free(1), freePerPeriod: 4 }, ...Array(5).fill({ ...owned(0), ...free(2) })], { se: { shuffle: true } }], '10 of 10 possible: 1 left over from last time, 2 from favorites, the rest picked by Shuffle'],
  // Nothing while running or signed out.
  [[[owned(6)], { st: { running: true } }], ''],
  [[[owned(6)], { st: { loggedIn: false } }], ''],
];
for (const [args, want] of cases) assert.equal(text(...args), want);

// Every novel is used up: the first ones that add up to the goal, or to as
// little over it as possible. Partly used novels go first. The same cases are
// in src-tauri/src/plan.rs.
const picks = (list, pick = 10) =>
  runPlan(snap(list.map(([left, per]) => ({ ...owned(0), ...free(left), freePerPeriod: per })), { pick }), now).novels.map((n) => +n.title.slice(1));
const fits = [
  [[[2, 2], [2, 2], [2, 2], [1, 4], [2, 2], [2, 2], [2, 2]], 10, [3, 0, 1, 2, 4, 5]],
  [[[2, 2], [2, 2], [2, 2], [1, 4], [2, 2], [2, 2], [1, 1]], 10, [3, 0, 1, 2, 4, 6]],
  [[[2, 2], [1, 2], [1, 4]], 2, [1, 2]],
  [[[2, 2], [2, 2], [2, 2], [2, 2], [4, 4], [2, 2]], 10, [0, 1, 2, 3, 5]],
  [[[4, 4], [4, 4], [4, 4], [2, 2]], 10, [0, 1, 3]],
  [[[4, 4], [4, 4], [4, 4]], 10, [0, 1, 2]],
  [[[4, 4], [3, 3]], 2, [1]],
];
for (const [list, pick, want] of fits) assert.deepEqual(picks(list, pick), want);
// Settings saved before the picker, and odd values.
assert.equal(runGoal({ settings: {}, status: {} }), 10);
assert.equal(runGoal({ settings: { readUpTo: 3 }, status: {} }), 5);
assert.equal(runGoal({ settings: { readUpTo: 99 }, status: {} }), 10);
console.log(`PASS (run preview, ${cases.length + fits.length + 3} checks)`);
