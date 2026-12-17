// Named stores whose site changes its state (the inline store of T1 S6 head 3b; `t1_ic.rs` of
// ep9_tier runs this program too). Each case has its own function, so its site starts empty.
// 1 line per store: the result, then the 2 fields of the object.
let out = '';
function show(v) {
  if (typeof v === 'function') return 'function';
  if (typeof v === 'object' && v !== null) return 'object ' + v.id;
  return typeof v + ' ' + (Object.is(v, -0) ? '-0' : String(v));
}
function log(name, f, o, v) {
  let r;
  try { r = show(f(o, v)); } catch (e) { r = 'throws ' + (e.name || e); }
  let s = '';
  if (typeof o === 'object' && o !== null) s = ' | ' + show(o.a) + ' | ' + show(o.b);
  out += name + ': ' + r + s + '\n';
}
function wide(n) { const o = {}; for (let i = 0; i < n; i++) o['p' + i] = i; return o; }
const ALL = [1, -5, 0.5, -0, NaN, undefined, null, true, 'str', { id: 'cell' }, 7];

// A field that holds int32 values, numbers, no number, anything; then each kind of value.
{ const f = (o, v) => o.a = v; const o = { a: 1, b: 2 }; for (const v of [3, 4, 5]) log('int32', f, o, v); for (const v of ALL) log('int32 then all', f, o, v); }
{ const f = (o, v) => o.a = v; const o = { b: 2, a: 1.5 }; for (const v of [3, 4.5, -0, 1e300]) log('number', f, o, v); for (const v of ALL) log('number then all', f, o, v); }
{ const f = (o, v) => o.a = v; const o = { c: 0, a: 'x', b: 'y' }; for (const v of ['z', null, undefined, false, { id: 1 }]) log('heap', f, o, v); for (const v of ALL) log('heap then all', f, o, v); }
{ const f = (o, v) => o.a = v; const o = { d: 0, a: 'x', b: 1 }; o.a = 1; o.a = 'x'; for (const v of ALL) log('any', f, o, v); for (const v of ALL) log('any', f, o, v); }
// The same out of line.
{
  const f = (o, v) => o.a = v, g = (o, v) => o.b = v; const o = wide(24); o.a = 1; o.b = 'x';
  for (const v of [3, 4, 5]) log('out of line', f, o, v); for (const v of ['z', null, { id: 2 }]) log('out of line', g, o, v);
  for (const v of ALL) log('out of line', f, o, v); for (const v of ALL) log('out of line', g, o, v);
}
// Other shapes at the site, a property added by the store, a delete, then the first shape.
{
  const f = (o, v) => o.a = v; const o = { a: 1, b: 2 };
  log('shapes', f, o, 3); log('shapes', f, o, 4); log('shapes', f, { b: 0, a: 5 }, 6); log('shapes', f, o, 7);
  log('add', f, { b: 1 }, 8); log('add', f, {}, 9); log('add', f, wide(24), 10); log('shapes', f, o, 11);
  delete o.a; log('deleted', f, o, 12); log('deleted', f, o, 13); log('shapes', f, { a: 1, b: 2 }, 14);
}
// An accessor, a field that is not writable, a frozen object, and the same on the prototype.
{
  const f = (o, v) => o.a = v; const o = { a: 1, b: 2 }; log('warm', f, o, 3); log('warm', f, o, 4);
  Object.defineProperty(o, 'a', { get() { return 'got'; }, set(v) { this.b = v; }, configurable: true }); log('setter', f, o, 5); log('setter', f, o, 6);
  Object.defineProperty(o, 'a', { value: 'fixed', writable: false, configurable: true }); log('read only', f, o, 7); log('read only', f, o, 8);
  Object.defineProperty(o, 'a', { value: 1, writable: true, configurable: true }); log('writable', f, o, 9); log('writable', f, o, 10);
  const g = (o, v) => o.a = v; const z = Object.freeze({ a: 1, b: 2 }); log('frozen', g, z, 3); log('frozen', g, z, 4); log('frozen', g, { a: 1, b: 2 }, 5); log('frozen', g, z, 6);
  const h = (o, v) => { 'use strict'; o.a = v; return o.a; }; log('strict', h, { a: 1, b: 2 }, 3); log('strict', h, { a: 1, b: 2 }, 4); log('strict frozen', h, z, 5); log('strict frozen', h, z, 6);
  const p = { set a(v) { this.b = v; }, get a() { return 'proto'; } }; const q = Object.create(p); q.b = 0;
  const k = (o, v) => o.a = v; log('proto setter', k, q, 3); log('proto setter', k, q, 4); log('proto setter', k, { a: 1, b: 2 }, 5); log('proto setter', k, q, 6);
}
// Receivers that are no object, at a warm site; a dictionary-mode object; an array.
{
  const f = (o, v) => o.a = v; log('warm', f, { a: 1, b: 2 }, 3); log('warm', f, { a: 1, b: 2 }, 4);
  for (const v of [5, 'str', true, undefined, null, Symbol('s')]) { log('primitive', f, v, 6); log('primitive', f, v, 7); }
  const d = wide(40); d.a = 1; for (let i = 0; i < 30; i++) delete d['p' + i]; log('dictionary', f, d, 8); log('dictionary', f, d, 9);
  const g = (o, v) => o.length = v; const a = [1, 2, 3]; log('length', g, a, 2); log('length', g, a, 1); out += a.join() + '\n';
}
// The fields of an object literal and of a class (DefineNamedOwnProperty), the result of the
// expression, the register that holds the object.
{
  const lit = (o, v) => ({ id: 'lit', a: v, b: [v].length }).a; for (const v of ALL) log('literal', lit, null, v);
  class C { a = 1; b = 'x'; constructor(v) { this.a = v; this.b = v; } } const c = (o, v) => new C(v).a; for (const v of ALL) log('class', c, null, v);
  const self = (o, v) => { o.a = v; o.b = o.a; return o.b = o.a = v; }; const o = { a: 1, b: 2 }; for (const v of [3, 4, 0.5, 'x', 5]) log('self', self, o, v);
}
// Old objects that get new cells, with garbage between the stores; shapes that die.
{
  const f = (o, v) => o.a = v; const o = { a: 'x', b: 'y' }, w = wide(24); w.a = 'x'; w.b = 'y'; let junk = [];
  for (let i = 0; i < 12; i++) {
    junk = []; for (let k = 0; k < 4; k++) junk.push({ k, s: 'x' + k });
    log('old', f, o, { id: 'n' + i }); const g = (o, v) => o.a = v; log('old out of line', g, w, { id: 'w' + i }); log('old out of line', g, w, 's' + i);
    const d = {}; d['q' + i] = i; d.a = 0; log('dying', f, d, i);
  }
}
print(out.trimEnd());
