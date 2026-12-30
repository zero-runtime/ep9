// node:timers/promises: setTimeout, setImmediate, setInterval, scheduler.
// node: 24.22.1
// stress-every: 20
'use strict';
const tp = require('timers/promises');
const log = (...a) => console.log(...a);
const err = (e) => `${e.name} ${e.code} ${JSON.stringify(e.message)} ${String(e.cause)}`;
const t = async (f) => { try { return await f(); } catch (e) { return err(e); } };
(async () => {
  log(require('timers').promises === tp, Object.keys(tp).join(), tp.setTimeout.length, tp.setImmediate.length, tp.setInterval.length);
  log(await tp.setTimeout(1, 'v'), await tp.setTimeout(), await tp.setImmediate('i'), await tp.setImmediate());
  for (const a of [['1'], [1, 0, 5], [1, 0, null], [1, 0, { signal: 1 }], [1, 0, { signal: {} }], [1, 0, { ref: 1 }], [null], [NaN, 'nan'], [-1, 'neg']]) log(await t(() => tp.setTimeout(...a)));
  for (const a of [[0, 5], [0, { signal: 'x' }], [0, { ref: 'x' }]]) log(await t(() => tp.setImmediate(...a)));
  for (const a of [['1'], [1, 0, 5], [1, 0, { signal: 1 }], [1, 0, { ref: 1 }]]) log(await t(() => tp.setInterval(...a).next()));
  log(await t(() => tp.setTimeout(1, 0, { signal: AbortSignal.abort('gone') })), await t(() => tp.setImmediate(0, { signal: AbortSignal.abort('gone') })), await t(() => tp.setInterval(1, 0, { signal: AbortSignal.abort('gone') }).next()));
  const a = new AbortController(); const p = tp.setTimeout(1e6, 0, { signal: a.signal }), q = tp.setImmediate(0, { signal: a.signal }); a.abort(new Error('stop')); log(await t(() => p), await t(() => q));
  const b = new AbortController(); log(await tp.setTimeout(1, 'done', { signal: b.signal })); b.abort(); log(await tp.setImmediate('done', { signal: (new AbortController()).signal }));
  let n = 0; for await (const v of tp.setInterval(1, 'tick')) { log(v); if (++n === 3) break; }
  const c = new AbortController(); n = 0; log(await t(async () => { for await (const v of tp.setInterval(1, n, { signal: c.signal })) if (++n === 2) c.abort('enough'); }), n);
  const d = new AbortController(); const it = tp.setInterval(1e6, 0, { signal: d.signal }); const next = it.next(); d.abort('late'); log(await t(() => next), await it.next());
  log(await tp.scheduler.wait(1), await tp.scheduler.yield(), await t(() => new tp.scheduler.constructor()), await t(() => tp.scheduler.wait.call({}, 1)), await t(() => tp.scheduler.yield.call({})), await t(() => tp.scheduler.wait('x')), await t(() => tp.scheduler.wait(1e6, { signal: AbortSignal.abort('s') })));
  const order = []; await Promise.all([tp.setTimeout(400).then(() => order.push('t')), tp.setImmediate().then(() => order.push('i')), Promise.resolve().then(() => order.push('m'))]); log(order.join());
  tp.setTimeout(1e6, 0, { ref: false }); tp.setInterval(1e6, 0, { ref: false }).next(); log('end');
})();
