// node-flag: --expose-gc
// stress-every: 200
// A store that nothing holds is collected: 200 for each way to leave a context. (An old word on the native stack can
// hold a few, more in a build with no optimization: the scan of the stack is conservative.)
'use strict';
const { AsyncLocalStorage, AsyncResource } = require("async_hooks");
const A = new AsyncLocalStorage(); const sleep = (n) => new Promise((r) => setTimeout(r, n));
const kinds = {
  run: (o) => A.run(o, () => {}), async: (o) => A.run(o, async () => { await 1; await sleep(1); }), enter: (o) => { A.enterWith(o); A.enterWith(undefined); },
  timer: (o) => A.run(o, () => clearTimeout(setTimeout(() => {}, 1e6))), immediate: (o) => A.run(o, () => setImmediate(() => {})), tick: (o) => A.run(o, () => process.nextTick(() => {})),
  never: (o) => A.run(o, async () => { await new Promise(() => {}); }), pending: (o) => A.run(o, () => { let p = new Promise(() => {}); p.then(() => {}); }),
  global: (o) => A.run(o, () => { globalThis.nv = new Promise(() => {}); nv.then(() => {}); }), rejected: (o) => A.run(o, () => { Promise.reject(1).catch(() => {}); }),
  resource: (o) => A.run(o, () => new AsyncResource("x")), bind: (o) => A.run(o, () => AsyncResource.bind(() => {})), micro: (o) => A.run(o, () => queueMicrotask(() => {})),
  threw: (o) => { try { A.run(o, () => { throw 1; }); } catch {} }, thenable: (o) => A.run(o, async () => { await { then(r) { r(); } }; }), all: (o) => A.run(o, () => Promise.all([sleep(1), 2])),
  fs: (o) => A.run(o, () => require("fs").stat(".", () => {})), fsp: (o) => A.run(o, () => require("fs").promises.stat(".")), port: (o) => A.run(o, () => { const c = new MessageChannel(); c.port1.close(); }),
  gen: (o) => A.run(o, async () => { async function* g() { yield 1; yield 2; } for await (const x of g()) break; }), disable: (o) => { const B = new AsyncLocalStorage(); B.run(o, () => B.disable()); },
};
// An old word on the stack can also hold a list that is gone, with all that was in it. It lies between the calls that lead
// to `gc`, so another way to `gc` does not have it. A store that has a holder stays on each way.
const ways = [
  () => gc(), () => { [2, 1].sort(() => (gc(), 0)); }, () => { JSON.stringify({ toJSON: () => gc() }); }, () => { 'a'.replace(/a/, () => gc()); },
  () => new Promise((r) => setImmediate(() => r(gc()))), () => new Promise((r) => process.nextTick(() => r(gc()))), () => Promise.resolve().then(() => gc()),
];
(async () => {
  for (const [k, f] of Object.entries(kinds)) {
    const refs = [];
    for (let i = 0; i < 200; i++) (() => { const o = { i }; refs.push(new WeakRef(o)); f(o); })();
    globalThis.nv = null; await sleep(8);
    let n = 200; const seen = [];
    for (let i = 0; i < 4 || (n > 10 && i < 70); i++) { await sleep(2); await ways[i % ways.length](); await sleep(0); n = refs.filter((r) => r.deref()).length; seen.push(n); }
    console.log(k, n > 10 ? `${n} (${seen})` : 'freed');
  }
})();
