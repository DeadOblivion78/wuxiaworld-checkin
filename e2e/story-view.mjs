// Unit check for the Stories list's search, filters and sorting (ui/view.js).
// Run: node e2e/story-view.mjs
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const src = readFileSync(new URL('../ui/view.js', import.meta.url), 'utf8');
const { viewStories, FILTERS } = new Function(`${src}; return { viewStories, FILTERS };`)();

const now = 1000;
const stories = [
  { slug: 'overgeared', title: 'Overgeared', totalChapters: 2059, chaptersOwned: 587, chaptersLocked: 1452, freeReady: true, gaps: 1452, enabled: true, lastReadMs: 5 },
  { slug: 'alchemist', title: 'An Alchemist’s Path to Eternity', totalChapters: 1332, chaptersOwned: 0, chaptersLocked: 1282, freeAtMs: 9000, enabled: true, scanPick: true },
  { slug: 'new-novel', title: '', enabled: false },
  { slug: 'day-of-ascension', title: 'Day of Ascension', totalChapters: 267, chaptersOwned: 4, chaptersLocked: 213, freeAtMs: 900, enabled: true, lastReadMs: 7 },
  { slug: 'star-gate', title: 'Star Gate', totalChapters: 500, chaptersOwned: 0, chaptersLocked: 450, freeAtMs: 5000, enabled: true },
];
const before = JSON.stringify(stories);
const show = (v) => viewStories(stories, { query: '', filter: 'all', sort: 'order', dir: 1, ...v }, now).map((s) => s.slug.split('-')[0]).join(' ');

const cases = [
  [{}, 'overgeared alchemist new day star'],
  // Search
  [{ query: 'ALCHEMISTS path' }, 'alchemist'],
  [{ query: "alchemist's" }, 'alchemist'],
  [{ query: 'eternity an' }, 'alchemist'],
  [{ query: 'new novel' }, 'new'],
  [{ query: '  ' }, 'overgeared alchemist new day star'],
  [{ query: 'zzz' }, ''],
  // Sort: unknown values last both ways, ties in reading order
  [{ sort: 'chapters', dir: -1 }, 'overgeared alchemist star day new'],
  [{ sort: 'chapters', dir: 1 }, 'day star alchemist overgeared new'],
  [{ sort: 'owned', dir: 1 }, 'alchemist star day overgeared new'],
  [{ sort: 'next', dir: 1 }, 'overgeared day star alchemist new'],
  [{ sort: 'read', dir: -1 }, 'day overgeared alchemist new star'],
  [{ sort: 'title', dir: 1 }, 'alchemist day new overgeared star'],
  // Filters
  [{ filter: 'ready' }, 'overgeared day'],
  [{ filter: 'waiting' }, 'alchemist star'],
  [{ filter: 'off' }, 'new'],
  [{ filter: 'ticked' }, 'alchemist'],
  [{ filter: 'short' }, 'day'],
  [{ filter: 'medium' }, 'alchemist star'],
  [{ filter: 'long' }, 'overgeared'],
  [{ filter: 'no-such-filter' }, 'overgeared alchemist new day star'],
  [{ filter: 'waiting', query: 'gate', sort: 'chapters', dir: -1 }, 'star'],
];
for (const [v, want] of cases) assert.equal(show(v), want, JSON.stringify(v));
assert.equal(JSON.stringify(stories), before, 'the saved list is left alone');
assert.ok(Object.keys(FILTERS).length);
console.log(`story view: ${cases.length} cases OK`);
