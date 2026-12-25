class A { constructor(a, b) { this.a = a; this.n = arguments.length; this.t = new.target.name; } }
class B extends A {}
class C extends B {}
class D extends C { constructor(x) { super(x, 2, 3); this.d = 1; } }
class E extends D {}
function say(o) { return o.constructor.name + ' ' + Object.keys(o).map((k) => k + '=' + o[k]).join() + ' ' + (o instanceof A); }
for (let i = 0; i < 4; i++) print(say(new B(i)), say(new C(i, 1)), say(new D(i)), say(new E(i)));
print(say(new C(...[7, 8, 9])), say(new B), say(Reflect.construct(C, [1], E)));
