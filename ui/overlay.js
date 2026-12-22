// Right-click status overlay. Kept hidden between uses so it opens instantly.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
let S = null;
let skew = 0;
const now = () => Date.now() + skew;
const pad = (n) => String(n).padStart(2, '0');
function fmtDur(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 3600)}:${pad(Math.floor((s % 3600) / 60))}:${pad(s % 60)}`;
}
const fmtTime = (ms) => new Date(ms).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function apply(snap) {
  S = snap;
  skew = (snap.now || Date.now()) - Date.now();
  const st = snap.status || {};
  const se = snap.settings || {};
  $('keys').textContent = st.keys != null ? Number(st.keys).toLocaleString() : '–';

  const done = st.resetAtMs != null && st.checkinForReset === st.resetAtMs;
  $('checkin').className = `pill ${st.running ? 'run' : done ? 'ok' : ''}`;
  $('checkinText').textContent = st.running
    ? st.phase || 'Working…'
    : st.halted ? 'Halted' : st.loggedIn === false ? 'Sign in needed' : se.paused ? 'Paused'
    : done ? `Checked in${st.checkinAtMs ? ` ${fmtTime(st.checkinAtMs)}` : ''}` : 'Check-in pending';
  $('streak').textContent = st.streak ? `Streak ${st.streak}` : '';

  // Missions, as the rewards page shows them (2/2, 5/5, 10/10).
  const missions = st.missions && st.missions.length ? st.missions : [2, 5, 10].map((t) => ({ target: t, total: t, progress: 0 }));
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
  $('marks').innerHTML = missions
    .map((m) => {
      const t = goalOf(m);
      const p = m.redeemed ? t : Math.min(t, m.progress || 0);
      return `<div class="chip ${m.redeemed ? 'done' : m.canRedeem ? 'claim' : ''}"><b>${m.redeemed ? '✓' : m.canRedeem ? '★' : ''}</b><span>${p}/${t}</span></div>`;
    })
    .join('');

  const ft = snap.freeTotal || 0;
  const fe = $('freeTotal');
  fe.classList.toggle('hidden', !ft);
  fe.classList.toggle('ready', !allRedeemed);
  fe.textContent = `${ft} free chapter${ft === 1 ? '' : 's'} ready${allRedeemed ? ' · saved until the reset' : ''}`;

  $('pauseBtn').textContent = se.paused ? 'Resume' : 'Pause';
  $('runBtn').disabled = !!st.running;
  $('runBtn').textContent = st.running ? 'Running…' : 'Run now';

  const stories = snap.stories || [];
  $('empty').classList.toggle('hidden', stories.length > 0);
  $('list').innerHTML = stories
    .map((s, i) => {
      const cs = s.chapterStatus === 'owned' ? 'o' : s.chapterStatus === 'locked' ? (s.freeReady && !s.autoUnlockOn ? 'f' : 'l') : s.mapStatus || '';
      const m = /^\s*Chapter\s+(\d+(?:\s*\([^)]{1,8}\))?)/i.exec(s.chapterLabel || '');
      const cur = m ? `Ch. ${m[1]}` : s.chapterLabel || 'Not checked yet';
      const nextNum = m && /^\d+$/.test(m[1]) ? `Ch. ${+m[1] + 1}` : 'Next';
      const locked = s.nextLocked || s.nextStatus === 'l';
      const next = locked
        ? `${icon('l')}<span>${nextNum} · <span class="s-free" data-i="${i}"></span></span>`
        : s.nextStatus === 'o' || s.nextStatus === 'f'
          ? `${icon(s.nextStatus)}<span>${nextNum}${s.ownedAhead > 1 ? ` · <span class="good">${s.ownedAhead} ahead</span>` : ` · ${s.nextStatus === 'f' ? 'free' : 'owned'}`}</span>`
          : `<span class="s-free" data-i="${i}"></span>`;
      const f = s.chaptersFree, o = s.chaptersOwned, l = s.chaptersLocked;
      const n = (f || 0) + (o || 0) + (l || 0);
      const p = n ? Math.round(((f + o) / n) * 100) : 0;
      const pct = n ? `<span class="s-pct" title="${p}% of the novel is yours"><span class="sb"><i class="bf" style="width:${(f / n) * 100}%"></i><i class="bo" style="width:${(o / n) * 100}%"></i></span><b>${p}%</b></span>` : '';
      return `<li class="story ${s.enabled ? '' : 'off'}" title="${esc(s.title || s.slug)}">
        <span class="s-cover" data-cover="${esc(s.slug)}" style="${coverBg(s)}">${coverInner(s)}</span>
        <div class="s-novel"><div class="s-line">${s.favorite ? '<span class="fav" title="Favorite: read first">★</span>' : ''}<span class="s-title" data-slug="${esc(s.slug)}" title="Open in your browser">${esc(s.title || s.slug)}</span></div></div>
        <div class="s-main">
          <div class="s-line">${icon(cs)}<span class="s-chapter"><b>${esc(cur)}</b></span></div>
          <div class="s-line s-next">${next}<span class="ov-pct">${pct}</span></div>
        </div></li>`;
    })
    .join('');
  loadCovers(stories);
  tick();
}

const OK = '<svg viewBox="0 0 12 12"><path d="M2.5 6.3l2.3 2.2 4.7-5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const LOCK = '<svg viewBox="0 0 12 12"><rect x="2.5" y="5.5" width="7" height="5" rx="1.2" fill="currentColor"/><path d="M4 5.5V4a2 2 0 0 1 4 0v1.5" fill="none" stroke="currentColor" stroke-width="1.4"/></svg>';
const icon = (k) => (k === 'o' ? `<span class="ic own">${OK}</span>` : k === 'f' ? `<span class="ic free">${OK}</span>` : k === 'l' ? `<span class="ic lock">${LOCK}</span>` : '');
let covers = {};
let coverKey = '';
function hue(slug) { let h = 0; for (const c of slug) h = (h * 31 + c.charCodeAt(0)) % 360; return h; }
const coverBg = (s) => (covers[s.slug] ? 'background:#111' : `background:linear-gradient(160deg, hsl(${hue(s.slug)} 55% 50%), hsl(${(hue(s.slug) + 30) % 360} 55% 22%))`);
const coverInner = (s) => (covers[s.slug] ? `<img alt="" src="${covers[s.slug]}">` : esc((s.title || s.slug).split(/\s+/).map((w) => w[0]).join('').slice(0, 2).toUpperCase()));
async function loadCovers(stories) {
  const key = stories.map((s) => `${s.slug}:${s.coverFile || ''}`).join('|');
  if (key === coverKey) return;
  coverKey = key;
  try { covers = await invoke('story_covers'); } catch (_) { covers = {}; }
  for (const el of document.querySelectorAll('[data-cover]')) {
    const s = stories.find((x) => x.slug === el.dataset.cover);
    if (s) { el.setAttribute('style', coverBg(s)); el.innerHTML = coverInner(s); }
  }
}

function tick() {
  if (!S) return;
  renderPlan(S, now(), fmtTime);
  const r = (S.status || {}).resetAtMs;
  $('reset').textContent = r && r > now() ? `Resets in ${fmtDur(r - now())}` : '';
  const stories = S.stories || [];
  for (const el of document.querySelectorAll('.s-free')) {
    const s = stories[+el.dataset.i];
    if (!s) continue;
    let t = '';
    let ready = false;
    if (s.autoUnlockOn) t = 'Auto Unlock on';
    else if (s.freeReady) {
      const n = s.freeAvailable || s.freePerPeriod || 1;
      t = n > 1 ? `${n} free ready` : 'Free ready';
      ready = true;
    } else if (s.freeAtMs && s.freeAtMs > now()) t = s.nextLocked || s.nextStatus === 'l' ? fmtDur(s.freeAtMs - now()) : `Free in ${fmtDur(s.freeAtMs - now())}`;
    else if (s.freeAtMs) { t = 'Free ready'; ready = true; }
    el.textContent = t;
    el.classList.toggle('ready', ready);
  }
}

const act = (a) => invoke('overlay_action', { action: a }).catch(() => {});
$('openBtn').onclick = () => act('open');
$('list').onclick = (e) => {
  const t = e.target.closest && e.target.closest('.s-title');
  if (t) invoke('open_story', { slug: t.dataset.slug }).catch(() => {});
  else act('open');
};
$('runBtn').onclick = () => invoke('run_now').catch(() => {});
onPick((n) => {
  if (S) invoke('save_settings', { settings: { ...S.settings, readUpTo: n } }).catch(() => {});
});
$('pauseBtn').onclick = () => {
  if (S) invoke('save_settings', { settings: { ...S.settings, paused: !S.settings.paused } }).catch(() => {});
};
$('quitBtn').onclick = () => invoke('quit');
document.addEventListener('keydown', (e) => e.key === 'Escape' && act('hide'));
document.addEventListener('contextmenu', (e) => e.preventDefault());

// Bringing the app to the front, or clicking or typing in it, counts as
// seeing the new day: the tray's red dot goes away.
const seen = () => {
  if (S && S.status && S.status.resetBadge != null) invoke('app_seen').catch(() => {});
};
window.addEventListener('focus', seen);
document.addEventListener('pointerdown', seen, true);
document.addEventListener('keydown', seen, true);
listen('state', (e) => apply(e.payload));
invoke('get_state').then(apply);
setInterval(tick, 1000);
// The app checks this page is still running each time it's shown; a page
// that doesn't answer is reloaded (blank-window guard).
window.__wwAlive = () => invoke('ui_alive').catch(() => {});
