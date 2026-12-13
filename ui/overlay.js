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
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function apply(snap) {
  S = snap;
  skew = (snap.now || Date.now()) - Date.now();
  const st = snap.status || {};
  const se = snap.settings || {};
  $('keys').textContent = st.keys != null ? Number(st.keys).toLocaleString() : '–';
  const checked = st.resetAtMs && st.checkinForReset === st.resetAtMs;
  const dot = $('dot');
  dot.className = `dot ${st.running ? 'run' : st.halted || st.loggedIn === false ? 'warn' : checked ? 'ok' : ''}`;
  $('headline').textContent = st.running
    ? st.phase || 'Working…'
    : st.halted ? 'Halted' : st.loggedIn === false ? 'Sign in needed' : se.paused ? 'Paused' : checked ? 'Checked in' : 'Check-in pending';
  const missions = st.missions || [];
  const total = Math.max(1, ...missions.map((m) => m.total || m.target || 0), missions.length ? 0 : se.chapterGoal || 10);
  const prog = Math.min(total, Math.max(0, ...missions.map((m) => (m.redeemed ? m.total || m.target : m.progress || 0))));
  $('fill').style.width = `${Math.min(100, (prog / total) * 100)}%`;
  const allRedeemed = missions.length > 0 && missions.every((m) => m.redeemed);
  $('progress').textContent = allRedeemed ? `${prog}/${total} · missions redeemed` : `${prog} / ${total} chapters today`;
  const ft = snap.freeTotal || 0;
  $('freeTotal').textContent = ft ? `${ft} free ${allRedeemed ? 'saved' : 'ready'}` : '';
  $('freeTotal').classList.toggle('ready', !allRedeemed && !!se.freeSweep && ft >= (se.freeSweepAt || 10));
  $('pauseBtn').textContent = se.paused ? 'Resume' : 'Pause';
  $('runBtn').disabled = !!st.running;

  const stories = snap.stories || [];
  $('empty').classList.toggle('hidden', stories.length > 0);
  $('list').innerHTML = stories
    .map((s, i) => {
      const status = s.chapterStatus === 'owned' ? 'owned' : s.chapterStatus === 'locked' ? (s.freeReady && !s.autoUnlockOn ? 'free' : 'locked') : '';
      const badge = status ? status.toUpperCase() : '–';
      return `<li class="${s.enabled ? '' : 'off'}" data-i="${i}">
        <span class="t">${esc(s.title || s.slug)}</span><span class="b ${status}">${badge}</span>
        <span class="c">${esc(s.chapterLabel || 'Not checked yet')}</span><span class="f" data-i="${i}"></span></li>`;
    })
    .join('');
  tick();
}

function tick() {
  if (!S) return;
  const r = (S.status || {}).resetAtMs;
  $('reset').textContent = r && r > now() ? `Resets in ${fmtDur(r - now())}` : '';
  const stories = S.stories || [];
  for (const el of document.querySelectorAll('.f')) {
    const s = stories[+el.dataset.i];
    if (!s) continue;
    let t = '';
    let ready = false;
    if (s.autoUnlockOn) t = 'Auto Unlock on';
    else if (s.freeReady) {
      const n = s.freeAvailable || s.freePerPeriod || 1;
      t = n > 1 ? `${n} free ready` : 'Free ready';
      ready = true;
    } else if (s.freeAtMs && s.freeAtMs > now()) t = fmtDur(s.freeAtMs - now());
    else if (s.freeAtMs) { t = 'Free ready'; ready = true; }
    el.textContent = t;
    el.classList.toggle('ready', ready);
  }
}

const act = (a) => invoke('overlay_action', { action: a }).catch(() => {});
$('openBtn').onclick = () => act('open');
$('list').onclick = () => act('open');
$('runBtn').onclick = () => invoke('run_now').catch(() => {});
$('pauseBtn').onclick = () => {
  if (S) invoke('save_settings', { settings: { ...S.settings, paused: !S.settings.paused } }).catch(() => {});
};
$('quitBtn').onclick = () => invoke('quit');
document.addEventListener('keydown', (e) => e.key === 'Escape' && act('hide'));
document.addEventListener('contextmenu', (e) => e.preventDefault());

listen('state', (e) => apply(e.payload));
invoke('get_state').then(apply);
setInterval(() => document.visibilityState === 'visible' && tick(), 1000);
