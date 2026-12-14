// Tray popup. Plain JS, no framework: it only lives while the popup is open.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
let S = null; // latest snapshot
let skew = 0; // backend clock minus local clock
let editingSettings = false;
let editing = null; // slug whose start-chapter editor is open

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
    return await invoke(cmd, args);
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
    b.textContent = 'Paused. Nothing runs until you resume.';
  } else {
    b.className = 'banner hidden';
  }

  // Check-in
  const done = st.resetAtMs != null && st.checkinForReset === st.resetAtMs;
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
  const at = se.freeSweepAt || 10;
  const fe = $('freeTotal');
  fe.classList.toggle('hidden', !ft);
  fe.classList.toggle('ready', !allRedeemed && se.freeSweep && ft >= at);
  fe.textContent = `${ft} free chapter${ft === 1 ? '' : 's'} ready` +
    (allRedeemed ? ' · saved until the reset' : !se.freeSweep ? '' : ft >= at ? (st.running ? ' · using them now' : ' · using them on the next check') : ` · used automatically at ${at}`);

  // Phase
  let phase = 'Idle';
  if (st.running) phase = st.phase || 'Working…';
  else if (se.paused) phase = 'Paused';
  else if (st.lastRunMs) phase = `${st.lastResult || 'Last run'} · ${ago(st.lastRunMs)}`;
  $('phase').textContent = phase;
  $('phase').title = phase;
  $('runBtn').disabled = !!st.running;
  $('runBtn').textContent = st.running ? 'Running…' : 'Run now';
  $('pauseBtn').textContent = se.paused ? 'Resume' : 'Pause';

  renderStories(stories);
  if (!editingSettings) renderSettings();
  renderLog(st.log || []);
  tick();
}

// "2 free / 23h": how many chapters each countdown gives for this novel.
function perText(s) {
  return s.freePerPeriod ? `${s.freePerPeriod} free / ${s.freePeriodHours || 23}h` : '';
}

function renderStories(stories) {
  // Don't redraw under the user's typing.
  if (editing && document.activeElement && document.activeElement.classList.contains('s-edit-input')) return;
  const ul = $('stories');
  ul.innerHTML = '';
  $('emptyStories').classList.toggle('hidden', stories.length > 0);
  stories.forEach((s, i) => {
    const li = $('storyTpl').content.firstElementChild.cloneNode(true);
    li.classList.toggle('off', !s.enabled);
    const tt = li.querySelector('.s-title');
    tt.textContent = s.title || s.slug;
    tt.title = `Open ${s.chapterLabel || s.title || s.slug} in your browser`;
    tt.onclick = () => call('open_story', { slug: s.slug });
    const badge = li.querySelector('.badge');
    const status = s.chapterStatus === 'owned' ? 'owned' : s.chapterStatus === 'locked' ? (s.freeReady && !s.autoUnlockOn ? 'free' : 'locked') : '';
    badge.className = `badge ${status}`;
    badge.textContent = status === 'owned' ? 'Owned' : status === 'locked' ? 'Locked' : status === 'free' ? 'Free' : 'Not checked';
    const ch = li.querySelector('.s-chapter');
    ch.textContent = s.chapterLabel || 'Continue Reading';
    if (s.pinnedStart) ch.append(Object.assign(document.createElement('span'), { className: 'pin', textContent: ' •', title: 'Start chapter you picked' }));
    ch.title = `${s.chapterLabel || 'Continue Reading'}${s.pinnedStart ? ' (your pick)' : ''}. Click to change where this story starts`;
    const form = li.querySelector('.s-edit');
    const input = li.querySelector('.s-edit-input');
    const openEdit = () => {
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
    const per = li.querySelector('.s-per');
    per.textContent = perText(s);
    per.title = s.freePerPeriod ? `${s.freePerPeriod} free chapter${s.freePerPeriod > 1 ? 's' : ''} every ${s.freePeriodHours || 23} hours` : '';
    const free = li.querySelector('.s-free');
    free.dataset.at = s.freeAtMs || '';
    free.dataset.info = [s.freeInfo, s.freeStatus && `Novel page shows: ${s.freeStatus}`].filter(Boolean).join(' · ');
    free.dataset.ready = s.freeReady ? '1' : '';
    free.dataset.waiting = s.nextLocked ? '1' : '';
    free.dataset.n = s.freeReady ? (s.freeAvailable || s.freePerPeriod || '') : '';
    li.querySelector('.s-note').textContent = s.note || '';
    const en = li.querySelector('.s-enabled');
    en.checked = !!s.enabled;
    en.onchange = () => call('set_story_enabled', { slug: s.slug, enabled: en.checked });
    const up = li.querySelector('.s-up');
    up.disabled = i === 0;
    up.onclick = () => call('move_story', { slug: s.slug, up: true });
    li.querySelector('.s-remove').onclick = () => call('remove_story', { slug: s.slug });
    ul.append(li);
  });
}

function renderSettings() {
  const se = S.settings;
  $('intervalValue').value = se.intervalValue;
  $('intervalUnit').value = se.intervalUnit;
  $('dwellSeconds').value = se.dwellSeconds;
  $('launchAtLogin').checked = se.launchAtLogin;
  $('notifications').checked = se.notifications;
  $('showReader').checked = se.showReader;
  $('freeSweep').checked = se.freeSweep !== false;
  $('freeSweepLabel').textContent = `Use free chapters once ${se.freeSweepAt || 10} are ready`;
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

function renderLog(log) {
  const ul = $('log');
  ul.innerHTML = '';
  for (const e of [...log].reverse()) {
    const li = document.createElement('li');
    const t = document.createElement('time');
    t.textContent = fmtTime(e.at);
    t.title = new Date(e.at).toLocaleString();
    const m = document.createElement('span');
    m.className = e.level;
    m.textContent = e.msg;
    li.append(t, m);
    ul.append(li);
  }
  if (!log.length) ul.innerHTML = '<li><span></span><span class="muted">Nothing yet.</span></li>';
}

// Live countdowns (once a second, only while the popup is open).
function tick() {
  if (!S) return;
  const st = S.status;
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
  }
}
setInterval(tick, 1000);

// ----------------------------------------------------------------- actions --
document.querySelectorAll('.tab').forEach((t) => {
  t.onclick = () => {
    document.querySelectorAll('.tab').forEach((x) => x.classList.toggle('active', x === t));
    for (const name of ['stories', 'settings', 'activity']) $(`tab-${name}`).classList.toggle('hidden', name !== t.dataset.tab);
  };
});

$('runBtn').onclick = () => call('run_now');
$('pauseBtn').onclick = () => saveSettings({ paused: !S.settings.paused });
$('scanBtn').onclick = () => call('refresh_stories').then(() => flash('Refreshing stories in the background…', 'warn'));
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
    notifications: $('notifications').checked,
    showReader: $('showReader').checked,
    freeSweep: $('freeSweep').checked,
  };
}
for (const id of ['intervalValue', 'intervalUnit', 'dwellSeconds', 'launchAtLogin', 'notifications', 'showReader', 'freeSweep']) {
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
  if (e.key === 'Escape' && S && S.settings.appMode !== 'window') invoke('hide_popup');
});

// -------------------------------------------------------------------- boot --
function apply(snap) {
  S = snap;
  skew = snap.now - Date.now();
  render();
}
listen('state', (e) => apply(e.payload));
invoke('get_state').then(apply);
