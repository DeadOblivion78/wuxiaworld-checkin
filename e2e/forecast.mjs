// Unit check for the finish estimate and the key goal (ui/forecast.js).
// Run: node e2e/forecast.mjs
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const src = readFileSync(new URL('../ui/forecast.js', import.meta.url), 'utf8');
const { novelDays, listForecast, about, keysPerDay, goalForecast } = new Function(`${src}; return { novelDays, listForecast, about, keysPerDay, goalForecast };`)();

const novel = (chaptersLocked, x) => ({ enabled: true, chaptersLocked, freePerPeriod: 2, freePeriodHours: 23, gaps: 0, ...x });
const days = (s, se = {}, n = 10) => novelDays(s, se, n);

// My Journey: 593 locked at 2 a day.
assert.equal(days(novel(593)), 297);
assert.equal(about(297), '10 months');
assert.equal(days(novel(100, { freePerPeriod: 4 })), 25);
assert.equal(days(novel(100, { freePerPeriod: 4 }), {}, 2), 50); // set to read 2 a day
assert.equal(days(novel(10, { freePeriodHours: 47 })), 10); // every second day
assert.equal(days(novel(0)), 0);
assert.equal(days(novel(5, { complete: true })), 0);
// Gaps count only while they're being filled.
assert.equal(days(novel(100, { gaps: 60 })), 50);
assert.equal(days(novel(100, { gaps: 60, fillGaps: false })), 20);
assert.equal(days(novel(100, { gaps: 60 }), { fillGaps: false }), 20);
// Unknown: no list yet, no timer, Auto Unlock.
for (const x of [{ chaptersLocked: undefined }, { freePerPeriod: undefined }, { freeInfo: 'No free timer' }, { autoUnlockOn: true }]) assert.equal(days(novel(9, x)), null);

// The list shares the 10 reads a day, unless one novel is slower than that.
const many = Array.from({ length: 10 }, () => novel(100));
assert.deepEqual(listForecast(many, {}, 10), { left: 1000, counted: 10, skipped: 0, days: 100 });
assert.equal(listForecast([novel(100), novel(4)], {}, 10).days, 50);
assert.deepEqual(listForecast([novel(100), novel(500, { enabled: false }), novel(9, { autoUnlockOn: true })], {}, 10), { left: 100, counted: 1, skipped: 1, days: 50 });
assert.equal(listForecast([], {}, 10).counted, 0);

assert.deepEqual([1, 13, 14, 59, 61, 700, 740, 1200].map(about), ['1 day', '13 days', '2 weeks', '8 weeks', '2 months', '23 months', '2 years', '3.3 years']);

// Keys per day: full days only, the last 30.
const D = 864e5, now = 1000 * D + 5000;
const kd = (...v) => ({ keyDays: v.map(([day, keys]) => ({ day, keys })) });
assert.deepEqual(keysPerDay(kd([900, 99], [998, 10], [999, 14], [1000, 3]), now), { rate: 12, days: 2 });
assert.deepEqual(keysPerDay({ keysWeek: [13, 13, 9, 13, 13, 13, 5] }, now), { rate: 74 / 6, days: 6 });
assert.equal(keysPerDay({}, now), null);

const st = { keys: 9536, ...kd([998, 13], [999, 13]) };
assert.equal(goalForecast({}, st, now), null);
const g = goalForecast({ keyGoal: 10000 }, st, now);
assert.deepEqual([g.left, (g.at - now) / D], [464, 36]);
assert.deepEqual([goalForecast({ keyGoal: 9000 }, st, now).left, goalForecast({ keyGoal: 9000 }, st, now).share], [0, 1]);
assert.equal(goalForecast({ keyGoal: 10000 }, { keys: 5, ...kd([999, 0]) }, now).at, null);
assert.equal(goalForecast({ keyGoal: 10000 }, {}, now).left, null);
console.log('PASS (forecasts)');
