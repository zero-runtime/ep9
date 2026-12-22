// `instanceof` at sites that see 1 function, 2 to 6 functions, and functions and chains that change
// (the shared routine of T1; `t1_shared.rs` of ep9_cli runs this program too).
let out = '';
function row(name, f, pairs, n = 3) {
  let r = '';
  for (let i = 0; i < n; i++) for (const [o, c] of pairs) { let s; try { s = f(o, c) ? 1 : 0; } catch (e) { s = e.name + ' '; } r += s; }
  out += name + ' ' + r + '\n';
}
function A() {} function B() {} function C() {} function D() {} function E() {} function F() {}
class K {} class L extends K {} class M extends L {}
const chain = (n, end) => { let o = end; for (let i = 0; i < n; i++) o = Object.create(o); return o; };
const others = [null, undefined, 1, 0.5, 'a', true, Symbol('s'), 1n, {}, [], () => 1, Object.create(null)];

row('mono', (o, c) => o instanceof c, [[new A(), A], [new B(), A], [{}, A]]);
row('others', (o, c) => o instanceof c, others.map((o) => [o, A]));
row('builtin', (o, c) => o instanceof c, others.map((o) => [o, Object])); row('array', (o, c) => o instanceof c, others.map((o) => [o, Array]));
row('class', (o, c) => o instanceof c, [[new M(), M], [new M(), L], [new M(), K], [new K(), M], [new L(), K]]);
for (let n = 2; n <= 6; n++) { const f = [A, B, C, D, E, F].slice(0, n); row('poly ' + n, new Function('o', 'c', 'return o instanceof c /* ' + n + ' */'), f.flatMap((c) => [[new c(), c], [new A(), c], [{}, c]])); }
row('no function', (o, c) => o instanceof c, [[{}, A], [{}, {}], [{}, 1], [1, {}], [{}, null], [{}, undefined], [{}, 'x']]);
row('arrow', (o, c) => o instanceof c, [[{}, () => 1], [1, () => 1]]);
row('if', (o, c) => { if (o instanceof c) return 1; return 0; }, [[new A(), A], [new B(), A]]); row('not', (o, c) => !(o instanceof c), [[new A(), A], [new B(), A]]);
// Long chains: the walk of 8 steps, and past it.
{ const f = (o, c) => o instanceof c; for (let n = 0; n < 20; n++) row('chain ' + n, f, [[chain(n, A.prototype), A], [chain(n, null), A], [chain(n, B.prototype), A]]); }
// The prototype property changes; it is no object; it is out of line; it is an accessor.
{
  function P() {} const f = (o, c) => o instanceof c, o = new P(); row('warm', f, [[o, P]]); P.prototype = {}; row('new prototype', f, [[o, P], [new P(), P]]);
  P.prototype = 5; row('no object', f, [[o, P], [1, P]]); P.prototype = Object.getPrototypeOf(o); row('back', f, [[o, P]]);
  function Q() {} for (let i = 0; i < 12; i++) Q['s' + i] = i; const q = new Q(); row('many fields', f, [[q, Q], [o, Q]]); Q.prototype = A.prototype; row('many fields', f, [[q, Q], [new A(), Q]]);
  const G = Object.defineProperty(() => 1, 'prototype', { get() { out += 'get '; return A.prototype; } }); row('getter', f, [[new A(), G], [{}, G]]);
}
// Symbol.hasInstance on the function, on its class, and a bound function.
{
  const f = (o, c) => o instanceof c; class H { static [Symbol.hasInstance](v) { return v === 5; } } row('hasInstance', f, [[5, H], [new H(), H], [6, H]]);
  function T() {} const t = new T(); row('warm', f, [[t, T]]); Object.defineProperty(T, Symbol.hasInstance, { value: () => false, configurable: true }); row('own hasInstance', f, [[t, T]]); delete T[Symbol.hasInstance]; row('deleted', f, [[t, T]]);
  const b = A.bind(null), bb = b.bind(1); row('bound', f, [[new A(), b], [new B(), b], [new A(), bb], [1, b]]);
  const s = (o, c) => o instanceof c; function U() {} class V extends U {} const v = new V(); row('static chain', s, [[v, V], [v, U]]); Object.setPrototypeOf(V, { [Symbol.hasInstance]: () => true, __proto__: Function.prototype }); row('new static chain', s, [[{}, V], [v, U]]);
}
// The chain changes; proxies on both sides and in the chain.
{
  const f = (o, c) => o instanceof c, o = new A(); row('warm', f, [[o, A]]); Object.setPrototypeOf(o, B.prototype); row('other chain', f, [[o, A], [o, B]]); Object.setPrototypeOf(A.prototype, B.prototype); row('longer chain', f, [[new A(), B], [new A(), A]]); Object.setPrototypeOf(A.prototype, Object.prototype); row('back', f, [[new A(), B], [new A(), A]]);
  const p = new Proxy(new A(), {}), t = new Proxy({}, { getPrototypeOf() { out += 'trap '; return A.prototype; } }), c = new Proxy(A, {});
  row('proxy', f, [[p, A], [p, B], [t, A], [Object.create(t), A], [Object.create(p), A], [new A(), c], [p, c], [new Proxy(() => 1, {}), Function]]);
}
// Functions and objects that die between the tests.
{ const f = (o, c) => o instanceof c; let r = ''; for (let i = 0; i < 8; i++) { const X = class {}, x = new X(); r += [f(x, X), f({}, X), f(x, A), f(new A(), A)].map(Number).join(''); if (i & 1) gc(); r += Number(f(x, X)); } out += 'dying ' + r + '\n'; }
print(out.trimEnd());
