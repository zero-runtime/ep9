// Generators as methods (class, static, private, super), with each kind of receiver and
// parameter list, and the readers that end one early.
const L = (...a) => print(a.map(x => typeof x === 'object' && x ? JSON.stringify(x) : String(x)).join(' '));
class Base { *m(a) { yield ['base', a, this.k]; } static *s() { yield 'bs'; } }
class C extends Base {
  k = 5; #p = 7;
  *m(a, b = a + 1) { yield* super.m(a); yield [a, b, this.#p]; return 'm'; }
  static *s() { yield* super.s(); yield this === C; }
  *[Symbol.iterator]() { yield this.k; yield this.#p; }
  *#q() { yield this.#p++; } q() { return this.#q(); }
  get g() { return (function* (t) { yield t.k; })(this); }
}
const c = new C();
L([...c.m(1)], [...C.s()], [...c], [...c.q()], [...c.q()], [...c.g]);
const o = { *a() { yield* arguments; }, *'b c'(...r) { yield r.length; yield* r; }, k: 1, *t() { 'use strict'; yield this; } };
L([...o.a(1, 2, 3)], [...o['b c'](4, 5)]);
const bare = o.t; L([...bare()].length, [...bare.call(9)][0]);
function* sloppy() { yield typeof this; yield this === globalThis; }
L([...sloppy()], [...sloppy.call(1)]);
const [x, , y = 9, ...z] = (function* () { yield 1; yield 2; yield; yield 4; yield 5; })();
L(x, y, z);
let closed = 0;
function* w() { try { yield 1; yield 2; yield 3; } finally { closed++; } }
const [f1] = w(); for (const v of w()) if (v === 2) break;
(function () { for (const v of w()) return v; })();
try { for (const v of w()) throw 1; } catch (e) { L('threw', e); }
L(f1, closed, Math.max(...w()), closed, Array.from(w(), v => v * 2), new Set(w()).size, Object.fromEntries((function* () { yield ['a', 1]; })()));
function* fib() { let [a, b] = [0, 1]; for (;;) { yield a; [a, b] = [b, a + b]; } }
let n = 0, last; for (const v of fib()) { last = v; if (++n > 60) break; } L(n, last);
function* many(a, b, c, d, e, f, g, h, i, j) { let s = a + b; yield s; let t = c + d, u = e + f; yield t; { let q = g + h; yield u; yield q; const r = () => q + i + j; yield r; } yield [a, b, c, d, e, f, g, h, i, j, s, t, u].join(''); }
L([...many(1, 2, 3, 4, 5, 6, 7, 8, 9, 10)].map(v => typeof v === 'function' ? v() : v));
L([...many(1)].slice(-1), [...many(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12)].length);
