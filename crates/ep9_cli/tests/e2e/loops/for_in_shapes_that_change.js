// stress-every: 120
// `for-in` with each kind of receiver, and with a receiver, a prototype or a key that changes in the
// loop: the next key comes from the list of the shape, from the list of a chain or from the slow way.
const out = [];
const keys = (o) => { let s = ''; for (const k in o) s += k + ','; return s; };
const values = (o) => { let s = ''; for (const k in o) s += k + '=' + String(o[k]) + ','; return s; };
const own = (o) => { let s = ''; for (const k in o) if (Object.prototype.hasOwnProperty.call(o, k)) s += k + ','; return s; };
class P { constructor() { this.a = 1; this.b = 2; } m() {} get g() { return 1; } }
class Q extends P { constructor() { super(); this.c = 3; } }
const above = Object.create({x: 1, y: 2, z: 3}, {w: {value: 4, enumerable: true}, hidden: {value: 5}});
const deep = Object.create(Object.create(Object.create({p: 1, q: 2}), {r: {value: 3, enumerable: true}}));
deep.s = 4; deep.t = 5;
const table = {}; for (let i = 0; i < 40; i++) table['k' + i] = i; delete table.k3;
const list = [10, 11, 12]; list.name = 'n';
const holes = [1, , 3, , 5];
const all = {
  plain: {a: 1, b: 2, c: 3}, none: {}, one: {only: 1}, index: {2: 'b', 1: 'a', x: 'c'}, p: new P(), q: new Q(),
  above, deep, table, list, holes, string: 'abc', number: 5, boxed: new String('xy'), nothing: null, missing: undefined,
  typed: new Uint8Array(3), args: (function () { return arguments; })(7, 8), func: Object.assign(function () {}, {u: 1, v: 2}),
  proxy: new Proxy({a: 1, b: 2}, {ownKeys() { return ['b', 'a', 'zz']; }}), sym: {[Symbol.iterator]: 1, d: 1}, frozen: Object.freeze({f: 1, g: 2}),
  error: Object.assign(new Error('x'), {code: 1}), date: Object.assign(new Date(0), {d: 1}),
  map: Object.assign(new Map(), {m: 1, n: 2}), nul: Object.assign(Object.create(null), {n1: 1, n2: 2}),
};
for (const n in all) {
  const f = new Function('o', "let s = ''; for (const k in o) s += k + ','; return s;");
  let s = ''; for (let i = 0; i < 60; i++) s = f(all[n]);
  out.push(n + ': ' + s + ' | ' + values(all[n]) + ' | ' + own(Object(all[n])));
}
// 1 loop with all of them.
for (let i = 0; i < 3; i++) out.push(Object.values(all).map(keys).join(';').length);

// A change in the loop at the first, the middle and the last key.
const make = () => { const o = {a: 1, b: 2, c: 3, d: 4}; return o; };
const changes = {
  none() {}, add(o) { o.e = 5; }, remove_next(o, k) { delete o[{a: 'b', b: 'c', c: 'd'}[k]]; }, remove_this(o, k) { delete o[k]; },
  remove_all(o) { for (const k of ['a', 'b', 'c', 'd']) delete o[k]; }, hide(o) { Object.defineProperty(o, 'c', {enumerable: false}); },
  proto(o) { Object.setPrototypeOf(o, {z: 9}); }, index(o) { o[0] = 1; }, accessor(o) { Object.defineProperty(o, 'd', {get() { return 'g'; }, configurable: true}); },
  back(o) { delete o.b; o.b = 7; }, value(o) { o.d = 'other'; }, freeze(o) { Object.freeze(o); },
};
for (const n in changes) {
  const f = new Function('o', 'at', 'change', "let s = ''; for (const k in o) { s += k; if (k === at) change(o, k); s += String(o[k]) + ','; } return s;");
  const r = [];
  for (const at of ['a', 'b', 'd', 'none']) for (let i = 0; i < 12; i++) { const s = f(make(), at, changes[n]); if (i === 11) r.push(s); }
  out.push(n + ' ' + r.join(' '));
}
// The same with keys of a prototype: an add, a delete or a hide above ends the list.
{
  const f = (o, up, at) => { let s = ''; for (const k in o) { s += k + ','; if (k === at) up(Object.getPrototypeOf(o)); } return s; };
  const ups = [(p) => {}, (p) => { p.late = 1; }, (p) => { delete p.y; }, (p) => { delete p.x; p.x = 1; }, (p) => { p.own = 2; }, (p) => { Object.defineProperty(p, 'y', {enumerable: false}); }];
  for (const up of ups) {
    const r = [];
    for (const at of ['own', 'own2', 'x', 'y']) for (let i = 0; i < 12; i++) {
      const o = Object.create({x: 1, y: 2}); o.own = 1; o.own2 = 2;
      const s = f(o, up, at); if (i === 11) r.push(s + f(o, () => {}, ''));
    }
    out.push('above ' + r.join(' '));
  }
  // The same object again and again.
  const o = Object.create({x: 1, y: 2}); o.own = 1;
  for (let i = 0; i < 40; i++) f(o, () => {}, '');
  Object.getPrototypeOf(o).z = 3; out.push(f(o, () => {}, ''));
  delete Object.getPrototypeOf(o).x; out.push(f(o, () => {}, ''));
  Object.setPrototypeOf(o, null); out.push(f(o, () => {}, ''));
}
// Another receiver after the first key: a loop in a loop, a break, a continue, a return, a throw.
{
  const a = {a: 1, b: 2, c: 3}, b = {x: 1, a: 2}; let s = '';
  for (let i = 0; i < 20; i++) { s = ''; for (const k in a) { for (const j in b) { if (j === k) continue; s += k + j; if (k === 'c') break; } s += ';'; } }
  out.push(s);
  const f = (o, stop) => { for (const k in o) { if (k === stop) return k; if (k === 'c' && stop === 'throw') throw new Error(k); } return 'end'; };
  const g = (o, stop) => { try { return f(o, stop); } catch (e) { return 'thrown ' + e.message; } finally { s += '.'; } };
  for (let i = 0; i < 20; i++) s = [g(a, 'a'), g(a, 'b'), g(a, 'throw'), g(a, 'x'), g(b, 'a')].join();
  out.push(s);
}
// A string and an Array as the loop variable, a key that is written, the `var` form with the last key.
{
  let r = '';
  for (let i = 0; i < 20; i++) { r = ''; const o = {}; for (o.k in {a: 1, b: 2}) r += o.k; for (o[0] in 'ab') r += o[0]; for (var v in {y: 1, z: 2}); r += v; let [c] = ['q']; for ([c] in {hello: 1, world: 1}) r += c; }
  out.push(r);
}
print(out.join('\n'));
