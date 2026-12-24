// ToBoolean of each kind of value in each form that has a test of its own (the inline test of T1):
// a jump on true and on false, `!`, `!!`, `&&`, `||`, a loop. 1 line per function.
function yes(v) { if (v) return 1; return 0; }
function no(v) { if (!v) return 1; return 0; }
function not(v) { return !v; }
function notnot(v) { return !!v; }
function pick(v) { return v ? 'a' : 'b'; }
function and(v) { return v && 5; }
function or(v) { return v || 5; }
function loop(v) { let n = 0; while (v) { n++; if (n === 3) v = n === 3 ? 0 : v; } return n; }
function value(v) { const b = !v; return b === true ? 1 : b === false ? 0 : 'no boolean'; }
function chain(a, b, c) { if (a && (b || !c)) return 1; if (a || b) return 2; return 3; }
function name(v) { return typeof v === 'string' ? '"' + v + '"' : typeof v === 'object' && v ? 'object' : typeof v === 'number' && Object.is(v, -0) ? '-0' : typeof v === 'function' ? 'function' : String(v); }
const word = 'word', none = '';
const V = [true, false, null, undefined, 0, 1, -1, 2, 10, 2147483647, -2147483648, -0, 0.5, -0.5, NaN, 1e999, 5e-324, 4294967296,
  '', 'a', '0', word + word + word + word, none + none, none + word, {}, [], [0], function () {}, Symbol('s'), 0n, 1n, -1n];
let out = '';
for (const f of [yes, no, not, notnot, pick, and, or, loop, value]) out += f.name + ': ' + V.map((v) => name(f(v))).join(' ') + '\n';
const W = [true, false, undefined, 0, 7, '', 'x', {}];
for (const a of W) out += 'chain ' + name(a) + ': ' + W.map((b) => W.map((c) => chain(a, b, c)).join('')).join(' ') + '\n';
print(out.trimEnd());
