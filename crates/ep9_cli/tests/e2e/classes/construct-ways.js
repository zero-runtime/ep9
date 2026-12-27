// stress-every: 7
// Each way through `new` and `super(...)`: the first shape and the constant fields of a class are kept
// per constructor (`construct_ic.rs`), and T1 text pushes the 2 frames itself (`t1_shared.rs` of ep9_cli
// runs this program too). Each part first runs the common case until it is kept, then the change.
let out = [];
const show = (v) => typeof v + ':' + String(v);
const rec = (f) => { let r; try { r = show(f()); } catch (e) { r = 'throws ' + (e && e.name || e) + ' ' + (e && e.message ? e.message.length > 0 : ''); } out.push(r); };
const row = (name) => { let h = 0; const all = out.join('|'); for (let i = 0; i < all.length; i++) h = (h * 31 + all.charCodeAt(i)) | 0; print(name, out.length, h, out.slice(-2).join(' ')); out = []; };
const each = (f, n = 12) => { for (let i = 0; i < n; i++) rec(() => f(i)); };
const text = (o) => JSON.stringify(o) + Object.keys(o) + (Object.getPrototypeOf(o) === Object.prototype);

// The prototype of the object.
function P(a, b) { this.a = a; this.b = b; }
const makeP = (i) => { const o = new P(i, 'x'); return o.a + o.b + o.tag + (o instanceof P); };
each(makeP); P.prototype.tag = 1; each(makeP); P.prototype = { tag: 2 }; each(makeP);
P.prototype = null; each(makeP); P.prototype = 7; each((i) => { const o = new P(i, 1); return o.tag + text(o); });
P.prototype = { tag: 3 }; each(makeP); Object.freeze(P); each(makeP);
const protos = [{ tag: 4 }, { tag: 5 }, null];
function Q(a) { this.a = a; }
each((i) => { Q.prototype = protos[i % 3]; const o = new Q(i); return o.tag + text(o); }, 30);
row('prototype');

// Constructors that change: ES5 classes as TypeScript and Babel write them and a frozen one keep a fast
// shape; one with a deleted `length` is in dictionary mode. The place of `prototype` in the table moves
// with a delete and with a larger table. (`construct-refits.js` has the changes of both.)
// (A gc() empties the table of first shapes, which else replaces an entry at each 512th request only.)
const extend = (d, b) => { Object.setPrototypeOf(d, b); function T() { this.constructor = d; } T.prototype = b.prototype; d.prototype = new T(); };
const fixed = (d, b) => { Object.setPrototypeOf(d, b); d.prototype = Object.create(b.prototype, { constructor: { value: d } }); Object.defineProperty(d, 'prototype', { writable: false }); };
const make = (C) => (i) => { const o = new C(i, 2); return text(o) + o.tag + (Object.getPrototypeOf(o) === C.prototype); };
function Base(k) { this.kind = k; } Base.prototype.tag = 'base';
function Leaf(k, v) { Base.call(this, k); this.v = v; } extend(Leaf, Base);
function Tip(k) { Leaf.call(this, k, 1); this.tip = 0; } extend(Tip, Leaf);
function Fix(k) { Base.call(this, k); this.f = 1; } fixed(Fix, Leaf);
function Ice(k) { this.i = k; } Ice.prototype = { tag: 'ice' }; Object.freeze(Ice);
for (const C of [Leaf, Tip, Fix, Ice]) { each(make(C)); C.prototype.tag = C.name; each(make(C)); C.prototype = { tag: 'new' }; each(make(C)); gc(); each(make(C)); }
Leaf.prototype = { tag: 'last' }; each(make(Leaf), 520);
function Table(a) { this.a = a; } delete Table.length; Table.prototype.tag = 't'; each(make(Table));
for (let k = 0; k < 36; k++) { Table['p' + k] = k; if (k % 3 === 2) delete Table['p' + (k >> 1)]; if (k % 9 === 8) Table.prototype = { tag: k }; if (k % 4 === 1) gc(); each(make(Table)); }
// After the delete the entry behind `prototype` is at its old place, with the old value of it.
function Moved(a) { this.a = a; } Moved.prototype = { tag: 'old' }; delete Moved.name; Moved.copy = Moved.prototype;
each(make(Moved)); delete Moved.length; Moved.prototype = { tag: 'new' }; each(make(Moved)); gc(); each(make(Moved)); Moved.prototype = Moved.copy; each(make(Moved));
row('dictionary mode');

// new.target.
class K { x = 1; y = 'k'; constructor(a) { this.a = a; this.t = new.target === K; } }
class K2 { z = 0; }
const makeK = (i) => { const o = Reflect.construct(K, [i], [K, K2, P, Map][i & 3]); return text(o) + (o instanceof K) + (o instanceof K2); };
each((i) => text(new K(i))); each(makeK, 24); each((i) => text(new K(i)));
function F(a) { this.nt = new.target === F; this.a = a; }
const bound = F.bind(null, 'b');
each((i) => text(new bound(i))); each((i) => text(Reflect.construct(F, [i], K2)));
each((i) => text(Reflect.construct(bound, [i], i & 1 ? bound : K)));
const proxy = new Proxy(K, {}), trap = new Proxy(K, { get(t, k, r) { return k === 'prototype' ? { own: 1 } : Reflect.get(t, k, r); } });
each((i) => text(new proxy(i))); each((i) => { const o = new trap(i); return text(o) + o.own; });
each(() => new (() => 1)()); each(() => new ({ m() {} }).m()); each(() => K(1)); each(() => K.call({}, 1)); each(() => new 5);
row('new.target');

// The result of the constructor.
const other = { other: 1 };
function Ret(v) { this.v = 1; return v; }
class RetK { f = 1; constructor(v) { return v; } }
class RetD extends RetK { g = 2; constructor(v, w) { super(v); return w; } }
class RetN extends RetK { constructor(v, w) { if (v) super(v); return w; } }
const values = [undefined, null, 1, 'a', true, Symbol.iterator, 1n, other, [1], () => 1, new Proxy({}, {})];
const what = (o) => o === other ? 'other' : typeof o + (typeof o === 'object' ? Object.keys(o) : '');
for (let k = 0; k < 3; k++) for (const v of values) {
  rec(() => what(new Ret(v))); rec(() => what(new RetK(v)));
  for (const w of [undefined, 3, other]) { delete other.g; delete other.f; rec(() => what(new RetD(v, w))); rec(() => what(new RetN(v, w))); rec(() => what(new RetN(0, w))); }
}
row('results');

// super(...): never, twice, a parent that changes, a parent that is no constructor.
let parent = 'A', order = '';
class A { constructor(x) { this.p = 'A' + x + (new.target === D); } }
class A2 { q = 5; constructor(x) { this.p = 'B' + x; order += 's'; } }
class D extends A { r = 1; constructor(x, how) { if (how !== 1) super(x); if (how === 2) super(x + 1); if (how === 3) { try { super(x); } catch (e) { order += e.name[0]; } } this.d = x; } }
class DD extends D {}
class D3 extends DD { constructor(...a) { const get = () => this; super(...a); this.same = get() === this; } }
each((i) => text(new D(i))); each((i) => text(new D(i, i & 3)), 16); each((i) => text(new D3(i, i & 3)), 16);
Object.setPrototypeOf(D, A2); each((i) => text(new DD(i))); each((i) => text(new D3(i)));
Object.setPrototypeOf(D, function (x) { this.fn = x; }); each((i) => text(new D3(i)));
for (const bad of [null, {}, Math.max, () => 1, new Proxy(() => 1, {})]) { Object.setPrototypeOf(D, bad); each((i) => text(new DD(i)), 4); }
Object.setPrototypeOf(D, new Proxy(A, {})); each((i) => text(new DD(i))); Object.setPrototypeOf(D, A); each((i) => text(new DD(i)));
class Nul extends null { constructor(i) { if (i & 1) super(); return i & 2 ? {} : undefined; } } each((i) => text(new Nul(i)));
class Arr extends Array { n = 1; } each((i) => { const a = new Arr(1, 2, i); return a.length + text(a); });
class Err extends Error { code = 'E'; constructor(m) { super(m); this.name = 'Err'; } } each((i) => { const e = new Err('m' + i); return text(e) + e.message + (e.stack.length > 0); });
out.push(order); row('super');

// The fields of a class: constants of each kind, private names, methods, accessors, many of them, and
// the ones that are no constants.
const syms = [Symbol('s'), Symbol('t')];
class C1 { a = 0; b = -5; c = 1.5; d = 'str'; e = null; f; g = true; h = false; i = 1e300; j = 100000; }
class C2 { #a = 0; #b = 'p'; #c; c = 3; sum() { return this.#a + this.#b + this.#c + this.c; } set(v) { this.#a = v; this.#c = v; return this; } static has(o) { return #a in o; } }
class C3 { #m() { return this.x; } get #g() { return 'g' + this.x; } x = 4; run() { return this.#m() + this.#g; } }
class C4 { f1 = 1; f2 = 2; f3 = 3; f4 = 4; f5 = 5; f6 = 6; f7 = 7; f8 = 8; f9 = 9; f10 = 10; f11 = 11; f12 = 12; f13 = 13; f14 = 14; f15 = 15; constructor(n) { this.n = n; } }
class C5 { a = 1; b = [this.a]; c = { v: this.b }; d = () => this.a; e = 2; }
class C6 { [syms[0]] = 1; ['k' + 1] = 2; 3 = 4; [syms[1]] = 5; }
class C7 { x = 1; constructor() { this.x += 1; this.y = this.x; delete this.x; } }
class C8 { x = 1; constructor(v) { Object.defineProperty(this, 'x', { value: v, writable: false }); } }
class C9 { a = 1; a = 2; b = 3; constructor(i) { if (i & 1) this.a = 'x' + i; else this.z = i; } }
each((i) => text(new C1()) + new C1().f); each((i) => { const o = new C2(), p = new C2().set(i); return o.sum() + p.sum() + C2.has(o) + C2.has({}) + text(o); });
each((i) => { const o = new C3(); o.x = i; return o.run() + new C3().run(); }); each((i) => text(new C4(i))); each((i) => text(new C5()) + new C5().d());
each((i) => { const o = new C6(); return text(o) + String(Reflect.ownKeys(o).map(String)) + o[syms[1]]; }); each(() => text(new C7())); each((i) => { 'use strict'; const o = new C8(i); o.x = 1; return o.x; }); each((i) => text(new C8(i)) + text(new C9(i)));
// The value of a parameter, a `var` and a `let` that change after the class is made: no constants.
const late = (v) => { var w = v; let l = v; class B { a = v; b = w; c = l; d = 1; } const r = []; for (let i = 0; i < 6; i++) { v = i; w = 'w' + i; l = -i; const o = new B(); r.push(o.a, o.b, o.c, o.d); } return r.join(); };
each((i) => late('s' + i));
row('fields');
// Each object has values of its own, and a class of each evaluation has a prototype of its own.
const list = Array.from({ length: 20 }, () => new C1()); list.forEach((o, i) => { o.a = i; o['n' + (i & 3)] = i; }); out.push(JSON.stringify(list));
const mk = (v) => class { a = 1; b = 'c'; m() { return v + this.a; } };
const classes = [mk(1), mk('q'), mk(2.5)]; each((i) => { const o = new classes[i % 3](); o.a += i; return o.m() + text(o); }, 30);
const ctors = Array.from({ length: 300 }, (_, k) => { function G(x) { this.k = k; this.x = x; } G.prototype.k2 = k * 2; return G; });
each((i) => { const G = ctors[(i * 7) % 300], o = new G(i); return o.k + o.k2 + o.x + (o instanceof G); }, 900);
row('evaluations');

// The shape of the prototype changes: a setter or a read-only property on it takes the store.
function S(v) { this.v = v; this.w = v; }
const makeS = (i) => { const o = new S(i); return text(o) + o.v + o.w + (o.got || ''); };
each(makeS); Object.defineProperty(S.prototype, 'w', { set(v) { Object.defineProperty(this, 'got', { value: v * 2 }); }, configurable: true }); each(makeS);
Object.defineProperty(S.prototype, 'v', { value: 'ro' }); each(makeS); delete S.prototype.w; each(makeS); Object.freeze(S.prototype); each(makeS);
class W { set x(v) { order += 'never'; } x = 1; } each(() => text(new W()));
// The object leaves the constructor before its end, also by a throw.
let left; class L { a = 1; constructor(i) { left = this; this.b = i; if (i % 3 === 0) throw new RangeError('at ' + i); this.c = i; } }
each((i) => { try { new L(i); } catch (e) { return e.name + text(left); } return text(left); });
// Arguments: fewer, more, `arguments`, a rest, defaults.
class Ar { constructor(a, b = 'd', ...r) { this.all = [a, b, r.length, arguments.length].join(); } }
each((i) => [new Ar(), new Ar(i), new Ar(i, 2, 3, 4), new Ar(...[i, 1, 2])].map(text).join());
// A chain, and a construct in the arguments of a construct.
class Node1 { next = null; v = 0; constructor(d) { this.v = d; if (d > 0) this.next = new Node1(d - 1); } }
each((i) => { let n = 0; for (let o = new Node1(50 + i); o; o = o.next) n += o.v; return n; });
each((i) => text(new K(new K(new Node1(i % 4)))));
row('ways out');

// A host function that throws in the first frame of the stack: the function is a promise job.
const parse = (s) => { 'use strict'; const v = JSON.parse(s); return v + 1; };
Promise.all(Array.from({ length: 40 }, (_, i) => Promise.resolve(i % 3 ? '' + i : '{').then(parse).then((v) => rec(() => v), (e) => rec(() => e.name)))).then(() => row('jobs'));
