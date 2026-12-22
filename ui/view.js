// How the Stories list is shown: search, filter and sort. Display only: the
// saved order (which runs read in) and the scan ticks are never changed here.
// No DOM in this file, so e2e/story-view.mjs can test it in Node.

// Sort choices: key -> [label, value (null = unknown, always last), first direction].
const SORTS = {
  order: ['Reading order', null, 1],
  title: ['Title', (s) => s.title || s.slug, 1],
  chapters: ['Chapter count', (s) => chapterCount(s), -1],
  owned: ['Owned chapters', (s) => s.chaptersOwned, -1],
  locked: ['Locked chapters', (s) => s.chaptersLocked, -1],
  next: ['Next free chapter', (s, now) => (freeNow(s, now) ? 0 : s.freeAtMs), 1],
  read: ['Last read', (s) => s.lastReadMs, -1],
};

// Filter choices: key -> [label, test, group].
const FILTERS = {
  all: ['All novels', () => true, ''],
  fav: ['Favorites', (s) => !!s.favorite, 'Status'],
  ready: ['Free chapter ready', (s, now) => freeNow(s, now), 'Status'],
  waiting: ['Waiting for free chapter', (s, now) => !freeNow(s, now) && !!s.freeAtMs, 'Status'],
  gaps: ['Has gaps', (s) => (s.gaps || 0) > 0, 'Status'],
  complete: ['Complete', (s) => !!s.complete, 'Status'],
  on: ['Switched on', (s) => !!s.enabled, 'Status'],
  off: ['Switched off', (s) => !s.enabled, 'Status'],
  ticked: ['Ticked for scans', (s) => !!s.scanPick, 'Status'],
  short: ['Under 500 chapters', (s) => chapterCount(s) != null && chapterCount(s) < 500, 'Length'],
  medium: ['500 to 1,500 chapters', (s) => chapterCount(s) >= 500 && chapterCount(s) <= 1500, 'Length'],
  long: ['Over 1,500 chapters', (s) => chapterCount(s) > 1500, 'Length'],
};

function chapterCount(s) { return s.totalChapters || null; }
// Ready now, including a countdown that has just ended.
function freeNow(s, now) { return !!s.freeReady || (!!s.freeAtMs && s.freeAtMs <= now); }

// Ignores case, accents and punctuation, so "alchemists" finds "Alchemist's".
function searchText(v) {
  return String(v || '').normalize('NFD').replace(/[\p{M}'’‘`]/gu, '').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
}

// view: { query, filter, sort, dir }. Every word typed must be in the title.
function viewStories(stories, view, now) {
  const words = searchText(view.query).split(' ').filter(Boolean);
  const test = (FILTERS[view.filter] || FILTERS.all)[1];
  const list = stories.filter((s) => {
    const text = searchText(`${s.title || ''} ${s.slug}`);
    return test(s, now) && words.every((w) => text.includes(w));
  });
  const value = (SORTS[view.sort] || SORTS.order)[1];
  if (!value) return list;
  // Array.sort is stable: ties stay in reading order.
  return list.map((s) => [value(s, now), s]).sort(([a], [b]) => {
    if (a == null || b == null) return (a == null) - (b == null);
    return view.dir * (typeof a === 'string' ? a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' }) : a - b);
  }).map(([, s]) => s);
}
