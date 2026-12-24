// Unit check for how often the page is redrawn (ui/pace.js).
// Run: node e2e/pace.mjs
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const src = readFileSync(new URL('../ui/pace.js', import.meta.url), 'utf8');
const { pacer } = new Function(`${src}; return { pacer };`)();

function setup(isHidden = false) {
  const t = { now: 1000, hidden: isHidden, state: 0, drawn: [], timers: new Map(), id: 0 };
  const p = pacer(() => t.drawn.push(t.state), 250, () => t.hidden, {
    now: () => t.now,
    later: (f, ms) => { t.timers.set(++t.id, [t.now + ms, f]); return t.id; },
    cancel: (id) => t.timers.delete(id),
  });
  const wait = (ms) => {
    t.now += ms;
    for (const [id, [at, f]] of [...t.timers]) if (at <= t.now) { t.timers.delete(id); f(); }
  };
  const set = (v) => { t.state = v; p.changed(); };
  return { t, p, wait, set };
}

{ // A lone change is drawn at once.
  const { t, wait, set } = setup();
  set(1);
  assert.deepEqual(t.drawn, [1]);
  wait(1000); set(2);
  assert.deepEqual(t.drawn, [1, 2]);
}
{ // A scan: 80 updates in 2 seconds become a few draws, and the last one is shown.
  const { t, wait, set } = setup();
  for (let i = 1; i <= 80; i++) { set(i); wait(25); }
  wait(250);
  assert.ok(t.drawn.length <= 10, `${t.drawn.length} draws`);
  assert.equal(t.drawn.at(-1), 80);
  assert.equal(t.timers.size, 0, 'nothing keeps running afterwards');
}
{ // After the user's own click the result is drawn without the pause, once.
  const { t, p, wait, set } = setup();
  set(1); set(2); p.flush();
  assert.deepEqual(t.drawn, [1, 2]);
  wait(1000); p.flush();
  assert.deepEqual(t.drawn, [1, 2]);
}
{ // Minimized: nothing is drawn until it's back, then only the newest.
  const { t, p, wait, set } = setup();
  set(1); set(2);
  t.hidden = true;
  wait(300); set(3); wait(300); set(4); wait(300);
  assert.deepEqual(t.drawn, [1]);
  t.hidden = false; p.flush();
  assert.deepEqual(t.drawn, [1, 4]);
}
{ // A window built hidden still gets its first draw.
  const { t, set } = setup(true);
  set(1);
  assert.deepEqual(t.drawn, [1]);
}
{ // The clock set back an hour doesn't hold up drawing.
  const { t, set } = setup();
  set(1); t.now -= 3600e3; set(2);
  assert.deepEqual(t.drawn, [1, 2]);
}
console.log('PASS (redraw pace)');
