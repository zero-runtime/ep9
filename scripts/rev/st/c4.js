class A {
  static s = f(1);
  static { f(2); }
  x = f(3);
  ['k' + f(4)] = 5;
  get g() { return this.x; }

  m() { return f(6); }
}
class B extends A { y = f(7); }
class D extends A { constructor() { super(); this.z = 1; } w = f(8); }
class N { }
function f(v) { return v; }
new B().m(); new D(); new N(); new A().g;
const o = { get p() { return 1; }, q: (a) => a + 1, r(b) { return b; } };
o.p; o.q(1); o.r(2);
