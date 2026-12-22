// Rough forecasts: when a novel could be fully unlocked, and when the key
// goal could be reached. No DOM in this file, so e2e/forecast.mjs can test it.
const DAY = 864e5;

// Free unlocks a novel still needs, and how many it can get per day. Runs
// start with a click, so a 23-hour countdown gives one batch a day. Null
// when the app can't tell (no chapter list yet, no free timer, Auto Unlock).
function unlocksLeft(s, globalFill) {
  if (s.chaptersLocked == null) return null;
  if (s.complete || !s.chaptersLocked) return { left: 0, perDay: 0 };
  if (s.autoUnlockOn || !s.freePerPeriod || s.freeInfo === 'No free timer') return null;
  // With gap filling off, the gaps stay locked.
  const fill = globalFill && s.fillGaps !== false;
  const left = Math.max(0, s.chaptersLocked - (fill ? 0 : s.gaps || 0));
  return { left, perDay: s.freePerPeriod / Math.max(1, Math.round((s.freePeriodHours || 23) / 24)) };
}

// Days until one novel is done if it gets every free chapter it can.
function novelDays(s, settings, perRun) {
  const u = unlocksLeft(s, settings.fillGaps !== false);
  if (!u) return null;
  return u.left ? Math.ceil(u.left / Math.min(perRun, u.perDay)) : 0;
}

// The whole list: the slowest novel, or all unlocks sharing the daily reads,
// whichever takes longer. That many days is also enough, so it's the earliest.
function listForecast(stories, settings, perRun) {
  const on = stories.filter((s) => s.enabled);
  let left = 0, days = 0, counted = 0;
  for (const s of on) {
    const u = unlocksLeft(s, settings.fillGaps !== false);
    if (!u) continue;
    counted++;
    left += u.left;
    days = Math.max(days, novelDays(s, settings, perRun));
  }
  return { left, counted, skipped: on.length - counted, days: Math.max(days, Math.ceil(left / perRun)) };
}

function about(days) {
  const n = (v, w) => `${v} ${w}${v === 1 ? '' : 's'}`;
  if (days < 14) return n(days, 'day');
  if (days < 60) return n(Math.round(days / 7), 'week');
  const months = Math.round(days / 30.44);
  if (months < 24) return n(months, 'month');
  return `${(days / 365.25).toFixed(1).replace(/\.0$/, '')} years`;
}

// Keys per day over the last full days, up to 30. Today isn't over yet, so
// it's left out.
function keysPerDay(status, now) {
  const today = Math.floor(now / DAY);
  let days = (status.keyDays || []).filter((d) => d.day < today && d.day >= today - 30).map((d) => d.keys);
  if (!days.length) days = (status.keysWeek || []).slice(0, -1);
  if (!days.length) return null;
  return { rate: days.reduce((a, b) => a + b, 0) / days.length, days: days.length };
}

// The goal counts the keys held now, so spending some moves the date back.
function goalForecast(settings, status, now) {
  const goal = settings.keyGoal;
  if (!goal) return null;
  if (status.keys == null) return { goal, left: null, share: 0, at: null, avg: null };
  const left = Math.max(0, goal - status.keys);
  const avg = keysPerDay(status, now);
  const at = left && avg && avg.rate > 0 ? now + Math.ceil(left / avg.rate) * DAY : null;
  return { goal, left, share: Math.min(1, status.keys / goal), at, avg };
}
