// stress-every: 7
// The number operators whose operand or result is no int32 (the cold ways of T1; `t1_shared.rs` of
// ep9_cli runs this program too): an overflow, -0, a double, and the operands that convert. `s` = the
// site sees small int32 first, `o` = int32 whose result is no int32, `d` = doubles, `x` = other types.
let out = '';
const box = { valueOf() { return 2147483647; } }, bad = { valueOf() { throw new TypeError('no'); } };
const V = [0, 1, -1, 2, 7, -7, 46341, 65536, 1073741824, 2147483647, -2147483647, -2147483648, -0, 0.5, -0.5, 1.5, NaN, Infinity, -Infinity,
  2147483648, -2147483649, 4294967295, 4294967296, 4294967296.5, 9007199254740991, 9007199254740993, 9223372036854774784, 9223372036854775808, 1e300, 5e-324,
  '12', '', 'x', null, undefined, true, box, bad, 3n];
function show(v) { return typeof v === 'bigint' ? v + 'n' : Object.is(v, -0) ? '-0' : typeof v === 'string' ? JSON.stringify(v) : String(v); }
function call(f, a, b) { try { return show(f(a, b)); } catch (e) { return e.name; } }
function hash(h, s) { for (let i = 0; i < s.length; i++) h = Math.imul(h, 31) + s.charCodeAt(i) | 0; return h; }
// The results of the warm calls, then a hash of the result of each pair, and again the warm calls.
function pairs(name, f, warm) {
  let r = '', h = 7;
  for (let i = 0; i < 3; i++) for (const [a, b] of warm) r += call(f, a, b) + ' ';
  for (const a of V) for (const b of V) h = hash(h, call(f, a, b));
  for (const [a, b] of warm) r += call(f, a, b) + ' ';
  out += name + ': ' + r + h + '\n';
}
function each(name, f, warm) {
  let r = '';
  for (let i = 0; i < 3; i++) for (const a of warm) r += call(f, a) + ' ';
  r += '|';
  for (const a of V) r += ' ' + call(f, a);
  out += name + ': ' + r + '\n';
}
const S = [[6, 3], [-7, 2]], O = [[2147483647, 1], [-2147483648, -1], [65536, 65536], [0, -5]], D = [[6.5, 3], [3, 2.5], [-0, 0]], X = [['6', 3], [null, 2]];
pairs('add s', (a, b) => a + b, S); pairs('add o', (a, b) => a + b, O); pairs('add d', (a, b) => a + b, D); pairs('add x', (a, b) => a + b, X); pairs('add od', (a, b) => a + b, [...O, ...D]);
pairs('sub s', (a, b) => a - b, S); pairs('sub o', (a, b) => a - b, [[-2147483648, 1], [2147483647, -1]]); pairs('sub d', (a, b) => a - b, D); pairs('sub x', (a, b) => a - b, X);
pairs('mul s', (a, b) => a * b, S); pairs('mul o', (a, b) => a * b, O); pairs('mul d', (a, b) => a * b, D); pairs('mul od', (a, b) => a * b, [...O, ...D]);
pairs('div s', (a, b) => a / b, S); pairs('div i', (a, b) => a / b, [[6, 3], [8, -2]]); pairs('div z', (a, b) => a / b, [[1, 0], [0, 0], [0, -3], [-2147483648, -1]]); pairs('div d', (a, b) => a / b, D); pairs('div x', (a, b) => a / b, X);
// The sites after the first 16 of a function call the shared routine.
const far = (op) => new Function('a', 'b', 'let r;' + ('r = a ' + op + ' b;').repeat(16) + 'return a ' + op + ' b;');
for (const op of ['+', '-', '*', '/']) { pairs('far ' + op + ' s', far(op), S); pairs('far ' + op + ' o', far(op), O); pairs('far ' + op + ' od', far(op), [...O, ...D]); }
pairs('shr s', (a, b) => a >>> b, S.slice(0, 1)); pairs('shr o', (a, b) => a >>> b, [[-1, 0], [-7, 32], [-5, 31]]); pairs('shr d', (a, b) => a >>> b, D);

const s = [5, -5], o = [2147483647, -2147483648], d = [0.5, -0.5, 1e10, -0], x = ['5', null];
for (const [w, name] of [[s, 's'], [o, 'o'], [d, 'd'], [x, 'x'], [[...s, ...o, ...d], 'all']]) {
  // A new function for each warm-up: `eval` gives it a feedback vector of its own.
  const f = (body) => (0, eval)('(a) => ' + body);
  each('+1 ' + name, f('a + 1'), w); each('+ -1 ' + name, f('a + -1'), w); each('+max ' + name, f('a + 2147483647'), w); each('+min ' + name, f('a + -2147483648'), w); each('+0 ' + name, f('a + 0'), w);
  each('-1 ' + name, f('a - 1'), w); each('-0 ' + name, f('a - 0'), w); each('-max ' + name, f('a - 2147483647'), w); each('-min ' + name, f('a - -2147483648'), w);
  each('++x ' + name, f('{ ++a; return a; }'), w); each('x++ ' + name, f('{ const b = a++; return b + "," + a; }'), w); each('--x ' + name, f('{ --a; return a; }'), w); each('x-- ' + name, f('{ const b = a--; return b + "," + a; }'), w);
  each('>>>0 ' + name, f('a >>> 0'), w); each('>>>1 ' + name, f('a >>> 1'), w); each('>>>31 ' + name, f('a >>> 31'), w); each('>>>32 ' + name, f('a >>> 32'), w);
  each('*3 ' + name, f('a * 3'), w); each('*-1 ' + name, f('a * -1'), w); each('*0 ' + name, f('a * 0'), w); each('-x ' + name, f('-a'), w); each('+x ' + name, f('+a'), w);
}
// Wrapping hashes and generators: each step overflows, and a bit operator takes the double back.
function jenkins(a) { a = (a + 0x7ed55d16 + (a << 12)) & -1; a = (a ^ 0xc761c23c ^ (a >>> 19)) & -1; a = (a + 0x165667b1 + (a << 5)) & -1; a = ((a + 0xd3a2646c) ^ (a << 9)) & -1; a = (a + 0xfd7046c5 + (a << 3)) & -1; a = (a ^ 0xb55a4f09 ^ (a >>> 16)) & -1; return (a >>> 0) / 4294967296; }
function lcg(n, x) { let t = 0; for (let i = 0; i < n; i++) { x = (x * 1103515245 + 12345) % 2147483648; t += x / 2147483648; } return t; }
function clock(n) { let t = 2147483640; const r = []; for (let i = 0; i < n; i++) { t++; if (i > 5 && i < 12) r.push(t); } for (let i = 0; i < n; i++) t--; return r + ';' + t; }
let h = 1, t = 0; for (let i = 0; i < 200; i++) { t += jenkins(i * 7919); h = Math.imul(h ^ i, 16777619) >>> 0; }
out += [t, h, lcg(100, 42), clock(20)].join() + '\n';
print(out.trimEnd());
