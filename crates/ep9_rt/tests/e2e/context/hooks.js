// stress-every: 40
// createHook over promises, immediates, ticks and microtasks.
// Each program runs with a hook of all events; the log has small numbers for the ids in the order of their first sight.
const ah = require("async_hooks"); const fs = require("fs");
let log = [], ids = new Map(), on = false; const no = (id) => { if (id === 0) return 0; if (!ids.has(id)) ids.set(id, ids.size + 1); return ids.get(id); };
const say = (...a) => log.push(a.join(" "));
const hook = ah.createHook({
  init(id, type, trigger, res) { if (type === "Timeout" || type === "Immediate" || type === "TickObject" || type === "Microtask") { say("init", no(id), type, no(trigger)); return; } if (type === "PROMISE") say("init", no(id), "P", no(trigger), "in", no(ah.executionAsyncId())); },
  before(id) { say("before", no(id), "now", no(ah.executionAsyncId()), "trig", no(ah.triggerAsyncId())); },
  after(id) { say("after", no(id), "now", no(ah.executionAsyncId())); },
  promiseResolve(id) { say("resolve", no(id)); },
});
const P = {
  then: () => { Promise.resolve(1).then((x) => { say("cb", x, no(ah.executionAsyncId())); return x; }).then(() => {}); },
  ctor: () => { new Promise((r) => r(5)).then(() => {}, () => {}); },
  pending: () => { let r; const p = new Promise((q) => (r = q)); p.then(() => say("a")); p.then(() => say("b")); r(1); },
  reject: () => { Promise.reject(1).catch(() => say("caught")); },
  await1: async () => { say("start"); await 1; say("mid", no(ah.executionAsyncId())); await 2; say("end"); },
  awaitp: async () => { const p = Promise.resolve(3); await p; say("mid"); await new Promise((r) => setImmediate(r)); say("end", no(ah.executionAsyncId())); },
  awaitrej: async () => { try { await Promise.reject(new Error("x")); } catch (e) { say("caught", e.message); } },
  awaitthen: async () => { say(await { then(r) { say("then called", no(ah.executionAsyncId())); r(7); } }); },
  chain: () => { Promise.resolve(1).then(() => Promise.resolve(2)).then((x) => say("got", x)); },
  all: () => { Promise.all([1, Promise.resolve(2), new Promise((r) => r(3))]).then((x) => say(x)); },
  race: () => { Promise.race([1, Promise.resolve(2)]).then((x) => say(x)); },
  any: () => { Promise.any([Promise.reject(1), 2]).then((x) => say(x)); },
  allSettled: () => { Promise.allSettled([Promise.reject(1), 2]).then((x) => say(x.length)); },
  finally: () => { Promise.resolve(1).finally(() => say("fin")).then((x) => say(x)); },
  finallythrow: () => { Promise.resolve(1).finally(() => { throw 2; }).catch((x) => say("c", x)); },
  resolvers: () => { const { promise, resolve } = Promise.withResolvers(); promise.then((x) => say(x)); resolve(1); },
  thenable: () => { Promise.resolve({ then(r) { say("t", no(ah.executionAsyncId())); r(1); } }).then((x) => say(x)); },
  asyncgen: async () => { async function* g() { say("g1"); yield 1; say("g2"); await 0; yield 2; } for await (const x of g()) say("x", x); },
  asyncgenret: async () => { async function* g() { try { yield 1; } finally { say("f"); } } const it = g(); await it.next(); say(JSON.stringify(await it.return(9))); },
  forsync: async () => { for await (const x of [1, Promise.resolve(2)]) say("x", x); },
  sub: () => { class S extends Promise {} S.resolve(1).then((x) => say(x)); },
  nested: async () => { const f = async (n) => (n ? await f(n - 1) : 0); say(await f(3)); },
  tick: () => { process.nextTick(() => { say("tick", no(ah.executionAsyncId())); Promise.resolve().then(() => say("in")); }); },
  micro: () => { queueMicrotask(() => say("micro", no(ah.executionAsyncId()))); },
  thenundef: () => { Promise.resolve(1).then().then((x) => say(x)); },
  selfres: () => { let r; const p = new Promise((q) => (r = q)); r(p); p.catch((e) => say(e.constructor.name)); },
  twice: () => { new Promise((a, b) => { a(1); a(2); b(3); }).then((x) => say(x)); },
  respending: () => { let r; const q = new Promise((a) => (r = a)); new Promise((a) => a(q)).then((x) => say(x)); r(4); },
  fromAsync: () => { Array.fromAsync([1, 2]).then((x) => say(x)); },
  enablemid: () => { hook.disable(); on = false; Promise.resolve(1).then(() => { hook.enable(); say("on"); }).then(() => say("next")); },
  disablemid: () => { Promise.resolve(1).then(() => { hook.disable(); say("off"); }).then(() => say("next")); },
  old: () => { hook.disable(); let r; const p = new Promise((q) => (r = q)); const q = p.then(() => say("old")); hook.enable(); r(1); q.then(() => say("two")); },
};
(async function () {
  const keep = setInterval(() => {}, 1e9); let n = 0; // (it never calls)
  for (const [k, f] of Object.entries(P)) {
    log = []; ids = new Map(); n++;
    // `done` comes one round of the loop behind all that `f` starts: no time counts.
    await new Promise((done) => setTimeout(() => {
      setImmediate(() => { hook.disable(); setImmediate(done); hook.enable(); });
      hook.enable(); f();
    }, 0)); hook.disable();
    await new Promise((r) => setImmediate(r));
    fs.writeSync(1, `== ${k}\n` + log.join("\n") + "\n");
  }
  clearInterval(keep); fs.writeSync(1, `ALL ${n} ENDED\n`);
})();
