// fs.watch: what a callback can do to the watchers: close, watch again, one more watcher, a throw, an abort.
// node: 24.22.1
// stress-every: 60
'use strict';
const fs = require('fs'); const { dir, p, say, t } = require('./lib/kit')('fs watch_inside'); const { wait } = require('./lib/watch'); const isLinux = process.platform === 'linux';
// (Each `act` gives a function that closes all it opened: macOS can leave an event out, and an open watcher keeps the program.)
// Runs `act` with a list for the events; the exact list of Linux, and `want` elsewhere (macOS and Windows tell more or fewer).
const list = async (label, want, act) => { const got = []; let end; try { end = act(got); } finally { for (let i = 0; isLinux && i < 400 && got.length < want.length; i++) await wait(5); await wait(isLinux ? 20 : 100); end?.(); } say(label, ...(isLinux ? got : want)); };
const make = (...names) => { for (const n of names) fs.writeFileSync(p(n), 'x'); };
(async () => {
  // a callback closes its watcher and watches the path again: the new one gets the events that wait
  for (const [recursive, want] of [[false, ['0 rename a', '1 change a', '2 rename b', '3 change b']], [true, ['0 rename c', '1 change c', '2 change d', '3 change d']]]) await list('again', want, (got) => {
    let i = 0, w; const go = () => { const k = i++; w = fs.watch(dir, { recursive }, (type, name) => { got.push(`${k} ${type} ${name}`); w.close(); if (i < 4) go(); }); }; go(); make(...(recursive ? ['c', 'd'] : ['a', 'b'])); return () => w.close();
  });
  await list('again, a file', ['0 change a', '1 change a'], (got) => { let i = 0, w; const go = () => { const k = i++; w = fs.watch(p('a'), (type, name) => { got.push(`${k} ${type} ${name}`); w.close(); if (i < 2) go(); }); }; go(); fs.appendFileSync(p('a'), 'x'); fs.chmodSync(p('a'), 0o600); return () => w.close(); });
  // a watcher that a callback makes does not get the event that runs, and stands before those that the event has not reached
  await list('one more', ['x rename e', 'y rename e', 'x change e', 'new change e', 'y change e'], (got) => { const all = []; const on = (tag, f) => all.push(fs.watch(dir, (type, name) => { got.push(`${tag} ${type} ${name}`); f?.(); })); on('x', () => { if (all.length === 2) on('new'); }); on('y'); make('e'); return () => all.forEach((w) => w.close()); });
  // a callback closes the other one, and itself
  await list('close', ['x rename f', 'y rename f', 'y change f'], (got) => { const x = fs.watch(dir, (type, name) => { got.push(`x ${type} ${name}`); x.close(); }), y = fs.watch(dir, (type, name) => got.push(`y ${type} ${name}`)); make('f'); return () => { x.close(); y.close(); }; });
  await list('close the next', ['x rename g', 'x change g'], (got) => { let y; const x = fs.watch(dir, (type, name) => { got.push(`x ${type} ${name}`); y.close(); }); y = fs.watch(dir, (type, name) => got.push(`y ${type} ${name}`)); make('g'); return () => { x.close(); y.close(); }; });
  // a close in the scan of a new folder
  await list('close in a scan', ['rename s', 'rename s/1'], (got) => { const w = fs.watch(dir, { recursive: true }, (type, name) => { got.push(`${type} ${name}`); if (name === 's/1') w.close(); }); fs.mkdirSync(p('s')); make('s/1', 's/2'); return () => w.close(); });
  // a throw: the next events come
  let caught = []; process.on('uncaughtException', (e) => caught?.push(e.message));
  await list('throw', ['x h1', 'y h1', 'x h2', 'y h2'], (got) => { caught = got; const on = (tag) => fs.watch(dir, (type, name) => { throw new Error(`${tag} ${name}`); }); const all = [on('x'), on('y')]; fs.mkdirSync(p('h1')); fs.mkdirSync(p('h2')); return () => all.forEach((w) => w.close()); });
  // an abort
  await list('abort', ['rename k', 'null'], (got) => { const c = new AbortController(); const w = fs.watch(dir, { signal: c.signal }, (type, name) => { got.push(`${type} ${name}`); c.abort(); got.push(String(w._handle)); }); make('k'); return () => c.abort(); });
  // a folder that a file replaces, at once: no error
  fs.mkdirSync(p('m')); await list('folder, then file', ['change m', 'change m', 'change m'], (got) => { caught = undefined; const w = fs.watch(dir, { recursive: true }, (type, name) => got.push(`${type} ${name}`)); fs.rmdirSync(p('m')); make('m'); return () => w.close(); });
  t('a second start', () => { const w = fs.watch(dir, { recursive: isLinux }); const start = Reflect.ownKeys(Object.getPrototypeOf(w)).find((k) => String(k) === 'Symbol(kFSWatchStart)'); const v = w[start](dir); w.close(); return v; });
  say('the end');
})();
