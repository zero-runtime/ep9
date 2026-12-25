function outer(a, b) {
  const k = 10; let m = { deep: [1, 2] }; const un = undefined;
  var arguments_ = arguments.length;
  class Q { #p = 3; peek() { debugger; return this.#p; } static sm() { const z = super.toString; debugger; return z; } }
  const arrow = (z) => { debugger; return z + k; };
  new Q().peek(); Q.sm(); arrow(4);
  { let eval_ = 1; const async = 2, let_ = 3, of = 4, get = 5; debugger; use(eval_ + async + let_ + of + get); }
  debugger;
  return a + m.deep[0];
}
function use() {}
outer.call({ me: 1 }, 1, 'two');
function strictOne() { 'use strict'; let v = 1; debugger; return v; }
strictOne();
function* gg(q) { let inner = q; const r = yield inner; debugger; return r; }
const it = gg(5); it.next(); it.next(6);
