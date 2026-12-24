// stress-every: 3
// Copies of whole objects, `{...o}` and `{a, ...rest} = o`: the keys, their order, the attributes and the
// values, for plain objects of each size and for every source that is not plain. Each case runs in code
// that runs once and in code that runs often.
const attrs = (o) => Reflect.ownKeys(o).map((k) => { const d = Reflect.getOwnPropertyDescriptor(o, k); return String(k) + (d.get || d.set ? '!' : '=' + (typeof d.value === 'object' && d.value ? '{}' : String(d.value))) + (d.writable ? 'w' : '') + (d.enumerable ? 'e' : '') + (d.configurable ? 'c' : ''); }).join(' ') || '-';
const T = (f) => { try { return f(); } catch (e) { return e.name; } };
const often = (o) => ({ ...o });
const oftenRest = (o) => { const { a, 1: one, ...r } = o; return r; };
const show = (name, make) => {
  print(name, '|', T(() => attrs({ ...make() })), '|', T(() => { const { a, 1: one, ...r } = make(); return attrs(r); }));
  let x = '', y = '';
  for (let i = 0; i < 24; i++) { x = T(() => attrs(often(make()))); y = T(() => attrs(oftenRest(make()))); }
  print(' '.repeat(name.length), '|', x, '|', y);
};
const sized = (n) => { const o = {}; for (let i = 0; i < n; i++) o['k' + i] = i; return o; };
for (const n of [0, 1, 2, 3, 4, 5, 6, 7, 8, 13]) show('size ' + n, () => sized(n));
for (const n of [30, 130, 251, 252, 253, 254, 255, 256, 300, 1030]) {
  let c; for (let i = 0; i < 12; i++) c = often(sized(n));
  c.more = 1; c.k0 = 'changed';
  const { k1, ...r } = c;
  print(n, Object.keys(c).length, c['k' + (n - 1)], c.k0, c.more, Object.keys(r).length, r.k2, r.more, 'k1' in r);
}
const s1 = Symbol('s1'), s2 = Symbol('s2');
const log = [];
const plain = {
  literal: () => ({ a: 1, b: 'two', c: null, d: undefined, e: 1.5, f: [1], g() {} , h: -0 }),
  reversed: () => ({ c: 3, b: 2, a: 1 }),
  symbols: () => ({ [s1]: 1, a: 2, [s2]: 3, b: 4 }),
  index: () => ({ b: 1, 2: 'two', 1: 'one', a: 2 }),
  getter: () => ({ z: 1, get a() { log.push('a'); return 5; }, get y() { log.push('y'); return this.z; } }),
  setter: () => ({ z: 1, set y(v) { log.push('never'); } }),
  hidden: () => Object.defineProperty({ a: 1, b: 2, c: 3 }, 'b', { enumerable: false }),
  readonly: () => Object.defineProperty({ a: 1, b: 2 }, 'b', { writable: false, configurable: false }),
  frozen: () => Object.freeze({ a: 1, b: 2, c: 3 }),
  sealed: () => Object.seal({ a: 1, b: 2 }),
  noproto: () => Object.assign(Object.create(null), { a: 1, b: 2 }),
  inherits: () => Object.assign(Object.create({ up: 1 }), { a: 1, b: 2 }),
  proto: () => ({ ['__proto__']: { p: 1 }, a: 1 }),
  deleted: () => { const o = { a: 1, b: 2, c: 3 }; delete o.b; return o; },
  dictionary: () => { const o = sized(40); for (let i = 0; i < 37; i++) delete o['k' + i]; o.a = 1; return o; },
  instance: () => { class P { #h = 1; a = 1; b = 2; static has(o) { return #h in o; } m() {} } const p = new P(); if (!P.has(p) || P.has({ ...p })) throw new Error('private'); return p; },
  prototype: () => { function F() {} F.prototype.a = 1; F.prototype.b = 2; new F(); return F.prototype; },
  array: () => [5, , 7], text: () => 'text', wrapped: () => Object('ab'), number: () => 5, yes: () => true,
  func: () => Object.assign(function f(x) {}, { a: 1, b: 2 }), error: () => Object.assign(new Error('m'), { a: 1, b: 2 }),
  map: () => Object.assign(new Map([[1, 2]]), { b: 2 }), date: () => Object.assign(new Date(0), { b: 1 }),
  args: () => (function () { return arguments; })(1, 2, 3), nothing: () => null, missing: () => undefined,
  proxy: () => new Proxy({ a: 1, b: 2, c: 3 }, {
    ownKeys(t) { log.push('keys'); return Reflect.ownKeys(t); },
    getOwnPropertyDescriptor(t, k) { log.push('d' + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); },
    get(t, k) { log.push('g' + String(k)); return t[k]; },
  }),
};
for (const k in plain) { show(k, plain[k]); if (log.length) print(k, log.length, log.slice(0, 12).join()); log.length = 0; }

// A getter that changes the source: the keys are those of the start, a deleted one is left out.
print(attrs({ ...{ get a() { delete this.b; this.c = 9; this.z = 1; return 1; }, b: 2, c: 3 } }));
// The keys that a rest leaves out: computed ones, symbols, and ones that the source does not have.
const except = (o, ...k) => { const { [k[0]]: x, [k[1]]: y, [k[2]]: z, ...r } = o; return attrs(r); };
for (let i = 0; i < 12; i++) except({ a: 1, b: 2 }, 'a', 'none', s1);
print(except({ a: 1, b: 2, [s1]: 3, 7: 4 }, 'b', s1, 7), '|', except({ a: 1, bc: 2 }, 'b' + 'c', { toString: () => 'a' }, 'x'), '|', except({ a: 1 }, 'a', 'a', 'a'));
// The setter of a prototype has no part in it.
Object.defineProperty(Object.prototype, 'trap', { set() { throw new Error('set'); }, get() { return 'up'; }, configurable: true });
for (let i = 0; i < 12; i++) print.last = attrs(often({ ['trap']: i, a: 1 }));
print(print.last, attrs(oftenRest({ ['trap']: 1, a: 1 })));
delete Object.prototype.trap;

// The copy is an object of its own: writes, new properties, other kinds of values in the same fields.
const make = (v) => { const c = { ...{ x: v, y: v, z: v, w: v, u: v } }; c.x = [v]; c.extra = v; c.more = v; return c; };
let sum = '';
for (const v of [1, 2, 1.5, 'text', { o: 1 }, null, 3, -0, NaN, 2 ** 31, 1n, true]) { const c = make(v), d = { ...c }; d.y = 0; sum += typeof c.y + (Object.is(c.y, v)) + Object.keys(d).join('') + (d.x === c.x) + ';'; }
print(sum);
// More properties before and after it, and copies of copies.
let state = { a: 0, b: { c: 0 } };
for (let i = 0; i < 40; i++) state = { ...state, a: state.a + 1, b: { ...state.b, c: i, ['n' + (i % 3)]: i }, ['p' + (i % 5)]: i };
print(JSON.stringify(state));
const both = (x, y) => ({ first: 1, ...x, middle: 2, ...y, a: 'last' });
for (let i = 0; i < 12; i++) both(state, {});
print(JSON.stringify(both({ first: 'x', a: 1, b: 2 }, { b: 3, middle: 'y', q: 1 })), JSON.stringify(both(null, 'ab')), Object.keys({ __proto__: { up: 1 }, ...{ a: 1 } }).join(), ({ __proto__: { up: 1 }, ...{ a: 1 } }).up);
// Objects whose keys come in many orders: each copy has the order of its source.
const orders = new Set();
for (let i = 0; i < 200; i++) { const o = {}; for (let j = 0; j < 5; j++) o['m' + ((i * 7 + j * (1 + (i % 4))) % 11)] = j; const c = often(o); orders.add(Object.keys(c).join()); if (Object.keys(c).join() !== Object.keys(o).join()) print('order', i); }
print(orders.size);
// A private name is no property of the copy, and a symbol comes after each string.
class Hidden { #p = 1; a = 2; static has(o) { return #p in o; } rest() { const { a, ...r } = this; return r; } copy() { return { ...this }; } into() { return { z: 0, ...this }; } }
{ const h = new Hidden(); h.b = 3; let r; for (let i = 0; i < 12; i++) r = [h, h.copy(), h.rest(), h.into()].map((o) => Hidden.has(o) + Reflect.ownKeys(o).join('')); print(r.join()); }
{ const s = Symbol('s'), f = (o) => { const { a, ...r } = o; return [{ ...o }, { z: 1, ...o }, r].map((c) => Reflect.ownKeys(c).map(String).join('') + c[s]).join(); }; let r; for (let i = 0; i < 12; i++) r = f({ [s]: i, a: 1, b: 2 }); print(r); }
