// The 2 / 5 / 10 picker and the line beside Run now that says what a run
// would do. It follows the reading rules in src-tauri/src/direct.rs and the
// choice of novels in src-tauri/src/plan.rs (change them together), using
// the data from the last refresh, so it's an estimate: the run itself asks
// the site again before it opens anything.
// No DOM at load time, so e2e/run-plan.mjs can test it in Node.

function missionTargets(st) {
  const t = (st.missions || []).map((m) => m.target || m.total).filter((n) => n > 0).sort((a, b) => a - b);
  return t.length ? t : [2, 5, 10];
}
// The same rule as run_goal in state.rs.
function runGoal(snap) {
  const t = missionTargets(snap.status);
  return t.find((n) => n >= (snap.settings.readUpTo ?? 10)) || t[t.length - 1];
}

// Free unlocks this novel has right now (Story::free_waiting in state.rs).
function freeNowCount(s, now) {
  if (s.autoUnlockOn) return 0;
  if (s.freeReady) return s.freeAvailable || s.freePerPeriod || 1;
  return s.freeAtMs && s.freeAtMs <= now ? s.freePerPeriod || 1 : 0;
}

// Some of this period's free chapters are used and some are left (same as
// Story::partly_used). The next countdown waits for the leftover.
const partlyUsed = (s) => !!s.freeReady && s.freeAvailable > 0 && s.freeAvailable < s.freePerPeriod;

// Which novels to use up for `need` chapters: the first ones that add up to it
// exactly, or else to as little over it as possible (fit in plan.rs).
function fit(caps, need) {
  if (need <= 0) return [];
  const all = caps.map((_, i) => i).filter((i) => caps[i] > 0);
  if (caps.reduce((a, b) => a + b, 0) <= need) return all;
  // can[i]: every total some of the novels from i on add up to.
  const can = [];
  can[caps.length] = new Set([0]);
  for (let i = caps.length - 1; i >= 0; i--) can[i] = new Set([...can[i + 1]].flatMap((t) => [t, t + caps[i]]));
  let left = Math.min(...[...can[0]].filter((t) => t >= need));
  return all.filter((i) => {
    if (!can[i + 1].has(left - caps[i])) return false;
    left -= caps[i];
    return true;
  });
}

// Reading on from the current chapter. Only a locked chapter opened with a
// free unlock counts. Open ones on the way are read too (at most 10 a run,
// PASS_LIMIT in direct.rs), but add nothing.
function forward(s, max, unlocks) {
  const cur = s.chapterStatus === 'locked' ? 'l' : s.chapterStatus === 'owned' ? 'o' : s.mapStatus || '';
  // The current chapter was read already, unless it's still locked or the
  // user just picked it as the place to start.
  const first = s.parked ? '' : cur === 'l' ? 'l' : s.pinnedStart ? cur : '';
  let n = 0, open = 0;
  for (const c of first + (s.upcoming || '')) {
    if (n >= max || n >= unlocks) break;
    if (c === 'l') n++;
    else if (++open > 10) break;
  }
  return n;
}

// How many chapters one novel can unlock now, up to `max`.
function novelPlan(s, max, now, globalFill) {
  if (!s.enabled || s.complete) return 0;
  const filling = globalFill && s.fillGaps !== false;
  if (filling && s.gapPaused) return 0;
  const unlocks = freeNowCount(s, now);
  const explicit = s.fillGaps === true && (s.chaptersLocked || 0) > 0;
  if (!filling || !((s.gaps || 0) > 0 || explicit)) return forward(s, max, unlocks);
  // Once the last gap is filled, the run goes back to reading on.
  const n = Math.min(max, unlocks, explicit ? s.chaptersLocked : s.gaps);
  return explicit || n < s.gaps ? n : n + forward(s, max - n, unlocks - n);
}

function runPlan(snap, now) {
  const { status: st, settings: se } = snap;
  const goal = runGoal(snap);
  // Past the reset, the saved missions are yesterday's.
  const newDay = st.resetAtMs != null && now >= st.resetAtMs;
  const ms = newDay ? [] : st.missions || [];
  const progress = Math.max(0, ...ms.map((m) => (m.redeemed ? m.target || m.total : m.progress || 0)));
  const p = { goal, progress, done: ms.length > 0 && ms.every((m) => m.redeemed), unlocked: 0, novels: [], unknown: 0, next: null, exact: true };
  const need = Math.max(0, goal - progress);
  const on = (snap.stories || []).filter((s) => s.enabled);
  p.none = !on.length;
  p.unknown = on.filter((s) => s.upcoming == null && !s.complete).length;
  const fill = se.fillGaps !== false;
  // Every novel the run opens is used up, so its countdown starts again.
  // Partly used novels come first; the snapshot lists favorites next.
  const can = on.map((s) => ({ s, n: novelPlan(s, Infinity, now, fill) })).filter((x) => x.n > 0);
  const pick = (list, want) => fit(list.map((x) => x.n), want).map((i) => list[i]);
  const sum = (list) => list.reduce((a, x) => a + x.n, 0);
  const started = pick(can.filter((x) => partlyUsed(x.s)), need);
  const fresh = can.filter((x) => !partlyUsed(x.s));
  const picked = pick(fresh, need - sum(started));
  p.fromStarted = sum(started);
  p.fromFavorites = sum(picked.filter((x) => x.s.favorite));
  p.novels = [...started, ...picked].map(({ s, n }) => ({ title: s.title || s.slug, unlocked: n, leftOver: partlyUsed(s) }));
  p.unlocked = p.fromStarted + sum(picked);
  p.reach = Math.min(goal, progress + p.unlocked);
  // Shuffled, and only some of the other novels are needed: which ones it
  // takes is chance.
  const others = picked.filter((x) => !x.s.favorite).length;
  p.exact = !(se.shuffle && others > 0 && others < fresh.filter((x) => !x.s.favorite).length);
  if (p.unlocked < need) {
    const t = on
      .filter((s) => !s.complete && !s.autoUnlockOn && !freeNowCount(s, now) && s.freeAtMs > now && !(fill && s.fillGaps !== false && s.gapPaused))
      .map((s) => s.freeAtMs);
    p.next = t.length ? Math.min(...t) : null;
    p.nextToday = p.next != null && (st.resetAtMs == null || newDay || p.next < st.resetAtMs);
  }
  return p;
}

const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;
const parts = (x) => (x.unlocked ? [plural(x.unlocked, 'free unlock')] : []);

const shuffled = (p) => {
  const first = [p.fromStarted && `${p.fromStarted} left over from last time`, p.fromFavorites && `${p.fromFavorites} from favorites`].filter(Boolean);
  return first.length ? [...first, 'the rest picked by Shuffle'] : ['novels picked by Shuffle'];
};

// The line itself: { text, title, kind } where kind is ok, short or done.
function planText(snap, now, fmtTime) {
  const st = snap.status;
  if (st.running || st.halted || st.loggedIn === false) return { text: '', title: '', kind: '' };
  const p = runPlan(snap, now);
  if (p.done) return { text: 'All missions done. Nothing to read until the reset.', title: '', kind: 'done' };
  if (p.progress >= p.goal) return { text: p.goal < Math.max(...missionTargets(st)) ? `Already at ${p.progress} today. Pick a higher number to read more.` : 'All chapters read for today. The rewards are redeemed on the next check.', title: '', kind: 'done' };
  if (p.none) return { text: 'No novels are switched on.', title: '', kind: 'short' };
  const bits = [p.progress && `${p.progress} read`, ...(p.exact ? parts(p) : shuffled(p))].filter(Boolean);
  let text = `${p.reach} of ${p.goal} possible${bits.length ? `: ${bits.join(', ')}` : ''}`;
  if (p.reach < p.goal && p.next != null) text += ` · next free ${p.nextToday ? fmtTime(p.next) : 'after the reset'}`;
  if (p.reach < p.goal && p.unknown) text += ` · ${plural(p.unknown, 'novel')} not read yet, click Refresh`;
  const title = [
    ...(p.exact ? p.novels.map((n) => `${n.title}: ${parts(n).join(', ')}${n.leftOver ? ' (left over from last time)' : ''}`) : ['Shuffle is on and there is more to read than needed, so the novels differ each run.']),
    "Each novel's free chapters are all used, so its countdown starts again. That can go slightly past the goal.",
    'Only chapters opened with a free unlock count toward the missions.',
    'Estimated from the last refresh. The run checks each novel again.',
  ].join('\n');
  return { text, title, kind: p.reach >= p.goal ? 'ok' : 'short' };
}

// Draw every picker and preview line on the page.
function renderPlan(snap, now, fmtTime) {
  const goal = runGoal(snap);
  const targets = missionTargets(snap.status);
  for (const el of document.querySelectorAll('.run-pick')) {
    const key = targets.join();
    if (el.dataset.key !== key) {
      el.dataset.key = key;
      el.innerHTML = targets.map((t) => `<button type="button" data-n="${t}" title="Run now stops once ${t} chapters are read today, after using up the last novel's free chapters">${t}</button>`).join('');
    }
    for (const b of el.children) {
      const on = +b.dataset.n === goal;
      b.classList.toggle('on', on);
      b.setAttribute('aria-pressed', on);
      b.disabled = !!snap.status.running;
    }
  }
  const t = planText(snap, now, fmtTime);
  for (const el of document.querySelectorAll('.run-plan')) {
    if (el.textContent !== t.text) el.textContent = t.text;
    if (el.title !== t.title) el.title = t.title;
    el.classList.toggle('ok', t.kind === 'ok');
    el.classList.toggle('short', t.kind === 'short');
  }
}
function onPick(save) {
  for (const el of document.querySelectorAll('.run-pick')) {
    el.addEventListener('click', (e) => {
      const b = e.target.closest('button');
      if (b) save(+b.dataset.n);
    });
  }
}
