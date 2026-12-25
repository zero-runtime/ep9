// Constructors that run a while (some for 12 ms: a client comes and sets breakpoints meanwhile), in each way
// that T0 and T1 enter them.
const out = []; const log = (x) => { out.push(String(x)); };
let cnt = 0;
function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
function* gen(n) { for (let i = 0; i < n; i++) { const d = new D2(i); yield d.x; } }
let calls = 0; function slow() { const t = Date.now() + 12; let n = 0; while (Date.now() < t) n++; return n; }
function work(x) { let s = 0; if (++calls % 89 === 0) slow(); for (let i = 0; i < 60; i++) { s = (s + i * x) | 0; if (i % 20 === 0) s += fib(4); } return s & 1023; }
class A { constructor(x, y = 1) { this.x = work(x); this.y = y; cnt++; } get g() { return this.x; } }
class D1 extends A {}
class D2 extends D1 {}
class F1 extends A { f = work(this.x); }
class F2 extends F1 { h = () => this.f; k = 2; }
class F3 extends F2 {}
class F4 extends F3 { #p = work(3); static s = work(4); get p() { return this.#p; } }
class C1 extends D2 { constructor(...a) { const t = () => this; super(...a); this.z = work(t().y); } }
class C2 extends C1 {}
class Arr extends Array { constructor(...a) { super(...a); this.w = work(this.length); } }
class Arr2 extends Arr {}
class Arr3 extends Array { q = work(5); }
class Err extends Error { v = work(6); }
class Err2 extends Err {}
class Der extends Map { constructor(n) { super([[1, work(n)]]); } add(k) { this.v = this.get(1) + k; return this; } }
class Obj extends A { constructor(x) { super(x); if (x & 1) return { x: work(x), o: 1 }; } }
class Obj2 extends Obj {}
class Bad extends A { constructor(x) { super(x); if (x % 3 === 0) throw new Err2('bad ' + x); } }
class Bad2 extends Bad {}
class No extends A { constructor(x) { if (x % 2) super(x); } }
class No2 extends No {}
function Old(x) { this.x = work(x); } Old.prototype.m = function () { return this.x; };
class Old2 extends Old {}
class Old3 extends Old2 { o = work(1); }
class PF extends Promise { f = work(2); }
class PD extends Promise {}
class PF2 extends PF { g = work(3); }
class MF extends Map { f = work(3); }
class MF2 extends MF {}
class SD extends Set {}
const ALL = [A, D1, D2, F1, F2, F3, F4, C1, C2, Obj2, Old, Old2, Old3];
function plain(r) { let s = 0; for (const K of ALL) { const o = new K(r, 2); s += o.x + (o.y ?? 0) + (o.f ?? 0); } return s; }
function spread(r) { let s = 0; const a = [r, 3]; for (const K of ALL) { const o = new K(...a); s += o.x; const q = new K(r, ...[4]); s += q.x; } return s; }
function reflect(r) { let s = 0; for (const K of ALL) { s += Reflect.construct(K, [r, 5]).x; s += Reflect.construct(K, [r], D1).x; } return s; }
function bound(r) { let s = 0; for (const K of ALL) { const B = K.bind(null, r); s += new B(6).x; const BB = B.bind(null, 1); s += new BB().x; } return s; }
function one(r) { let s = 0; for (let i = 0; i < 6; i++) { const o = new D2(i); s += o.x; s += new F4(i).p; s += new C2(new D1(i).x).z; } return s + r; }
function host(r) { const a = new Arr2(r % 7 + 2, 1); const b = new Arr3(1, 2, 3); const e = new Err2('m'); return a.length + a.w + b.q + b.length + e.v + e.message + new Der(r).add(2).v; }
function hostjs(r) {
  let s = 0; const p = new PF2((ok) => { const t = work(r); s += t; ok(1); }); s += p.f + p.g; const q = new PD((ok) => { s += work(r + 1); ok(); }); s += q instanceof PD ? 1 : 0;
  const m = new MF2((function* () { const a = work(4); yield [1, a]; s += new D1(a).x; yield [2, work(5)]; })()); s += m.get(1) + m.f; const k = new SD({ [Symbol.iterator]() { let i = 0; return { next: () => ({ done: i > 1, value: work(i++) }) }; } }); s += k.size;
  s += Reflect.construct(PF, [(ok) => { s += work(6); ok(); }]).f; const B = PF.bind(null, (ok) => { s += work(7); }); s += new B().f; s += new MF(...[[[1, work(r)]]]).f; return s;
}
function back(r) { return [1, 2, 3].map((x) => new D2(x + r).x).join() + [3, 1, 2].sort((a, b) => new D1(a).y - new F1(b).y + a - b) + JSON.stringify(new F3(r), (k, v) => (k === 'y' ? new D2(1).x : v)); }
function bad(r) { let s = ''; for (let i = 0; i < 6; i++) { try { s += new Bad2(i + r).x; } catch (e) { s += e.message; } finally { s += new D1(i).y; } try { s += new No2(i).x; } catch (e) { s += e.name; } } return s; }
function nested(r) { return new D2(new F2(new C1(new D1(r).x).z).f, new Old3(2).o).x; }
function main(R) {
  for (let r = 0; r < R; r++) {
    log(plain(r)); log(spread(r)); log(reflect(r)); log(bound(r)); log(one(r)); log(host(r)); log(hostjs(r)); log(back(r)); log(bad(r)); log(nested(r)); log([...gen(4)].join());
    log(new Function('K', 'r', 'return new K(r).x + new K(...[r]).x;')(D2, r)); log(eval('class E extends F2 { e = work(7) } class E2 extends E {} new E2(r).e + new E2(r).f'));
  }
  let h = 0; for (const l of out) for (let i = 0; i < l.length; i++) h = (h * 31 + l.charCodeAt(i)) | 0; console.log(out.length, h, out.slice(0, 12).join(';'));
}
main(+process.argv[2] || 6);
