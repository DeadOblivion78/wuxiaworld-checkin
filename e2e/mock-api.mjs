// A small stand-in for the site's own API (gRPC-web), for the runs without a
// window (src-tauri/src/direct.rs). Field numbers follow what direct.rs reads.
// Like the live site, a novel's countdown starts again only once all its free
// chapters are used, and only chapters opened with one count as missions.
// NOVELS: [{ slug, left, per, states }], states being one letter a chapter:
// "f" free for everyone, "o" owned, "l" locked. BOOKMARK is after the last
// "f"/"o" before the first "l" unless `at` (1-based) says otherwise.
// UNLOCKS: what each unlock with a key does in turn, "ok" by default:
// "no" (refused), "lost" (it works, but the answer never comes) or "greedy"
// (it takes 3 keys).
import http from 'node:http';

const novels = JSON.parse(process.env.NOVELS).map((n, i) => ({ ...n, id: i + 1, at: n.at || n.states.indexOf('l') }));
const answers = (process.env.UNLOCKS || '').split(',').filter(Boolean);
const S = { count: +(process.env.COUNT || 0), keys: 100, redeemed: {}, events: [], justOpened: new Set() };
const log = (e) => { S.events.push(e); console.log(e); };

const varint = (v) => { const b = []; v = BigInt(v); while (v > 127n) { b.push(Number(v & 127n) | 128); v >>= 7n; } b.push(Number(v)); return Buffer.from(b); };
// Fields as [number, value]: numbers and booleans as varints, the rest as bytes.
const msg = (...f) => Buffer.concat(f.filter((x) => x && x[1] != null).flatMap(([n, v]) =>
  typeof v === 'number' || typeof v === 'boolean' ? [varint(n * 8), varint(Number(v))]
    : (v = Buffer.from(v), [varint(n * 8 + 2), varint(v.length), v])));
const parse = (b) => {
  const out = {}; let i = 0;
  const rd = () => { let v = 0, m = 1; for (;;) { const c = b[i++]; v += (c & 127) * m; if (c < 128) return v; m *= 128; } };
  while (i < b.length) { const k = rd(); if (k % 8 === 0) out[k >> 3] = rd(); else { const n = rd(); out[k >> 3] = b.subarray(i, i + n); i += n; } }
  return out;
};
const secs = (ms) => Math.floor((Date.now() + ms) / 1000);
const H23 = 23 * 3600;

const chapter = (n, k, extra = []) => msg([1, n.id * 1000 + k], [2, `Chapter ${k}`], [3, `${n.slug}-chapter-${k}`], [7, true], [17, k], ...extra);
const row = (n, k) => {
  const c = n.states[k - 1];
  return chapter(n, k, [[20, msg([1, c === 'f'])], [16, msg([5, msg([1, c === 'o'])])]]);
};
const missions = () => msg(...[2, 5, 10].map((t) => [1, msg([1, msg([1, `read-${t}`], [2, 3], [3, 3], [4, t], [5, t === 10 ? 4 : 2])], [2, Math.min(S.count, t)], [3, !!S.redeemed[t]])]));
const novel = (n) => {
  const ready = n.left > 0;
  const timer = msg([2, msg([1, ready ? secs(-60e3) : secs(H23 * 1000)])], [3, ready], [4, n.left]);
  const model = msg([3, true], [6, msg([1, msg([1, H23])], [4, n.per])]);
  return msg([1, msg([1, n.id], [2, n.title || n.slug], [25, msg([2, model], [3, msg([1, msg([1, timer])])])])]);
};

const calls = {
  'Users/GetMyUser': () => msg([1, msg([1, 1], [2, 'tester'])]),
  'UserStreaks/GetUserStreaks': () => msg(),
  'Missions/GetMyMissionProgress': missions,
  'Missions/CompleteMission': (r) => {
    if (r[1] === 1) { log('check-in'); return msg([1, msg([1, true])]); }
    const t = +parse(r[3])[1].toString().split('-')[1];
    if (S.count < t || S.redeemed[t]) { log(`!!! bad redeem ${t}`); return msg(); }
    S.redeemed[t] = true; S.keys += 2; log(`redeemed ${t}`);
    return msg([1, msg([1, true])]);
  },
  'Vouchers/GetVoucherCounts': () => msg([1, msg([1, 3], [2, S.keys])]),
  'Vouchers/GetVoucherHistory': () => msg(),
  'Karma/GetMyKarmaTotals': () => msg([1, msg([1, 1], [2, 500])]),
  'Novels/GetNovel': (r) => novel(novels.find((n) => n.slug === r[2].toString())),
  'Chapters/GetChapterList': (r) => {
    const n = novels.find((x) => x.id === r[1]);
    return msg([1, msg([1, 1], [2, 'Volume 1'], [3, 1], ...[...n.states].map((_, i) => [6, row(n, i + 1)]))]);
  },
  'Bookmarks/GetBookmarks': (r) => {
    const n = novels.find((x) => x.slug === r[3]?.toString());
    return n && n.at ? msg([1, msg([2, row(n, n.at)])]) : msg();
  },
  'Chapters/GetChapter': (r) => {
    const id = parse(r[1])[1], n = novels.find((x) => x.id === Math.floor(id / 1000)), k = id % 1000;
    const text = [5, msg([1, 'word '.repeat(100)])];
    if (n.states[k - 1] !== 'l') return msg([1, chapter(n, k, [text])]);
    if (!n.left) { log(`!!! opened ${n.slug} ${k} with no free chapter`); return msg([1, chapter(n, k)]); }
    n.left--; n.states = `${n.states.slice(0, k - 1)}o${n.states.slice(k)}`; S.justOpened.add(id);
    log(`unlock ${n.slug} ${k}`);
    return msg([1, chapter(n, k, [text, [16, msg([6, msg([1, true], [2, 4])])]])]);
  },
  'Unlocks/UnlockItem': (r) => {
    const id = parse(r[2])[2], n = novels.find((x) => x.id === Math.floor(id / 1000)), k = id % 1000;
    const how = answers.shift() || 'ok';
    if (r[1] !== 5) { log(`!!! unlock by method ${r[1]}`); return msg(); }
    if (n.states[k - 1] !== 'l' || S.keys < 1) { log(`!!! key on ${n.slug} ${k}, which is ${n.states[k - 1]}`); return msg(); }
    if (how === 'no') { log(`refused ${n.slug} ${k}`); return { error: 9, text: 'not now' }; }
    S.keys -= how === 'greedy' ? 3 : 1; n.states = `${n.states.slice(0, k - 1)}o${n.states.slice(k)}`;
    log(`key ${n.slug} ${k}`);
    return how === 'lost' ? { error: 14, text: 'lost' } : msg([1, msg([2, id], [5, 5])]);
  },
  'Bookmarks/AddBookmark': (r) => { if (S.justOpened.delete(r[1])) S.count++; return msg([1, true]); },
};

http.createServer((req, res) => {
  if (req.url === '/__state') return res.end(JSON.stringify({ ...S, justOpened: undefined, novels }));
  const parts = [];
  req.on('data', (c) => parts.push(c)).on('end', () => {
    const f = calls[req.url.replace('/wuxiaworld.api.v2.', '')];
    if (!f) { log(`!!! unknown request ${req.url}`); res.writeHead(404); return res.end(); }
    const data = f(parse(Buffer.concat(parts).subarray(5)));
    const frame = (flag, b) => { const h = Buffer.alloc(5); h[0] = flag; h.writeUInt32BE(b.length, 1); return Buffer.concat([h, b]); };
    res.writeHead(200, { 'content-type': 'application/grpc-web+proto' });
    if (data.error) return res.end(frame(128, Buffer.from(`grpc-status: ${data.error}\r\ngrpc-message: ${data.text}\r\n`)));
    res.end(Buffer.concat([frame(0, data), frame(128, Buffer.from('grpc-status: 0\r\n'))]));
  });
}).listen(4598, '127.0.0.1', () => console.log('mock API on http://127.0.0.1:4598'));
