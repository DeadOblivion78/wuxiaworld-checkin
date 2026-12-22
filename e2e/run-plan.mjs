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
  // The pick decides where it stops, counting what's read today.
  [[[{ ...owned(6), ...free(4) }]], '10 of 10 possible: 6 owned chapters, 4 free unlocks'],
  [[[{ ...owned(6), ...free(4) }], { pick: 5 }], '5 of 5 possible: 5 owned chapters'],
  [[[{ ...owned(6), ...free(4) }], { done: 5 }], '10 of 10 possible: 5 read, 5 owned chapters'],
  [[[owned(6)], { pick: 5, done: 5 }], 'Already at 5 today. Pick a higher number to read more.'],
  [[[owned(6)], { done: 10 }], 'All missions done. Nothing to read until the reset.'],
  [[[owned(6)], { st: { missions: [{ target: 10, total: 10, progress: 10, canRedeem: true }] } }], 'All chapters read for today. The rewards are redeemed on the next check.'],
  // Yesterday's missions don't count after the reset.
  [[[owned(10)], { done: 10, st: { resetAtMs: 500 } }], '10 of 10 possible: 10 owned chapters'],
  // Owned chapters behind a lock need the unlock first.
  [[[{ upcoming: 'olooo', ...free(1) }]], '5 of 10 possible: 4 owned chapters, 1 free unlock'],
  [[[{ upcoming: 'olooo' }]], '1 of 10 possible: 1 owned chapter'],
  // Caught up: a free unlock with nothing to use it on.
  [[[{ upcoming: '', ...free(2) }]], '0 of 10 possible'],
  // The current chapter counts only when it's locked or a picked start.
  [[[{ parked: false, chapterStatus: 'unknown', mapStatus: 'o', ...owned(1) }]], '1 of 10 possible: 1 owned chapter'],
  [[[{ parked: false, chapterStatus: 'unknown', mapStatus: 'o', pinnedStart: true, ...owned(1) }]], '2 of 10 possible: 2 owned chapters'],
  [[[{ parked: false, chapterStatus: 'locked', ...owned(0), ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  // Filling gaps: only unlocks count, until the last gap is filled.
  [[[{ gaps: 50, ...owned(8), ...free(2) }]], '2 of 10 possible: 2 free unlocks'],
  [[[{ gaps: 50, ...owned(8), ...free(2) }], { se: { fillGaps: false } }], '10 of 10 possible: 8 owned chapters, 2 free unlocks'],
  [[[{ gaps: 50, fillGaps: false, ...owned(8) }]], '8 of 10 possible: 8 owned chapters'],
  [[[{ gaps: 1, ...owned(3), ...free(2) }]], '5 of 10 possible: 3 owned chapters, 2 free unlocks'],
  [[[{ fillGaps: true, ...owned(3), ...free(1) }]], '1 of 10 possible: 1 free unlock'],
  // Left out: switched off, complete, stopped, Auto Unlock.
  [[[{ enabled: false, ...owned(5) }, { complete: true, ...owned(5) }, { gaps: 3, gapPaused: 'x', ...owned(5), ...free(1) }, { autoUnlockOn: true, ...owned(1), ...free(2) }]], '1 of 10 possible: 1 owned chapter'],
  [[[{ enabled: false }]], 'No novels are switched on.'],
  // Short: when the next one comes, and a countdown that has just ended.
  [[[{ ...owned(0), freeAtMs: 4000 }, { ...owned(0), freeAtMs: 3000 }]], '0 of 10 possible · next free @3000'],
  [[[{ ...owned(0), freeAtMs: 9500 }]], '0 of 10 possible · next free after the reset'],
  [[[{ ...owned(0), freeAtMs: 900, freePerPeriod: 2 }]], '2 of 10 possible: 2 free unlocks'],
  [[[{ upcoming: undefined }]], '0 of 10 possible · 1 novel not read yet, click Refresh'],
  // Shuffle: the novels are only known when everything gets read anyway.
  [[[owned(6), { ...owned(0), ...free(6) }], { se: { shuffle: true } }], '10 of 10 possible: novels picked by Shuffle'],
  [[[owned(6), { ...owned(0), ...free(2) }], { se: { shuffle: true } }], '8 of 10 possible: 6 owned chapters, 2 free unlocks'],
  // Favorites come first and aren't shuffled.
  [[[{ favorite: true, ...owned(6) }, owned(6), owned(6)], { se: { shuffle: true } }], '10 of 10 possible: 6 from favorites, the rest picked by Shuffle'],
  [[[{ favorite: true, ...owned(10) }, owned(6), owned(6)], { se: { shuffle: true } }], '10 of 10 possible: 10 owned chapters'],
  [[[{ favorite: true, ...owned(6) }, owned(6)], { se: { shuffle: true } }], '10 of 10 possible: 10 owned chapters'],
  // Nothing while running or signed out.
  [[[owned(6)], { st: { running: true } }], ''],
  [[[owned(6)], { st: { loggedIn: false } }], ''],
];
for (const [args, want] of cases) assert.equal(text(...args), want);

// List order: the first novels are used up first, never past the goal.
const p = runPlan(snap([owned(4), owned(9), owned(9)]), now);
assert.deepEqual(p.novels.map((n) => n.owned), [4, 6]);
// Settings saved before the picker, and odd values.
assert.equal(runGoal({ settings: {}, status: {} }), 10);
assert.equal(runGoal({ settings: { readUpTo: 3 }, status: {} }), 5);
assert.equal(runGoal({ settings: { readUpTo: 99 }, status: {} }), 10);
console.log(`PASS (run preview, ${cases.length + 4} checks)`);
