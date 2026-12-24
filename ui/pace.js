// How often the page is redrawn. During a scan or a run the app sends many
// updates a second, and each one redraws the whole page. The first is drawn at
// once; the ones that follow within `gap` ms are drawn together. Nothing is
// drawn while the page is hidden (window minimized): the newest state is drawn
// when it's back.
// No DOM in this file, so e2e/pace.mjs can test it in Node.
function pacer(draw, gap, hidden, { now = Date.now, later = setTimeout, cancel = clearTimeout } = {}) {
  let last = -Infinity;
  let timer = null;
  let waiting = false;
  // Draw what's waiting now, without the pause.
  const flush = () => {
    if (!waiting) return;
    cancel(timer);
    timer = null;
    waiting = false;
    try { draw(); } finally { last = now(); }
  };
  // Something changed: draw it now, or shortly along with what follows.
  const changed = () => {
    waiting = true;
    // The first draw always happens, so a window is never shown empty.
    if (timer != null || (hidden() && last !== -Infinity)) return;
    const wait = last + gap - now();
    // A wait longer than the gap means the clock was set back.
    if (wait <= 0 || wait > gap) return flush();
    timer = later(() => { timer = null; if (!hidden()) flush(); }, wait);
  };
  return { changed, flush };
}
