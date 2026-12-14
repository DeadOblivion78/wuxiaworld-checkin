// Unit check for page.js parseItem, using text from the live site (Dec 2026).
// Run: node e2e/parse-items.mjs
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const src = readFileSync(new URL('../src-tauri/src/page.js', import.meta.url), 'utf8');
const body = src.slice(src.indexOf('  function parseItem('), src.indexOf('  function readChapter('));
const clean = (s) => String(s || '').replace(/\s+/g, ' ').trim();
const parseItem = new Function('clean', `${body}; return parseItem;`)(clean);

const cases = [
  // [text, href, n, t, owned, priced]  (\n = separate text pieces; '' = glued)
  ['Chapter 2050\n2024.06.04\n·\nOwned', '/novel/overgeared/chapter-2050', '2050', '', true, false],
  ['Chapter 20502024.06.04 · Owned', '/novel/overgeared/chapter-2050', '2050', '', true, false],
  ['Chapter 212017.10.19 · Owned', '/novel/overgeared/chapter-21', '21', '', true, false],
  ['Chapter 12017.10.15', '/novel/overgeared/chapter-1', '1', '', false, false],
  ['Chapter 502017.10.30 · 40', '/novel/overgeared/chapter-50', '50', '', false, true],
  ['Chapter 2210 – Summons2019.04.02·31', '/novel/martial-world/mw-chapter-2210', '2210', 'Summons', false, true],
  ['Chapter 2255 – Epilogue (2)\n2019.04.24\n·\n27', '/novel/martial-world/mw-chapter-2255', '2255', 'Epilogue (2)', false, true],
  ['MW Chapter 2245B2019.04.20 · 39', '/novel/martial-world/mw-chapter-2245b', '2245B', 'MW Chapter 2245B', false, true],
  ['Afterword\n2019.04.24\n·\n4', '/novel/martial-world/afterword', '', 'Afterword', false, true],
  ['Chapter 2017 – The Year2019.04.02', '/novel/x/chapter-2017', '2017', 'The Year', false, false],
  ['Chapter 118 (II) – Split\n2020.01.02\n· Owned', '/novel/x/chapter-118-2', '118 (II)', 'Split', true, false],
];
for (const [raw, href, n, t, owned, priced] of cases) {
  const r = parseItem(raw, href);
  assert.deepEqual([r.n, r.t, r.owned, r.priced], [n, t, owned, priced], raw);
}
console.log(`parseItem: ${cases.length} cases OK`);
