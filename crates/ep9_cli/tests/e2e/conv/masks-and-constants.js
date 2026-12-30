// stress-every: 7
// Bit masks before a jump, compares with a constant before a jump, and the slots of contexts (the texts
// of T1 that leave out the result, the constant, and the later tests of a context), with every kind of
// operand and each way out. 1 line per function.
let out = '';
const log = [];
const box = { valueOf() { log.push('v'); return 5; } }, bad = { valueOf() { throw new TypeError('no'); } };
const V = [0, 1, 4, 5, -1, -5, 70000, 2147483647, -2147483648, 5.5, -0, 0.5, NaN, 4294967300, 1e300, '', '5', 'x',
  null, undefined, true, false, box, bad, 5n, 0n, [], [5], {}, () => 1];
function mask1(a) { if (a & 4) return 'y'; return 'n'; }
function mask2(a) { return a & 5 ? 'y' : 'n'; }
function mask3(a) { if (!(a & 1)) return 'n'; return 'y'; }
function mask4(a) { if (a & -2147483648) return 'y'; return 'n'; }
function mask5(a) { let n = 0; while (a & 7) { a = a - 1; n++; if (n > 9) break; } return n; }
function mask6(a) { return a & 4 || 'z'; }
function mask7(a, b = a & 1) { return (a & 4 && b & 1) || a & 2 ? 'y' : 'n'; }
function mask8(a) { return ((a | 0) >> 1 & 3) << 2 ^ 1; }
function mask9(a) { return !(a & 4); }
function mask10(a) { return !!((a | 8) & 9); }
function mask11(a) { if (a | 0) return 'y'; return 'n'; }
function mask12(a) { if (~a) return 'y'; return 'n'; }
function mask13(a) { return (a >>> 0) - 1 ? 'y' : 'n'; }
// Operators whose result is a double for some int32, or for the operand itself.
function mask14(a) { return (a >>> 0) & 4 ? 'y' : 'n'; }
function mask15(a) { if (a >>> 0) return 'y'; return 'n'; }
function mask16(a) { return a++ & 4 ? 'y' : 'n'; }
function mask17(a) { if (a++) return 'y'; return 'n'; }
function mask18(a) { return (++a & 4 ? 'y' : 'n') + (a-- ? 'y' : 'n') + (--a ? 'y' : 'n') + (-a & 1 ? 'y' : 'n'); }
function mask19(a) { return (+a & 4 ? 'y' : 'n') + (+a ? 'y' : 'n'); }
function same(a) { if (a === 5) return 'y'; return 'n'; }
function notSame(a) { if (a !== 5) return 'y'; return 'n'; }
function equal(a) { if (a == 5) return 'y'; return 'n'; }
function zero(a) { if (a === 0) return 'y'; return 'n'; }
function zero2(a) { if (a == 0) return 'y'; return 'n'; }
function minus(a) { if (a === -5) return 'y'; return 'n'; }
function large(a) { if (a === 70000) return 'y'; return 'n'; }
function least(a) { if (a <= -2147483648) return 'y'; return 'n'; }
function less(a) { if (a < 5) return 'y'; return 'n'; }
function more(a) { return a > 5 ? 'y' : 'n'; }
function atMost(a) { return a <= 5 ? 'y' : 'n'; }
function atLeast(a) { while (a >= 5) return 'y'; return 'n'; }
function read(a) { const b = a === 5; if (b) return b; return b; }
function both(a) { return a === 4 || a === 5 || a < -4 && a > -6 ? 'y' : 'n'; }
function left(a) { let b = a; if (b === 1) b = 2; if (b < 3) b = 'low'; return b === 'low' ? b : 'n'; }
const all = [mask1, mask2, mask3, mask4, mask5, mask6, mask7, mask8, mask9, mask10, mask11, mask12, mask13, mask14, mask15,
  mask16, mask17, mask18, mask19, same, notSame, equal, zero, zero2, minus, large, least, less, more, atMost, atLeast, read, both, left];
for (const f of all) {
  let r = '';
  // First int32 only, then each kind 2 times: the second one finds the record of the first one.
  for (let i = 0; i < 4; i++) f(i);
  for (const v of V) for (let i = 0; i < 2; i++) { try { r += f(v) + ' '; } catch (e) { r += e.name + ' '; } }
  out += f.name + ': ' + r + '\n';
}
out += 'conversions: ' + log.length + '\n';

// A context: the first access of a way reads a low slot, a later one a high slot; the current context
// changes in a block and in each turn of a loop.
function slots(k) {
  let a = 1, b = 2, c = 3, d = 4;
  const all = () => a + b + c + d;
  let r = a;
  if (k > 1) r += d;
  { let e = 5, f = 6; const g = () => e + f + a; r += e; if (k > 2) r += f + d; r += g(); }
  for (let i = 0, j = 10; i < k; i++) { const h = () => i + j; r += h() + b; if (i === 2) { r += j; continue; } c += i; }
  d = r; a = 7;
  return r + ':' + all();
}
function outer(p) {
  let x = p, y = p + 1, z = p + 2;
  return {
    low(k) { let r = x; if (k) { let m = k; const n = () => m + z; r += n() + y; } return r + z; },
    set(k) { if (k > 1) z = k; x = k; return () => { y = k + z; return x + y + z; }; },
  };
}
// A hole: the throw in the same function, in a caller, and after the slot has its value.
function hole(k) { try { if (k) { const f = () => late; f(); } } catch (e) { return (e.name === 'ReferenceError') + ' ' + e.message; } let late = k; return (() => late)(); }
function hole2(k) { let r = ''; for (let i = 0; i < 3; i++) { try { r += i === k ? early : i; let early = 1; const f = () => early; r += f(); } catch (e) { r += e.name === 'ReferenceError' ? 'R' : e; } } return r; }
// A hole after a side effect: the frame goes on at the throw, so nothing before it runs again. 1 in a slot, 1 in a register.
let runs = 0;
function hole3(k) { let r = ''; runs++; try { if (k & 1) r += early; r += 'n'; } catch (e) { r += e.name[0]; } let early = k; r += (() => early)(); return r + runs; }
function hole4(k) { let r = ''; runs += 10; try { if (k & 1) r += early; r += 'n'; } catch (e) { r += e.name[0]; } let early = k; r += early; return r + runs; }
let r = '';
for (let k = 0; k < 6; k++) r += slots(k) + ' ';
out += 'slots: ' + r + '\n';
r = '';
for (let k = 0; k < 4; k++) { const o = outer(k * 10); r += o.low(0) + ' ' + o.low(k) + ' ' + o.set(k)() + ' ' + o.low(1) + '; '; }
out += 'outer: ' + r + '\n';
r = '';
for (let k = 0; k < 4; k++) r += hole(k) + ' ' + hole2(k) + '; ';
out += 'holes: ' + r + '\n';
r = '';
for (let k = 0; k < 4; k++) r += hole3(k) + ' ' + hole4(k) + '; ';
out += 'runs: ' + r + '\n';
print(out.trimEnd());
