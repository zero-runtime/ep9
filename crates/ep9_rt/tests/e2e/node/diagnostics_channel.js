// node: 24.22.1
// node:diagnostics_channel: members, subscribers, stores and the 5 channels of a trace.
const dc = require("diagnostics_channel");
const show = (o) => Object.getOwnPropertyNames(o).map((k) => { const d = Object.getOwnPropertyDescriptor(o, k); return [k, typeof (d.value ?? d.get), d.value?.name ?? d.get?.name, d.value?.length, d.writable, d.enumerable, d.configurable].join(" "); }).join("\n");
console.log(show(dc)); console.log(show(dc.Channel)); console.log(show(dc.Channel.prototype));
const a = dc.channel("a"); console.log(a, a instanceof dc.Channel, dc.channel("a") === a, dc.hasSubscribers("a"), a.hasSubscribers);
const log = (...x) => console.log(...x);
const s1 = (m, n) => log("s1", m, n), s2 = (m, n) => { log("s2", m, n); a.unsubscribe(s2); };
a.subscribe(s1); console.log(show(Object.getPrototypeOf(a)), Object.getPrototypeOf(a).constructor.name, a._subscribers, a._stores.size, a.hasSubscribers, dc.hasSubscribers("a"));
dc.subscribe("a", s2); dc.subscribe("a", s1);
a.publish({ x: 1 }); a.publish(2);
console.log(a.unsubscribe(s1), a.unsubscribe(s1), a.unsubscribe(s1), a.hasSubscribers, a.publish(3), a._subscribers, a._stores);
const t = (f) => { try { return f(); } catch (e) { return `${e.name} ${e.code} ${e.message}`; } };
console.log(t(() => dc.channel()), t(() => dc.channel(null)), t(() => dc.channel(5)), t(() => a.subscribe(1)), t(() => dc.subscribe("a")), t(() => dc.Channel("x")), t(() => dc.tracingChannel()), t(() => dc.tracingChannel(5)), t(() => dc.tracingChannel({})), t(() => dc.tracingChannel({ start: {} })));
const sym = Symbol("s"); const cs = dc.channel(sym); cs.subscribe((m, n) => log(m, n)); cs.publish("y");
// stores
const store = { run(c, f) { log("run", c); const r = f(); log("ran", c); return r; } };
const st2 = { run(c, f) { log("run2", c); return f(); } };
a.bindStore(store, (d) => ({ d })); a.bindStore(st2); a.bindStore(store, (d) => ({ again: d }));
a.subscribe((m) => log("m", m));
console.log(a.runStores({ q: 1 }, function (...r) { log("in", this, r); return 7; }, "th", 1, 2, 3));
console.log(t(() => a.runStores({ q: 1 }, 5)));
{ const m = a._stores, S = m.constructor, P = S.prototype; console.log(a, m, S, show(S), show(P).split("\n").filter((x) => !x.startsWith("getOrInsert")).join("\n")); // (node 24 has no Map.prototype.getOrInsert)
  console.log(m instanceof Map, Object.getPrototypeOf(P), Object.getPrototypeOf(S) === Map, Object.isFrozen(S), Object.isFrozen(P), P.get === Map.prototype.get, P[Symbol.toStringTag], new S([[1, 2]]), t(() => S())); }
console.log(a.unbindStore(store), a.unbindStore(store), a.unbindStore(st2));
console.log(cs.runStores(1, function (...r) { return [this === globalThis, r]; }, undefined, 4));
// tracing
const tc = dc.tracingChannel("t"); console.log(show(tc), tc, tc.hasSubscribers); console.log(show(Object.getPrototypeOf(tc)));
console.log(tc.traceSync((...r) => r, {}, null, 1, 2));
const hs = {}; for (const n of ["start", "end", "asyncStart", "asyncEnd", "error"]) hs[n] = (m) => log(n, m.error ? { ...m, error: String(m.error) } : m);
tc.subscribe(hs); console.log(tc.hasSubscribers);
console.log(tc.traceSync(function (...r) { return [this, r]; }, { c: 1 }, "me", 1, 2));
console.log(t(() => tc.traceSync(() => { throw new RangeError("no"); }, { c: 2 })));
tc.traceCallback(function (x, cb) { log("f", this, x); setImmediate(cb, null, "res"); return 3; }, -1, { c: 3 }, "me", 9, (e, r) => log("cb", e, r));
tc.traceCallback(function (cb, x) { setImmediate(cb, new Error("bad").message, "res"); }, 0, undefined, "me", function (e, r) { log("cb", e, r); }, 9);
console.log(t(() => tc.traceCallback(() => 1, 0, {}, null, 5)), t(() => tc.traceCallback(() => 1, 5, {}, null, () => 1)));
const p = tc.tracePromise(async (x) => x + 1, { c: 4 }, null, 5);
p.then((v) => log("got", v)); tc.tracePromise(() => Promise.reject(9), { c: 5 }).catch((v) => log("rej", v));
tc.tracePromise(() => 8, { c: 6 }).then(log);
// (behind the 2 callbacks above)
setImmediate(() => { console.log(tc.unsubscribe(hs), tc.unsubscribe(hs), tc.hasSubscribers);
  process.on("uncaughtException", (e) => log("unc", e.message));
  a.subscribe(() => { throw new Error("sub"); }); a.publish(1); log("after"); a.bindStore(store, () => { throw new Error("tr"); }); log(a.runStores(1, () => "r")); });
