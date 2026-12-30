let depth = 0, seen = 0;
class A { constructor() { depth++; new C(); } } class B extends A {} class C extends B {}
class A1 { constructor() { depth++; new D(); } } class D extends A1 { d = 1; } class E extends D { e = 1; }
class M extends Map { constructor(x) { super(x); depth++; new M(x); } } class N extends M {}
class R { constructor() { depth++; Reflect.construct(S, []); } } class S extends R {}
class Bo { constructor() { depth++; new bo(); } } const bo = Bo.bind(null, 1);
for (const K of [C, E, N, S, Bo, C]) { depth = 0; try { new K(); print('no error'); } catch (e) { print(e.name, depth > 100); } }
let top = class { constructor() { this.x = 1; } }; for (let i = 0; i < 3000; i++) top = class extends top {}; print(new top().x, Reflect.construct(top, []).x);
let f = class { constructor() { this.x = 1; } }; for (let i = 0; i < 40; i++) f = class extends f { y = i; }; print(new f().x, new f().y);
