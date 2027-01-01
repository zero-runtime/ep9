// stress-every: 30
// The context of 'uncaughtException' and 'unhandledRejection', and of what their listeners start.
'use strict';
const ah = require("async_hooks"); const { AsyncLocalStorage, executionAsyncId, triggerAsyncId } = ah; const fs = require("fs");
const als = new AsyncLocalStorage();
// (node runs the ticks and the jobs after a throw in another order)
const later = []; let told = 0;
process.on("exit", () => console.log(later.sort().join("\n")));
const st = () => `${als.getStore()} ${executionAsyncId() > 1 ? "id" : executionAsyncId()} ${triggerAsyncId() > 1 ? "tid" : triggerAsyncId()}`;
process.on("uncaughtException", (e) => { told++; console.log("unc", e.message, st()); Promise.resolve().then(() => later.push([" job of", e.message, st()].join(" "))); process.nextTick(() => later.push([" tick of", e.message, st()].join(" "))); });
process.on("unhandledRejection", (e) => { told++; console.log("unh", e, st()); });
console.log("top", st());
// (it ends 20 ms after the last of the `want` errors and events, not 20 ms after the start: a slow machine has the same order)
const T = (n, f, want = 1) => new Promise((r) => als.run(n, () => {
  const end = told + want; const wait = () => setTimeout(told < end ? wait : r, 20);
  f(); wait();
}));
(async () => {
  console.log("async", st());
  await T("timer", () => setTimeout(() => { throw new Error("timer"); }, 1));
  await T("timerB", () => { setTimeout(() => { als.enterWith("X"); throw new Error("timerX"); }, 1); setTimeout(() => later.push(["next timer", st()].join(" ")), 1); });
  await T("tick", () => process.nextTick(() => { throw new Error("tick"); }));
  await T("imm", () => setImmediate(() => { throw new Error("imm"); }));
  await T("micro", () => queueMicrotask(() => { throw new Error("micro"); }));
  await T("fs", () => fs.stat(".", () => { throw new Error("fs"); }));
  await T("rej", () => { Promise.reject("rej"); });
  await T("rej2", () => { (async () => { await 1; als.enterWith("Y"); throw "rej2"; })(); });
  await T("rejstore", () => { const p = new Promise((_, j) => { als.run("inner", () => setTimeout(() => j("rejstore"), 1)); }); });
  await T("res", () => { const r = new ah.AsyncResource("R"); als.run("other", () => setImmediate(() => r.runInAsyncScope(() => { throw new Error("res"); }))); });
  await T("sig", () => { const c = new AbortController(); c.signal.addEventListener("abort", () => { told++; console.log("abort", st()); }); als.run("aborter", () => c.abort()); const s = AbortSignal.timeout(2); s.onabort = () => { told++; console.log("timeout abort", st()); }; als.exit(() => { const s2 = AbortSignal.timeout(2); globalThis.s2 = s2; s2.addEventListener("abort", () => { told++; console.log("timeout abort2", st()); }); }); }, 3);
})();
