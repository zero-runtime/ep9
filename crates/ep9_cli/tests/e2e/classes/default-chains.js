// stress-every: 5
// Classes with default constructors: a construct passes those without fields and makes the frames of
// those with fields at once (`construct_ic.rs`, PAST-DEFAULTS; `slow::call`, `default_fields`), and the same
// for bound classes and `Reflect.construct`. T1 code must leave the same facts (`t1_shared.rs` of ep9_cli).
{
class A { constructor(a, b) { this.a = a; this.n = arguments.length; this.t = new.target.name; } }
class B extends A {}
class C extends B {}
class D extends C { constructor(x) { super(x, 2, 3); this.d = 1; } }
class E extends D {}
function say(o) { return o.constructor.name + ' ' + Object.keys(o).map((k) => k + '=' + o[k]).join() + ' ' + (o instanceof A); }
for (let i = 0; i < 4; i++) print(say(new B(i)), say(new C(i, 1)), say(new D(i)), say(new E(i)));
print(say(new C(...[7, 8, 9])), say(new B), say(Reflect.construct(C, [1], E)));
}
{
class A { constructor() { this.k = 'A'; } }
class A2 { constructor() { this.k = 'A2'; } }
class B extends A {}
class C extends B {}
function make() { try { const o = new C(1); return o.k + ' ' + (Object.getPrototypeOf(o) === C.prototype) + ' ' + Object.keys(o); } catch (e) { return e.name + ' ' + (e.message.length > 0); } }
const out = [];
for (const p of [A, A2, A, Object, Array, function F() { this.k = 'F'; }, function G() { return { k: 'G' }; }, () => 1, null, Function.prototype, { a: 1 }, Math.max, async function h() {}, new Proxy(A, {}), A.bind(), A2]) {
  Object.setPrototypeOf(B, p);
  for (let i = 0; i < 3; i++) out.push(make());
}
out.forEach((l, i) => { if (i % 3 === 0) print(l, out[i + 1] === l && out[i + 2] === l); });
}
{
let swap = 0;
class A { constructor(x) { if (swap) { Object.setPrototypeOf(C, swap); } this.x = x; } }
class Z { constructor(x) { this.z = x; } }
class B extends A {}
class C extends B { }
class W extends C { w = 5; }
const one = (K, i) => Object.entries(new K(i)).join('/');
print(one(C, 1), one(C, 2), one(W, 3), one(W, 4));
swap = Z; print(one(C, 5)); swap = 0; print(one(C, 6), one(W, 7), one(W, 8));
const args = [1, 2];
Object.setPrototypeOf(C, B);
class P extends C { constructor() { super(...args, args.push(3)); } }
print(one(P), one(P), args.join());
}
{
class M extends Map {} class M2 extends M {} class S extends Set {} class R extends Array {} class R2 extends R {}
class X extends TypeError {} class X2 extends X {} class Q extends Promise {} class O extends Object {} class O2 extends O {}
class F extends Boolean {} class M3 extends M2 { size2 = this.size; tag = new.target; }
for (let i = 0; i < 3; i++) {
  const m = new M2([[1, 2], [3, 4]]), s = new S([1, 1, 2]), r = new R2(1, 2, 3), l = new R2(4), x = new X2('msg', { cause: i }), m3 = new M3([[1, 1]]);
  print(m.size, m.get(3), m instanceof M, s.size, r.length, r.join(), l.length, x.name, x.message, x.cause, x instanceof X, Object.getPrototypeOf(x) === X2.prototype, m3.size, m3.size2, m3.tag);
  print(new Q((f) => f(1)) instanceof Promise, Object.getPrototypeOf(new O2(5)) === O2.prototype, new F(i).valueOf(), new M(...[[[5, 6]]]).get(5), r.map((v) => v) instanceof R2);
}
for (const f of [() => new M(5), () => new Q(1), () => new R2(-1), () => M2(), () => new M2({ [Symbol.iterator]() { throw new RangeError('it'); } })]) try { f(); print('no error'); } catch (e) { print(e.name); }
}
{
const log = []; const ev = (v) => { log.push(v); return v; };
class A { constructor(...a) { ev('A ' + a.length + ' ' + new.target.name); this.a = a[0]; } }
class B extends A { b = ev('b' + this.a); }
class C extends B {}
class D extends C { [ev('key')] = ev('d' + this.b); #p = ev('p'); p() { return this.#p; } }
class E extends D { e = ev('e'); }
class G extends E { constructor(x) { super(x, x); ev('G'); } g = ev('g'); }
for (let i = 0; i < 3; i++) for (const K of [B, C, D, E, G]) { const o = new K(i, 1, 2); ev(Object.keys(o).join() + ' ' + (o.p ? o.p() : '-')); }
print(log.length); print(log.join(';'));
class T extends A { t = (() => { throw new Error('field'); })(); }
class T2 extends T { u = ev('never'); }
for (let i = 0; i < 3; i++) try { new T2(i); } catch (e) { print(e.message ?? e); }
class V extends (class { constructor() { return V.other; } }) { #v = 1; static has(o) { return #v in o; } }
V.other = {}; new V(); print(V.has(V.other)); try { new V(); } catch (e) { print(e.name); }
class N extends A { n = 1; } Object.setPrototypeOf(N, null); for (let i = 0; i < 2; i++) try { new N(); } catch (e) { print(e.name); }
class I extends Array { i = this.length; j = 2; } class I2 extends I { k = 3; } print(new I(1, 2, 3).i, new I2(1, 2).length, Object.keys(new I2(7, 8)).join(), new I2(...[4, 5, 6]).i);
// The first construct of each class comes from a function: under a forced tier that function has code, and the class has none yet.
class Q extends A { g = 1; } class Q2 extends Q { h = 2; } class Q3 extends class extends Q2 {} { i = 3; } class QM extends Map { z = 1; } class QM2 extends QM { y = this.size; } class QT extends Q { t = null.x; }
const first = [() => new Q(1), () => new Q2(1, 2), () => new Q3(...[1, 2]), () => new QM([[1, 2]]), () => new QM2([[1, 2], [3, 4]]), () => new QT(1), () => new QM2(5), () => Reflect.construct(Q2, [1], Q3)];
const row = (f) => { try { const o = f(); return Object.keys(o).map((k) => k + '=' + o[k]).join() + ' ' + (o.size ?? '-') + ' ' + Object.getPrototypeOf(o).constructor.name; } catch (e) { return e.name; } };
for (let i = 0; i < 3; i++) for (const f of first) print(row(f));
}
{
class A { constructor(...a) { this.v = a.join(); this.t = new.target.name; } }
class B extends A {} class C extends B { c = 1; }
function F(a, b) { this.v = a + '-' + b; this.t = new.target === F; }
const say = (o) => o.v + ' ' + o.t + ' ' + Object.keys(o).length;
const bA = A.bind(1, 'x', 'y'), bB = B.bind(2, 'z'), bC = C.bind(null), bF = F.bind({}, 1), bb = bB.bind(3, 'w'), bM = Map.bind(null, [[1, 2]]), bP = new Proxy(A, {}).bind(null, 9);
for (let i = 0; i < 3; i++) { print(say(new bA(i)), say(new bB(i, 5)), say(new bC(i)), say(new bF(i)), say(new bb(i)), new bM().size, say(new bP(i)), say(new bA(...[i, i])));
  print(say(Reflect.construct(bA, [i], bA)), say(Reflect.construct(bB, [i], C)), say(Reflect.construct(A, [i, i], bB)), say(Reflect.construct(bb, [], bB)), say(Reflect.construct(bF, [i], bF))); }
for (const f of [() => new (() => 1).bind(), () => new (Math.max.bind())(1), () => bA(1)]) try { f(); print('no error'); } catch (e) { print(e.name); }
}
{
class A { constructor(...a) { this.v = a.join(); this.t = new.target.name; } } class B extends A {} class C extends B { c = 1; }
function F(a, b) { this.v = a + '-' + b + arguments.length; this.t = typeof new.target; }
const say = (o) => o.v + ' ' + o.t + ' ' + (o instanceof B); const args = function () { return arguments; };
for (let i = 0; i < 3; i++) print(say(Reflect.construct(A, [i, 1])), say(Reflect.construct(B, [i], C)), say(Reflect.construct(C, args(i, 2, 3))), say(Reflect.construct(F, [i, 2, 3], B)), say(Reflect.construct(F, { length: 2, 1: i })), say(Reflect.construct(B, [, i, , 4])), Reflect.construct(Array, [3], B).length, Reflect.construct(B, [], Object) instanceof A);
const gets = []; const log = (n, v) => new Proxy({}, { get(t, k) { gets.push(n + String(k)); return k === 'length' ? 1 : v; } });
const nt = new Proxy(B, { get(t, k) { gets.push('nt ' + String(k)); return t[k]; } }); print(say(Reflect.construct(A, log('l ', 5), nt)), gets.join());
function G() {} Object.defineProperty(G, 'prototype', { writable: false, value: null }); class H { static get prototype2() { return 1; } } print(Object.getPrototypeOf(Reflect.construct(A, [], G)) === Object.prototype);
for (const f of [() => Reflect.construct(A), () => Reflect.construct(A, 1), () => Reflect.construct(A, null), () => Reflect.construct(() => 1, []), () => Reflect.construct(A, [], () => 1), () => Reflect.construct(A, [], undefined), () => Reflect.construct(), () => Reflect.construct(class extends A { constructor() {} }, []), () => Reflect.construct(class extends A { constructor() { return 1; } }, [])]) try { f(); print('no error'); } catch (e) { print(e.name); }
}
