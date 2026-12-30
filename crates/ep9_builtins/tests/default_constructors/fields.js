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
