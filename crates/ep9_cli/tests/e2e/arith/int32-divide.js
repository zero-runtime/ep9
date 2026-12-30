// stress-every: 3
// `/` and `%` on int32 operands at their edges (the inline paths of T1): an exact quotient, a
// fraction, -0, a quotient outside int32, a zero on the right, a negative left operand of `%`.
// 1 function for each constant on the right. 1 line per function.
function div(a, b) { return a / b; }
function mod(a, b) { return a % b; }
function both(a, b) { const q = a / b, r = a % b; return q === (q | 0) && r === 0 ? q : r; }
function exact(a, b) { return a / b; }
function d1(a) { return a / 1; }
function dm1(a) { return a / -1; }
function d2(a) { return a / 2; }
function d3(a) { return a / 3; }
function d0(a) { return a / 0; }
function d1000(a) { return a / 1000; }
function dmin(a) { return a / -2147483648; }
function m0(a) { return a % 0; }
function m1(a) { return a % 1; }
function mm1(a) { return a % -1; }
function m2(a) { return a % 2; }
function m3(a) { return a % 3; }
function mm3(a) { return a % -3; }
function m8(a) { return a % 8; }
function mm8(a) { return a % -8; }
function m1000(a) { return a % 1000; }
function m65521(a) { return a % 65521; }
function m2p20(a) { return a % 1048576; }
function mmax(a) { return a % 2147483647; }
function mmin(a) { return a % -2147483648; }
function gcd(a, b) { while (b !== 0) { const t = a % b; a = b; b = t; } return a; }
function digits(n) { let s = 0; while (n >= 1) { s = s * 10 + n % 10; n = (n - n % 10) / 10; } return s; }
function hash(s) { let h = 7; for (let i = 0; i < s.length; i++) h = (h * 31 + s[i]) % 1000003; return h; }
function half(a) { const q = a / 2; return q - q % 1; }
function show(v) { return typeof v === 'number' ? (Object.is(v, -0) ? '-0' : String(v)) : typeof v + ' ' + String(v); }
function run(f, a, b) { try { return show(f(a, b)); } catch (e) { return 'throws ' + e.name; } }
const V = [0, 1, -1, 2, 3, -3, 6, 7, -7, 8, 1000, 46341, 2147483647, -2147483647, -2147483648];
const M = [6, 0.5, -0, 7.25, 1e999, NaN, '6', 'x', null, undefined, true, { valueOf() { return 9; } }, 4294967296, -2147483649];
let out = '';
for (const f of [div, mod, both]) out += f.name + ': ' + V.map((a) => V.map((b) => run(f, a, b)).join(' ')).join(' | ') + '\n';
// A site that sees only exact quotients first, then each other kind.
out += 'exact: ' + [[6, 3], [-6, 3], [0, 5], [6, 3], [0, -5], [6, 3], [7, 2], [8, 2], [1, 0], [0, 0], [-2147483648, -1], [9, 3]].map(([a, b]) => run(exact, a, b)).join(' ') + '\n';
for (const f of [d1, dm1, d2, d3, d0, d1000, dmin, m0, m1, mm1, m2, m3, mm3, m8, mm8, m1000, m65521, m2p20, mmax, mmin, half])
  out += f.name + ': ' + [...V, ...M].map((a) => run(f, a)).join(' ') + '\n';
for (const f of [div, mod]) out += f.name + ' mixed: ' + M.map((a) => M.map((b) => run(f, a, b)).join(' ')).join(' | ') + '\n';
out += 'gcd: ' + [[12, 18], [17, 5], [0, 4], [2147483647, 46341], [-12, 18], [12, -18]].map(([a, b]) => run(gcd, a, b)).join(' ') + '\n';
out += 'digits: ' + [0, 7, 120, 98765].map(digits).join(' ') + '\n';
out += 'hash: ' + [[], [97], [116, 104, 101, 32, 113, 117, 105, 99, 107]].map(hash).join(' ') + '\n';
print(out.trimEnd());
