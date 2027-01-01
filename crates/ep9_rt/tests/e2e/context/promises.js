// stress-every: 40
// The store of an AsyncLocalStorage behind each way to wait for a promise.
'use strict';
const { AsyncLocalStorage } = require('node:async_hooks');
const A = new AsyncLocalStorage();
const B = new AsyncLocalStorage({ defaultValue: 'b0', name: 'B' });
const s = () => `${A.getStore()}/${B.getStore()}`;
const log = (...x) => console.log(...x, s());
const sleep = (n) => new Promise((r) => setTimeout(r, n));
const util = require('util');
const tests = {
  async then_in() { await Promise.resolve(1).then(() => log("then")); },
  async catch_() { await Promise.reject(1).catch(() => log("catch")); },
  async finally_() { await Promise.resolve(1).finally(() => log("finally")); await Promise.reject(2).finally(() => log("finally rej")).catch(() => log("after finally")); },
  async other_ctx_settle() { let r; const p = new Promise((x) => (r = x)); const q = p.then(() => log("reaction of maker")); A.run("settler", () => setTimeout(() => { log("settle"); r(); }, 1)); await q; await p; log("await of maker"); },
  async added_after() { const p = A.run("maker", () => Promise.resolve(1)); await A.run("adder", () => p.then(() => log("added"))); await p; log("awaited"); },
  async all() { await Promise.all([sleep(1), A.run("x", () => sleep(2)), 5, { then(r) { log("thenable in all"); r(1); } }]); log("all"); await Promise.race([sleep(1), A.run("x", () => sleep(20))]); log("race"); await Promise.any([Promise.reject(1), sleep(1)]); log("any"); await Promise.allSettled([Promise.reject(1), sleep(1)]); log("allSettled"); },
  async thenable() { const t = { then(r) { log("then of thenable"); setTimeout(() => A.run("inner", () => r(7)), 1); } }; const v = await t; log("await thenable", v); const p = Promise.resolve(t); await p.then(() => log("then of resolved")); },
  async asyncgen() { async function* g() { log("gen 1"); try { yield 1; log("gen 2"); await sleep(1); log("gen 3"); yield 2; } finally { log("gen finally"); } } const it = g(); await A.run("first", () => it.next()); await A.run("second", () => it.next()); await A.run("third", () => it.return(9)); log("done"); for await (const v of g()) log("for await", v); async function* h() { yield* g(); log("after yield*"); } for await (const v of A.run("outer", () => h())) log("star", v); },
  async forawait_sync() { for await (const v of [sleep(1), 2, Promise.resolve(3)]) log("sync it"); },
  async enter_in_async() { const f = async () => { log("f0"); A.enterWith("entered"); log("f1"); await 1; log("f2"); await sleep(1); log("f3"); }; const p = f(); log("caller after call"); await p; log("caller after await"); },
  async enter_after_await() { const f = async () => { await 1; A.enterWith("late"); await 1; log("g"); }; await f(); log("caller"); },
  async nested() { await A.run(1, async () => { log("n1"); await B.run(2, async () => { log("n2"); await sleep(1); log("n3"); await A.exit(async () => { log("exit"); await sleep(1); log("exit 2"); }); log("n4"); }); log("n5"); }); log("n6"); },
  async throws() { try { A.run("thrower", () => { throw 1; }); } catch { log("caught"); } try { await A.run("rejecter", async () => { await 1; throw 2; }); } catch { log("caught async"); } },
  async cb_ify() { await new Promise((r) => util.callbackify(async () => { await 1; })(() => { log("callbackify"); r(); })); },
  async fromAsync() { await Array.fromAsync([sleep(1), 2], (x) => { log("fromAsync map"); return x; }); log("fromAsync"); },
  async withResolvers() { const { promise, resolve } = A.run("w", () => Promise.withResolvers()); A.run("r", () => setTimeout(resolve, 1)); await promise; log("withResolvers"); await Promise.try(() => { log("try"); }); },
  async iterator_helpers() { const g = (function* () { log("g"); yield 1; log("g2"); yield 2; })(); A.run("h", () => g.next()); g.next(); },
  async disable() { const C = new AsyncLocalStorage(); await C.run(1, async () => { setTimeout(() => console.log("held", C.getStore()), 1); C.disable(); console.log("disabled", C.getStore()); await sleep(3); console.log("later", C.getStore()); C.enterWith(4); await 1; console.log("again", C.getStore()); }); console.log("out", C.getStore()); },
  async scope_() { { using x = A.withScope("scoped"); log("scope"); await 1; log("scope after await"); } log("after scope"); },
  async sameval() { A.run("sameval", () => log("same")); const o = {}; A.run(o, () => A.run(o, () => log("same o"))); A.run(NaN, () => A.run(NaN, () => log("nan"))); },
};
(async () => {
  for (const [k, f] of Object.entries(tests)) {
    console.log('--', k, s());
    await A.run(k, f);
    console.log('  end', s());
  }
  A.enterWith('top');
  await (async () => { log('f1'); })();
})().then(() => { log('last'); process.on('exit', () => log('exit')); });
log('main');
