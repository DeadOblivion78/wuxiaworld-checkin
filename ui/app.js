// Tray popup. Plain JS, no framework: it only lives while the popup is open.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
let S = null; // latest snapshot
let skew = 0; // backend clock minus local clock
let editingSettings = false;
let editing = null; // slug whose start-chapter editor is open
let replacing = null; // slug whose Replace form is open

const pad = (n) => String(n).padStart(2, '0');
function fmtDur(ms) {
  if (ms <= 0) return '0:00:00';
  const s = Math.floor(ms / 1000);
  return `${Math.floor(s / 3600)}:${pad(Math.floor((s % 3600) / 60))}:${pad(s % 60)}`;
}
function fmtTime(ms) {
  return new Date(ms).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}
function ago(ms) {
  const m = Math.round((now() - ms) / 60000);
  if (m < 1) return 'just now';
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  return h < 24 ? `${h} h ago` : new Date(ms).toLocaleDateString();
}
const now = () => Date.now() + skew;

async function call(cmd, args) {
  try {
    const res = await invoke(cmd, args);
    pace.flush(); // show what the click changed right away
    return res;
  } catch (e) {
    flash(String(e), 'warn');
    throw e;
  }
}

function flash(msg, kind) {
  const b = $('banner');
  b.className = `banner ${kind || 'warn'}`;
  b.textContent = msg;
  clearTimeout(flash.t);
  flash.t = setTimeout(() => render(), 4000);
}

const esc = (v) => String(v ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const OK = '<svg viewBox="0 0 12 12"><path d="M2.5 6.3l2.3 2.2 4.7-5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const LOCK = '<svg viewBox="0 0 12 12"><rect x="2.5" y="5.5" width="7" height="5" rx="1.2" fill="currentColor"/><path d="M4 5.5V4a2 2 0 0 1 4 0v1.5" fill="none" stroke="currentColor" stroke-width="1.4"/></svg>';
const WIDE = window.matchMedia('(min-width: 1000px)');
let covers = {}; // slug -> data URL
let coverKey = '';

// A placeholder cover until the real one is saved: the novel's initials.
function hue(slug) { let h = 0; for (const c of slug) h = (h * 31 + c.charCodeAt(0)) % 360; return h; }
function paintCover(el, s) {
  const src = covers[s.slug];
  el.style.background = src ? '#111' : `linear-gradient(160deg, hsl(${hue(s.slug)} 55% 50%), hsl(${(hue(s.slug) + 30) % 360} 55% 22%))`;
  el.innerHTML = src ? `<img alt="" src="${src}">` : esc((s.title || s.slug).split(/\s+/).map((w) => w[0]).join('').slice(0, 2).toUpperCase());
}
async function loadCovers(stories) {
  const key = stories.map((s) => `${s.slug}:${s.coverFile || ''}`).join('|') + `|_streak:${(S && S.status.streakBadgeFile) || ''}`;
  if (key === coverKey) return;
  coverKey = key;
  try { covers = await invoke('story_covers'); } catch (_) { covers = {}; }
  if (covers._streak && S) { $('wStreakBox').innerHTML = streakHtml(S.status); $('nStreak').innerHTML = streakHtml(S.status); }
  for (const el of document.querySelectorAll('[data-cover]')) {
    const s = S.stories.find((x) => x.slug === el.dataset.cover);
    if (s) paintCover(el, s);
  }
}
// Chapter labels are split by the app (chapter_name.rs), never here: a story's
// current chapter comes as chapterName { label: "Ch. 829.2", title }, and a
// chapter in the grid as n ("829.2"), or h for other labels ("Episode 12").
const chLabel = (c) => c.h || (c.n ? `Ch. ${c.n}` : '');
// Free + owned share of the novel, and the counts line.
function shares(s) {
  const f = s.chaptersFree, o = s.chaptersOwned, l = s.chaptersLocked;
  if (f == null || o == null || l == null) return null;
  const n = f + o + l || 1;
  return { f, o, l, n, pct: Math.round(((f + o) / n) * 100) };
}

// ------------------------------------------------------------------ render --
function render() {
  if (!S) return;
  const { status: st, settings: se, stories } = S;

  $('who').textContent = st.loggedIn ? (st.userName ? `Signed in as ${st.userName}` : 'Signed in') : st.loggedIn === false ? 'Not signed in' : 'Waiting for first check';
  $('keys').textContent = st.keys != null ? st.keys.toLocaleString() : '–';

  // Banner: halted > sign-in > paused
  const b = $('banner');
  b.innerHTML = '';
  if (st.halted) {
    b.className = 'banner bad';
    b.append(Object.assign(document.createElement('span'), { textContent: st.halted }));
    const btn = Object.assign(document.createElement('button'), { className: 'ghost', textContent: 'Resume' });
    btn.onclick = () => call('clear_halt');
    b.append(btn);
  } else if (st.loggedIn === false) {
    b.className = 'banner warn';
    b.append(Object.assign(document.createElement('span'), { textContent: st.loginNote || 'Sign in to Wuxiaworld to start checking in.' }));
    const btn = Object.assign(document.createElement('button'), { className: 'primary', textContent: 'Sign in' });
    btn.onclick = () => call('sign_in');
    b.append(btn);
  } else if (st.updateAvailable && se.manualUpdates) {
    b.className = 'banner warn';
    b.append(Object.assign(document.createElement('span'), { textContent: `Version ${st.updateAvailable} is ready.` }));
    const btn = Object.assign(document.createElement('button'), { className: 'primary', textContent: 'Install' });
    btn.onclick = () => { btn.disabled = true; btn.textContent = 'Installing…'; call('install_update'); };
    b.append(btn);
  } else if (se.paused) {
    b.className = 'banner warn';
    b.textContent = 'Paused. No check-ins or reward checks until you resume.';
  } else {
    b.className = 'banner hidden';
  }

  // Check-in
  const done = st.resetAtMs != null && st.checkinForReset === st.resetAtMs && Date.now() < st.resetAtMs;
  const pill = $('checkin');
  pill.className = `pill ${st.running ? 'run' : done ? 'ok' : ''}`;
  $('checkinText').textContent = done ? `Checked in${st.checkinAtMs ? ` ${fmtTime(st.checkinAtMs)}` : ''}` : 'Check-in pending';
  $('streak').textContent = st.streak ? `Streak ${st.streak}` : '';

  // Missions, exactly as the rewards page shows them (2/2, 5/5, 10/10).
  const missions = (st.missions && st.missions.length ? st.missions : [2, 5, 10].map((t) => ({ target: t, total: t, progress: 0 })));
  const goalOf = (m) => m.target || m.total;
  const total = Math.max(...missions.map(goalOf));
  const allRedeemed = (st.missions || []).length > 0 && st.missions.every((m) => m.redeemed);
  const prog = Math.min(total, Math.max(0, ...missions.map((m) => (m.redeemed ? goalOf(m) : m.progress || 0))));
  $('progNum').textContent = prog;
  $('progTotal').textContent = total;
  $('progressText').textContent = allRedeemed ? 'all missions redeemed' : 'chapters today';
  $('progressText').classList.toggle('good', allRedeemed);
  $('fill').style.width = `${Math.min(100, (prog / total) * 100)}%`;
  $('fill').classList.toggle('done', allRedeemed);
  const marks = $('marks');
  marks.innerHTML = '';
  for (const m of missions) {
    const t = goalOf(m);
    const p = m.redeemed ? t : Math.min(t, m.progress || 0);
    const el = document.createElement('div');
    el.className = `chip ${m.redeemed ? 'done' : m.canRedeem ? 'claim' : ''}`;
    el.title = m.redeemed ? `Read ${t}: redeemed` : m.canRedeem ? `Read ${t}: ready to redeem` : `Read ${t}: ${p}/${t}`;
    el.innerHTML = `<b>${m.redeemed ? '✓' : m.canRedeem ? '★' : ''}</b><span>${p}/${t}</span>`;
    marks.append(el);
  }

  // Free chapters waiting across stories
  const ft = S.freeTotal || 0;
  const fe = $('freeTotal');
  fe.classList.toggle('hidden', !ft);
  fe.classList.toggle('ready', !allRedeemed);
  fe.textContent = `${ft} free chapter${ft === 1 ? '' : 's'} ready` +
    (allRedeemed ? ' · saved until the reset' : '');

  // Phase
  let phase = 'Idle';
  if (st.running) phase = st.phase || 'Working…';
  else if (se.paused) phase = 'Paused';
  else if (st.lastRunMs) phase = `${st.lastResult || 'Last run'} · ${ago(st.lastRunMs)}`;
  $('phase').textContent = phase;
  $('phase').title = phase;
  $('topPhase').textContent = phase;
  $('topPhase').title = phase;
  $('runBtn2').disabled = !!st.running;
  $('runBtn2').textContent = st.running ? 'Running…' : 'Run now';
  $('pauseBtn2').textContent = se.paused ? 'Resume' : 'Pause';
  renderTiles(st, se, missions, prog, total, allRedeemed, done);
  $('runBtn').disabled = !!st.running;
  $('runBtn').textContent = st.running ? 'Running…' : 'Run now';
  $('pauseBtn').textContent = se.paused ? 'Resume' : 'Pause';

  renderStories(stories);
  loadCovers(stories);
  if (!editingSettings) renderSettings();
  renderLog(st.log || []);
  tick();
}

// "2 free / 23h": how many chapters each countdown gives for this novel.
function perText(s) {
  return s.freePerPeriod ? `${s.freePerPeriod} free / ${s.freePeriodHours || 23}h` : '';
}

// "~10 months left" on a novel, and what it's based on.
function etaOf(s) {
  const d = novelDays(s, S.settings, runGoal(S));
  if (!d) return null;
  const date = new Date(now() + d * DAY).toLocaleDateString(undefined, { month: 'long', year: 'numeric' });
  return {
    text: `~${about(d)} left`,
    title: `Fully unlocked around ${date} at the earliest: ${s.chaptersLocked.toLocaleString()} locked, ${s.freePerPeriod} free every ${s.freePeriodHours || 23}h, one run a day. Your novels share the ${runGoal(S)} reads a day, and new chapters push it back.`,
  };
}
function renderListEta(stories) {
  const f = listForecast(stories, S.settings, runGoal(S));
  const el = $('listEta');
  el.textContent = f.left ? `${f.counted === 1 ? '1 novel' : `All ${f.counted} novels`}: ~${about(f.days)} at the earliest` : '';
  el.title = `${f.left.toLocaleString()} chapters left to unlock in the novels that are switched on, at up to ${runGoal(S)} a day. New chapters push it back.${f.skipped ? ` ${f.skipped} novel${f.skipped === 1 ? " isn't" : "s aren't"} counted: no chapter list or free timer yet, or Auto Unlock is on.` : ''}`;
}

// The key goal, in the Keys tile and in the popup.
function renderGoal() {
  const g = goalForecast(S.settings, S.status, now());
  let text = 'Set a key goal';
  let title = 'Pick how many keys you want to hold, and see roughly when you get there';
  if (g) {
    const at = g.at && new Date(g.at);
    const far = at && at - now() > 300 * DAY;
    const when = at ? `~${at.toLocaleDateString(undefined, far ? { month: 'short', day: 'numeric', year: 'numeric' } : { month: 'short', day: 'numeric' })}` : 'no date yet';
    text = `Goal ${g.goal.toLocaleString()} · ${g.left === 0 ? 'reached' : g.left == null ? 'keys not read yet' : `${g.left.toLocaleString()} to go · ${when}`}`;
    title = [g.avg && `Based on ${g.avg.rate.toFixed(1)} keys a day over the last ${g.avg.days} full day${g.avg.days === 1 ? '' : 's'}.`, 'Counts the keys you hold, so spending some moves the date back. Click to change.'].filter(Boolean).join(' ');
  }
  for (const box of document.querySelectorAll('.key-goal')) {
    const line = box.querySelector('.kg-line');
    line.textContent = text;
    line.title = title;
    line.classList.toggle('set', !!g);
    line.classList.toggle('good', !!g && g.left === 0);
    box.querySelector('.kg-track').classList.toggle('hidden', !g);
    box.querySelector('.fill').style.width = `${(g ? g.share : 0) * 100}%`;
  }
}

function renderTiles(st, se, missions, prog, total, allRedeemed, done) {
  $('wProg').textContent = prog;
  $('wTotal').textContent = total;
  $('wProgText').textContent = allRedeemed ? 'all redeemed' : '';
  $('wProgText').className = `small ${allRedeemed ? 'good' : 'muted'}`;
  $('wFill').style.width = `${Math.min(100, (prog / total) * 100)}%`;
  $('wFill').classList.toggle('done', allRedeemed);
  $('wMissions').innerHTML = missions.map((m) => {
    const t = m.target || m.total;
    const p = m.redeemed ? t : Math.min(t, m.progress || 0);
    const cls = m.redeemed ? 'done' : m.canRedeem ? 'claim' : '';
    const ic = m.redeemed ? OK : m.canRedeem ? '★' : '';
    const state = m.redeemed ? 'Redeemed' : m.canRedeem ? 'Ready to redeem' : `${t - p} to go`;
    return `<div class="tm ${cls}" title="Read ${t} new chapters: ${state}">
      <div class="tm-top"><b class="tm-ic">${ic}</b><span class="tm-name">Read ${t}</span>${m.reward ? `<span class="tm-rw">${KEY_IC}${m.reward}</span>` : ''}</div>
      <div class="tm-bar"><i style="width:${(p / t) * 100}%"></i></div>
      <div class="tm-foot"><span>${p}/${t}</span><span>${state}</span></div></div>`;
  }).join('');
  $('wCheckin').className = `pill small ${st.running ? 'run' : done ? 'ok' : ''}`;
  $('wCheckinText').textContent = done ? (st.checkinAtMs ? fmtTime(st.checkinAtMs) : 'done') : 'pending';
  $('wStreakBox').innerHTML = streakHtml(st);
  $('nStreak').innerHTML = streakHtml(st);
  $('mKeys').textContent = st.keysToday != null ? `+${st.keysToday}` : '–';
  $('wKeysToday').textContent = st.keysToday != null ? `+${st.keysToday}` : '–';
  const week = st.keysWeek || [];
  const max = Math.max(1, ...week);
  $('wSpark').innerHTML = week.map((k) => `<i style="height:${Math.max(4, (k / max) * 100)}%" title="${k} keys"></i>`).join('');
  $('wKeysSub').textContent = week.length ? `${week.reduce((a, b) => a + b, 0)} in 7 days` : '';
  renderGoal();
  // Free chapters: ready now, and what's on the way across enabled stories.
  const on = S.stories.filter((s) => s.enabled && !s.autoUnlockOn);
  const coming = on.filter((s) => !s.freeReady && s.freeAtMs).reduce((n, s) => n + (s.freePerPeriod || 1), 0);
  const ft = S.freeTotal || 0;
  $('wFree').textContent = ft;
  $('mFree').textContent = ft;
  $('wFreeSub').textContent = coming ? `ready · ${coming} coming` : 'ready';
  $('wStack').innerHTML = Array.from({ length: Math.min(30, ft + coming) }, (_, i) => `<i class="${i < ft ? 'on' : ''}"></i>`).join('');
  renderTicks();
}

// The rewards page's "My Cultivation Keys" box: the streak tier and its
// progress, and the next streak rewards (Day 8 · 5 keys · Today, ...).
const KEY_IC = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="8" cy="12" r="3.2" fill="none" stroke="currentColor" stroke-width="2.4"/><path d="M11 12h9M16.5 12v2.5M19.5 12v2" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/></svg>';
function streakHtml(st) {
  const sm = /(\d+)\s*\/\s*(\d+)/.exec(st.streak || '');
  if (!sm) return '<span class="small muted">Read on the next check-in</span>';
  const [d, of] = [+sm[1], +sm[2]];
  const badge = covers._streak ? `<img alt="" src="${covers._streak}">` : KEY_IC;
  const left = of - d;
  const days = (st.streakRewards || []).slice(0, 5).map((r) => {
    const lab = r.label === 'TODAY' ? 'Today' : r.label === 'BONUS' ? 'Bonus' : 'keys';
    return `<div class="sd ${r.label === 'TODAY' ? 'now' : ''} ${r.label === 'BONUS' ? 'bonus' : ''}" title="Day ${r.day}: ${r.keys} keys${r.label === 'BONUS' ? ' (bonus)' : ''}">
      <span class="d">Day ${r.day}</span><b>${KEY_IC}${r.keys}</b><span class="l">${lab}</span></div>`;
  }).join('');
  const upcoming = (st.streakRewards || []).filter((r) => r.label !== 'TODAY');
  const bonus = upcoming.find((r) => r.label === 'BONUS');
  const sub = left > 0 ? `${left} day${left === 1 ? '' : 's'} to finish${bonus ? ` · bonus on day ${bonus.day}` : ''}` : 'Streak complete';
  return `<div class="st-rank"><div class="st-badge">${badge}</div>
      <div class="st-main"><div class="st-head"><span class="st-tier">${esc(st.streakTier || 'Check-in streak')}</span><span class="st-n"><b>${d}</b>/${of} days</span></div>
      <div class="st-bar"><i style="width:${Math.min(100, (d / of) * 100)}%"></i></div>
      <div class="st-sub">${sub}</div></div></div>
    ${days ? `<div class="st-days">${days}</div>` : '<div class="st-days empty">Streak rewards show after the next check-in</div>'}`;
}

// Times that change every second: reset, next free unlock.
function renderTicks() {
  if (!S) return;
  const st = S.status;
  const left = st.resetAtMs ? st.resetAtMs - now() : null;
  $('wReset').textContent = left != null ? fmtDur(left) : '–';
  $('wResetFill').style.width = left != null ? `${Math.max(0, Math.min(100, 100 - (left / 864e5) * 100))}%` : '0%';
  $('wResetSub').textContent = st.resetAtMs ? `Next check-in after ${fmtTime(st.resetAtMs)}` : '';
  const next = S.stories.filter((s) => s.enabled && !s.autoUnlockOn && s.freeAtMs && s.freeAtMs > now()).map((s) => s.freeAtMs).sort((a, b) => a - b);
  $('mNext').textContent = next.length ? fmtTime(next[0]) : '–';
  $('wFreeNext').textContent = next.length ? `next ${fmtTime(next[0])} · in ${fmtDur(next[0] - now())}` : '';
}

// "2 free / 23h": how many chapters each countdown gives for this novel.
function perText(s) {
  return s.freePerPeriod ? `${s.freePerPeriod} free / ${s.freePeriodHours || 23}h` : '';
}

// The current chapter's status: the app's own check first, then the chapter list.
function curStatus(s) {
  if (s.chapterStatus === 'owned') return 'o';
  if (s.chapterStatus === 'locked') return s.freeReady && !s.autoUnlockOn ? 'f' : 'l';
  return s.mapStatus || '';
}
const icon = (k) => (k === 'o' ? `<span class="ic own">${OK}</span>` : k === 'f' ? `<span class="ic free">${OK}</span>` : k === 'l' ? `<span class="ic lock">${LOCK}</span>` : '');

// The line under the current chapter: the next one, owned or locked.
function nextLine(s) {
  const nextNum = esc(s.nextLabel || 'Next chapter');
  const locked = s.nextLocked || s.nextStatus === 'l';
  if (locked) {
    const t = s.freeAtMs && s.freeAtMs > now() ? ` · <span data-cd="${s.freeAtMs}">${fmtDur(s.freeAtMs - now())}</span>` : s.freeReady ? ' · free ready' : ' · locked';
    return `${icon('l')}<span class="tt">${nextNum}${t}</span>`;
  }
  if (s.nextStatus === 'o' || s.nextStatus === 'f') {
    const a = s.ownedAhead || 0;
    return `${icon(s.nextStatus)}<span class="tt">${nextNum} · ${s.nextStatus === 'f' ? 'free' : 'owned'}${a > 1 ? ` · <span class="ahead">${a} ahead</span>` : ''}</span>`;
  }
  return '';
}

// Search, filter and sort for the Stories list (view.js). The sort is
// remembered; the search and filter start clear, so no novel is ever missing
// from the list for a reason set days ago.
const view = { query: '', filter: 'all', sort: 'order', dir: 1 };
try {
  const v = JSON.parse(localStorage.getItem('storySort') || '{}');
  if (SORTS[v.sort]) { view.sort = v.sort; view.dir = v.dir === -1 ? -1 : 1; }
} catch (_) {}
// The small popup has only the search box, so it keeps the reading order.
const activeView = () => (WIDE.matches ? view : { ...view, filter: 'all', sort: 'order', dir: 1 });
let readyShown = 0; // novels with a free chapter ready when the list was drawn
const readyCount = () => S.stories.filter((s) => freeNow(s, now())).length;

function changeView(patch) {
  Object.assign(view, patch);
  try { localStorage.setItem('storySort', JSON.stringify({ sort: view.sort, dir: view.dir })); } catch (_) {}
  if (!S) return;
  renderStories(S.stories);
  $('stories').scrollTop = 0;
}
function clearSearch() {
  $('searchInput').value = '';
  changeView({ query: '', filter: 'all' });
}

function renderViewBar(stories, shown) {
  const se = S.settings;
  $('viewBar').classList.toggle('hidden', !stories.length);
  $('searchBox').classList.toggle('hidden', !stories.length);
  $('searchClear').classList.toggle('hidden', !$('searchInput').value);
  // Rebuilt only when a count changes, so an open dropdown stays open.
  const groups = {};
  for (const [k, [label, test, group]] of Object.entries(FILTERS)) {
    if (k === 'ticked' && !se.scanSelected) continue;
    const n = stories.filter((s) => test(s, now())).length;
    (groups[group] = groups[group] || []).push(`<option value="${k}">${label} (${n})</option>`);
  }
  const html = Object.entries(groups).map(([g, o]) => (g ? `<optgroup label="${g}">${o.join('')}</optgroup>` : o.join(''))).join('');
  const sel = $('viewFilter');
  if (sel.dataset.html !== html && document.activeElement !== sel) { sel.innerHTML = html; sel.dataset.html = html; }
  sel.value = view.filter;
  $('viewSort').value = view.sort;
  const dir = $('viewDir');
  dir.classList.toggle('hidden', view.sort === 'order');
  dir.textContent = view.dir === 1 ? '↑' : '↓';
  const asc = { title: 'A to Z', next: 'Soonest first', read: 'Oldest first' }[view.sort] || 'Fewest first';
  const desc = { title: 'Z to A', next: 'Latest first', read: 'Newest first' }[view.sort] || 'Most first';
  dir.title = `${view.dir === 1 ? asc : desc}. Click for ${(view.dir === 1 ? desc : asc).toLowerCase()}`;
  dir.setAttribute('aria-label', dir.title);
  // Say what's hidden, and that hidden ticks still count for the scans.
  const narrowed = !!view.query.trim() || view.filter !== 'all';
  const ticks = se.scanSelected ? stories.filter((s) => s.scanPick && !shown.includes(s)).length : 0;
  $('viewInfo').textContent = narrowed ? `${shown.length} of ${stories.length} shown${ticks ? ` · ${ticks} ticked novel${ticks === 1 ? ' is' : 's are'} hidden but still scanned` : ''}` : '';
  $('viewClear').classList.toggle('hidden', !narrowed);
  const none = stories.length > 0 && !shown.length;
  $('noMatch').classList.toggle('hidden', !none);
  $('noMatch').textContent = !none ? '' : view.query.trim() ? `No novels match “${view.query.trim()}”${activeView().filter !== 'all' ? ' with this filter' : ''}.` : 'No novels match this filter.';
}

function renderStories(stories) {
  // Don't redraw under the user's typing.
  if (editing && document.activeElement && document.activeElement.classList.contains('s-edit-input')) return;
  if (replacing && document.activeElement && document.activeElement.classList.contains('s-rep-input')) return;
  if (view.filter === 'ticked' && !S.settings.scanSelected) view.filter = 'all';
  const av = activeView();
  const shown = viewStories(stories, av, now());
  readyShown = readyCount();
  renderViewBar(stories, shown);
  renderListEta(stories);
  // Reordering only makes sense while the list shows the reading order.
  const inOrder = av.sort === 'order' && shown.length === stories.length;
  const ul = $('stories');
  // Redrawn on every update: keep the place the user scrolled to.
  const panel = $('tab-stories');
  const scroll = [ul.scrollTop, panel.scrollTop];
  ul.innerHTML = '';
  $('emptyStories').classList.toggle('hidden', stories.length > 0);
  $('storyCount').textContent = stories.length || '';
  shown.forEach((s, i) => {
    const li = $('storyTpl').content.firstElementChild.cloneNode(true);
    li.classList.toggle('off', !s.enabled);
    const cov = li.querySelector('.s-cover');
    cov.dataset.cover = s.slug;
    paintCover(cov, s);
    cov.onclick = () => openGrid(s.slug);
    const tt = li.querySelector('.s-title');
    tt.textContent = s.title || s.slug;
    tt.title = `Open ${s.chapterLabel || s.title || s.slug} in your browser`;
    tt.onclick = () => call('open_story', { slug: s.slug });
    const fav = li.querySelector('.s-fav');
    fav.classList.toggle('on', !!s.favorite);
    fav.setAttribute('aria-pressed', !!s.favorite);
    fav.title = s.favorite ? 'Favorite: read before the other novels, also with Shuffle on. Click to remove' : 'Make this a favorite: read before the other novels, also with Shuffle on';
    fav.onclick = () => call('set_story_favorite', { slug: s.slug, on: !s.favorite });
    // Chapter counts and where you are in the novel.
    const sh = shares(s);
    const total = s.totalChapters;
    li.querySelector('.s-counts').innerHTML = [
      total ? `<span class="tc">${total.toLocaleString()} chapters</span>` : '',
      sh ? `<span class="f">${sh.f.toLocaleString()} free</span> · <span class="o">${sh.o.toLocaleString()} owned</span> · ${sh.l.toLocaleString()} locked` : '',
    ].filter(Boolean).join(' · ');
    const pos = li.querySelector('.s-pos');
    pos.classList.toggle('none', !sh);
    if (sh) {
      pos.querySelector('.bf').style.width = `${(sh.f / sh.n) * 100}%`;
      pos.querySelector('.bo').style.width = `${(sh.o / sh.n) * 100}%`;
      pos.querySelector('u').style.left = s.place ? `${Math.min(100, (s.place / sh.n) * 100)}%` : '-10px';
    }
    const eta = etaOf(s);
    li.querySelector('.s-eta').textContent = eta ? eta.text : '';
    li.querySelector('.s-eta').title = eta ? eta.title : '';
    const pct = li.querySelector('.s-pct');
    pct.classList.toggle('none', !sh);
    if (sh) {
      pct.querySelector('.bf').style.width = `${(sh.f / sh.n) * 100}%`;
      pct.querySelector('.bo').style.width = `${(sh.o / sh.n) * 100}%`;
      pct.querySelector('b').textContent = `${sh.pct}%`;
      pct.title = `${sh.pct}% of the novel is yours (${sh.f} free + ${sh.o} owned), ${sh.l} locked${eta ? `. ${eta.text}, at the earliest` : ''}`;
    }
    // Current chapter, with owned / locked icon.
    const cs = curStatus(s);
    li.querySelector('.s-cur-ic').outerHTML = icon(cs) || '<span class="ic"></span>';
    const badge = li.querySelector('.s-badge');
    badge.className = `badge s-badge ${cs === 'o' ? 'owned' : cs === 'l' ? 'locked' : cs === 'f' ? 'free' : ''}`;
    badge.textContent = cs === 'o' ? 'Owned' : cs === 'l' ? 'Locked' : cs === 'f' ? 'Free' : 'Not checked';
    const ch = li.querySelector('.s-chapter');
    const { label, title } = s.chapterName;
    ch.innerHTML = s.chapterLabel ? `${label ? `<b>${esc(label)}</b>` : ''}${esc(title)}` : 'Continue Reading';
    if (s.pinnedStart) ch.append(Object.assign(document.createElement('span'), { className: 'pin', textContent: ' •', title: 'Start chapter you picked' }));
    ch.title = `${s.chapterLabel || 'Continue Reading'}${s.pinnedStart ? ' (your pick)' : ''}. Click to change where this story starts`;
    li.querySelector('.s-next').innerHTML = nextLine(s);
    const form = li.querySelector('.s-edit');
    const input = li.querySelector('.s-edit-input');
    const openEdit = () => {
      // One editor at a time: close any other row's editor first.
      for (const f of document.querySelectorAll('.s-edit')) if (f !== form) f.classList.add('hidden');
      editing = s.slug;
      form.classList.remove('hidden');
      input.value = s.pinnedStart && s.chapterUrl ? s.chapterUrl : '';
      input.focus();
    };
    const closeEdit = () => { editing = null; form.classList.add('hidden'); };
    if (editing === s.slug) { form.classList.remove('hidden'); }
    ch.onclick = openEdit;
    li.querySelector('.s-pencil').onclick = openEdit;
    li.querySelector('.s-cancel').onclick = closeEdit;
    input.onkeydown = (e) => { if (e.key === 'Escape') closeEdit(); };
    li.querySelector('.s-follow').onclick = async () => {
      const msg = await call('set_story_start', { slug: s.slug, input: null });
      closeEdit();
      flash(msg, 'warn');
    };
    form.onsubmit = async (e) => {
      e.preventDefault();
      const msg = await call('set_story_start', { slug: s.slug, input: input.value });
      closeEdit();
      flash(msg, 'warn');
    };
    for (const per of li.querySelectorAll('.s-per')) {
      per.textContent = per.classList.contains('s-per2') ? (s.freePerPeriod ? `${s.freePerPeriod} / ${s.freePeriodHours || 23}h` : '') : perText(s);
      per.title = s.freePerPeriod ? `${s.freePerPeriod} free chapter${s.freePerPeriod > 1 ? 's' : ''} every ${s.freePeriodHours || 23} hours` : '';
    }
    const free = li.querySelector('.s-free');
    free.dataset.at = s.freeAtMs || '';
    free.dataset.period = (s.freePeriodHours || 23) * 3600000;
    free.dataset.info = [s.freeInfo, s.freeStatus && `Novel page shows: ${s.freeStatus}`].filter(Boolean).join(' · ');
    free.dataset.ready = s.freeReady ? '1' : '';
    free.dataset.waiting = s.nextLocked ? '1' : '';
    free.dataset.n = s.freeReady ? (s.freeAvailable || s.freePerPeriod || '') : '';
    li.querySelector('.s-today').textContent = s.readToday ? `${s.readToday} read` : s.lastReadMs ? fmtTime(s.lastReadMs) : '';
    li.querySelector('.s-today').title = s.lastReadMs ? `Last read ${new Date(s.lastReadMs).toLocaleString()}` : '';
    li.querySelector('.s-note').textContent = noteFor(s);
    renderGapLine(li, s);
    const pick = li.querySelector('.s-pick');
    pick.checked = !!s.scanPick;
    pick.onchange = () => call('set_story_scan', { slug: s.slug, on: pick.checked });
    const en = li.querySelector('.s-enabled');
    en.checked = !!s.enabled;
    en.onchange = () => call('set_story_enabled', { slug: s.slug, enabled: en.checked });
    const up = li.querySelector('.s-up');
    const top = i === 0 || !!shown[i - 1].favorite !== !!s.favorite;
    up.disabled = !inOrder || top;
    up.title = inOrder ? (top && i ? 'Already first after the favorites' : 'Move up') : 'To move novels, sort by Reading order and clear the search and filter';
    up.onclick = () => call('move_story', { slug: s.slug, up: true });
    li.querySelector('.s-remove').onclick = () => call('remove_story', { slug: s.slug });
    ul.append(li);
  });
  [ul.scrollTop, panel.scrollTop] = scroll;
}

// Fill the gaps: whether it's on for a novel, and the row's gap line or the
// "Complete" flag with Replace / Remove.
const fillOn = (s) => S.settings.fillGaps !== false && s.fillGaps !== false;
// The row's note. "Waiting for the free chapter countdown" is written when a
// run finds none ready, so it's left out once that countdown has ended.
function noteFor(s) {
  const ready = s.freeReady || (s.freeAtMs && s.freeAtMs <= now());
  if (ready && /waiting for the free chapter countdown$/.test(s.note || '')) return '';
  return s.note || '';
}

function renderGapLine(li, s) {
  const gl = li.querySelector('.s-gaps');
  const done = li.querySelector('.s-done');
  const rep = li.querySelector('.s-rep');
  li.classList.toggle('complete', !!s.complete);
  done.classList.toggle('hidden', !s.complete);
  if (s.complete) {
    done.querySelector('.ic').innerHTML = OK;
    gl.classList.add('hidden');
    li.querySelector('.s-replace').onclick = () => {
      replacing = s.slug;
      rep.classList.remove('hidden');
      li.querySelector('.s-rep-input').focus();
    };
    li.querySelector('.s-drop').onclick = () => call('remove_story', { slug: s.slug });
    li.querySelector('.s-rep-cancel').onclick = () => { replacing = null; rep.classList.add('hidden'); };
    rep.classList.toggle('hidden', replacing !== s.slug);
    rep.onsubmit = async (e) => {
      e.preventDefault();
      const msg = await call('replace_story', { slug: s.slug, input: li.querySelector('.s-rep-input').value });
      replacing = null;
      flash(msg, 'warn');
    };
    return;
  }
  rep.classList.add('hidden');
  const gaps = s.gaps || 0;
  const global = S.settings.fillGaps !== false;
  // Shown when there's something to fill, or the user switched it on.
  const show = global && (gaps > 0 || s.fillGaps === true || !!s.gapPaused);
  gl.classList.toggle('hidden', !show);
  if (!show) return;
  const on = fillOn(s);
  gl.classList.toggle('paused', !!s.gapPaused && on);
  const txt = gl.querySelector('.g-txt');
  if (s.gapPaused && on) {
    txt.textContent = `Gap filling stopped: ${s.gapPaused}. Switch on to retry.`;
    txt.title = s.gapPaused;
  } else {
    txt.innerHTML = on
      ? `Filling <b>${gaps} gap${gaps === 1 ? '' : 's'}</b>${s.firstLocked ? ` · next ${esc(s.firstLocked)}` : ''}`
      : `${gaps} gap${gaps === 1 ? '' : 's'} · gap filling off`;
    txt.title = on ? 'Free chapters go to the oldest locked chapter first' : 'Free chapters go to the next chapter after where you are';
  }
  const tg = gl.querySelector('.s-fill');
  tg.checked = on && !s.gapPaused;
  tg.onchange = () => call('set_story_fill_gaps', { slug: s.slug, on: tg.checked });
}

// ------------------------------------------------------------ chapter grid --
let grid = null; // { slug, map, sort, open: Set of group names }
async function openGrid(slug) {
  const s = S.stories.find((x) => x.slug === slug);
  if (!s) return;
  let map = null;
  try { map = await invoke('chapter_map', { slug }); } catch (_) {}
  grid = { slug, map, sort: 'newest', open: new Set() };
  // Start with the group holding the current chapter open.
  const cur = currentPath(s);
  for (const g of (map && map.groups) || []) if (g.chapters.some((c) => samePath(c.p, cur) || (!cur && chLabel(c) && s.chapterName.label === chLabel(c)))) grid.open.add(g.name);
  $('grid').classList.remove('hidden');
  renderGrid();
  const el = document.querySelector('#gBody .vol.open');
  if (el) el.scrollIntoView({ block: 'start' });
}
const currentPath = (s) => { try { return s.chapterUrl ? new URL(s.chapterUrl).pathname.replace(/\/$/, '') : ''; } catch (_) { return ''; } };
const samePath = (a, b) => !!a && !!b && a.replace(/\/$/, '') === b;
function renderGrid() {
  if (!grid) return;
  const s = S.stories.find((x) => x.slug === grid.slug);
  if (!s) return closeGrid();
  const gc = $('gCover');
  gc.dataset.cover = s.slug;
  paintCover(gc, s);
  $('gTitle').textContent = s.title || s.slug;
  const map = grid.map;
  const groups = (map && map.groups) || [];
  const all = groups.flatMap((g) => g.chapters);
  const cnt = (k) => all.filter((c) => c.s === k).length;
  const f = cnt('f'), o = cnt('o'), l = cnt('l'), n = all.length || 1;
  const { label } = s.chapterName;
  const eta = etaOf(s);
  $('gStats').innerHTML = all.length
    ? `<span><b>${all.length.toLocaleString()}</b> chapters · ${groups.length} groups</span><span class="f"><b class="f">${f}</b> free</span><span class="o"><b class="o">${o}</b> owned</span><span class="l"><b class="l">${l}</b> locked</span>` +
      `<span>Reading <b>${esc(label || s.chapterLabel || '–')}</b>${s.freeAtMs && s.freeAtMs > now() ? ` · next free in <b data-cd="${s.freeAtMs}">${fmtDur(s.freeAtMs - now())}</b>` : ''}</span>${eta ? `<span title="${esc(eta.title)}">${eta.text}, at the earliest</span>` : ''}`
    : '';
  $('gBf').style.width = `${(f / n) * 100}%`;
  $('gBo').style.width = `${(o / n) * 100}%`;
  $('gYours').innerHTML = all.length ? `<b class="good">${Math.round(((f + o) / n) * 100)}%</b> yours · ${Math.round((f / n) * 100)}% free + ${Math.round((o / n) * 100)}% owned` : '';
  $('gLocked').innerHTML = all.length ? `<b style="color:#ff9a6b">${Math.round((l / n) * 100)}%</b> locked` : '';
  document.querySelector('.g-tot').classList.toggle('hidden', !all.length);
  for (const b of document.querySelectorAll('#gSort button')) b.classList.toggle('on', b.dataset.sort === grid.sort);
  const body = $('gBody');
  if (!groups.length) {
    body.innerHTML = `<p class="g-empty muted small">The chapter list hasn't been read yet. It's read with the next Refresh, and once a day after that.</p>`;
    return;
  }
  const cur = currentPath(s);
  const isCur = (c) => (cur ? samePath(c.p, cur) : !!label && chLabel(c) === label);
  // The next gap: the oldest locked chapter, when gap filling is on.
  const gapOn = fillOn(s) && !s.gapPaused && !s.complete;
  const nextGap = gapOn ? (all.find((c) => c.s === 'l') || null) : null;
  const gapCls = (c) => (c === nextGap ? ' gap' : '');
  $('gFillBox').classList.toggle('hidden', S.settings.fillGaps === false || !!s.complete);
  $('gFill').checked = gapOn;
  $('gFill').onchange = () => call('set_story_fill_gaps', { slug: s.slug, on: $('gFill').checked });
  const order = grid.sort === 'newest' ? [...groups].reverse() : groups;
  body.innerHTML = order.map((g) => {
    const ch = grid.sort === 'newest' ? [...g.chapters].reverse() : g.chapters;
    const gf = g.chapters.filter((c) => c.s === 'f').length, go = g.chapters.filter((c) => c.s === 'o').length;
    const gl = g.chapters.length - gf - go, gn = g.chapters.length || 1;
    const pct = Math.round(((gf + go) / gn) * 100);
    const first = g.chapters[0], last = g.chapters[g.chapters.length - 1];
    const range = !first ? '' : first.n && last.n ? `Ch. ${esc(first.n)}–${esc(last.n)} · ` : chLabel(first) && chLabel(last) ? `${esc(chLabel(first))} – ${esc(chLabel(last))} · ` : '';
    const open = grid.open.has(g.name);
    const head = `<div class="vh" data-g="${esc(g.name)}"><span class="chev">${open ? '▾' : '▸'}</span><span class="n">${g.index}</span><span class="nm">${esc(g.name)}</span>
      <span class="r"><span class="rt">${g.unread ? 'not read yet' : `${range}${gf ? `${gf} free · ` : ''}${go ? `${go} owned · ` : ''}${gl} locked`}</span>
      <span class="sb"><i class="bf" style="width:${(gf / gn) * 100}%"></i><i class="bo" style="width:${(go / gn) * 100}%"></i></span><b class="${pct ? '' : 'z'}">${pct}% owned</b></span></div>`;
    const items = open
      ? `<div class="tiles2">${ch.map((c) => `<div class="t ${c.s}${isCur(c) ? ' cur' : ''}${gapCls(c)}" title="${esc(c.h || (c.n ? `Chapter ${c.n}` : ''))}${c.t ? `${chLabel(c) ? ': ' : ''}${esc(c.t)}` : ''} · ${c.s === 'o' ? 'Owned' : c.s === 'f' ? 'Free' : 'Locked'}">${icon(c.s)}<div class="tx"><b>${esc(chLabel(c) || c.t)}</b>${c.sp ? '<span class="sp">(Spoiler Title)</span>' : `<span>${esc(chLabel(c) ? c.t : '')}</span>`}</div></div>`).join('')}</div>`
      : `<div class="sq">${ch.map((c) => `<i class="c ${c.s}${isCur(c) ? ' cur' : ''}${gapCls(c)}" title="${esc(chLabel(c) || c.t)} · ${c.s === 'o' ? 'Owned' : c.s === 'f' ? 'Free' : 'Locked'}"></i>`).join('')}</div>`;
    return `<div class="vol${open ? ' open' : ''}">${head}${items}</div>`;
  }).join('');
}
function closeGrid() { grid = null; $('grid').classList.add('hidden'); }
$('gBody').onclick = (e) => {
  const h = e.target.closest && e.target.closest('.vh');
  if (!h || !grid) return;
  const g = h.dataset.g;
  if (grid.open.has(g)) grid.open.delete(g); else grid.open.add(g);
  renderGrid();
};
for (const b of document.querySelectorAll('#gSort button')) b.onclick = () => { if (grid) { grid.sort = b.dataset.sort; renderGrid(); } };
$('gClose').onclick = closeGrid;
$('gOpen').onclick = () => grid && call('open_story', { slug: grid.slug });
$('grid').onclick = (e) => { if (e.target === $('grid')) closeGrid(); };

function renderSettings() {
  const se = S.settings;
  $('intervalValue').value = se.intervalValue;
  $('intervalUnit').value = se.intervalUnit;
  $('dwellSeconds').value = se.dwellSeconds;
  $('launchAtLogin').checked = se.launchAtLogin;
  $('startMinimized').checked = !!se.startMinimized;
  $('startMinimizedRow').classList.toggle('hidden', se.appMode !== 'window');
  $('refreshOnStart').checked = se.refreshOnStart !== false;
  $('resetCheck').checked = se.resetCheck !== false;
  $('directMode').checked = se.directMode !== false;
  $('notifications').checked = se.notifications;
  $('showReader').checked = se.showReader;
  $('fillGaps').checked = se.fillGaps !== false;
  const picked = S.stories.filter((s) => s.scanPick).length;
  for (const b of document.querySelectorAll('#scanScope button')) {
    const on = !!b.dataset.sel === !!se.scanSelected;
    b.classList.toggle('on', on);
    b.setAttribute('aria-pressed', String(on));
    if (b.dataset.sel) b.textContent = se.scanSelected ? `Selected (${picked})` : 'Selected';
  }
  $('tab-stories').classList.toggle('picking', !!se.scanSelected);
  $('shuffleBtn').textContent = se.shuffle ? '⤨ Shuffle: on' : 'Shuffle: off';
  $('shuffleBtn').classList.toggle('on', !!se.shuffle);
  $('shuffleBtn').setAttribute('aria-pressed', String(!!se.shuffle));
  for (const b of document.querySelectorAll('#appMode button')) b.classList.toggle('on', b.dataset.mode === (se.appMode || 'tray'));
  const st = S.status;
  $('acct').textContent = st.loggedIn ? (st.userName ? `Signed in as ${st.userName}` : 'Signed in') : 'Not signed in';
  $('signOutBtn').classList.toggle('hidden', !st.loggedIn);
  $('signInBtn').textContent = st.loggedIn ? 'Switch' : 'Sign in';
  $('credsForm').classList.toggle('hidden', S.hasCredentials);
  $('credsSaved').classList.toggle('hidden', !S.hasCredentials);
  $('version').textContent = `v${S.version}`;
  $('autoUpdates').checked = !se.manualUpdates;
  $('updateText').textContent = S.status.updateAvailable ? `v${S.status.updateAvailable} available` : `You have v${S.version}`;
}

// One heading per day ("Today", "Yesterday", or the date), then each entry
// with its date and time.
function dayLabel(ms) {
  const d = new Date(ms);
  const key = (x) => `${x.getFullYear()}-${x.getMonth()}-${x.getDate()}`;
  const today = new Date();
  const yest = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1);
  const date = d.toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' });
  if (key(d) === key(today)) return `Today · ${date}`;
  if (key(d) === key(yest)) return `Yesterday · ${date}`;
  return date;
}
function fmtStamp(ms) {
  const d = new Date(ms);
  return `${d.toLocaleDateString(undefined, { month: 'numeric', day: 'numeric' })} ${d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })}`;
}
const openRuns = new Set(); // runs opened in Activity
let logKey = '';
function renderLog(log) {
  const last = log[log.length - 1];
  // Redrawn only when something changed, so a hover or focus isn't lost.
  const key = [log.length, last && last.at, last && last.msg, S.status.running, dayLabel(now()), [...openRuns]].join('|');
  if (key === logKey) return;
  logKey = key;
  const ul = $('log');
  const focused = document.activeElement && document.activeElement.dataset.run;
  ul.innerHTML = '';
  const make = (tag, cls, text) => Object.assign(document.createElement(tag), { className: cls || '', textContent: text || '' });
  const stamp = (at) => Object.assign(make('time', '', fmtStamp(at)), { title: new Date(at).toLocaleString() });
  let day = null;
  for (const it of logItems(log, S.status)) {
    const label = dayLabel(it.at);
    if (label !== day) {
      day = label;
      ul.append(make('li', 'day', label));
    }
    const li = make('li', it.kind ? 'run' : '');
    const head = make(it.lines.length ? 'button' : 'span', `head ${it.level}`);
    if (it.title) head.title = it.title;
    if (it.kind) head.append(make('b', '', it.kind), ' · ');
    head.append(it.text);
    const box = make('div', 'entry');
    box.append(head);
    const open = openRuns.has(it.run);
    if (it.lines.length) {
      head.type = 'button';
      head.dataset.run = it.run;
      head.setAttribute('aria-expanded', open);
      head.onclick = () => {
        if (!openRuns.delete(it.run)) openRuns.add(it.run);
        renderLog(S.status.log || []);
      };
    }
    const lines = open ? it.lines : it.alerts || [];
    if (lines.length) {
      const sub = make('ul', 'sub');
      if (!open && it.more) sub.append(make('li', 'warn', `${it.more} earlier warning${it.more === 1 ? '' : 's'}`));
      for (const e of lines) {
        const l = make('li', e.level, e.msg);
        l.title = new Date(e.at).toLocaleTimeString();
        sub.append(l);
      }
      box.append(sub);
    }
    li.append(stamp(it.at), box);
    ul.append(li);
    if (focused && focused === String(it.run)) head.focus({ preventScroll: true });
  }
  if (!log.length) ul.innerHTML = '<li><span></span><span class="muted">Nothing yet.</span></li>';
}

// Live countdowns (once a second, only while the page can be seen).
function tick() {
  if (!S || document.hidden) return;
  const st = S.status;
  renderPlan(S, now(), fmtTime);
  if (st.resetAtMs) $('reset').textContent = `Resets in ${fmtDur(st.resetAtMs - now())}`;
  for (const el of document.querySelectorAll('.s-free')) {
    const at = +el.dataset.at;
    const info = el.dataset.info;
    el.classList.toggle('ready', !!el.dataset.ready);
    const n = +el.dataset.n;
    el.title = info || '';
    if (el.dataset.ready) el.textContent = `${n > 1 ? `${n} free` : 'Free'} ready`;
    else if (at && at > now()) el.textContent = `${el.dataset.waiting ? 'Next free in' : 'Free in'} ${fmtDur(at - now())}`;
    else if (at) el.textContent = 'Free ready';
    else el.textContent = '';
    const bar = el.parentElement && el.parentElement.querySelector('.s-cd i');
    if (bar) bar.style.width = at && at > now() ? `${Math.max(2, 100 - ((at - now()) / +el.dataset.period) * 100)}%` : el.dataset.ready ? '100%' : '0%';
  }
  // A countdown ended: put that novel where the sort and filter now want it.
  if (readyCount() !== readyShown && WIDE.matches && (view.sort === 'next' || ['ready', 'waiting'].includes(view.filter))) renderStories(S.stories);
  for (const el of document.querySelectorAll('[data-cd]')) el.textContent = fmtDur(+el.dataset.cd - now());
  renderTicks();
}
setInterval(tick, 1000);

// ----------------------------------------------------------------- actions --
let tab = 'stories';
function showTab(name) {
  tab = name;
  // Wide window: the stories table is always shown; the rail shows Activity
  // or Settings.
  const shown = WIDE.matches && name === 'stories' ? 'activity' : name;
  document.querySelectorAll('.tab').forEach((x) => x.classList.toggle('active', x.dataset.tab === shown));
  for (const n of ['stories', 'settings', 'activity']) $(`tab-${n}`).classList.toggle('hidden', n !== shown && !(WIDE.matches && n === 'stories'));
}
document.querySelectorAll('.tab').forEach((t) => { t.onclick = () => showTab(t.dataset.tab); });
WIDE.addEventListener('change', () => { showTab(tab); if (S) renderStories(S.stories); });
showTab('stories');

$('runBtn').onclick = $('runBtn2').onclick = () => call('run_now');
onPick((n) => saveSettings({ readUpTo: n }));
for (const box of document.querySelectorAll('.key-goal')) {
  const [line, form, input] = ['.kg-line', '.kg-form', '.num'].map((q) => box.querySelector(q));
  const edit = (on) => { form.classList.toggle('hidden', !on); line.classList.toggle('hidden', on); };
  const save = (keyGoal) => saveSettings({ keyGoal }).then(() => edit(false));
  line.onclick = () => {
    input.value = S.settings.keyGoal || '';
    box.querySelector('.kg-off').textContent = S.settings.keyGoal ? 'Remove' : 'Cancel';
    edit(true);
    input.focus();
  };
  form.onsubmit = (e) => {
    e.preventDefault();
    save(Math.floor(+input.value) || null);
  };
  box.querySelector('.kg-off').onclick = () => (S.settings.keyGoal ? save(null) : edit(false));
  form.onkeydown = (e) => {
    if (e.key !== 'Escape') return;
    e.stopPropagation(); // Escape also closes the popup
    edit(false);
  };
}
$('pauseBtn').onclick = $('pauseBtn2').onclick = () => saveSettings({ paused: !S.settings.paused });
// What Refresh, Full scan and Deep scan read: all novels, or the ticked ones.
const scanWhat = () => {
  if (!S.settings.scanSelected) return 'all novels';
  const n = S.stories.filter((s) => s.scanPick).length;
  return `${n} selected novel${n === 1 ? '' : 's'}`;
};
for (const b of document.querySelectorAll('#scanScope button')) {
  b.onclick = () => saveSettings({ scanSelected: !!b.dataset.sel }).then(() => {
    if (b.dataset.sel) flash('Tick the novels that Refresh, Full scan and Deep scan should read', 'warn');
  });
}
$('scanBtn').onclick = () => call('refresh_stories').then(() => flash(`Refreshing ${scanWhat()} in the background…`, 'warn'));
$('fullScanBtn').onclick = () => call('full_scan_stories').then(() => flash(`Full scan: re-reading every chapter group of ${scanWhat()} in the background…`, 'warn'));
$('deepScanBtn').onclick = () => call('deep_scan_stories').then(() => flash(`Deep scan: re-reading everything in ${scanWhat()} in the background…`, 'warn'));
$('directBtn').onclick = async () => {
  $('directBtn').disabled = true;
  $('directText').textContent = 'Testing…';
  try {
    $('directText').textContent = await invoke('test_direct');
  } catch (e) {
    $('directText').textContent = String(e);
  } finally {
    $('directBtn').disabled = false;
  }
};
$('viewSort').innerHTML = Object.entries(SORTS).map(([k, [label]]) => `<option value="${k}">${label}</option>`).join('');
$('viewSort').onchange = () => changeView({ sort: $('viewSort').value, dir: SORTS[$('viewSort').value][2] });
$('viewDir').onclick = () => changeView({ dir: -view.dir });
$('viewFilter').onchange = () => changeView({ filter: $('viewFilter').value });
$('viewClear').onclick = clearSearch;
$('searchInput').oninput = () => changeView({ query: $('searchInput').value });
$('searchClear').onclick = () => { $('searchInput').value = ''; changeView({ query: '' }); $('searchInput').focus(); };
$('searchInput').onkeydown = (e) => {
  // Escape clears the search first; pressed again, it does what it always did.
  if (e.key !== 'Escape' || !$('searchInput').value) return;
  e.stopPropagation();
  $('searchClear').onclick();
};
$('shuffleBtn').onclick = () => {
  const on = !S.settings.shuffle;
  saveSettings({ shuffle: on }).then(() => flash(on ? (S.stories.some((s) => s.favorite) ? 'Shuffle on: favorites are read first, then the other novels in a random order' : 'Shuffle on: novels are picked in a random order each run') : 'Shuffle off: novels are read top to bottom', 'warn'));
};
$('importBtn').onclick = async () => {
  $('importBtn').disabled = true;
  $('importBtn').textContent = 'Importing…';
  try {
    const n = await call('import_bookmarks');
    flash(n ? `Added ${n} bookmarked stories (switched off; turn on the ones to read)` : 'No new bookmarks found', 'warn');
  } finally {
    $('importBtn').disabled = false;
    $('importBtn').textContent = 'Import from bookmarks';
  }
};
$('addForm').onsubmit = async (e) => {
  e.preventDefault();
  const v = $('addInput').value.trim();
  if (!v) return;
  const msg = await call('add_story', { input: v, title: null });
  $('addInput').value = '';
  clearSearch(); // so the new novel is in view
  if (msg) flash(msg, 'warn');
};

function saveSettings(patch) {
  const se = { ...S.settings, ...patch };
  return call('save_settings', { settings: se });
}
function readSettingsForm() {
  return {
    intervalValue: Math.max(1, parseInt($('intervalValue').value, 10) || 1),
    intervalUnit: $('intervalUnit').value,
    dwellSeconds: Math.min(120, Math.max(1, parseInt($('dwellSeconds').value, 10) || 6)),
    launchAtLogin: $('launchAtLogin').checked,
    startMinimized: $('startMinimized').checked,
    refreshOnStart: $('refreshOnStart').checked,
    resetCheck: $('resetCheck').checked,
    directMode: $('directMode').checked,
    notifications: $('notifications').checked,
    showReader: $('showReader').checked,
    fillGaps: $('fillGaps').checked,
  };
}
for (const id of ['intervalValue', 'intervalUnit', 'dwellSeconds', 'launchAtLogin', 'startMinimized', 'refreshOnStart', 'resetCheck', 'directMode', 'notifications', 'showReader', 'fillGaps']) {
  const el = $(id);
  el.addEventListener('focus', () => (editingSettings = true));
  el.addEventListener('blur', () => (editingSettings = false));
  el.addEventListener('change', () => saveSettings(readSettingsForm()));
}

for (const b of document.querySelectorAll('#appMode button')) {
  b.onclick = () => saveSettings({ appMode: b.dataset.mode });
}
$('autoUpdates').onchange = () => saveSettings({ manualUpdates: !$('autoUpdates').checked });
$('checkUpdatesBtn').onclick = async () => {
  $('checkUpdatesBtn').disabled = true;
  try { flash(await call('check_updates'), 'warn'); } finally { $('checkUpdatesBtn').disabled = false; }
};
$('signInBtn').onclick = () => call('sign_in');
$('signOutBtn').onclick = () => call('sign_out');
$('credSave').onclick = async () => {
  await call('save_credentials', { username: $('credUser').value, password: $('credPass').value });
  $('credPass').value = '';
  $('credUser').value = '';
};
$('credClear').onclick = () => call('clear_credentials');
$('quitBtn').onclick = () => call('quit');
document.addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f' && !grid && S && S.stories.length) {
    e.preventDefault();
    showTab('stories');
    $('searchInput').select();
    return;
  }
  if (e.key === 'Escape' && grid) return closeGrid();
  if (e.key === 'Escape' && MENU) return menuAction('hide');
  if (e.key === 'Escape' && S && S.settings.appMode !== 'window') invoke('hide_popup');
});

// The tray's right-click menu is this same page with an Open and Quit bar.
const MENU = !!window.__trayMenu;
document.documentElement.classList.toggle('menu', MENU);
const menuAction = (action) => invoke('overlay_action', { action }).catch(() => {});
$('menuOpen').onclick = () => menuAction('open');
$('menuQuit').onclick = () => call('quit');
if (MENU) {
  document.addEventListener('contextmenu', (e) => { if (!e.target.closest('input')) e.preventDefault(); });
  // The app hides the menu instead of closing it, and calls this then.
  window.__menuReset = () => {
    if (grid) closeGrid();
    $('searchInput').value = '';
    changeView({ query: '' });
    showTab('stories');
    $('tab-stories').scrollTop = document.querySelector('.app').scrollTop = 0;
  };
}

// -------------------------------------------------------------------- boot --
const pace = pacer(() => {
  render();
  if (grid) renderGrid();
}, 250, () => document.hidden);
function apply(snap) {
  S = snap;
  skew = snap.now - Date.now();
  pace.changed();
}
// Back from being minimized: catch up with what changed meanwhile.
const catchUp = () => { pace.flush(); tick(); };
document.addEventListener('visibilitychange', () => { if (!document.hidden) catchUp(); });
window.addEventListener('focus', catchUp);
// Bringing the app to the front, or clicking or typing in it, counts as
// seeing the new day: the tray's red diamond goes away.
const seen = () => {
  if (S && S.status && S.status.resetBadge != null) invoke('app_seen').catch(() => {});
};
window.addEventListener('focus', seen);
document.addEventListener('pointerdown', seen, true);
document.addEventListener('keydown', seen, true);
listen('state', (e) => apply(e.payload));
invoke('get_state').then(apply);
// The app checks this page is still running each time it's shown; a page
// that doesn't answer is reloaded (blank-window guard). While the window is on
// screen it also says whether it drew a frame.
window.__wwAlive = (shown) => {
  invoke('ui_alive').catch(() => {});
  if (!shown) return;
  catchUp();
  let drew = false;
  requestAnimationFrame(() => (drew = true));
  setTimeout(() => invoke('ui_drawn', { drew, visible: document.visibilityState === 'visible' }).catch(() => {}), 1000);
};
