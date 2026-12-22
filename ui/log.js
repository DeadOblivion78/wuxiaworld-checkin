// Activity: one line per run, scan or rewards check, opened to see what it
// did. No DOM in this file, so e2e/log-view.mjs can test it in Node.

// Lines of one run become one item, newest first. Lines from before v0.2.38
// (and ones outside a run, such as updates) stay on their own.
function logItems(log, status) {
  const items = [];
  const runs = new Map();
  for (const e of log || []) {
    if (e.run == null) {
      items.push({ at: e.at, level: e.level, text: e.msg, title: '', kind: '', lines: [], alerts: [], more: 0 });
      continue;
    }
    let r = runs.get(e.run);
    if (!r) runs.set(e.run, (r = { run: e.run, kind: e.kind || 'Run', lines: [] }));
    else items.splice(items.indexOf(r), 1); // placed by its latest line
    r.lines.push(e);
    items.push(r);
  }
  const live = status && status.running ? Math.max(0, ...runs.keys()) : null;
  for (const r of runs.values()) {
    const last = r.lines[r.lines.length - 1];
    const end = r.lines.find((e) => e.end);
    r.at = (end || last).at;
    r.level = end ? end.level : 'info';
    r.running = !end && r.run === live;
    r.text = end ? shortResult(r.kind, end.msg) : r.running ? last.msg : 'stopped before it finished';
    r.title = end ? end.msg : '';
    // Problems stay in view while the run is closed: the last three, since a
    // run usually stops over the latest one.
    const alerts = r.lines.filter((e) => e !== end && e.level !== 'info');
    r.alerts = alerts.slice(-3);
    r.more = alerts.length - r.alerts.length;
    // A run that wrote only its result has nothing to open.
    if (r.lines.length === 1 && end) r.lines = [];
  }
  return items.reverse();
}

// "Checked in · 10/10 chapters (read 10) · 4 free unlocked · redeemed 3 ·
// +9 keys · without a window" → "10/10 chapters · 4 free unlocks · +9 keys"
function shortResult(kind, msg) {
  let t = msg.replace(/ · without a window$/, '');
  if (kind === 'Run') {
    t = t
      .replace(/^Checked in · /, '')
      .replace(/ \(read \d+\)/, '')
      .replace(/(\d+) free unlocked/, (_, n) => `${n} free unlock${n === '1' ? '' : 's'}`)
      .replace(/ · redeemed \d+/, '');
  }
  return t
    .replace(/^Rewards check: /, '')
    .replace(/^Stories and rewards refreshed$/, 'all novels and rewards')
    .replace(/^(\d+ novels? and rewards) refreshed$/, '$1');
}
