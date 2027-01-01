// node-flag: --expose-gc
// stress-every: 50
// A callback of a FinalizationRegistry sets a store: the callback of the next registry and the jobs do not see it. (Many
// objects for each registry, and only its first callback counts: a stale word on the stack can hold one of them. The lines
// are sorted: which collection finds an object is not fixed.)
'use strict';
const { AsyncLocalStorage } = require("async_hooks");
const A = new AsyncLocalStorage(), seen = [];
const told = new Set();
const all = ["a", "b", "c"].map((name) => new FinalizationRegistry(() => {
  if (told.has(name)) return;
  told.add(name); seen.push(`callback ${name} ${A.getStore()}`); Promise.resolve().then(() => seen.push(`job ${name} ${A.getStore()}`)); A.enterWith("set in " + name);
}));
(() => { for (let i = 0; i < 30; i++) for (const r of all) r.register({ r }, 1); })();
let n = 0;
(function wait() { if (seen.length < 6 && n++ < 200) { gc(); setTimeout(wait, 1); } else { seen.push(`timer ${A.getStore()}`); console.log(seen.sort().join("\n")); } })();
