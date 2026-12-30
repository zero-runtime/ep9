// The functions of node:timers/promises make a Timeout or an Immediate: the option ref, an abort at each time.
// node: 24.22.1
// stress-every: 20
'use strict';
const tp = require('timers/promises');
const { promisify } = require('util');
const log = (...a) => console.log(...a);
const t = async (p) => { try { return await p; } catch (e) { return `${e.name} ${e.code} ${String(e.cause)}`; } };
const wait = () => new Promise((r) => setTimeout(r, 1));
(async () => {
  // (something else is alive up to the last part, on a slow machine too)
  const alive = setInterval(() => {}, 50);
  // An immediate with ref: false runs in its place while something else keeps the process alive.
  let order = [];
  const done = new Promise((r) => {
    setImmediate(() => order.push('a'));
    tp.setImmediate('b', { ref: false }).then((v) => order.push(v));
    promisify(setImmediate)('c', { ref: false }).then((v) => order.push(v));
    tp.setImmediate('d', { ref: true }).then((v) => order.push(v));
    setImmediate(() => { order.push('e'); r(); });
  });
  await done;
  log(order.join());
  log(await tp.setImmediate(undefined, { ref: false }));

  // node calls the method unref of the Immediate, and none for a timer.
  const [T, I] = [setTimeout(() => {}, 1), setImmediate(() => {})].map((o) => Object.getPrototypeOf(o));
  const old = [T.unref, I.unref];
  T.unref = function() { log('Timeout', this.hasRef()); return old[0].call(this); };
  I.unref = function() { log('Immediate', this.hasRef()); return old[1].call(this); };
  const one = tp.setImmediate('i', { ref: false });
  const two = tp.setTimeout(1, 't', { ref: false });
  const it = tp.setInterval(1, 'n', { ref: false });
  const three = it.next();
  await Promise.all([wait(), new Promise((r) => setTimeout(r, 5))]);
  log(await one, await two, (await three).value, (await it.return(3)).value);
  I.unref = () => { throw new Error('mine'); };
  try { tp.setImmediate(0, { ref: false }); } catch (e) { log(e.message); }
  [T.unref, I.unref] = old;

  // An abort before the run, in the same phase, after the run, and while the value is read.
  for (const ref of [true, false]) {
    const [a, b, c, d] = [1, 2, 3, 4].map(() => new AbortController());
    const p = [tp.setImmediate(1, { ref, signal: a.signal }), tp.setTimeout(1, 1, { ref, signal: a.signal })];
    a.abort('before');
    setImmediate(() => b.abort('same phase'));
    p.push(tp.setImmediate(2, { ref, signal: b.signal }));
    p.push(tp.setImmediate(3, { ref, signal: c.signal }));
    const value = { get then() { d.abort('read'); return undefined; } };
    p.push(tp.setTimeout(1, value, { ref, signal: d.signal }).then((v) => v === value));
    log((await Promise.all([...p.map(t), wait(), tp.setTimeout(5)])).slice(0, 5).join(' | '));
    c.abort('after');
    log(await t(p[3]), d.signal.reason);
  }
  const f = new AbortController();
  const next = tp.setInterval(1e6, 0, { ref: false, signal: f.signal }).next();
  f.abort('interval');
  log(await t(next));

  // An array and no value at all.
  log(Array.isArray(await tp.setTimeout(1, [1, 2])), await tp.setTimeout(1, undefined), await tp.setImmediate([3]));
  // Nothing else is alive now: these do not run.
  clearInterval(alive);
  tp.setImmediate('never', { ref: false }).then(log);
  tp.setTimeout(1e6, 'never', { ref: false }).then(log);
  tp.setInterval(1e6, 'never', { ref: false }).next().then(log);
  log('end');
})();
