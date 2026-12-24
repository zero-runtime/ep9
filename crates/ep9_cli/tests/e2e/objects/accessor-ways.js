// stress-every: 7
// Each way through a getter and a setter: a value, a throw to a handler in the caller and above it, the
// value of a store whose setter changes its parameter, a pair with 1 half, accessors that are no plain
// function, an accessor that replaces itself, generators and async functions (`t1_shared.rs` of ep9_cli
// runs this program too).
let out = [];
const show = (v) => (typeof v === 'object' && v ? 'object' : typeof v + ':' + String(v));
const rec = (f) => { let r; try { r = show(f()); } catch (e) { r = 'throws ' + (e && e.name || e); } out.push(r); };
const row = (name) => { let h = 0; const all = out.join('|'); for (let i = 0; i < all.length; i++) h = (h * 31 + all.charCodeAt(i)) | 0; print(name, out.length, h, out.slice(-4).join(' ')); out = []; };

class T {
  constructor(i) { this.i = i; this.log = ''; }
  get plain() { return this.i; }
  get v() { this.log += 'g'; if (this.i % 5 === 0) throw 'G' + this.i; return this.i; }
  set v(x) { this.log += 's'; if (x % 7 === 0) throw 'S' + x; this.i = x; }
  get only() { return this.i + 1; }
  set just(x) { this.i = x; return 'no'; }
  // The parameter and the value of the store are 2 slots.
  set kept(x) { x = null; const a = []; for (let k = 0; k < 4; k++) a.push({ k }); this.n = a.length; }
}
const caller = (t) => {
  'use strict'; let r = '';
  for (let k = 0; k < 3; k++) {
    try { r += t.v; t.v = k * 3 + t.i; r += t.plain; } catch (e) { r += 'C' + e; t.i++; continue; } finally { r += 'F'; }
    r += '.';
  }
  return r + t.log;
};
const through = (t) => { 'use strict'; return t.v; };
const caught = (t) => { try { return through(t); } catch (e) { return 'x' + e; } };
const value = (t) => { 'use strict'; const r = (t.kept = { o: t.i, s: 'v' + t.i }); return r.s + r.o + t.n; };
const chain = (t) => { 'use strict'; const b = new T(0); return (t.just = b.just = t.i + 2) + t.i + b.i; };
const compound = (t) => { 'use strict'; return [(t.v += 1), t.v++, ++t.v, (t.v ||= 5), (t.v &&= 4), t.only].join(); };
const sloppy = (t) => { t.only = 1; return 'sloppy ' + t.just; };
const strict = (t) => { 'use strict'; t.only = 1; return 'no throw'; };
const self = (t) => { 'use strict'; let t2 = t; t2 = t2.plain; return t2; };
function* yields(t) { 'use strict'; for (let k = 0; k < 3; k++) { try { yield t.v; t.v = k; yield (t.v = k + 1); } catch (e) { yield 'c' + e; } } }
const parts = (t) => { 'use strict'; const { v, log = 'L', ...rest } = t; return v + log + Object.keys(rest); };
for (let i = 1; i < 60; i++) for (const f of [caller, caught, value, chain, compound, sloppy, strict, self, (t) => [...yields(t)].join(), parts]) rec(() => f(new T(i)));
row('ways');

// Accessors that are no plain function with bytecode.
class K { static get k() { return 1; } }
const get = (o) => { 'use strict'; return o.p; }, put = (o, v) => { 'use strict'; return (o.p = v); };
const of = (get, set) => Object.defineProperty({ q: 3 }, 'p', { get, set, configurable: true });
const list = [
  of(function () { return this.q; }, function (v) { this.q = v; }), of(Object.keys, Object.keys), of(K, K), of(undefined, undefined),
  of(function () { return this.q; }.bind({ q: 'bound' }), function (v) { out.push('B' + this.q + v); }.bind({ q: 1 })),
  of(new Proxy(function () { return 'proxy'; }, {}), new Proxy(function (v) { out.push('P' + v); }, {})),
  of(() => 'arrow', (v) => { out.push('A' + v); }), of(function* () { yield 1; }, async function (v) {}),
];
for (const o of list) for (let i = 0; i < 12; i++) { rec(() => get(o)); rec(() => put(o, i)); rec(() => get(Object.create(o))); }
const size = (m) => { 'use strict'; return m.size; }, source = (r) => { 'use strict'; return r.source + r.flags; };
for (let i = 0; i < 12; i++) { rec(() => size(new Map([[i, 1], [1, 1]]))); rec(() => size({})); rec(() => source(/a/g)); }
row('other functions');

// The property changes while the frame of its accessor is on the stack.
class Z {
  get own() { Object.defineProperty(this, 'own', { value: 'own', configurable: true }); return 'first'; }
  get proto() { delete Z.prototype.proto; Z.prototype.proto = 'data'; return 'once'; }
}
const own = (o) => { 'use strict'; return o.own; }, pr = (o) => { 'use strict'; return o.proto; };
for (let i = 0; i < 20; i++) {
  const z = new Z(); rec(() => own(z)); rec(() => own(z)); rec(() => pr(z)); rec(() => pr(z));
  if (i % 6 === 5) Object.defineProperty(Z.prototype, 'proto', { get() { delete Z.prototype.proto; Z.prototype.proto = 'd' + i; return 'again'; }, configurable: true });
}
row('changes');

// A dictionary with accessors, a megamorphic site, a string receiver, a collection.
const dict = {}; for (let i = 0; i < 40; i++) dict['d' + i] = i; for (let i = 0; i < 30; i++) delete dict['d' + i];
Object.defineProperty(dict, 'p', { get() { return 'dict'; }, set(v) { this.d35 = v; } });
String.prototype.p = 's';
for (let i = 0; i < 20; i++) { rec(() => get(dict)); rec(() => put(dict, i)); rec(() => get(Object.create(dict))); rec(() => dict.d35); rec(() => get('text')); }
for (let i = 0; i < 40; i++) { const o = of(function () { return 'mega' + this.q; }, function (v) { this.q = v; }); o['m' + (i % 9)] = i; rec(() => get(o)); rec(() => put(o, i)); if (i % 13 === 0) gc(); }
delete String.prototype.p;
row('other receivers');

// Getters that recurse, with calls, constructs and callbacks between. (A full stack is in `t1_access.rs`
// of ep9_tier: how deep it is differs between the tiers, and with it the calls that a fact names.)
class N {
  constructor(d) { this.d = d; }
  get r() { return this.d <= 0 ? 0 : [1].map(() => new N(this.d - 1).r + 1)[0]; }
  get q() { return this.d <= 0 ? 0 : Reflect.get(new N(this.d - 1), 'q') + 1; }
  get w() { return this.d <= 0 ? 0 : new N(this.d - 1).w + 1; }
}
for (let i = 0; i < 30; i++) { const m = new N(i); rec(() => m.r + m.q + m.w); }
row('depth');

// Operands of 2 bytes: constants, slots and registers.
{
  class W { constructor() { this.k = 1; } }
  for (let i = 0; i < 300; i++) {
    if (i % 3) W.prototype['p' + i] = i;
    else Object.defineProperty(W.prototype, 'p' + i, { get: i % 2 ? function () { return this.k + i; } : function () { return this.k; }, set(v) { this.k = v; }, configurable: true });
  }
  const lines = (f) => Array.from({ length: 300 }, (_, i) => f(i)).join('');
  const reads = new Function('o', '"use strict"; let s = 0;' + lines((i) => `const v${i} = o.p${i}; s = (s + v${i}) | 0;`) + 'return s;');
  const writes = new Function('o', 'i', '"use strict"; let s = 0;' + lines((i) => `const w${i} = (o.p${(i * 3) % 300} = i + ${i}); s = (s + w${i} + o.k) | 0;`) + 'return s;');
  for (let i = 0; i < 14; i++) { rec(() => reads(new W())); rec(() => writes(new W(), i)); }
  row('wide');
}
