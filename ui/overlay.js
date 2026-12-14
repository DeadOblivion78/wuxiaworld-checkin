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
  fe.classList.toggle('ready', !allRedeemed && !!se.freeSweep && ft >= (se.freeSweepAt || 10));
  fe.textContent = `${ft} free chapter${ft === 1 ? '' : 's'} ready${allRedeemed ? ' · saved until the reset' : ''}`;

  $('pauseBtn').textContent = se.paused ? 'Resume' : 'Pause';
  $('runBtn').disabled = !!st.running;
  $('runBtn').textContent = st.running ? 'Running…' : 'Run now';

  const stories = snap.stories || [];
  $('empty').classList.toggle('hidden', stories.length > 0);
  $('list').innerHTML = stories
    .map((s, i) => {
      const status = s.chapterStatus === 'owned' ? 'owned' : s.chapterStatus === 'locked' ? (s.freeReady && !s.autoUnlockOn ? 'free' : 'locked') : '';
      const badge = status === 'owned' ? 'Owned' : status === 'locked' ? 'Locked' : status === 'free' ? 'Free' : 'Not checked';
      return `<li class="story ${s.enabled ? '' : 'off'}" title="${esc(s.title || s.slug)}">
        <div class="s-main">
          <div class="s-line"><span class="s-title" data-slug="${esc(s.slug)}" title="Open in your browser">${esc(s.title || s.slug)}</span><span class="badge ${status}">${badge}</span></div>
          <div class="s-line sub"><span class="s-chapter">${esc(s.chapterLabel || 'Not checked yet')}</span><span class="s-per">${esc(s.freePerPeriod ? `${s.freePerPeriod} free / ${s.freePeriodHours || 23}h` : '')}</span><span class="s-free" data-i="${i}"></span></div>
        </div></li>`;
    })
    .join('');
  tick();
}

function tick() {
  if (!S) return;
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
    } else if (s.freeAtMs && s.freeAtMs > now()) t = `${s.nextLocked ? 'Next free in' : 'Free in'} ${fmtDur(s.freeAtMs - now())}`;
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
$('pauseBtn').onclick = () => {
  if (S) invoke('save_settings', { settings: { ...S.settings, paused: !S.settings.paused } }).catch(() => {});
};
$('quitBtn').onclick = () => invoke('quit');
document.addEventListener('keydown', (e) => e.key === 'Escape' && act('hide'));
document.addEventListener('contextmenu', (e) => e.preventDefault());

listen('state', (e) => apply(e.payload));
invoke('get_state').then(apply);
setInterval(tick, 1000);
