// stress-every: 3
// The ways on which a fact of T1 does not hold (`templates/block.rs`; `t1_shared.rs` of ep9_cli runs
// this program too). The first call of each function has an object as its receiver, because that call
// can still run in T0. Then receivers that are no cell come, which only strict code can get: each access
// tests for them, and none runs 2 times or not at all (`seen` counts the calls of the getters).
'use strict';
let seen = 0;
Object.defineProperty(Number.prototype, 'g', { get() { seen++; return this + 0.5; }, set(v) { seen += v; } });
Number.prototype.v = 10; Number.prototype.w = 3; Boolean.prototype.v = 4;
function attempt(f, r, ...a) { try { return f.call(r, ...a); } catch (e) { return e.constructor.name; } }
const RECEIVERS = [{ v: 2, w: 1, g: 5 }, 7, { v: 1, w: 2, g: 6 }, 0.5, true, 'text', undefined, 7];
function line(name, f, ...calls) {
  const r = [];
  for (const a of calls) { seen = 0; for (const o of RECEIVERS) r.push(attempt(f, typeof o === 'object' ? { ...o } : o, ...a)); r.push('g' + seen); }
  print(name + ': ' + r.join(' '));
}

function first() { let t = 3; t += this.v; t += this.v; return t; }
function getter() { let t = this.g; t += this.g; t += this.v; return t; }
function store(x) { this.g = x; this.g = x + 1; return this.v; }
line('first', first, []); line('getter', getter, []); line('store', store, [1], [2]);

// 2 jumps to 1 place, and a case that the one before it falls into.
function joined(k) { let t = 0; switch (k) { case 0: break; case 1: t = this.v; break; default: t = this.v + 1; } return t + this.v; }
function falls(k) { let t = 0; switch (k) { case 0: t += this.v; case 1: t += this.w; case 2: t += this.v; } return t + this.w; }
function logical(k) { return (k && this.v || this.w) + (k ? this.v : 1) + this.w; }
line('joined', joined, [0], [1], [2]); line('falls', falls, [0], [1], [2], [3]); line('logical', logical, [0], [1]);

// Loops before, around and after the accesses, and a way out of a `try`.
function sumTo(n) { let s = this.v | 0; const d = this.w; for (let i = 0; i < n; i += d) s += i ^ (i >> 1); return s; }
function around(n) { let t = 0; for (let i = 0; i < n; i++) { t += this.v; if (i & 1) continue; t += this.w; } return t; }
function after(n) { let t = 0; while (n-- > 0) t += this.v; t += this.w; t += this.v; return t + this.w; }
function thrown(n) { let t = 0; try { if (n) t = this.v; if (n > 1) throw this.w; t += this.w; } catch (e) { t += e === undefined ? 1 : this.v; } finally { t += this.w; } return t + this.v; }
line('sumTo', sumTo, [0], [9], [40]); line('around', around, [0], [3], [8]); line('after', after, [0], [5]); line('thrown', thrown, [0], [1], [2]);
class C { constructor(n) { this.v = n; for (let i = 0; i < n; i++) this.v += i; this.w = this.v; } both(n) { let t = this.v; for (const x of [1, 2, n]) t += x * this.w; return t + this.v; } }
for (const n of [0, 3, 9]) { const c = new C(n); print('class: ' + [c.v, c.w, c.both(n), C.prototype.both.call(7, n), c.both(1)].join()); }

// The value that a register and the accumulator have: only the way into the loop has it.
function head(o, p) { let t = 0, x = o.a; while (x.n < 4) { t += x.n; x.n++; o.k = p; } return t; }
function next(l) { let t = 0; for (let e = l; e; e = e.next) { t = t * 10 + e.n; const m = e.next; if (m) t += m.n; } return t; }
for (let i = 0; i < 3; i++) print('head: ' + [head({ a: { n: i } }, { n: 100 }), head({ a: { n: 1 } }, { n: -100 }), next({ n: 1, next: { n: 2, next: { n: 3 } } })].join());
