// node:readline (the 4 cursor functions), node:perf_hooks and node:v8.
// node: 24.22.1
// stress-every: 10
'use strict';
const rl = require('readline'); const { performance: perf } = require('perf_hooks'); const v8 = require('v8'); const { PassThrough } = require('stream');
const t = (l, f) => { try { console.log(l, f()); } catch (e) { console.log(l, e.name, e.code, JSON.stringify(e.message), Object.keys(e).join(), String(e.stack).split('\n')[0]); } };
const out = () => { const p = new PassThrough(); p.get = () => JSON.stringify(String(p.read())); return p; };
for (const f of [(s) => rl.cursorTo(s, 0), (s) => rl.cursorTo(s, 3, 4), (s) => rl.cursorTo(s, 1, () => {}), (s) => rl.cursorTo(s), (s) => rl.cursorTo(s, NaN), (s) => rl.cursorTo(s, 'a', 1), (s) => rl.cursorTo(s, 1, NaN), (s) => rl.cursorTo(null, 1), (s) => rl.cursorTo(s, 1, 1, 5), (s) => rl.moveCursor(s, 0, -1), (s) => rl.moveCursor(s, 2, 3), (s) => rl.moveCursor(s, -2, 0), (s) => rl.moveCursor(s, 0, 0), (s) => rl.moveCursor(s, 1, 1, 'x'), (s) => rl.clearLine(s, 0), (s) => rl.clearLine(s, -1), (s) => rl.clearLine(s, 1), (s) => rl.clearLine(undefined, 1), (s) => rl.clearScreenDown(s), (s) => rl.clearScreenDown(s, 1)]) t('rl', () => { const s = out(); return f(s) + ' ' + s.get(); });
t('perf', () => [perf === globalThis.performance, typeof perf.now(), perf.now() <= perf.now(), typeof perf.now.bind(perf)()].join()); t('v8', () => v8.startupSnapshot.isBuildingSnapshot());
{ const p = globalThis.performance; globalThis.performance = 5; t('perf2', () => [require('perf_hooks').performance === p, globalThis.performance].join()); }
