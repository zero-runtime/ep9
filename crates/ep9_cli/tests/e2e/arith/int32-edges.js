// The int32 operators at their edges (the inline int32 paths of T1 S6): 1 function or more per
// opcode, each called with each value of V (or each pair of them). `t1_ic.rs` of ep9_tier runs
// this program too, with more values in V; the tests of ep9_baseline translate it. 1 line per
// function (and first operand).
function add(a, b) { return a + b; }
function sub(a, b) { return a - b; }
function or(a, b) { return a | b; }
function xor(a, b) { return a ^ b; }
function and(a, b) { return a & b; }
function lt(a, b) { return a < b; }
function gt(a, b) { return a > b; }
function le(a, b) { return a <= b; }
function ge(a, b) { return a >= b; }
function eq(a, b) { return a == b; }
function seq(a, b) { return a === b; }
function adds(a) { return a + 3; }
function subs(a) { return a - 3; }
function submax(a) { return a - 2147483647; }
function inc(a) { return ++a; }
function dec(a) { return --a; }
function ors(a) { return a | 5; }
function orz(a) { return a | 0; }
function xors(a) { return a ^ 3; }
function ands(a) { return a & 7; }
function not(a) { return ~a; }
function shl0(a) { return a << 0; }
function shl1(a) { return a << 1; }
function shl31(a) { return a << 31; }
function shl33(a) { return a << 33; }
function sar0(a) { return a >> 0; }
function sar3(a) { return a >> 3; }
function sar31(a) { return a >> 31; }
function sar32(a) { return a >> 32; }
function shr0(a) { return a >>> 0; }
function shr1(a) { return a >>> 1; }
function shr31(a) { return a >>> 31; }
function shr32(a) { return a >>> 32; }
function chain(a, b) { let x = a - b; x = x ^ a; x = x & 255; x = x >> 1; return (x | 0) - a; }
// A compare with a jump after it, in each form.
function jlt(a, b) { if (a < b) return 1; return 2; }
function jgt(a, b) { if (a > b) return 1; return 2; }
function jle(a, b) { if (a <= b) return 1; return 2; }
function jge(a, b) { if (a >= b) return 1; return 2; }
function jeq(a, b) { if (a == b) return 1; return 2; }
function jseq(a, b) { if (a === b) return 1; return 2; }
function jne(a, b) { if (a != b) return 1; return 2; }
function nlt(a, b) { if (!(a < b)) return 1; return 2; }
function nge(a, b) { if (!(a >= b)) return 1; return 2; }
function tor(a, b) { if (a < b || a > b) return 1; return 2; }
function tand(a, b) { return a <= b && a >= b ? 1 : 2; }
function oror(a, b) { return a < b || a > b; }
function andand(a, b) { return a <= b && a >= b; }
function down(a, b) { let n = 0; while (a > b) { n++; if (n >= 3) break; a--; } return n; }
function show(v) { return typeof v === 'number' ? (Object.is(v, -0) ? '-0' : String(v)) : typeof v + ' ' + String(v); }
function run(f, a, b) { try { return show(f(a, b)); } catch (e) { return 'throws ' + e; } }
const PAIRS = [add, sub, or, xor, and, lt, gt, le, ge, eq, seq, chain,
  jlt, jgt, jle, jge, jeq, jseq, jne, nlt, nge, tor, tand, oror, andand, down];
const ONES = [adds, subs, submax, inc, dec, ors, orz, xors, ands, not, shl0, shl1, shl31, shl33,
  sar0, sar3, sar31, sar32, shr0, shr1, shr31, shr32];
const V = [1, -2, 2147483647, -2147483648, 0.5, '7'];
let out = '';
for (const f of ONES) out += f.name + ': ' + V.map((a) => run(f, a)).join(' | ') + '\n';
for (const f of PAIRS) {
  for (let i = 0; i < V.length; i++) out += f.name + ' ' + i + ': ' + V.map((b) => run(f, V[i], b)).join(' | ') + '\n';
}
print(out.trimEnd());
