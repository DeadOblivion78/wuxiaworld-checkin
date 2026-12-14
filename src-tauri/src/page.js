// Injected into every page the reader and sign-in windows load, before the
// site's own scripts run. Two jobs:
//   1. SAFETY GUARD: make it impossible for this window to spend keys or karma.
//   2. TOOLKIT: small read-only probes the Rust side calls with eval().
(() => {
  if (window.__ww) return;

  // ---------------------------------------------------------------- guard --
  // Requests that can spend anything are refused outright, always.
  const ALWAYS_BLOCK = /(purchase|buy|checkout|payment|billing\/|autounlock|auto-unlock|spend|karma\/(?!get))/i;
  // Unlock requests are refused unless this exact page load was armed for a
  // *free* timed unlock (the app checks the free timer and the key balance
  // before and after). Read-only calls (GetX, ListX, ...) are let through.
  const UNLOCK = /unlock/i;
  const READ_ONLY = /\/(get|list|search|count|check|has|is)[a-z]*\/?(\?.*)?$/i;

  const start = Date.now();
  const armedPath = location.hash === '#ww-free-unlock' ? location.pathname : null;
  const isArmed = () => armedPath !== null && location.pathname === armedPath && Date.now() - start < 45000;

  const blocked = [];
  const allowedUnlocks = [];

  // An armed page load may send at most this many unlock requests: one free
  // unlock (plus one retry the site may make). Anything past that is refused,
  // so one armed load can never unlock a run of chapters.
  const ARMED_UNLOCKS = 2;
  // An unlock request that names a paid method is refused even when armed.
  const PAID_METHOD = /(voucher|karma|coin|method=key\b|[?&](type|method|currency)=(key|keys|paid)\b|"(type|method|currency)"\s*:\s*"(key|keys|voucher|karma|paid)")/i;
  function bodyText_(body) {
    try {
      if (body == null) return '';
      if (typeof body === 'string') return body;
      if (body instanceof URLSearchParams) return body.toString();
      if (body instanceof ArrayBuffer) return new TextDecoder('utf-8', { fatal: false }).decode(new Uint8Array(body));
      if (ArrayBuffer.isView(body)) return new TextDecoder('utf-8', { fatal: false }).decode(body);
    } catch (_) {}
    return '';
  }

  function verdict(url, body) {
    const u = String(url || '');
    if (ALWAYS_BLOCK.test(u)) return 'block';
    if (UNLOCK.test(u) && !READ_ONLY.test(u)) {
      if (!isArmed()) return 'block';
      if (PAID_METHOD.test(u) || PAID_METHOD.test(bodyText_(body))) return 'block';
      if (allowedUnlocks.length >= ARMED_UNLOCKS) return 'block';
      allowedUnlocks.push(u);
      return 'allow';
    }
    return 'allow';
  }
  function note(u) { blocked.push(String(u).slice(0, 200)); }

  // Wrap fetch with a plain assignment (no locked properties the site could
  // trip over). If the site later swaps in its own fetch, wrap that one too.
  function wrapFetch(inner) {
    const guarded = function (input, init) {
      const url = typeof input === 'string' ? input : (input && input.url) || String(input);
      if (verdict(url, init && init.body) === 'block') {
        note(url);
        return Promise.reject(new TypeError('Blocked by Wuxiaworld Check-In: this app never spends keys or karma.'));
      }
      return inner.apply(this, arguments);
    };
    guarded.__wwGuard = true;
    return guarded;
  }
  window.fetch = wrapFetch(window.fetch);
  setInterval(() => {
    if (typeof window.fetch === 'function' && !window.fetch.__wwGuard) window.fetch = wrapFetch(window.fetch);
  }, 200);

  const XHR = XMLHttpRequest.prototype;
  const origOpen = XHR.open;
  const origSend = XHR.send;
  XHR.open = function (method, url) {
    this.__wwUrl = url;
    this.__wwBlocked = false;
    // Unlock requests are judged in send(), where the body is known.
    if (ALWAYS_BLOCK.test(String(url || '')) || (UNLOCK.test(String(url || '')) && !READ_ONLY.test(String(url || '')) && !isArmed())) {
      this.__wwBlocked = true;
      note(url);
    }
    return origOpen.apply(this, arguments);
  };
  XHR.send = function (body) {
    if (!this.__wwBlocked && UNLOCK.test(String(this.__wwUrl || '')) && verdict(this.__wwUrl, body) === 'block') {
      this.__wwBlocked = true;
      note(this.__wwUrl);
    }
    if (this.__wwBlocked) {
      setTimeout(() => { try { this.dispatchEvent(new ProgressEvent('error')); } catch (_) {} }, 0);
      return;
    }
    return origSend.apply(this, arguments);
  };
  if (navigator.sendBeacon) {
    const origBeacon = navigator.sendBeacon.bind(navigator);
    // Never an unlock by beacon, armed or not.
    navigator.sendBeacon = (url, data) => (verdict(url, data) === 'block' || UNLOCK.test(String(url || '')) ? (note(url), false) : origBeacon(url, data));
  }

  // Clicks on anything that spends (or turns on auto-spending) are swallowed,
  // whether a person or a script makes them.
  const DANGER = /(unlock\s*with|buy\s*and\s*read|\bbuy\b|purchase|subscribe|auto\s*-?\s*unlock|karma\s*shop|unlock\s*more|champion)/i;
  function dangerous(target) {
    if (!(target instanceof Element)) return false;
    const el = target.closest('button, a, [role="button"], [role="switch"], [role="checkbox"], label, input');
    if (!el) return false;
    if (el.tagName !== 'A' && el.querySelector && el.querySelector('[data-testid="voucher-amount"], [data-testid="karma-icon"]')) return true;
    const text = `${el.innerText || ''} ${el.value || ''} ${el.getAttribute('aria-label') || ''}`;
    if (DANGER.test(text)) return true;
    // A checkbox/switch whose label mentions auto unlock.
    const label = el.closest('label') || (el.id && document.querySelector(`label[for="${CSS.escape(el.id)}"]`));
    return !!(label && DANGER.test(label.innerText || ''));
  }
  for (const type of ['click', 'auxclick', 'mousedown', 'mouseup', 'pointerdown', 'pointerup', 'touchstart', 'touchend', 'keydown', 'change']) {
    window.addEventListener(type, (e) => {
      if (type === 'keydown' && e.key !== 'Enter' && e.key !== ' ') return;
      if (dangerous(e.target)) {
        e.preventDefault();
        e.stopImmediatePropagation();
        note(`click:${(e.target.innerText || '').slice(0, 40)}`);
      }
    }, true);
  }

  // -------------------------------------------------------------- toolkit --
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const clean = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const text = (el) => clean(el && (el.innerText || el.textContent));
  const bodyText = () => (document.body ? document.body.innerText || '' : '');
  async function waitFor(fn, timeout = 20000, step = 250) {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      try { const v = fn(); if (v) return v; } catch (_) {}
      await sleep(step);
    }
    return null;
  }
  const hms = (h, m, s) => ((+h * 60 + +m) * 60 + +s) * 1000;

  // Keep timers and lazy content running when the reader window is off-screen.
  try {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' });
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
  } catch (_) {}

  function loginState() {
    try {
      const u = JSON.parse(localStorage.getItem('user') || 'null');
      const name = u && (u.userName || u.username || u.name || (u.profile && u.profile.name));
      if (name) return { loggedIn: true, userName: String(name) };
    } catch (_) {}
    return { loggedIn: false, userName: null };
  }

  const MONTHS = { jan: 0, feb: 1, mar: 2, apr: 3, may: 4, jun: 5, jul: 6, aug: 7, sep: 8, oct: 9, nov: 10, dec: 11 };
  function parseAwardTime(s, utc) {
    const m = /([A-Za-z]{3})\w*\s+(\d{1,2}),?\s+(\d{4})\s+(\d{1,2}):(\d{2}):(\d{2})\s*([AP]M)/i.exec(s);
    if (!m) return null;
    let h = +m[4] % 12;
    if (/pm/i.test(m[7])) h += 12;
    const mon = MONTHS[m[1].toLowerCase()];
    if (mon === undefined) return null;
    return utc ? Date.UTC(+m[3], mon, +m[2], h, +m[5], +m[6]) : new Date(+m[3], mon, +m[2], h, +m[5], +m[6]).getTime();
  }

  // Reads the three mission cards ("Read 2/5/10 new chapters") the way the
  // page shows them. The numbers come from the page text, split at each
  // "Read N new chapters" heading, so the layout's nesting doesn't matter.
  // The REDEEM buttons are matched in page order.
  function missionCards() {
    const body = bodyText();
    const heads = [...body.matchAll(/Read\s+(\d+)\s+new\s+chapters?/gi)];
    const btns = [...document.querySelectorAll('button')].filter((b) => /^\s*(REDEEM(ED)?|CLAIM(ED)?)\s*$/i.test(text(b)));
    const out = [];
    const seen = new Set();
    heads.forEach((h, i) => {
      const target = +h[1];
      if (seen.has(target)) return;
      seen.add(target);
      const end = i + 1 < heads.length ? heads[i + 1].index : Math.min(body.length, h.index + 300);
      const seg = body.slice(h.index + h[0].length, end);
      // The progress for "Read N" is the "x/N" figure. Look for it in this
      // card's text first, then anywhere on the page, so the page's layout
      // order can't pair a card with another card's numbers.
      const ofN = new RegExp(`(\\d+)\\s*\\/\\s*${target}(?!\\d)`);
      const prog = ofN.exec(seg) || ofN.exec(body) || /(\d+)\s*\/\s*(\d+)/.exec(seg);
      const btn = btns.length === heads.length ? btns[i] : cardButton(target);
      const btxt = btn ? text(btn).toUpperCase() : '';
      const redeemed = /REDEEMED|CLAIMED/.test(btxt) || (!btn && /REDEEMED|CLAIMED/i.test(seg));
      const disabled = !btn || btn.disabled || btn.getAttribute('aria-disabled') === 'true';
      let progress = prog ? +prog[1] : 0;
      const total = target;
      if (redeemed) progress = Math.max(progress, total);
      out.push({
        target,
        progress,
        total,
        redeemed,
        canRedeem: !disabled && !redeemed && /^(REDEEM|CLAIM)\b/.test(btxt),
        // The keys this mission pays ("2 keys").
        reward: (/(\d+)\s*keys?\b/i.exec(seg) || [0, 0])[1] | 0,
        _btn: btn,
      });
    });
    return out.sort((a, b) => a.target - b.target);
  }

  // Fallback: the button inside the smallest box around one mission heading.
  function cardButton(target) {
    const re = new RegExp(`Read\\s+${target}\\s+new\\s+chapters?`, 'i');
    const label = [...document.querySelectorAll('body *')].find((el) => el.children.length <= 3 && re.test(text(el)) && text(el).length < 60);
    let card = label;
    for (let i = 0; i < 8 && card; i++) {
      card = card.parentElement;
      if (!card) break;
      if ((text(card).match(/Read\s+\d+\s+new\s+chapters?/gi) || []).length > 1) return null;
      const b = card.querySelector('button');
      if (b) return b;
    }
    return null;
  }

  function probeRewardsNow() {
    const body = bodyText();
    const keysM = /My Cultivation Keys[^\d]{0,40}([\d,]+)/i.exec(body);
    const streakM = /(\d+)\s*\/\s*(\d+)\s*DAYS/i.exec(body);
    const resetM = /Resets in\s*(\d+)\s*:\s*(\d+)\s*Hour/i.exec(body);
    const utc = (() => {
      const lab = [...document.querySelectorAll('label, span, p, div')].find((e) => /Show awarded time in UTC/i.test(text(e)) && text(e).length < 40);
      const input = lab && (lab.querySelector('input') || (lab.parentElement && lab.parentElement.querySelector('input')));
      return !!(input && input.checked);
    })();
    const rows = [];
    const re = /(\d+)\s+([A-Za-z]{3}\w*\s+\d{1,2},?\s+\d{4}\s+\d{1,2}:\d{2}:\d{2}\s*[AP]M)\s*\((Local|UTC)\)\s*(Check-?In|Chapter read|[^\n\t]{1,40})/gi;
    let m;
    while ((m = re.exec(body)) && rows.length < 60) {
      rows.push({ keys: +m[1], at: parseAwardTime(m[2], /utc/i.test(m[3]) || utc), reason: clean(m[4]) });
    }
    const missions = missionCards().map(({ _btn, ...rest }) => rest);
    // The "My Cultivation Keys" box: the streak tier ("Immersed Reader") and
    // the next streak rewards ("Day 8 / 5 / TODAY", "Day 11 / 7 / BONUS").
    const tierM = /([^\n]{2,40})\n\s*PROGRESS\s*\n?\s*\d+\s*\/\s*\d+\s*DAYS/i.exec(body);
    const sr = body.search(/STREAK\s+REWARDS/i);
    const streakRewards = [];
    if (sr >= 0) {
      const seg = body.slice(sr, sr + 600);
      const reD = /Day\s+(\d+)\D{0,12}?(\d+)\s*(TODAY|KEYS?|BONUS)\b/gi;
      let d;
      while ((d = reD.exec(seg)) && streakRewards.length < 10) streakRewards.push({ day: +d[1], keys: +d[2], label: d[3].toUpperCase() });
    }
    return {
      url: location.href,
      ...loginState(),
      hasRewards: /Mission rewards/i.test(body),
      keys: keysM ? +keysM[1].replace(/,/g, '') : null,
      streak: streakM ? `${streakM[1]}/${streakM[2]}` : null,
      streakTier: tierM ? clean(tierM[1]) : null,
      streakBadge: tierM ? streakBadge(clean(tierM[1])) : null,
      streakRewards,
      resetInMs: resetM ? hms(resetM[1], resetM[2], 0) : null,
      missions,
      awards: rows,
      blocked: blocked.slice(),
    };
  }

  // The rank's badge picture next to its name ("Immersed Reader"): an <img>
  // (or a background image) in the box around the name.
  function streakBadge(tier) {
    const abs = (u) => { try { return new URL(u, location.href).href; } catch (_) { return null; } };
    const name = [...document.querySelectorAll('body *')].find((el) => el.children.length === 0 && text(el) === tier);
    for (let box = name, i = 0; box && i < 4; box = box.parentElement, i++) {
      const img = box.querySelector && box.querySelector('img');
      if (img && (img.currentSrc || img.src)) return abs(img.currentSrc || img.src);
      const bg = box.querySelector && [...box.querySelectorAll('*')].map((e) => getComputedStyle(e).backgroundImage).find((b) => /^url\(/.test(b || ''));
      if (bg) return abs(/url\(["']?(.*?)["']?\)/.exec(bg)[1]);
    }
    return null;
  }

  async function probeRewards() {
    // Wait for every mission card and its button, not just the first one.
    await waitFor(() => {
      const body = bodyText();
      const n = (body.match(/Read\s+\d+\s+new\s+chapters?/gi) || []).length;
      const cards = n ? missionCards() : [];
      return /Mission rewards/i.test(body) && n > 0 && cards.length >= Math.min(n, 3) && cards.every((c) => c._btn) && /My Cultivation Keys[^\d]{0,40}\d/i.test(body);
    }, 25000);
    await sleep(800);
    return probeRewardsNow();
  }

  // One at a time: the page may reload or re-render after each click, so the
  // app re-opens the rewards page and calls this again until none are left.
  async function redeemOne() {
    await probeRewards();
    const m = missionCards().find((x) => x.canRedeem && x._btn);
    if (!m) return { clicked: false, target: null };
    m._btn.click();
    return { clicked: true, target: m.target };
  }

  function findFreeWidget() {
    const all = [...document.querySelectorAll('body *')].filter((el) => /Free Chapters?\s+Every\s+\d+\s*H/i.test(text(el)));
    // innermost element that still says "N Free Chapter(s) Every X Hrs"
    const inner = all.filter((el) => !all.some((o) => o !== el && el.contains(o)));
    return inner[0] || null;
  }

  function freeInfo() {
    const label = findFreeWidget();
    const wp = document.querySelector('[data-testid="wait-progress"]');
    const st = document.querySelector('[data-testid="status-text"]');
    let container = label;
    for (let i = 0; i < 4 && container && container.parentElement; i++) {
      container = container.parentElement;
      if (/\d{1,2}:\d{2}:\d{2}|Free Chapter(?!s?\s+Every)/i.test(text(container).replace(/\d+\s+Free Chapters?\s+Every\s+\d+\s*Hrs?/i, ''))) break;
    }
    const lt = text(label);
    const perM = /(\d+)\s+Free Chapters?\s+Every\s+(\d+)\s*H/i.exec(lt);
    const status = clean((st && text(st)) || text(container).replace(/\d+\s+Free Chapters?\s+Every\s+\d+\s*Hrs?/i, ''));
    const cd = /(\d{1,2}):(\d{2}):(\d{2})/.exec(status);
    const freeNow = /(\d+)\s*Free Chapters?\b/i.exec(status);
    let width = null;
    if (wp) {
      const w = /width:\s*([\d.]+)%/.exec(wp.getAttribute('style') || '');
      if (w) width = parseFloat(w[1]);
    }
    const periodMs = perM ? +perM[2] * 3600000 : null;
    const countdownMs = cd ? hms(cd[1], cd[2], cd[3]) : null;
    // "Ready" signals: the widget says "N Free Chapter", or the timer is
    // parked at full/empty (not counting down). The chapter page check and the
    // key-balance check back this up before anything is unlocked.
    // A countdown that is running means nothing is free right now, whatever
    // else the widget says (the page can show its default "free" text for a
    // moment before your own timer loads).
    const running = countdownMs !== null && countdownMs > 0 && (periodMs === null || countdownMs < periodMs - 60000);
    const ready = !running && (!!freeNow || (countdownMs === null && width !== null && (width <= 0 || width >= 100)) ||
      (countdownMs !== null && periodMs !== null && countdownMs >= periodMs - 60000));
    return {
      found: !!label || !!wp,
      perPeriod: perM ? +perM[1] : null,
      periodHours: perM ? +perM[2] : null,
      status,
      countdownMs: running ? countdownMs : null,
      width,
      ready,
      // How many free chapters are waiting right now.
      available: freeNow ? +freeNow[1] : ready ? (perM ? +perM[1] : 1) : 0,
    };
  }

  function continueLink(slug) {
    const cands = [...document.querySelectorAll('a, button')].filter((el) => /(continue|start)\s+reading|read\s+(first|now)/i.test(text(el)));
    for (const el of cands) {
      const a = el.tagName === 'A' ? el : el.closest('a') || el.querySelector('a');
      const label = clean(text(el).replace(/(continue|start)\s+reading|read\s+(first|now)/i, ''));
      if (a && a.href && new URL(a.href).pathname.startsWith(`/novel/${slug}/`)) return { url: a.href, label, el };
      return { url: null, label, el };
    }
    return null;
  }

  async function probeNovel(slug, opts = {}) {
    // The free widget first shows the site's default ("2 Free Chapters"),
    // then your own timer once your account data loads, which can take
    // several seconds on a cold start. A running countdown is always your
    // own and is answered at once. "Ready" is only answered once the widget
    // has stayed the same for 3 s (at most 12 s); the app then confirms it
    // with a second load before believing it.
    await waitFor(() => document.querySelector('h1') && (continueLink(slug) || findFreeWidget()) && (!findFreeWidget() || freeInfo().status), 20000, 150);
    if (findFreeWidget()) {
      const end = Date.now() + 12000;
      let last = freeInfo().status.replace(/\d/g, ''), since = Date.now();
      while (Date.now() < end && freeInfo().countdownMs === null) {
        await sleep(150);
        const now = freeInfo().status.replace(/\d/g, '');
        if (now !== last) { last = now; since = Date.now(); }
        else if (Date.now() - since >= 3000) break;
      }
    } else if (!opts.quick) {
      await sleep(1200);
    }
    const c = continueLink(slug);
    let url = c && c.url;
    if (c && !url && c.el && !opts.quick) {
      // Button without a link: let the site route, then report where it went.
      const before = location.pathname;
      c.el.click();
      const moved = await waitFor(() => location.pathname !== before && location.pathname.startsWith(`/novel/${slug}/`), 15000);
      if (moved) url = location.href;
    }
    return {
      url: location.href,
      title: text(document.querySelector('h1')) || document.title,
      continueUrl: url || null,
      continueLabel: c ? c.label : null,
      free: freeInfo(),
      coverUrl: coverUrl(),
      totalChapters: totalChapters(),
      ...loginState(),
    };
  }

  // The novel's cover: the page's share image, else the picture beside the title.
  function coverUrl() {
    const abs = (u) => { try { return new URL(u, location.href).href; } catch (_) { return null; } };
    const og = document.querySelector('meta[property="og:image"], meta[name="og:image"], meta[name="twitter:image"]');
    if (og && og.content) return abs(og.content);
    const h1 = document.querySelector('h1');
    const top = h1 ? h1.getBoundingClientRect().top + window.scrollY : 0;
    const imgs = [...document.querySelectorAll('img')].filter((i) => {
      const r = i.getBoundingClientRect();
      return i.src && !i.closest('header') && r.width >= 60 && r.height >= 80 && r.height > r.width && Math.abs(r.top + window.scrollY - top) < 500;
    });
    return imgs.length ? abs(imgs[0].currentSrc || imgs[0].src) : null;
  }

  // "Chapters: 850 Chapters" in the novel's details, else "Latest Chapter / Chapter 800".
  function totalChapters() {
    const body = bodyText();
    const m = /Chapters?\s*:?\s*([\d,]+)\s+Chapters\b/i.exec(body);
    if (m) return +m[1].replace(/,/g, '');
    const l = /Latest Chapter\s*\n?\s*Chapter\s+([\d,]+)/i.exec(body);
    return l ? +l[1].replace(/,/g, '') : null;
  }

  // ------------------------------------------------------- chapter list --
  // The novel page's Chapters tab: collapsible groups (named volumes, or
  // "Chapters 800-899"), each listing its chapters. An owned chapter says
  // "· Owned" after its date; a locked one shows its karma price and a timer
  // icon; a free one shows only the date. Read only: the app clicks the tab
  // and group headers, never a chapter or anything that spends.
  function chapterTab() {
    return [...document.querySelectorAll('[role="tab"], button, a')].find((el) => /^chapters$/i.test(text(el)) && visible(el)) || null;
  }
  function groupHeaders() {
    const heads = [...document.querySelectorAll('[aria-expanded]')].filter((el) => /^\d+\s+\S/.test(text(el)) && !el.closest('header, nav'));
    // The innermost element with aria-expanded per header.
    return heads.filter((el) => !heads.some((o) => o !== el && el.contains(o)));
  }
  const groupName = (h) => text(h).replace(/^\d+\s+/, '').trim();
  const groupIndex = (h) => +(/^(\d+)/.exec(text(h)) || [0, 0])[1];
  // The box holding one group: the largest ancestor with only this header in it.
  function groupBox(h) {
    let box = h;
    while (box.parentElement && box.parentElement !== document.body) {
      const p = box.parentElement;
      if (groupHeaders().filter((o) => p.contains(o)).length > 1) break;
      box = p;
    }
    return box;
  }
  function chapterLinks(scope, slug) {
    return [...scope.querySelectorAll('a[href]')].filter((a) => {
      try {
        const p = new URL(a.href).pathname.split('/').filter(Boolean);
        return p.length === 3 && p[0] === 'novel' && p[1] === slug;
      } catch (_) { return false; }
    });
  }
  const blurred = (el) => [el, ...el.querySelectorAll('*')].some((e) => /blur/.test(getComputedStyle(e).filter || ''));
  // The item's text with a line break between separate text pieces. The site
  // puts "Chapter 2050" and "2024.06.04 · Owned" in separate elements with no
  // space between them, so plain textContent glues them ("Chapter 20502024.06.04").
  function itemLines(el) {
    const out = [];
    const w = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let n = w.nextNode(); n; n = w.nextNode()) {
      const t = clean(n.nodeValue || '');
      if (t) out.push(t);
    }
    return out.join('\n');
  }
  // Split one chapter item into number, title and state. Works on separate
  // lines, and also on text that was glued together. The date
  // ("2024.06.04") splits the title part from the state part.
  function parseItem(raw, href) {
    const s = String(raw || '').replace(/\r/g, '');
    const d = /((?:19|20)\d{2})[.\-/](\d{2})[.\-/](\d{2})(?!\d)/.exec(s);
    const head = (d ? s.slice(0, d.index) : s.split('\n')[0]).split('\n').map(clean).filter(Boolean).join(' ');
    const tail = d ? s.slice(d.index + d[0].length) : s.slice(head.length);
    const NUM = String.raw`(\d+[A-Za-z]?(?:\s*\([^)]{1,8}\))?)`;
    const lead = new RegExp(String.raw`^Chapter\s+` + NUM + String.raw`(?![\d.])\s*(?:[-–—:]\s*)?`, 'i').exec(head);
    const any = lead || new RegExp(String.raw`\bChapter\s+` + NUM + String.raw`(?![\d.])`, 'i').exec(head);
    const fromHref = /chapter-(\d+[a-z]?)(?:[^\d]|$)/i.exec(href || '');
    return {
      n: any ? clean(any[1]) : fromHref ? fromHref[1] : '',
      t: clean(lead ? head.slice(lead[0].length) : head),
      date: d ? `${d[1]}.${d[2]}.${d[3]}` : '',
      owned: /\bOwned\b/i.test(tail),
      priced: /·\s*\d+/.test(tail),
    };
  }
  function readChapter(a, box) {
    // The item: the largest ancestor (inside the group) with only this link.
    let item = a;
    while (item.parentElement && item.parentElement !== box && item.parentElement.querySelectorAll('a[href*="/novel/"]').length === 1) item = item.parentElement;
    const lines = itemLines(item);
    const spoiler = /\(Spoiler Title\)/i.test(lines) || blurred(item.querySelector('h1,h2,h3,h4,h5,h6,p,span,div') || a);
    const it = parseItem(lines, a.getAttribute('href') || '');
    const priced = it.priced || !!item.querySelector('[data-testid="karma-icon"], [data-testid="voucher-amount"]');
    return {
      n: it.n,
      t: spoiler ? '' : it.t,
      sp: spoiler || undefined,
      s: it.owned ? 'o' : priced ? 'l' : 'f',
      p: new URL(a.href).pathname,
    };
  }
  async function probeChapterList(slug, opts = {}) {
    // Open the Chapters tab if its groups aren't on the page yet.
    if (!groupHeaders().length) {
      const tab = await waitFor(chapterTab, 8000, 150);
      if (tab) tab.click();
      await waitFor(() => groupHeaders().length, 12000, 150);
    }
    const heads = groupHeaders();
    const want = new Set(opts.groups || []);
    const skip = new Set(opts.skip || []);
    const sortText = [...document.querySelectorAll('button, [role="button"], [role="combobox"], select')].map(text).find((t) => /^(Newest|Oldest)$/i.test(t)) || '';
    const names = heads.map(groupName);
    const takes = heads.map((h, i) => !skip.has(names[i]) && (opts.all || want.has(names[i])));
    // Wait until a group's list has appeared and stopped growing for 0.5 s.
    async function settle(hs) {
      const last = new Map(), since = new Map();
      return waitFor(() => {
        let done = true;
        for (const h of hs) {
          const n = chapterLinks(groupBox(h), slug).length;
          if (n !== last.get(h)) { last.set(h, n); since.set(h, Date.now()); done = false; }
          else if (!(n > 0 && Date.now() - since.get(h) >= 500)) done = false;
        }
        return done;
      }, 12000, 120);
    }
    const read = (h) => {
      const box = groupBox(h);
      const list = chapterLinks(box, slug).map((a) => readChapter(a, box));
      if (/newest/i.test(sortText)) list.reverse();
      return list;
    };
    const results = new Map();
    // Open a few groups at once and read them together, instead of one by
    // one. Small batches keep the site from getting a burst of requests.
    const wanted = heads.filter((h, i) => takes[i]);
    const BATCH = 4;
    for (let i = 0; i < wanted.length; i += BATCH) {
      const batch = wanted.slice(i, i + BATCH);
      for (const h of batch) if (h.getAttribute('aria-expanded') !== 'true') h.click();
      await settle(batch);
      // If the site closed a group when another opened, or a group came up
      // empty, that group is read again on its own, the old way.
      for (const h of batch) {
        if (h.getAttribute('aria-expanded') === 'true' && chapterLinks(groupBox(h), slug).length) results.set(h, read(h));
      }
    }
    for (const h of wanted) {
      if (results.has(h)) continue;
      if (h.getAttribute('aria-expanded') !== 'true') h.click();
      await settle([h]);
      results.set(h, read(h));
    }
    const groups = heads.map((h, i) => ({ name: names[i], index: groupIndex(h), chapters: takes[i] ? results.get(h) : null }));
    return { groups, newest: /newest/i.test(sortText), totalChapters: totalChapters(), ...loginState() };
  }

  function chapterLocked() {
    const body = bodyText();
    if (document.querySelector('.shadow-chapter-lock')) return true;
    if (/Time Until Free Chapter|Unlock more chapters|UNLOCK WITH|BUY AND READ/i.test(body)) return true;
    const heads = [...document.querySelectorAll('h1, h2, h3, h4')].map(text);
    return heads.some((h) => /\(Teaser\)/i.test(h));
  }

  function chapterTitle() {
    const heads = [...document.querySelectorAll('h1, h2, h3, h4')].map(text).filter((h) => /chapter|prologue|epilogue|side story/i.test(h));
    return (heads[0] || document.title || '').replace(/\s*\(Teaser\)\s*/i, '').replace(/^[^\p{L}\p{N}]+/u, '').trim();
  }

  function nextLink(slug) {
    const rel = document.querySelector('link[rel="next"], a[rel="next"]');
    if (rel && rel.href && new URL(rel.href).pathname.startsWith(`/novel/${slug}/`)) return rel.href;
    const here = location.pathname;
    const links = [...document.querySelectorAll('a[href]')].filter((a) => {
      try {
        const p = new URL(a.href).pathname;
        return p.startsWith(`/novel/${slug}/`) && p !== here;
      } catch (_) { return false; }
    });
    const nxt = links.find((a) => /\bnext\b/i.test(`${text(a)} ${a.getAttribute('aria-label') || ''} ${a.title || ''}`));
    return nxt ? nxt.href : null;
  }

  function autoUnlockOn() {
    const labels = [...document.querySelectorAll('label, span, p, div')].filter((e) => /^Enable Auto Unlock/i.test(text(e)) && text(e).length < 40);
    for (const l of labels) {
      const scope = l.closest('label') || l.parentElement;
      const input = scope && scope.querySelector('input[type="checkbox"], [role="switch"], [role="checkbox"]');
      if (input) return !!(input.checked || input.getAttribute('aria-checked') === 'true');
      if (scope && scope.querySelector('.Mui-checked, [data-checked="true"]')) return true;
    }
    return false;
  }

  // The site's free-unlock button: it must say "free", and must not mention
  // keys, karma, coins, vouchers or a price, or carry a key/karma icon. Any
  // button that could spend fails one of these, and the click guard and the
  // request guard would stop it anyway.
  const PAID_WORDS = /(\bkeys?\b|karma|coin|voucher|buy|purchase|spend|unlock\s*with|subscribe|champion|\bvip\b|[\d,]+\s*$)/i;
  function freeButton() {
    return [...document.querySelectorAll('button, [role="button"]')].find((b) => {
      const t = `${text(b)} ${b.getAttribute('aria-label') || ''}`.trim();
      return /\bfree\b/i.test(t) && t.length <= 48 && !PAID_WORDS.test(t) && !dangerous(b) && !b.disabled &&
        b.getAttribute('aria-disabled') !== 'true' && visible(b) &&
        !b.querySelector('[data-testid="voucher-amount"], [data-testid="karma-icon"], img[alt*="karma" i], img[alt*="key" i]');
    }) || null;
  }

  async function probeChapter(slug, opts = {}) {
    // After an arrow click on a site that changes chapters without a full
    // page load: wait for the address and the heading to move on.
    if (opts.from) {
      await waitFor(() => location.pathname !== opts.from, opts.moveMs || 15000);
      if (opts.fromTitle) await waitFor(() => chapterTitle() && chapterTitle() !== opts.fromTitle, 8000);
    }
    await waitFor(() => chapterTitle() && (chapterLocked() || bodyText().length > 1500), 25000);
    // Give the page a moment: the site may try an unlock right after loading.
    await sleep(opts.settleMs || 2500);
    if (opts.waitUnlocked) {
      const btn = freeButton();
      if (btn && isArmed()) { btn.click(); await sleep(1500); }
      await waitFor(() => !chapterLocked(), opts.waitUnlocked);
      await sleep(1000);
    }
    const body = bodyText();
    const cd = /Time Until Free Chapter[\s\S]{0,60}?(\d+)\s*h\s*:\s*(\d+)\s*m\s*:\s*(\d+)/i.exec(body);
    return {
      url: location.href,
      path: location.pathname,
      title: chapterTitle(),
      locked: chapterLocked(),
      next: nextLink(slug),
      countdownMs: cd ? hms(cd[1], cd[2], cd[3]) : null,
      autoUnlock: autoUnlockOn(),
      freeButton: !!freeButton(),
      blockedUnlockAttempts: blocked.filter((u) => /unlock/i.test(u)).length,
      allowedUnlocks: allowedUnlocks.length,
      blocked: blocked.slice(),
      ...loginState(),
    };
  }

  // The chapter page's own arrows (top right, next to the novel's name), or
  // its "Next"/"Prev" links. Never anything that spends: dangerous() rules
  // those out, and the click guard above swallows them anyway.
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const chapterPath = (el, slug) => {
    const a = el.tagName === 'A' ? el : el.closest('a');
    if (!a || !a.href) return null;
    try {
      const p = new URL(a.href).pathname;
      return p.startsWith(`/novel/${slug}/`) && p !== location.pathname ? p : null;
    } catch (_) { return null; }
  };
  const iconOnly = (el) => !text(el) && !!el.querySelector('svg, img, i, span');
  function arrowControl(slug, dir) {
    const word = dir === 'next' ? /\bnext\b/i : /\b(prev|previous)\b/i;
    const all = [...document.querySelectorAll('a[href], button, [role="button"]')]
      .filter((el) => visible(el) && !el.closest('header'));
    const usable = (el) => !dangerous(el) && !el.disabled && el.getAttribute('aria-disabled') !== 'true';
    const ctrls = all.filter(usable);
    const label = (el) => `${text(el)} ${el.getAttribute('aria-label') || ''} ${el.title || ''}`;
    const top = (el) => el.getBoundingClientRect().top + window.scrollY;
    // 1. The top arrow pair: two icon-only controls side by side above the
    //    chapter text. Left is previous, right is next.
    // Disabled arrows count for finding the pair (so a greyed-out Next at
    // the last chapter isn't mistaken for another pair), never for clicking.
    const icons = all.filter(iconOnly);
    for (const el of icons.sort((x, y) => top(x) - top(y))) {
      if (top(el) > 600) break;
      let pair = null;
      for (let box = el.parentElement, i = 0; box && i < 3; box = box.parentElement, i++) {
        const inBox = icons.filter((o) => box.contains(o));
        if (inBox.length === 2) { pair = inBox; break; }
        if (inBox.length > 2) break;
      }
      if (!pair) continue;
      const [l, r] = pair.sort((x, y) => x.getBoundingClientRect().left - y.getBoundingClientRect().left);
      const pick = dir === 'next' ? r : l;
      const lbl = label(pick);
      if (lbl.trim() && !word.test(lbl)) continue;
      if (!usable(pick)) return null;
      if (pick.tagName === 'A' && !chapterPath(pick, slug)) continue;
      return pick;
    }
    // 2. Anything labelled Next / Prev that leads to this novel, or a button.
    const named = ctrls.filter((el) => word.test(label(el)) && !/free|unlock/i.test(label(el)));
    return named.find((el) => chapterPath(el, slug)) || named.find((el) => el.tagName !== 'A') || null;
  }

  // Clicks the arrow a moment after answering, so the answer gets out even if
  // the click loads a whole new page.
  function go(slug, dir) {
    const el = arrowControl(slug, dir);
    const href = dir === 'next' ? nextLink(slug) : null;
    if (!el) return { clicked: false, from: location.pathname, href };
    setTimeout(() => { try { el.click(); } catch (_) {} }, 80);
    return { clicked: true, from: location.pathname, href: chapterPath(el, slug) ? el.closest('a').href : href };
  }
  const goNext = (slug) => go(slug, 'next');
  const goPrev = (slug) => go(slug, 'prev');

  async function probeBookmarks() {
    await waitFor(() => document.querySelectorAll('a[href*="/novel/"]').length > 0, 20000);
    await sleep(1500);
    const map = new Map();
    for (const a of document.querySelectorAll('a[href*="/novel/"]')) {
      let p;
      try { p = new URL(a.href).pathname.split('/').filter(Boolean); } catch (_) { continue; }
      if (p.length !== 2 || p[0] !== 'novel') continue;
      const t = text(a);
      if (!map.has(p[1]) || (t && t.length > (map.get(p[1]) || '').length && t.length < 120)) map.set(p[1], t);
    }
    return { ...loginState(), items: [...map].map(([slug, title]) => ({ slug, title })) };
  }

  async function startLogin() {
    const btnText = /^(log\s*in|sign\s*in)$/i;
    let btn = [...document.querySelectorAll('button, a')].find((b) => btnText.test(text(b)));
    if (!btn) {
      const nav = document.querySelector('[aria-label="profile nav"]');
      if (nav) { nav.click(); btn = await waitFor(() => [...document.querySelectorAll('button, a')].find((b) => btnText.test(text(b))), 8000); }
    }
    if (!btn) return { started: false };
    btn.click();
    return { started: true };
  }

  async function fillLogin(user, pass) {
    const u = await waitFor(() => document.querySelector('#Username, input[name="Username"], input[type="email"]'), 15000);
    const p = document.querySelector('#Password, input[name="Password"], input[type="password"]');
    if (!u || !p) return { filled: false };
    const set = (el, v) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, v);
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    };
    set(u, user);
    set(p, pass);
    const submit = document.querySelector('button[type="submit"], input[type="submit"]');
    if (!submit) return { filled: false };
    submit.click();
    return { filled: true };
  }

  async function waitLogin(timeout) {
    await waitFor(() => loginState().loggedIn, timeout || 8000);
    return loginState();
  }

  Object.defineProperty(window, '__ww', {
    configurable: false,
    writable: false,
    value: Object.freeze({
      probeRewards, redeemOne, probeNovel, probeChapter, goNext, goPrev, probeBookmarks,
      startLogin, fillLogin, waitLogin, loginState, probeChapterList, parseItem,
      freeButtonText: () => { const b = freeButton(); return b ? text(b) : null; },
      armed: isArmed, blocked: () => blocked.slice(),
    }),
  });
})();
