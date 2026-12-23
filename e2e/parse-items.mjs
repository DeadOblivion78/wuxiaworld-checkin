// Unit check for page.js parseItem, using text from the live site (Dec 2026).
// It cuts an item into the chapter's name and its state; splitting the name
// into number and title is tested in chapter_name.rs.
// Run: node e2e/parse-items.mjs
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const src = readFileSync(new URL('../src-tauri/src/page.js', import.meta.url), 'utf8');
const body = src.slice(src.indexOf('  function parseItem('), src.indexOf('  function readChapter('));
const clean = (s) => String(s || '').replace(/\s+/g, ' ').trim();
const parseItem = new Function('clean', `${body}; return parseItem;`)(clean);

const cases = [
  // [text, name, owned, priced]  (\n = separate text pieces; '' = glued)
  ['Chapter 2050\n2024.06.04\n·\nOwned', 'Chapter 2050', true, false],
  ['Chapter 20502024.06.04 · Owned', 'Chapter 2050', true, false],
  ['Chapter 212017.10.19 · Owned', 'Chapter 21', true, false],
  ['Chapter 12017.10.15', 'Chapter 1', false, false],
  ['Chapter 502017.10.30 · 40', 'Chapter 50', false, true],
  ['Chapter 829.2: The "Emperor"\n2026.12.22\n·\n38', 'Chapter 829.2: The "Emperor"', false, true],
  ['Chapter 1391.22026.12.22 · 38', 'Chapter 1391.2', false, true],
  ['Chapter 498.1: Paying With Your Life (1)\n(Spoiler Title)\n2026.12.02\n·\n43', 'Chapter 498.1: Paying With Your Life (1)', false, true],
  ['Chapter 2210 – Summons2019.04.02·31', 'Chapter 2210 – Summons', false, true],
  ['Chapter 2255 – Epilogue (2)\n2019.04.24\n·\n27', 'Chapter 2255 – Epilogue (2)', false, true],
  ['MW Chapter 2245B2019.04.20 · 39', 'MW Chapter 2245B', false, true],
  ['Afterword\n2019.04.24\n·\n4', 'Afterword', false, true],
  ['Chapter 2017 – The Year2019.04.02', 'Chapter 2017 – The Year', false, false],
  ['Chapter 118 (II) – Split\n2020.01.02\n· Owned', 'Chapter 118 (II) – Split', true, false],
];
for (const [raw, name, owned, priced] of cases) {
  const r = parseItem(raw);
  assert.deepEqual([r.name, r.owned, r.priced], [name, owned, priced], raw);
}
console.log(`parseItem: ${cases.length} cases OK`);
