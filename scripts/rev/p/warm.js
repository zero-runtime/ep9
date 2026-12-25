let sink = 0;
const add = (a, b) => a + b;
const cmp = (a, b) => a - b;
const dbl = (x) => x * 2;
const id = (x) => x;
function sum3(a, b, c) { return a + b + c; }
function empty() {}
function konst() { return 7; }
function getX(o) { return o.x; }
function setX(o, v) { o.x = v; }
function test(x) { return x > 1; }
class P {
  constructor(x) { this.x = x; }
  get gx() { return this.x; }
  set sx(v) { this.x = v; }
  get cx() { return this.x + 1; }
  m() { return this.x; }
  static of(x) { return new P(x); }
  toString() { return 'P' + this.x; }
  valueOf() { return this.x; }
  *[Symbol.iterator]() { yield this.x; }
}
class Q extends P {
  z = id(3);
  #h = 4;
  constructor(x) { super(x); this.q = 1; }
  m() { return super.m() + this.#h; }
  get h() { return this.#h; }
}
class R extends P {}
class S { constructor() { this.a = 1; this.b = 2; } }
function OldP(x) { this.x = x; }
OldP.prototype.m = function () { return this.x; };
function Empty() {}
function* gen(n) { for (let i = 0; i < n; i++) yield i; }
const lit = { k: 1, get lazy() { return this.k; }, f() { return this.k; } };
const px = new Proxy({}, { get(t, k) { return 5; }, has() { return true; } });
const bound = sum3.bind(null, 1, 2);
const tag = (s, ...v) => s.length + v.length;
function rest(...r) { return r.length; }
function def(a = konst()) { return a; }
const des = ({ x, k = 2 }) => x + k;
const cl = (() => { let n = 0; return { inc() { return ++n; }, get n() { return n; } }; })();
function rec(n) { return n ? rec(n - 1) : 0; }
function thr() { throw 1; }
function work() {
  sink += add(1, 2) + sum3(1, 2, 3) + konst();
  empty();
  sink += [3, 1, 2].sort(cmp).map(dbl).reduce(add, 0);
  sink += [3, 1, 2].filter(test).length + [1, 2].findIndex(test) + Array.from([1, 2], dbl).length;
  [1, 2].forEach(id);
  const p = new P(1);
  sink += p.gx + p.cx + p.m() + p;
  p.sx = 4;
  sink += getX(p);
  setX(p, 2);
  sink += `${p}`.length + [...p].length + P.of(2).x;
  const q = new Q(5);
  sink += q.m() + q.h + q.z + new R(1).x + new S().a + new OldP(3).m() + (new Empty() ? 1 : 0);
  for (const g of gen(2)) sink += g;
  sink += lit.lazy + lit.f() + px.foo + ('a' in px) + bound(3) + tag`a${1}b` + rest(1, 2) + rest(...[1, 2, 3]) + def() + def(1);
  sink += des({ x: 1 }) + cl.inc() * 0 + (cl.n ? 1 : 0) + rec(2);
  try { thr(); } catch { sink++; }
  sink += 'abc'.replace(/b/g, (m) => m + m).length + JSON.stringify({ toJSON() { return 1; } }).length;
  sink += Reflect.apply(sum3, null, [1, 2, 3]) + sum3.call(null, 1, 2, 3) + sum3.apply(null, [1, 2, 3]) + Reflect.construct(P, [3]).x;
  sink += Reflect.get(p, 'gx') + Object.entries({ get e() { return 1; } }).length + Object.assign({}, { get e() { return 2; } }).e;
  sink += new Map([[1, 2]]).forEach((v) => { sink += v; }) ?? 1;
  sink += eval('konst() + 1');
}
const W = +process.argv[2] || 0;
for (let i = 0; i < W; i++) work();
debugger;
work();
sink = sink | 0;
debugger;
console.log('done');
