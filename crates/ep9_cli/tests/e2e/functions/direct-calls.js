// Calls and constructs between functions that all get baseline code (the direct call and return
// of T1 S6 head 3). `t1_ic.rs` of ep9_tier runs this program too. 1 line per step.
let out = '';
function step(name, v) { out += name + ': ' + v + '\n'; }
function show(f) { try { return String(f()); } catch (e) { return 'throws ' + (e && e.name ? e.name : e); } }
function again(f) { return [0, 1, 2, 3].map(() => show(f)).join(' '); }

function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
function even(n) { return n === 0 ? true : odd(n - 1); }
function odd(n) { return n === 0 ? false : even(n - 1); }
step('recursion', [fib(10), even(10), odd(7), even(5)]);

function counter(n) { return (d) => { n = n + d; return n; }; }
function twice(f, d) { return f(d) + '/' + f(d); }
const c1 = counter(10), c2 = counter(100);
step('2 contexts at 1 site', [twice(c1, 1), twice(c2, 5), twice(c1, 2), twice(c2, -5)]);

function two(a, b) { return a + ':' + b + ':' + arguments.length; }
function argc(x) {
  return [two(), two(x), two(x, 2), two(x, 2, 3), two(x, 2, 3, 4), two.length].join();
}
step('argc 0 to 4 of 2 formals', again(() => argc('x')));
function nine(a, b, c, d, e, f, g, h, i) { let x = a, y = i; return [x, b, c, d, e, f, g, h, y].join(''); }
function ten() { return nine(1, 2, 3, 4, 5, 6, 7, 8, 9) + nine(1, 2, 3) + nine(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11); }
step('many arguments', again(ten));
function mapped(a, b) { arguments[0] = 'm'; b = 'n'; return a + arguments[1] + arguments.length; }
function rest(a, ...r) { return a + r.length + r.join(''); }
function dflt(a, b = a + 1) { return a + ',' + b; }
function kinds() { return [mapped(1, 2), mapped(1), rest(1), rest(1, 2, 3), dflt(1), dflt(1, 5), dflt(1, undefined)].join(); }
step('arguments, rest, default', again(kinds));

function live(a, b) { return a * 100 + fib(a) * 10 + (b + fib(b)) * (a - fib(3)); }
step('registers over a call', [live(5, 6), live(2, 1), live(7, 0)]);

const self = this;
function sloppy() { return this === self ? 'global' : typeof this + this; }
function strict() { 'use strict'; return typeof this + this; }
const o = { sloppy, strict, name: 'o', toString() { return this.name; }, get() { return this.name; } };
const p = { __proto__: o, name: 'p' };
function receivers(q) { return [sloppy(), strict(), q.sloppy(), q.strict(), q.get(), q.toString()].join(); }
step('receivers', again(() => receivers(o) + ' ' + receivers(p)));
Number.prototype.sloppy = sloppy; Number.prototype.strict = strict;
String.prototype.sloppy = sloppy; String.prototype.strict = strict;
function primitives(v) { return v.sloppy() + ' ' + v.strict(); }
step('primitive receivers', [primitives(5), primitives('s'), primitives(0.5), primitives('t'), primitives(6)]);

class K { constructor(x) { this.x = x; } m() { return this.x; } static s(y) { return y + 1; } }
function site(f) { return f(3); }
const callees = [(x) => x + 1, (x) => x * 2, function (x) { return x - 1; }, Object, K, 5, K.s, undefined, (x) => x];
step('many callees at 1 site', callees.map((f) => show(() => typeof site(f) + site(f))).join(' '));
step('and again', callees.map((f) => show(() => typeof site(f) + site(f))).join(' '));

let log = '';
function thrower(n) { if (n > 1) throw new RangeError('n' + n); return n; }
function mid(n) { try { return thrower(n) + 1; } finally { log += 'f' + n; } }
function outer(n) { try { return mid(n); } catch (e) { return e.message + '!'; } }
step('a throw over 2 frames', [outer(0), outer(1), outer(2), outer(3), log]);
step('a throw to the script', [0, 1, 2, 3].map((n) => show(() => mid(n))));
function rethrow(n) { try { mid(n); } catch (e) { throw e.message; } return 'no'; }
step('a new throw in the handler', [0, 1, 2, 3].map((n) => show(() => rethrow(n))));

function Plain(x) { this.x = x; }
function Obj(x) { this.x = x; return { y: x }; }
function Prim(x) { this.x = x; return 7; }
function Str(x) { this.x = x; return 's' + x; }
function Throws(x) { this.x = x; thrower(x); }
function Nested(x) { this.x = new Plain(x).x + new Obj(x).y; this.t = new.target === Nested; }
function makes(x) {
  return [new Plain(x).x, new Obj(x).y, new Obj(x).x, new Prim(x).x, new Str(x).x, new Nested(x).x, new Nested(x).t, new Plain().x].join();
}
step('constructs', again(() => makes(4)));
step('a throw in a constructor', [0, 1, 2, 3].map((n) => show(() => new Throws(n).x)));
class D extends K { constructor(x, r) { if (x > 0) super(x); if (r) return r; } }
function derived(x, r) {
  try { return new D(x, r).x; } catch (e) { return e.name === 'TypeError' ? 'a primitive' : 'no super'; }
}
step('derived constructors', [derived(1), derived(0), derived(2, { x: 'r' }), derived(0, { x: 's' }), derived(3, 5), derived(4)]);
function newSite(F) { return new F(2); }
step('many constructors at 1 site', [Plain, Obj, Prim, Str, K, Throws, Plain, Nested].map((F) => show(() => newSite(F).x + '' + newSite(F).y)).join(' '));

function* gen(n) { for (let i = 0; i < n; i++) yield i * 2; }
function drain(n) { let s = 0; for (const v of gen(n)) s += v; return s; }
function starts(n) { return drain(n) + typeof gen(n); }
step('generator callees', [starts(3), starts(4), starts(5), starts(6)]);

function depth(n) { return n === 0 ? 0 : 1 + depth(n - 1); }
step('depth', [depth(10), depth(200), depth(200)]);
print(out.trimEnd());
