// Named stores that add a field, at sites that see 1 shape, 2 to 6 shapes, and shapes that change
// under them (the shared store routine of T1; `t1_shared.rs` of ep9_cli runs this program too).
let out = '';
function show(v) {
  if (typeof v === 'function') return 'fn';
  if (typeof v === 'object' && v !== null) return '{' + Object.keys(v).map((k) => k + ':' + show(v[k])).join() + '}';
  return Object.is(v, -0) ? '-0' : typeof v === 'string' ? "'" + v + "'" : String(v);
}
function log(name, f) { let r; try { r = show(f()); } catch (e) { r = 'throws ' + (e.name || e); } out += name + ' ' + r + '\n'; }
const ALL = [1, -5, 0.5, -0, NaN, undefined, null, true, 'str', { id: 'cell' }, 2147483648, 7];

// 1 to 3 fields per object; the first values fix the representation of each field, then each kind.
{
  const add1 = (v) => { const o = {}; o.a = v; return o; };
  for (const v of [1, 2, 3, 4]) log('int', () => add1(v)); for (const v of ALL) log('int then all', () => add1(v));
  const add2 = (v) => { const o = {}; o.a = v; o.b = v; o.c = 1; return o; };
  for (const v of [0.5, 1.5, 2]) log('num', () => add2(v)); for (const v of ALL) log('num then all', () => add2(v));
  const add3 = (v) => { const o = {}; o.a3 = v; o.b3 = v; return o; };
  for (const v of ['x', 'y', null]) log('heap', () => add3(v)); for (const v of ALL) log('heap then all', () => add3(v));
}
// A constructor with fields in the object and out of line; objects that keep older fields.
{
  function P(x, y) { this.x = x; this.y = y; this.z = this.x; }
  for (let i = 0; i < 8; i++) log('ctor', () => new P(i, 'y' + i)); for (const v of ALL) log('ctor all', () => new P(v, v));
  function W(v) { this.f0 = v; this.f1 = 1; this.f2 = v; this.f3 = 'c'; this.f4 = v; this.f5 = 0.5; this.f6 = v; this.f7 = null; this.f8 = v; this.f9 = 9; this.g0 = v; this.g1 = [v].length; this.g2 = v; }
  for (let i = 0; i < 6; i++) log('wide', () => new W(i)); for (const v of ALL) log('wide all', () => new W(v));
  const late = (o, v) => { o.l0 = v; o.l1 = v; o.l2 = v; o.l3 = v; o.l4 = v; o.l5 = v; o.l6 = v; o.l7 = v; o.l8 = v; o.l9 = v; return o; };
  for (let i = 0; i < 6; i++) log('late', () => late({ a: 1 }, i)); for (const v of ALL) log('late all', () => late({ a: 1 }, v));
}
// 2 to 6 shapes at 1 site, with adds and existing fields mixed.
{
  const f = (o, v) => { o.k = v; return o; };
  const make = [() => ({}), () => ({ a: 1 }), () => ({ k: 0 }), () => ({ b: 1, c: 2 }), () => ({ d: 1 }), () => ({ e: 1 })];
  for (let n = 2; n <= 6; n++) for (let i = 0; i < 2 * n; i++) log('poly ' + n, () => f(make[i % n](), i % 3 ? i : 'v' + i));
}
// The chain changes under a warm site: a setter, a read-only field, another prototype, a proxy.
{
  const proto = {}, f = (o, v) => { o.w = v; return o; }, mk = () => Object.create(proto);
  for (let i = 0; i < 4; i++) log('chain', () => f(mk(), i));
  Object.defineProperty(proto, 'w', { set(v) { out += 'set ' + v + ' '; }, configurable: true }); for (let i = 0; i < 3; i++) log('setter', () => f(mk(), i));
  Object.defineProperty(proto, 'w', { value: 5, writable: false, configurable: true }); for (let i = 0; i < 3; i++) log('read only', () => f(mk(), i));
  log('read only strict', () => { 'use strict'; const o = mk(); o.w = 1; return o; });
  delete proto.w; for (let i = 0; i < 3; i++) log('deleted', () => f(mk(), i));
  Object.setPrototypeOf(proto, { set w(v) { out += 'far ' + v + ' '; } }); for (let i = 0; i < 3; i++) log('far setter', () => f(mk(), i));
  Object.setPrototypeOf(proto, null); for (let i = 0; i < 3; i++) log('no chain', () => f(mk(), i));
  const g = (o, v) => { o.w2 = v; return o; }; for (let i = 0; i < 3; i++) log('warm', () => g(Object.create({}), i));
  const px = new Proxy({}, { set(t, k, v) { out += 'trap ' + String(k) + ' '; return true; } }); for (let i = 0; i < 3; i++) log('proxy', () => { g(Object.create(px), i); return i; });
}
// Objects that take no new field, dictionary-mode objects, receivers that are no object, arrays.
{
  const f = (o, v) => { o.n = v; return o; }, s = (o, v) => { 'use strict'; o.n = v; return o; };
  for (let i = 0; i < 3; i++) { log('warm', () => f({ a: 1 }, i)); log('warm', () => s({ a: 1 }, i)); }
  for (const lock of [Object.preventExtensions, Object.seal, Object.freeze]) for (let i = 0; i < 2; i++) { log('locked', () => f(lock({ a: 1 }), i)); log('locked strict', () => s(lock({ a: 1 }), i)); }
  const d = {}; for (let i = 0; i < 40; i++) d['p' + i] = i; for (let i = 0; i < 38; i++) delete d['p' + i]; for (let i = 0; i < 3; i++) { log('dictionary', () => f(d, i)); delete d.n; }
  for (const v of [5, 'str', true, undefined, null]) { log('primitive', () => f(v, 1)); log('primitive strict', () => s(v, 1)); }
  for (let i = 0; i < 3; i++) { log('array', () => f([1, 2], i).n); log('function', () => f(() => 1, i).n); }
}
// Class fields define their fields: a setter of the same name on the prototype is not called.
{
  class A { a = 1; b = 'x'; #p = 2; c = this.a; get p() { return this.#p; } } for (let i = 0; i < 4; i++) log('class', () => { const o = new A(); return [o, o.p].map(show).join(); });
  class B { set a(v) { out += 'no '; } get b() { return 1; } } class C extends B { a = 1; b = 2; d; } for (let i = 0; i < 4; i++) log('define', () => new C());
  Object.defineProperty(B.prototype, 'd', { value: 1, writable: false }); for (let i = 0; i < 3; i++) log('define', () => new C());
}
// Old objects that get new fields and new cells, with garbage between the stores; shapes that die.
{
  const f = (o, v) => { o.m = v; return o; }, keep = [];
  for (let i = 0; i < 6; i++) keep.push({ a: i }); gc();
  for (let i = 0; i < 6; i++) { f(keep[i], { id: i }); let junk = []; for (let k = 0; k < 20; k++) junk.push({ k }); } gc(); log('old', () => keep.map(show).join());
  for (let i = 0; i < 6; i++) { const o = { a: i }; f(o, { id: i }); keep[i] = o; if (i & 1) gc(); } log('young', () => keep.map(show).join());
  const g = (o, v) => { o.last = v; return o; };
  for (let i = 0; i < 8; i++) { const o = {}; o['q' + i] = i; g(o, { i }); g({ a: 1 }, i); if (i & 1) gc(); log('dying', () => g(o, i)); }
  const wide = (v) => { const o = {}; o.r0 = v; o.r1 = {}; o.r2 = v; o.r3 = [v]; o.r4 = v; o.r5 = { v }; o.r6 = v; o.r7 = 's' + v; o.r8 = v; o.r9 = { v }; return o; };
  for (let i = 0; i < 6; i++) { const o = wide(i); gc(); log('wide', () => o); }
}
// The value of the store expression, and a store to an object that the value holds.
{
  const f = (v) => { const o = {}; const r = o.a = o.b = v; return [r, o.a, o.b].map(show).join(); }; for (const v of ALL) log('value', () => f(v));
  const self = () => { const o = {}; o.me = o; o.n = 1; return o.me.me.n; }; for (let i = 0; i < 4; i++) log('self', self);
}
print(out.trimEnd());
