// stress-every: 3
// What an instruction leaves for the next one (`templates/block.rs` of T1; `t1_shared.rs` of ep9_cli
// runs this program too): the receiver, the contexts, the value of a register in the accumulator, and
// the jump after a compare. Each part has the ways that end the knowledge.
let out = '';
function line(name, ...v) { out += name + ': ' + v.map((x) => typeof x === 'symbol' ? 'symbol' : Object.is(x, -0) ? '-0' : String(x)).join(' ') + '\n'; }
function attempt(f, ...a) { try { return f(...a); } catch (e) { return e.constructor.name; } }

// The receiver: a cell, a string, a number and so on in strict code, and no receiver.
class P {
  constructor(a) { this.a = a; this.b = this.a + 1; this.c = this.a + this.b; }
  sum() { return this.a + this.b + this.c; }
  late(k) { if (k) return this.a; let t = 0; for (let i = 0; i < 3; i++) { t += this.b; this.c = t; } return t + this.c; }
  set() { this.a = 9; this.b = this.a; return this.b; }
}
class Q extends P { constructor(k) { if (k === 0) { super(1); this.d = this.a; } else if (k === 1) { return { e: 1 }; } else { super(2); } this.f = this.a + this.b; } get() { return this.f + super.sum(); } }
function kinds() { 'use strict'; return typeof this + (this.x === undefined) + this.constructor.name + (this.toString === undefined); }
function twice() { 'use strict'; const l = this.length; return l === this.length ? this.y : 0; }
function store() { 'use strict'; this.z = 1; this.z2 = this.z; return this.z2; }
for (let i = 0; i < 4; i++) {
  const p = new P(i);
  line('receiver', p.sum(), p.late(0), p.late(1), p.set(), new Q(0).get(), new Q(1).e, new Q(2).f);
  for (const r of [p, 'text', 5, 0.5, true, Symbol(), 3n, [1, 2], () => 1, undefined, null])
    line(' ' + typeof r, attempt(() => kinds.call(r)), attempt(() => twice.call(r)), attempt(() => store.call(r)));
}
// The receiver in a loop whose body the first access is in, and after a throw.
function inLoop(n) { 'use strict'; let t = 0; for (let i = 0; i < n; i++) { if (i > 1) t += this.v; else t += 1; t += this.v; } return t; }
function afterThrow(n) { 'use strict'; let t = 0; try { if (n) t = this.v; throw 1; } catch { t += this.v; } finally { t += this.v; } return t; }
for (const r of [{ v: 2 }, 7, undefined, 'a', { get v() { return inLoop.call({ v: 1 }, 3); } }])
  for (const n of [0, 1, 4]) line('loop', attempt(() => inLoop.call(r, n)), attempt(() => afterThrow.call(r, n)));

// The contexts: 3 levels, blocks that come and go, closures that keep one.
function contexts(n) {
  let a = 1, b = 2;
  const keep = [];
  function inner(k) {
    let c = a + b; b = c + k; a = b - c;
    for (let i = 0; i < k; i++) { let d = i + a; keep.push(() => d + c + a); a++; { let e = d; keep.push(() => e++ + b); } b += a; }
    const deep = () => { a += c; const more = () => { b += a + c; c++; return a + b + c; }; return more() + more() + c; };
    return deep() + a + b + c;
  }
  let t = 0;
  for (let i = 0; i < n; i++) { let q = i; t += inner(i) + q; const g = () => q++ + a; t += g() + g() + q; if (i === 2) { let z = a; keep.push(() => z + b); continue; } try { let w = q; keep.push(() => w); if (i === 3) throw w; } catch (e) { let u = e + a; keep.push(() => u); a = u; } b = a + q; }
  return t + ':' + keep.map((f) => f()).join();
}
line('contexts', contexts(1), contexts(5));
function shadow(v) { let x = 1; { let x = 2; const f = () => x + v; v += f(); x = v; } { let x = v; v += (() => x)(); } switch (v & 3) { case 0: { let y = v; v = (() => y + x)(); break; } case 1: let z = 3; v += (() => z + x)(); default: v += x; } return v + x; }
line('shadow', shadow(1), shadow(2), shadow(3), shadow(4.5));
function tdz(k) { const f = () => w; if (k) return attempt(f); let w = 5; return f(); }
line('tdz', tdz(0), tdz(1), tdz(0));

// The value that a register and the accumulator both have.
const o = { p: { q: { r: { s: 5 } } }, n: 0, get g() { this.n++; return { q: this.n }; } };
function chain(x) { const p = x.p, q = p.q, r = q.r; return r.s + p.q.r.s + x.g.q + x.g.q; }
function moved(a, b) { let c = a; c = c + b; let d = c; d++; c = d; const e = c; a = e; return a + b + c + d + e; }
function writes(a) { let b = a; a = a.k; b = b.k2; return [a, b, (a = b, a), (b = a + 1, a)].join(); }
for (let i = 0; i < 3; i++) line('chain', chain(o), moved(1, 2), moved('a', 1), moved(2147483647, 1), writes({ k: 1, k2: 2 }), attempt(chain, { p: null }), attempt(chain, { p: 5 }));

// A compare with its jump: the 2 ways, the value after it, more ways to the jump.
const same = {}, other = {}, atom = 'atom', text = ['at', 'om'].join('');
const V = [0, 1, -0, 1.5, NaN, 2147483648, 'a', '', atom, text, null, undefined, true, false, same, other, 3n, 3n];
function jumps(a, b) {
  let r = '';
  if (a < b) r += 1; if (a > b) r += 2; else r += 3; if (!(a <= b)) r += 4; while (a >= b) { r += 5; break; }
  if (a === b) r += 6; if (a !== b) r += 7; if (a == b) r += 8; else r += 9; if (a != b) r += 'A';
  if (a === null) r += 'B'; if (a !== undefined) r += 'C'; if (a == null) r += 'D'; else r += 'E'; if (null === b) r += 'F';
  if (a === 1) r += 'G'; else if (a === 0) r += 'H'; else if (a === 'atom') r += 'I'; else if (a === true) r += 'J';
  if (typeof a === 'number') r += 'K'; if (typeof a !== 'string') r += 'L'; else r += 'M'; if (typeof a === 'undefined') r += 'N'; if (typeof a === 'object') r += 'O';
  if (a) r += 'P'; if (!b) r += 'Q'; else r += 'R';
  const c = a === b, d = a < b || a === b, e = a == null && b != null; r += c + ',' + d + ',' + e; if (c) r += 'S'; if (d && !e) r += 'T'; if (d ? c : e) r += 'U';
  let f = a < b; if (f) r += f; f = a > b ? a === b : a !== b; r += f;
  return r;
}
let h = 7;
for (let k = 0; k < 2; k++) for (const a of V) for (const b of V) { const r = attempt(jumps, a, b); for (let i = 0; i < r.length; i++) h = Math.imul(h, 31) + r.charCodeAt(i) | 0; if (k && b === same) line('jumps', r); }
line('jumps', h);
function nulls(l) { let n = 0; for (let e = l; e != null; e = e.next) n++; for (let e = l; e !== undefined && e !== null; e = e.next) n += 10; return n; }
line('nulls', nulls({ next: { next: null } }), nulls({ next: { next: undefined } }), nulls(null), nulls(undefined), nulls({ next: 5 }));
line('loops', (() => { let t = 0; for (let i = 0; i < 40; i++) { if (i % 3 === 0) continue; if (i === 37) break; t += i; do { t--; } while (t > 100 && t & 1); } return t; })());

async function later(k) { let a = k, t = 0; const f = () => a++; for (let i = 0; i < 3; i++) { let b = i; t += await f() + b; const g = () => b + a; t += g(); if (i === 1) { try { await Promise.reject(a); } catch (e) { t += e; } } } return this === undefined ? t : t + this.a + this.b; }
class R { constructor() { this.a = 1; this.b = 2; } } R.prototype.m = later;
later.call({ a: 1, b: 2 }, 1).then((v) => { line('later', v); return new R().m(5); }).then((v) => { line('later', v); print(out.trimEnd()); });
