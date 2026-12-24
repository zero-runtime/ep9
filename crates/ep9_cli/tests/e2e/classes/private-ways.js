// stress-every: 7
// Each way out of the access to a private name: other receivers, a missing name, a second add, each kind
// of value, 2 evaluations of a class, a collection (the shared routines of T1; `t1_shared.rs` of
// ep9_cli runs this program too).
let out = [];
const show = (v) => (typeof v === 'symbol' ? 'symbol' : typeof v + ':' + String(v));
const rec = (f) => { let r; try { r = show(f()); } catch (e) { r = 'throws ' + (e && e.name || e); } out.push(r); };
const row = (name) => { let h = 0; const all = out.join('|'); for (let i = 0; i < all.length; i++) h = (h * 31 + all.charCodeAt(i)) | 0; print(name, out.length, h, out.slice(-4).join(' ')); out = []; };

class P {
  #a; #b = 2;
  constructor(a) { this.#a = a; }
  #m() { return 'm' + this.#a; }
  get #x() { return 'x' + this.#a; }
  set #x(v) { this.#a = v + 1; }
  static get(o) { return o.#a; }
  static set(o, v) { return o.#a = v; }
  static inc(o) { return o.#a++ + o.#b; }
  static has(o) { return #a in o; }
  static call(o) { return o.#m(); }
  static getx(o) { return o.#x; }
  static setx(o, v) { return o.#x = v; }
}
class Q extends P { #a = 9; static own(o) { return o.#a; } }
// A constructor that returns its argument puts the names on any object.
class R { constructor(o) { return o; } }
class S extends R { #s; constructor(o, v) { super(o); this.#s = v; } static get(o) { return o.#s; } }
const all = [P.get, (o) => P.set(o, 3), P.inc, P.has, P.call, P.getx, (o) => P.setx(o, 1), Q.own, S.get];
const warm = (i) => {
  const p = new P(i), q = new Q(i), s = {}; new S(s, i);
  rec(() => P.get(p) + P.set(p, i + 1) + P.inc(p) + P.call(p) + P.getx(p) + P.setx(p, i) + P.get(p));
  rec(() => P.get(q) + ':' + Q.own(q) + S.get(s));
};
for (let i = 0; i < 40; i++) warm(i);
row('warm');
const others = [1, 1.5, 'str', true, null, undefined, Symbol('q'), 10n, [], [1, 2], {}, () => 1, new Proxy({}, {}), new Proxy(new P(1), {}), new Uint8Array(2), Object.create(null), Object.create(new P(5)), Object.freeze(new P(3)), P, P.prototype];
for (let k = 0; k < 2; k++) for (const o of others) { for (const f of all) rec(() => f(o)); warm(k); }
row('receivers');
for (let i = 0; i < 20; i++) for (const o of [{ q: i }, [i], function () {}, { get g() { return i; } }, new Proxy({}, {})]) for (let k = 0; k < 2; k++) rec(() => { new S(o, i + k); return S.get(o); });
row('adds');
for (const v of [1, -0, 1.5, 's', null, undefined, NaN, {}, 2 ** 31, true, Symbol.iterator, 5n]) for (let i = 0; i < 6; i++) { const p = new P(i); rec(() => Object.is(P.set(p, v), v) && Object.is(P.get(p), v)); }
row('values');
{
  const mk = () => class { #f = 1; #g = 'g'; static r(o) { return o.#f; } static w(o, v) { o.#f = v; return o.#g; } static h(o) { return #f in o; } };
  const cs = Array.from({ length: 5 }, mk);
  for (let i = 0; i < 60; i++) { const C = cs[i % 5], D = cs[(i * 3 + 1) % 5], o = new C(); rec(() => C.r(o) + C.w(o, i) + C.r(o) + C.h(o) + D.h(o)); rec(() => D.r(o)); rec(() => D.w(o, 1)); }
  row('evaluations');
}
for (let i = 0; i < 6; i++) { gc(); warm(i); warm(i); }
row('collections');
// Public symbols at keyed sites: own, of a prototype, missing, a store, an accessor.
{
  const k = Symbol('k'), get = (o) => o[k], put = (o, v) => { o[k] = v; return o[k]; };
  class H { get [k]() { return 'get' + this.i; } set [k](v) { this.i = v; } }
  for (let i = 0; i < 12; i++) for (const o of [{ [k]: i }, { a: 1, [k]: i }, Object.create({ [k]: i }), {}, [i], new H(), 'text', 5, Object.freeze({ [k]: i })]) { rec(() => get(o)); rec(() => put(o, i)); rec(() => typeof o[Symbol.iterator]); }
  row('symbols');
}
// 300 private names in 1 class: operands of 2 bytes.
{
  const lines = (f) => Array.from({ length: 300 }, (_, i) => f(i)).join('');
  const Wide = new Function('return class { ' + lines((i) => `#f${i} = ${i};`) + ' static sum(o) { let s = 0; ' + lines((i) => `s += o.#f${i};`) + ' return s; } static add(o, v) { ' + lines((i) => `o.#f${i} += v;`) + ' } }')();
  const o = new Wide();
  for (let i = 0; i < 14; i++) { rec(() => Wide.sum(o)); rec(() => Wide.add(o, i)); if (i === 9) rec(() => Wide.sum(new Wide())); }
  row('many names');
}
