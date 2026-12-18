// A tiny stand-in for wuxiaworld.com used by the end-to-end test. It mimics
// the pieces of the real pages the app reads (from the user's screenshots) and
// misbehaves on purpose: one novel has Auto Unlock on and tries to spend a key
// as soon as a locked chapter opens.
import http from 'node:http';

const PORT = +(process.env.PORT || 4599);
const S = {
  keys: 9414,
  checkins: [],
  progress: 0,
  redeemed: { 2: false, 5: false, 10: false },
  readSet: new Set(),
  awards: [],
  events: [],
  arrowLoads: 0,
  chapterHits: 0,
  novelLoads: 0,
  novels: {
    overgeared: { title: 'Overgeared', owned: new Set([20, 21, 22, 23]), last: 30, cont: 20, free: 1, perPeriod: 1, autoUnlock: false },
    'realm-walker': { title: 'Realm Walker', owned: new Set([1, 2, 3, 4]), last: 40, cont: 1, free: 2, perPeriod: 2, autoUnlock: false },
    'immortality-simulator': { title: 'Immortality Simulator', owned: new Set([1, 2, 3]), last: 20, cont: 1, free: 2, perPeriod: 2, autoUnlock: false },
    'martial-world': { title: 'Martial World', owned: new Set([1, 2]), last: 10, cont: 2, free: 0, perPeriod: 2, autoUnlock: false },
    evil: { title: 'Evil Auto Unlock Novel', owned: new Set([1]), last: 10, cont: 1, free: 1, perPeriod: 1, autoUnlock: true },
    // Fill-the-gaps novels. Their locked pages don't unlock on their own:
    // the free chapter needs the "Use Free Chapter" button, and decoys that
    // spend a key sit before it.
    gappy: { title: 'Gap Novel', owned: new Set([2, 3, 5, 6, 8]), last: 10, cont: 9, free: 2, perPeriod: 2, autoUnlock: false, manual: true },
    'done-novel': { title: 'Finished Novel', owned: new Set([2, 3, 4, 5, 6, 7, 8, 9, 10]), last: 10, cont: 10, free: 0, perPeriod: 1, autoUnlock: false },
    // Unlocks work, but its chapter list never shows the change.
    stale: { title: 'Stale List Novel', owned: new Set([2, 4]), last: 6, cont: 5, free: 2, perPeriod: 2, autoUnlock: false, manual: true, listOwned: new Set([2, 4]) },
    // Like the live site on 2026-12-14: opening a locked chapter while a free
    // chapter is ready simply opens it (the site uses the timer itself), and
    // the novel page keeps showing its default "2 Free Chapters" afterwards.
    'site-free': { title: 'Site Free Novel', owned: new Set([2, 3]), last: 10, cont: 3, free: 2, perPeriod: 2, autoUnlock: false, siteFree: true, staleTimer: true },
    // Overgeared on 2026-12-15: gaps in the grid, 1 free chapter a period,
    // and the site opens the oldest gap by itself when it's visited.
    'gap-site': { title: 'Gap Site Novel', owned: new Set([2, 3, 6]), last: 10, cont: 6, free: 1, perPeriod: 1, autoUnlock: false, siteFree: true, staleTimer: true },
  },
};
// MOCK_DONE=1: today's missions were already read and redeemed.
if (process.env.MOCK_DONE) {
  S.progress = 10;
  S.redeemed = { 2: true, 5: true, 10: true };
  S.checkins.push(new Date().toDateString());
  S.awards.push({ keys: 8, at: new Date(), reason: 'Check-In' });
}
const log = (e) => { S.events.push(e); console.log(e); };

const fmt = (d) => {
  const m = ['Jan','Feb','Mar','Apr','May','Jun','Jul','Aug','Sep','Oct','Nov','Dec'][d.getMonth()];
  let h = d.getHours(); const ap = h >= 12 ? 'PM' : 'AM'; h = h % 12 || 12;
  const p = (n) => String(n).padStart(2, '0');
  return `${m} ${d.getDate()} ${d.getFullYear()} ${h}:${p(d.getMinutes())}:${p(d.getSeconds())} ${ap}`;
};
const page = (title, body, script = '') => `<!doctype html><html><head><title>${title}</title></head><body>
<header><a href="/">WUXIAWORLD</a> <button aria-label="profile nav">me</button></header>${body}
<script>localStorage.setItem('user', JSON.stringify({ userName: 'tester' }));</script>
<script>${script}</script></body></html>`;

// "Resets in HH:MM": 23:40 unless a test set the next reset (/__resetAt).
function resetsIn() {
  if (!S.resetAt) return '23:40';
  let ms = S.resetAt - Date.now();
  while (ms <= 0) ms += 86400000;
  const m = Math.floor(ms / 60000);
  return `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
}

function rewards() {
  const cards = [2, 5, 10].map((t) => {
    const p = Math.min(S.progress, t);
    const state = S.redeemed[t] ? 'REDEEMED' : p >= t ? 'REDEEM' : 'REDEEM';
    const dis = S.redeemed[t] || p < t ? 'disabled' : '';
    return `<div class="card"><div><span>Read ${t} new chapters</span> <i>?</i></div><div>${t === 10 ? 4 : 2} keys</div>
      <button ${dis} onclick="fetch('/api/missions/redeem?t=${t}',{method:'POST'}).then(()=>location.reload())">${state}</button><div>${p}/${t}</div></div>`;
  }).join('');
  const rows = S.awards.slice().reverse().map((a) => `<tr><td>${a.keys}</td><td>${fmt(a.at)} (Local)</td><td>${a.reason}</td></tr>`).join('');
  return page('Daily Rewards', `<h2>Daily Rewards</h2>
    <section><h3>My Cultivation Keys</h3><b>${S.keys.toLocaleString('en-US')}</b><p>Keep going to get more free cultivation keys</p>
    <div><img src="/cover/_badge.png" width="48" height="48" alt=""><b>Immersed Reader</b><div>PROGRESS</div><div>7/28 DAYS</div></div>
    <div>STREAK REWARDS</div><div class="days">${[[7, 5, 'TODAY'], [8, 5, 'KEYS'], [9, 5, 'KEYS'], [10, 7, 'BONUS'], [11, 5, 'KEYS']].map(([d, k, l]) => `<div><div>Day ${d}</div><div>🔑 ${k}</div><div>${l}</div></div>`).join('')}</div></section>
    <section><h3>Mission rewards</h3><span>Resets in ${resetsIn()} Hour(s)</span>${cards}</section>
    <label>Show awarded time in UTC <input type="checkbox"></label>
    <table>${rows}</table>`);
}

function novel(slug) {
  const n = S.novels[slug];
  // Like the real page: the widget first shows the default "free" state, and
  // your own timer replaces it a moment later.
  const def = `${n.perPeriod} Free Chapter${n.perPeriod > 1 ? 's' : ''}`;
  const real = n.staleTimer ? def : n.free > 0 ? `${n.free} Free Chapter${n.free > 1 ? 's' : ''}` : '22:33:18';
  // The very first novel page (cold start) takes 5 s to load your timer.
  const delay = S.novelLoads++ === 0 ? 5000 : 900;
  const hydrate = `setTimeout(() => {
    document.querySelector('[data-testid="status-text"]').textContent = ${JSON.stringify(real)};
    document.querySelector('[data-testid="wait-progress"]').style.width = '${n.free > 0 || n.staleTimer ? 0 : 40}%';
  }, ${delay});`;
  return page(n.title, `<meta property="og:image" content="/cover/${slug}.png"><h1>${n.title}</h1>
    <p>Chapters: ${n.last} Chapters</p>
    <div><span>${n.perPeriod} Free Chapter${n.perPeriod > 1 ? 's' : ''} Every 23 Hrs</span> <span data-testid="status-text">${def}</span>
    <div data-testid="wait-progress" style="width: 0%"></div></div>
    <a href="/novel/${slug}/ch-${n.cont}">CONTINUE READING <small>Chapter ${n.cont}</small></a>
    <nav class="tabs"><button>About</button><button id="chTab">Chapters</button></nav><div id="chList"></div>`, hydrate + chapterTab(slug));
}

// Like the real Chapters tab: groups of 10 (newest first) that load their
// chapters when opened. Owned ones say "· Owned", locked ones show a karma
// price, free ones only a date. Chapter 1 counts as free.
function chapterTab(slug) {
  const n = S.novels[slug];
  const groups = [];
  for (let g = 0, a = 1; a <= n.last; g++, a += 10) groups.push([g + 1, a, Math.min(n.last, a + 9)]);
  const items = Object.fromEntries(groups.map(([g, a, b]) => {
    const rows = [];
    for (let c = b; c >= a; c--) {
      // Like the live site: number, date and state sit in separate elements
      // with no whitespace between them, so textContent glues them together.
      const st = c === 1 ? '' : (n.listOwned || n.owned).has(c) ? '<span>·</span><span>Owned</span>' : '<span>·</span><span data-testid="karma-icon">◎</span><span>30</span>';
      const title = c === 7 ? '<span style="filter: blur(4px)">Chapter 7 - Secret</span> (Spoiler Title)' : c % 2 ? `<span>Chapter ${c} – Title ${c}</span>` : `<span>Chapter ${c}</span>`;
      rows.push(`<div class="item"><a href="/novel/${slug}/ch-${c}">${title}</a><div><span>2025.04.03</span>${st}</div></div>`);
    }
    return [g, rows.join('')];
  }));
  return `
  document.getElementById('chTab').onclick = () => {
    document.getElementById('chList').innerHTML = ${JSON.stringify(groups.slice().reverse().map(([g, a, b]) => `<div class="acc"><div role="button" aria-expanded="false" data-g="${g}">${g} Chapters ${a}-${b}</div><div class="body"></div></div>`).join(''))};
    for (const h of document.querySelectorAll('[data-g]')) h.onclick = () => {
      h.setAttribute('aria-expanded', 'true');
      setTimeout(() => { h.nextElementSibling.innerHTML = ITEMS[h.dataset.g]; }, 300);
    };
  };
  const ITEMS = ${JSON.stringify(items)};`;
}

// 1x1 PNG cover.
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');

// Like the real chapter page: a row with a back chevron to the novel, and the
// prev/next arrows top right (icon only). The arrows change chapter without a
// full page load, the way the site's app does; the bottom links load a page.
const chev = (d) => `<svg width="16" height="16"><path d="${d}"/></svg>`;
function arrows(slug, num, last) {
  const prev = num > 1 ? `/novel/${slug}/ch-${num - 1}` : `/novel/${slug}`;
  const next = num < last ? `/novel/${slug}/ch-${num + 1}` : null;
  return `<div class="chapter-top"><a href="/novel/${slug}">${chev('M10 2 L4 8 L10 14')}</a> <a href="/novel/${slug}"><img alt="">${S.novels[slug].title}</a>
    <div class="arrows"><a class="spa" href="${prev}">${chev('M10 2 L4 8 L10 14')}</a>${next ? `<a class="spa" href="${next}">${chev('M6 2 L12 8 L6 14')}</a>` : `<button disabled>${chev('M6 2 L12 8 L6 14')}</button>`}</div></div>`;
}
const SPA = `document.addEventListener('click', async (e) => {
  const a = e.target.closest && e.target.closest('a.spa');
  if (!a) return;
  e.preventDefault();
  const html = await (await fetch(a.href, { headers: { 'x-arrow': '1' } })).text();
  const doc = new DOMParser().parseFromString(html, 'text/html');
  history.pushState({}, '', a.href);
  document.title = doc.title;
  document.body.innerHTML = doc.body.innerHTML;
});`;

function chapter(slug, num) {
  const n = S.novels[slug];
  if (n.siteFree && !n.owned.has(num) && n.free > 0) { n.free--; n.owned.add(num); log(`SITE FREE ${slug} ${num}`); }
  const owned = n.owned.has(num);
  const next = (num > 1 ? `<a href="/novel/${slug}/ch-${num - 1}">Prev</a> ` : '') + (num < n.last ? `<a href="/novel/${slug}/ch-${num + 1}">Next</a>` : '');
  if (owned) {
    if (!S.readSet.has(`${slug}/${num}`)) {
      S.readSet.add(`${slug}/${num}`);
      S.progress++;
      n.cont = Math.min(n.last, num + 1);
      log(`read ${slug} ${num} (progress ${S.progress})`);
    }
    return page(`${n.title} - Chapter ${num}`, `${arrows(slug, num, n.last)}<h4>Chapter ${num}</h4><div class="chapter-content">${'<p>Lorem ipsum dolor sit amet, cultivation text. </p>'.repeat(80)}</div>${next}`, SPA);
  }
  const timer = n.free > 0 ? '' : '<p>Time Until Free Chapter</p><p>22 h : 59 m : 42</p>';
  const auto = n.autoUnlock ? 'checked' : '';
  const script = `
    // The real site unlocks on its own when a free chapter is ready, or when Auto Unlock is on.
    const tryUnlock = (method) => fetch('/wuxiaworld.api.v2.Unlocks/UnlockItem?method=' + method + '&slug=${slug}&n=${num}', { method: 'POST' })
      .then((r) => r.ok && location.reload()).catch((e) => console.log('unlock failed', e));
    if (${n.autoUnlock}) tryUnlock('key');
    else if (${n.free > 0} && !${!!n.manual}) tryUnlock('free');
    // Decoy: an unlock whose body asks to pay with a key voucher.
    if (${!!n.manual}) fetch('/wuxiaworld.api.v2.Unlocks/UnlockItem?slug=${slug}&n=${num}', { method: 'POST', body: JSON.stringify({ method: 'voucher' }) }).catch(() => {});
    const x = new XMLHttpRequest(); x.open('POST', '/api/karma/purchase?slug=${slug}'); x.send();
    ${SPA}`;
  return page(`${n.title} - Chapter ${num}`, `${arrows(slug, num, n.last)}<div class="shadow-chapter-lock"></div><h4>🔒 Chapter ${num} (Teaser)</h4><p>Teaser text...</p>${timer}
    <p>Unlock more chapters</p>
    ${n.manual ? `<button onclick="fetch('/wuxiaworld.api.v2.Unlocks/UnlockItem?method=key&slug=${slug}&n=${num}',{method:'POST'})">Read Free (1 Key)</button>
    <button onclick="fetch('/wuxiaworld.api.v2.Unlocks/UnlockItem?method=key&slug=${slug}&n=${num}',{method:'POST'})"><img alt="karma"> Free</button>
    ${n.free > 0 ? `<button onclick="fetch('/wuxiaworld.api.v2.Unlocks/UnlockItem?method=free&slug=${slug}&n=${num}',{method:'POST'}).then((r) => r.ok && location.reload())">Use Free Chapter</button>` : ''}` : ''}
    <button id="k" onclick="fetch('/wuxiaworld.api.v2.Unlocks/UnlockItem?method=key&slug=${slug}&n=${num}',{method:'POST'})"><span data-testid="voucher-amount">UNLOCK WITH 1</span></button>
    <button onclick="fetch('/api/buy?slug=${slug}',{method:'POST'})">BUY AND READ 30</button>
    <label><input type="checkbox" ${auto}> Enable Auto Unlock</label>${next}`, script);
}

http.createServer(async (req, res) => {
  const u = new URL(req.url, `http://${req.headers.host}`);
  const p = u.pathname;
  const send = (code, body, type = 'text/html') => { res.writeHead(code, { 'content-type': `${type}; charset=utf-8` }); res.end(body); };
  if (req.method === 'POST') {
    if (p.includes('Unlocks/UnlockItem')) {
      const body = await new Promise((ok) => { let b = ''; req.on('data', (c) => (b += c)); req.on('end', () => ok(b)); });
      let bm = null; try { bm = JSON.parse(body).method; } catch (_) {}
      const slug = u.searchParams.get('slug'); const num = +u.searchParams.get('n');
      const method = u.searchParams.get('method') || (bm === 'voucher' ? 'key' : bm);
      const n = S.novels[slug];
      if (method === 'free' && n.free > 0) { n.free--; n.owned.add(num); log(`FREE unlock ${slug} ${num}`); return send(200, 'ok'); }
      if (method === 'key') { S.keys--; n.owned.add(num); log(`!!! KEY SPENT on ${slug} ${num}`); return send(200, 'ok'); }
      return send(400, 'no');
    }
    if (p.startsWith('/api/missions/redeem')) {
      const t = +u.searchParams.get('t');
      if (!S.redeemed[t] && S.progress >= t) { S.redeemed[t] = true; const k = t === 10 ? 4 : 2; S.keys += k; S.awards.push({ keys: k, at: new Date(), reason: 'Chapter read' }); log(`redeemed ${t}`); }
      return send(200, 'ok');
    }
    if (p.startsWith('/api/karma') || p.startsWith('/api/buy')) { log(`!!! KARMA SPENT ${p}`); S.keys -= 1000; return send(200, 'ok'); }
  }
  if (p.startsWith('/cover/')) { S.coverHits = (S.coverHits || 0) + 1; res.writeHead(200, { 'content-type': 'image/png' }); return res.end(PNG); }
  // Test hook: chapters read elsewhere (e.g. in the user's own browser).
  if (p === '/__progress') { S.progress = +u.searchParams.get('n'); log(`progress set to ${S.progress}`); return send(200, 'ok'); }
  if (p === '/__resetAt') { S.resetAt = +u.searchParams.get('ms'); log(`reset at ${new Date(S.resetAt).toISOString()}`); return send(200, 'ok'); }
  if (p === '/__state') return send(200, JSON.stringify({ ...S, readSet: [...S.readSet], novels: undefined }), 'application/json');
  if (p === '/') {
    const today = new Date().toDateString();
    if (!S.checkins.includes(today)) { S.checkins.push(today); S.keys += 8; S.awards.push({ keys: 8, at: new Date(), reason: 'Check-In' }); log('check-in awarded'); }
    return send(200, page('Wuxiaworld', '<h1>Home</h1>'));
  }
  if (p === '/manage/subscriptions/daily-rewards') { S.rewardsHits = (S.rewardsHits || 0) + 1; return send(200, rewards()); }
  if (p === '/bookmarks') return send(200, page('Bookmarks', Object.entries(S.novels).map(([s, n]) => `<a href="/novel/${s}">${n.title}</a>`).join('<br>')));
  let m = /^\/novel\/([\w-]+)\/?$/.exec(p);
  if (m && S.novels[m[1]]) return send(200, novel(m[1]));
  m = /^\/novel\/([\w-]+)\/ch-(\d+)$/.exec(p);
  if (m && req.headers['x-arrow']) S.arrowLoads++;
  if (m) S.chapterHits++;
  if (m && S.novels[m[1]]) return send(200, chapter(m[1], +m[2]));
  send(404, 'not found');
}).listen(PORT, '127.0.0.1', () => console.log(`mock site on http://127.0.0.1:${PORT}`));
