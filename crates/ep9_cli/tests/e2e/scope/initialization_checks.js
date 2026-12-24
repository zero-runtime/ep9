// A closure sees a binding that is not initialized yet as a ReferenceError, wherever it stands.
function check(name, f) {
  var out;
  try {
    out = String(f());
  } catch (e) {
    out = e.name + ': ' + e.message;
  }
  print(name.padEnd(26), out);
}
check('before', () => { { var f = () => x; f(); let x = 1; } });
check('before, called later', () => { var f = () => x; let x = 1; return f(); });
check('after', () => { let x = 1; var f = () => x; return f(); });
check('inside', () => { let x = (() => x)(); });
check('inside, called later', () => { let x = () => typeof x; return x(); });
check('typeof', () => { var f = () => typeof x; f(); let x; });
check('two deep', () => { var f = () => () => x; var g = f(); let x = 2; return g(); });
check('two deep, early', () => { var f = () => () => x; f()(); let x = 2; });
check('declaration', () => { return f(); let x = 1; function f() { return x; } });
check('declaration, later', () => { let x = 1; return f(); function f() { return x; } });
check('inner declaration', () => { { function f() { return x; } var g = f; } g(); let x = 1; });
check('declaration in a block', () => { let x = 1; { return f(); function f() { return x; } } });
check('switch, skipped', () => { switch (1) { case 0: let x = 1; case 1: return (() => x)(); } });
check('switch, not skipped', () => { switch (0) { case 0: let x = 1; case 1: return (() => x)(); } });
check('switch, in a block', () => { switch (1) { case 1: { let x = 3; return (() => x)(); } } });
check('switch, second time', () => {
  var r = '';
  for (var i = 0; i < 2; i++) {
    switch (i) {
      case 0: let x = 1; r += (() => x)(); break;
      case 1: try { r += x; } catch (e) { r += e.name; } r += typeof (() => { x = 2; return x; });
    }
  }
  return r;
});
check('store', () => { var f = () => { x = 1; }; f(); let x; });
check('store, constant', () => { var f = () => { x = 1; }; f(); const x = 2; });
check('store, constant, later', () => { var f = () => { x = 1; }; const x = 2; f(); });
check('store, then load', () => { var f = () => { x = 5; return x; }; let x; return f(); });
check('compound', () => { var f = () => { x += 1; }; f(); let x; });
check('for head', () => { for (let x of [(() => x)()]) ; });
check('for head, later', () => { var f; for (let x of [f = () => x]) ; f(); });
check('for body', () => { var fs = []; for (let x of [1, 2]) fs.push(() => x); return fs.map(f => f()); });
check('for update', () => { var fs = []; for (let i = 0; i < 3; fs.push(() => i), i++) ; return fs.map(f => f()); });
check('for initializer', () => { for (let i = 0, f = () => i; ; ) return f(); });
check('for initializer, early', () => { for (let f = (() => i)(), i = 0; ; ) return f; });
check('parameters', () => ((a, b = () => a) => b())(1));
check('parameters, early', () => ((a = (() => b)(), b) => a)());
check('parameters, body', () => ((a, b = 2) => { function f() { return a + b; } return f(); })(1));
check('parameters, pattern', () => (({ a, b = (() => a)() }) => b)({ a: 1 }));
check('parameters, pattern 2', () => (({ b = (() => a)(), a }) => b)({ a: 1 }));
check('catch pattern', () => { try { throw {}; } catch ({ a = (() => b)(), b }) { } });
check('destructuring', () => { let { a, b = (() => a)() } = { a: 4 }; return b; });
check('destructuring, early', () => { let { b = (() => a)(), a } = { a: 4 }; return b; });
check('class, method', () => { class C { static m() { return C.name; } } return C.m(); });
check('class, method, renamed', () => { class C { static m() { return C.name; } } var D = C; C = null; return D.m(); });
check('class, constructor', () => { class C { constructor() { this.c = C; } } return new C().c === C; });
check('class, field', () => { class C { f = C.name; } return new C().f; });
check('class, static field', () => { class C { static f = C.name; static g = (() => C.f)(); } return C.g; });
check('class, static block', () => { var r; class C { static { r = C.name; } } return r; });
check('class, computed key', () => { class C { [(() => C)()]() { } } });
check('class, computed method', () => { class C { [({ m() { return C; } }).m()]() { } } });
check('class, heritage', () => { class C extends (() => C)() { } });
check('class, private method', () => { class C { #p() { return C.name; } q() { return this.#p(); } } return new C().q(); });
check('class, before', () => { var f = () => new C(); f(); class C { } });
check('class, uses a later one', () => { class A { m() { return x; } } new A().m(); let x = 1; });
check('class, uses it later', () => { class A { m() { return x; } } var a = new A(); let x = 1; return a.m(); });
check('expression name', () => { var C = class D { m() { return D.name; } }; return new C().m(); });
check('this, before super', () => { class A { } class B extends A { constructor() { (() => this)(); super(); } } new B(); });
check('this, after super', () => { class A { } class B extends A { constructor() { super(); this.x = 1; this.y = this.x + 1; } } return new B().y; });
check('this, one way', () => {
  class A { } class B extends A { constructor(c) { if (c) super(); this.x = 1; return this; } }
  return new B(true).x + ', ' + (() => { try { new B(false); } catch (e) { return e.name; } })();
});
check('this, in a loop', () => {
  class A { } class B extends A { constructor() { for (var i = 0; i < 2; i++) { if (i) this.x = i; else super(); } this.z = this.x; } }
  return new B().z;
});
check('this, super twice', () => { class A { } class B extends A { constructor() { super(); this.a = 1; super(); } } new B(); });
check('this, in try', () => {
  class A { } class B extends A { constructor() { try { this.a; } catch (e) { super(); this.e = e.name; } finally { this.f = 2; } } }
  var b = new B(); return b.e + b.f;
});
check('branches', () => {
  var f = c => { if (c) x; else y; return x + y; };
  var r = [];
  for (var c of [0, 1]) try { r.push(f(c)); } catch (e) { r.push(e.message); }
  let x = 1;
  for (c of [0, 1]) try { r.push(f(c)); } catch (e) { r.push(e.message); }
  let y = 2;
  return r.concat(f(0), f(1));
});
check('loop, checked in the body', () => {
  var f = n => { while (n-- > 0) { x; } return x; };
  var r = [];
  for (var n of [0, 1]) try { f(n); } catch (e) { r.push(e.message); }
  let x = 7;
  return r.concat(f(0), f(2));
});
check('try, checked in the block', () => {
  var f = g => { try { g(); x; } catch (e) { return typeof e + x; } finally { x; } return x; };
  var r = [];
  for (var g of [() => 1, () => { throw 1; }]) try { f(g); } catch (e) { r.push(e.message); }
  let x = 8;
  return r.concat(f(() => 1), f(() => { throw 1; }));
});
check('short circuit', () => {
  var f = c => { (c && x) || (!c && 1); return x; };
  try { f(0); } catch (e) { var r = e.message; }
  let x = 9;
  return r + f(1);
});
check('optional chain', () => {
  var f = o => { o?.[x]; return x; };
  try { f(null); } catch (e) { var r = e.message; }
  let x = 'k';
  return r + f({});
});
check('direct eval', () => { var f = () => eval('x'); try { f(); } catch (e) { var r = e.message; } let x = 1; return r + f(); });
check('direct eval, store', () => { let x = 1; var f = () => eval('x = 2; x'); return f() + x; });
check('with', () => { var o = {}; var f = Function('o', 'let x = 1; with (o) { return () => x; }')(o); var a = f(); o.x = 2; return a + f(); });
(0, eval)("check('indirect eval', () => { var f = () => x; var r; try { f(); } catch (e) { r = e.message; } let x = 1; return r + f(); });");
check('generator', () => {
  function* g() { yield 0; x; yield 1; yield x; }
  var i = g(), r = [i.next().value];
  try { i.next(); } catch (e) { r.push(e.message); }
  let x = 3;
  i = g();
  return r.concat(i.next().value, i.next().value, i.next().value);
});
