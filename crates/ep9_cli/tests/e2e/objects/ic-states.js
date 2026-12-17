// Named loads whose site changes its state (the inline loads of T1 S6; `t1_ic.rs` of ep9_tier
// runs this program too). Each case has its own function, so its site starts empty, and runs it
// before, while and after the change. 1 line per call.
let out = '';
function show(v) {
  if (typeof v === 'function') return 'function ' + v.name;
  if (typeof v === 'object' && v !== null) return 'object';
  return typeof v + ' ' + (Object.is(v, -0) ? '-0' : String(v));
}
function log(name, f, a, b) {
  let r;
  try { r = show(f(a, b)); } catch (e) { r = 'throws ' + e; }
  out += name + ': ' + r + '\n';
}
function wide(n) { const o = {}; for (let i = 0; i < n; i++) o['p' + i] = i * 10; return o; }
class P { constructor(a) { this.a = a; } m() { return 1; } }

// 1 shape: the slot goes from empty to 1 case.
{ const f = (o) => o.a; for (let i = 0; i < 4; i++) log('own', f, { a: i, b: 9 }); }
// The field value changes its type; the shape stays.
{ const f = (o) => o.a; const o = { a: 1 }; for (const v of [1, 2.5, 'x', null, undefined, -0, o, 7]) { o.a = v; log('values', f, o); } }
// An out-of-line field, then an object with fewer fields, then the first again.
{
  const f = (o) => o.p19; const o = wide(24);
  for (let i = 0; i < 3; i++) log('out of line', f, o);
  o.p19 = 'set'; log('out of line', f, o); log('fewer fields', f, wide(8)); log('out of line', f, o);
}
// More shapes: 2 cases, 5 cases, 6 cases, then each again.
{
  const f = (o) => o.a;
  const os = [{ a: 1 }, { b: 0, a: 2 }, { c: 0, d: 0, a: 3 }, { e: 0, a: 4 }, { f: 0, g: 0, h: 0, a: 5 }, { i: 0, a: 6 }];
  for (let n = 1; n <= os.length; n++) for (let k = 0; k < 2; k++) for (let i = 0; i < n; i++) log('shapes ' + n, f, os[i]);
}
// A property added after the site is warm, then deletes.
{
  const f = (o) => o.a; const o = { a: 1, b: 2 };
  log('add', f, o); log('add', f, o); o.c = 3; log('add', f, o); log('add', f, o);
  delete o.a; log('deleted', f, o); log('deleted', f, o);
  o.a = 8; log('again', f, o); log('again', f, o);
  delete o.b; log('other deleted', f, o); log('other deleted', f, o);
}
// The last property deleted (the shape may go back), with a value of the prototype below it.
{
  const f = (o) => o.a; const o = Object.create({ a: 'proto' }); o.a = 1;
  log('shadow', f, o); log('shadow', f, o); delete o.a; log('shadow deleted', f, o); log('shadow deleted', f, o);
}
// A dictionary-mode object.
{
  const f = (o) => o.a; const o = wide(40); o.a = 1; for (let i = 0; i < 30; i++) delete o['p' + i];
  for (let i = 0; i < 3; i++) { o.a = i; log('dictionary', f, o); }
  delete o.a; log('dictionary', f, o);
}
// A data property that becomes an accessor, and back.
{
  const f = (o) => o.a; const o = { a: 1, b: 2 };
  log('data', f, o); log('data', f, o);
  let n = 0; Object.defineProperty(o, 'a', { get() { n++; return 'got ' + n; }, configurable: true });
  log('accessor', f, o); log('accessor', f, o); log('accessor', f, o);
  Object.defineProperty(o, 'a', { value: 5, configurable: true, writable: true });
  log('data again', f, o); log('data again', f, o);
  Object.defineProperty(o, 'a', { get() { throw 'thrown'; }, configurable: true });
  log('accessor throws', f, o); log('accessor throws', f, o);
}
// A frozen object, and an accessor on the prototype.
{ const f = (o) => o.a; const o = Object.freeze({ a: 4 }); log('frozen', f, o); log('frozen', f, o); }
{
  class G { get a() { return this.b * 2; } constructor(b) { this.b = b; } }
  const f = (o) => o.a; for (let i = 0; i < 3; i++) log('proto getter', f, new G(i)); log('proto getter', f, { a: 1 });
}
// A value of the prototype: a set, another property, a delete, a value further up, none, an
// accessor, another prototype, no prototype, an own property over it.
{
  const proto = { a: 1 }; const f = (o) => o.a; const o = Object.create(proto);
  for (let i = 0; i < 3; i++) log('proto', f, o);
  proto.a = 2; log('proto set', f, o); log('proto set', f, o);
  proto.z = 0; log('proto other', f, o); log('proto other', f, o);
  delete proto.a; log('proto deleted', f, o); log('proto deleted', f, o);
  Object.prototype.a = 'far'; log('proto far', f, o); log('proto far', f, o); delete Object.prototype.a;
  log('proto missing', f, o); log('proto missing', f, o);
  proto.a = 3; log('proto back', f, o); log('proto back', f, o);
  Object.defineProperty(proto, 'a', { get() { return 'got'; }, configurable: true }); log('proto accessor', f, o); log('proto accessor', f, o);
  Object.defineProperty(proto, 'a', { value: 6, writable: true, configurable: true }); log('proto data', f, o); log('proto data', f, o);
  Object.setPrototypeOf(o, { a: 'other' }); log('other proto', f, o); log('other proto', f, o);
  Object.setPrototypeOf(o, null); log('no proto', f, o); log('no proto', f, o);
  o.a = 'own'; log('own over', f, o); log('own over', f, o);
}
// A method, its change, an own property over it.
{
  const f = (o) => o.m; const p = new P(1);
  log('method', f, p); log('method', f, p); P.prototype.m = function other() {}; log('method set', f, p); log('method set', f, p);
  p.m = 4; log('method own', f, p); log('method own', f, p); log('method', f, new P(2)); log('method', f, new P(2));
}
// 2 prototypes: the near one gets the name, then loses it. Out-of-line fields of a prototype.
{
  const top = { a: 'top' }; const mid = Object.create(top); const o = Object.create(mid); const f = (o) => o.a;
  log('chain', f, o); log('chain', f, o); mid.a = 'mid'; log('chain mid', f, o); log('chain mid', f, o);
  delete mid.a; log('chain top', f, o); log('chain top', f, o);
  const g = (o) => o.p19; const w = Object.create(wide(24)); for (let i = 0; i < 3; i++) log('wide proto', g, w);
}
// Receivers that are no object, at a warm site.
{
  const f = (o) => o.a; log('warm', f, { a: 1 }); log('warm', f, { a: 1 });
  for (const v of [5, 2.5, true, 'str', undefined, null, Symbol('s'), NaN]) { log('primitive', f, v); log('primitive', f, v); }
  log('warm', f, { a: 1 });
}
{
  const f = (o) => o.a; Number.prototype.a = 'number'; String.prototype.a = 'string';
  for (const v of [5, 2.5, 'str', 's2']) { log('primitive proto', f, v); log('primitive proto', f, v); }
  delete Number.prototype.a; delete String.prototype.a;
  for (const v of [5, 'str']) log('primitive proto gone', f, v);
}
{ const f = (o) => o.length; for (const v of [[1, 2, 3], [1], 'four', '', f, { length: 'own' }, [1, 2], 'ab']) { log('length', f, v); log('length', f, v); } }
// A proxy, an array with a named property, a function with one.
{
  const f = (o) => o.a; const p = new Proxy({ a: 1 }, { get(t, k) { return 'trap ' + String(k); } });
  log('proxy', f, p); log('proxy', f, p); const arr = [1]; arr.a = 'arr'; log('array', f, arr); log('array', f, arr);
  function fn() {} fn.a = 'fn'; log('fn', f, fn); log('fn', f, fn);
}
// A load into a local (the Star form), and into the local that holds its object.
{
  const f = function (o) { const x = o.a; const y = o.b; return x + '/' + y + '/' + show(o); }; const o = { a: 1, b: 2 };
  for (let i = 0; i < 3; i++) log('star', f, o);
  log('star', f, { b: 3, a: 4 }); log('star', f, o); log('star', f, 5); log('star', f, null);
  const g = function (o) { o = o.next; o = o.next; return o; }; const c = { v: 1, next: { v: 2, next: { v: 3, next: 'end' } } };
  for (let i = 0; i < 3; i++) log('self', g, c);
  log('self', g, c.next); log('self', g, c.next.next); log('self', g, { next: null });
  const h = (o, p) => o.a + '/' + p.a + '/' + o.b; const x = { a: 1, b: 2 }; const y = { a: 3, b: 4 };
  for (let i = 0; i < 3; i++) log('two', h, x, y);
  log('two', h, y, { a: 5 }); log('two', h, x, undefined); log('two', h, x, y);
}
// Shapes that die: each round has objects with a new shape, and garbage between the calls.
{
  const f = (o) => o.a; const h = (o, p) => o.a + '/' + p.a; let junk = [];
  for (let i = 0; i < 12; i++) {
    const o = {}; o['q' + i] = i; o.a = 'n' + i; log('dying', f, o);
    junk = []; for (let k = 0; k < 4; k++) junk.push({ k, s: 'x' + k });
    log('dying', f, o); const p = {}; p.a = i; log('dying', h, o, p);
  }
}
print(out.trimEnd());
