class A { constructor(f) { this.s = f ? f() : new Error('e').stack; } }
class B extends A {}
class C extends B {}
class D extends C { d = 1; }
class E extends D {}
class F extends E { constructor(x) { super(x); } }
const lines = (o) => o.s.split('\n').slice(1).map((l) => l.trim().replace('at ', '')).join(' | ');
for (let i = 0; i < 3; i++) for (const K of [B, C, D, E, F]) print(lines(new K));
print(lines(new C(...[]))); print(lines(Reflect.construct(C, []))); print(lines(new (C.bind(null, undefined)))); print(lines(Reflect.construct(E, [undefined], A)));
class X extends Error {} class X2 extends X {} class X3 extends X2 { x = new Error('x').stack; }
for (let i = 0; i < 3; i++) { print(lines({ s: new X2('m').stack })); const x = new X3('m'); print(lines({ s: x.stack }), '&', lines({ s: x.x })); }
class M extends Map {} class M2 extends M {} class M3 extends M2 { m = 1; }
for (const K of [M2, M3]) for (let i = 0; i < 2; i++) try { new K(3); } catch (e) { print(e.name, lines({ s: e.stack })); }
class R0 { constructor() { return 1; } } class R1 extends R0 {} print(typeof new R1);
class V extends A { constructor() { return 1; } } class V2 extends V {} class V3 extends V2 { v = 1; } class V4 extends A { constructor() { } } class V5 extends V4 {}
for (const K of [V, V2, V3, V5]) for (let i = 0; i < 2; i++) try { new K(); } catch (e) { print(e.name, lines({ s: e.stack })); }
let deep = A; for (let i = 0; i < 15; i++) deep = class L extends deep {}; print(lines(new deep).split(' | ').length);
