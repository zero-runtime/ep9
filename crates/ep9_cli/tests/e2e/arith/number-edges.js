// The number operators and compares on doubles and on int32 pairs at their edges (the inline
// number paths of T1 S6 head 2). `t1_ic.rs` of ep9_tier runs this program too. 1 line per
// function and first operand.
function add(a, b) { return a + b; }
function sub(a, b) { return a - b; }
function mul(a, b) { return a * b; }
function div(a, b) { return a / b; }
function lt(a, b) { return a < b; }
function gt(a, b) { return a > b; }
function le(a, b) { return a <= b; }
function ge(a, b) { return a >= b; }
function eq(a, b) { return a == b; }
function seq(a, b) { return a === b; }
function ne(a, b) { return a != b; }
function jlt(a, b) { if (a < b) return 1; return 2; }
function jge(a, b) { if (a >= b) return 1; return 2; }
function nle(a, b) { if (!(a <= b)) return 1; return 2; }
function jseq(a, b) { if (a === b) return 1; return 2; }
function jne(a, b) { if (a != b) return 1; return 2; }
function poly(a, b) { let s = a; s = s * b + a; s = s - b * 0.5; return s / 4 + (s < a ? 1 : 0); }
// 1 operator for doubles only, 1 for int32 only, 1 for both, 1 for a string after numbers.
function onlyint(a, b) { return a * b; }
function onlydouble(a, b) { return a * b; }
function mixed(a, b) { return a + b; }
function horner(x) { let s = 0; for (let i = 0; i < 6; i++) s = s * x + i; return s; }
function dot(n) { let s = 0.25; for (let i = 0; i < n; i++) { const d = i * 0.5; s = s + d * d - i / 3; } return s; }
function show(v) { return typeof v === 'number' ? (Object.is(v, -0) ? '-0' : String(v)) : typeof v === 'boolean' ? (v ? 't' : 'f') : typeof v + ' ' + String(v); }
function run(f, a, b) { try { return show(f(a, b)); } catch (e) { return 'throws ' + e.name; } }
const V = [0, -0, 1, -3, 65536, 2147483647, -2147483648, 0.5, -2.5, 2147483647.5, 2147483648, 4294967296.25,
  NaN, 1e999, -1e999, 5e-324, 1.7976931348623157e308];
let out = '';
for (const f of [add, sub, mul, div]) for (const a of V) out += f.name + ' ' + show(a) + ': ' + V.map((b) => run(f, a, b)).join(' ') + '\n';
for (const f of [lt, gt, le, ge, eq, seq, ne, jlt, jge, nle, jseq, jne]) {
  for (const a of V) out += f.name + ' ' + show(a) + ': ' + V.map((b) => run(f, a, b)).join('') + '\n';
}
for (const a of V) out += 'poly ' + show(a) + ': ' + V.map((b) => run(poly, a, b)).join(' ') + '\n';
const I = [0, 1, -1, 7, 46341, -46341, 2147483647, -2147483648], D = [0.5, -0.25, 1e-9, 3e9, -0.5];
for (const a of I) out += 'onlyint ' + a + ': ' + I.map((b) => run(onlyint, a, b)).join(' ') + '\n';
for (const a of D) out += 'onlydouble ' + a + ': ' + D.map((b) => run(onlydouble, a, b)).join(' ') + '\n';
const M = [1, 0.5, 'x', null, undefined, true, { valueOf() { return 2.5; } }, 2, 0.25, { valueOf() { throw new TypeError('v'); } }];
for (const f of [mixed, mul, div, lt, eq, seq, jlt]) {
  for (let i = 0; i < M.length; i++) out += f.name + ' m' + i + ': ' + M.map((b) => run(f, M[i], b)).join(' ') + '\n';
}
out += 'horner: ' + [0, 1, 2, 0.5, -0.1, 100].map(horner).join(' ') + '\n';
out += 'dot: ' + [0, 1, 5, 40].map(dot).join(' ') + '\n';
print(out.trimEnd());
