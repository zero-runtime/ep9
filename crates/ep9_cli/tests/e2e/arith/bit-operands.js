// stress-every: 7
// The bit operators, the shifts by a register, `* n` and unary minus with every kind of operand
// (the shared routines of T1; `t1_shared.rs` of ep9_cli runs this program too). `s` = the site
// sees 2 int32 first, `d` = it sees a double first, `x` = it sees an operand of another type.
let out = '';
const box = { valueOf() { return 9.5; } }, bad = { valueOf() { throw new TypeError('no'); } };
const V = [0, 1, -1, 7, 31, 33, 2147483647, -2147483648, 0.5, -0.5, -0, NaN, Infinity, -Infinity,
  4294967295, 4294967296.5, 2147483648, -2147483649, 1e10, -1e10, 9007199254740992, 9223372036854775807,
  -9223372036854775808, 9223372036854774784, -9223372036854777856, 18446744073709551616, 1e300, 5e-324, '12', 'x', null, undefined, true, box, bad, 3n];
function show(v) { return typeof v === 'bigint' ? v + 'n' : Object.is(v, -0) ? '-0' : String(v); }
// 1 line per operator: the warm results, then a hash of the result of each pair (no string per
// pair: the program also runs with a collection before each allocation).
function pairs(name, f, warm) {
  let r = '', h = 0, sum = 0, throws = 0;
  for (let i = 0; i < 3; i++) for (const [a, b] of warm) { try { r += show(f(a, b)) + ' '; } catch (e) { r += e.name + ' '; } }
  for (const a of V) for (const b of V) {
    try { const v = f(a, b); if (typeof v !== 'number') { h = Math.imul(h, 7) + 1; continue; } sum += v; h = (Math.imul(h, 31) + (v % 65521) * 3 + (v < 0 ? 1 : v > 2147483647 ? 2 : 0)) | 0; } catch (e) { throws++; h = Math.imul(h, 5) + 1 | 0; }
  }
  out += name + ': ' + r + h + ' ' + sum + ' ' + throws + '\n';
}
function each(name, f, warm) {
  let r = '';
  for (let i = 0; i < 3; i++) for (const a of warm) { try { r += show(f(a)) + ' '; } catch (e) { r += e.name + ' '; } }
  for (const a of V) { let s; try { s = show(f(a)); } catch (e) { s = e.name; } r += s + ' '; }
  out += name + ': ' + r + '\n';
}
const S = [[6, 3], [-7, 2]], D = [[6.5, 3], [3, 2.5], [1e10, -1e10]], X = [['6', 3], [null, 2]];

pairs('or s', (a, b) => a | b, S); pairs('or d', (a, b) => a | b, D); pairs('or x', (a, b) => a | b, X);
pairs('xor s', (a, b) => a ^ b, S); pairs('xor d', (a, b) => a ^ b, D);
pairs('and s', (a, b) => a & b, S); pairs('and d', (a, b) => a & b, D);
pairs('shl s', (a, b) => a << b, S); pairs('shl d', (a, b) => a << b, D); pairs('shl x', (a, b) => a << b, X);
pairs('sar s', (a, b) => a >> b, S); pairs('sar d', (a, b) => a >> b, D);
pairs('shr s', (a, b) => a >>> b, S); pairs('shr d', (a, b) => a >>> b, D); pairs('shr n', (a, b) => a >>> b, [[-7, 0], [-1, 32], [-1, 1]]);
// The accumulator is the right operand after the left one has its register: `a op a`.
pairs('self', (a, b) => (a | a) ^ (b & b) ^ (a << a) ^ (b >> b), D);

each('or 0 s', (a) => a | 0, [5, -5]); each('or 0 d', (a) => a | 0, [5.5, 1e10]); each('or 0 x', (a) => a | 0, ['5', null]);
each('xor 5', (a) => a ^ 5, [5.5, 1e10]); each('and 255', (a) => a & 255, [5.5, 1e10]); each('not', (a) => ~a, [5.5, 1e10]); each('not s', (a) => ~a, [5]);
each('shl 3', (a) => a << 3, [5.5, 1e10]); each('sar 3', (a) => a >> 3, [5.5, 1e10]); each('shr 3', (a) => a >>> 3, [5.5, 1e10]); each('shr 0', (a) => a >>> 0, [5, -5]);
each('mul 3 s', (a) => a * 3, [5, -5]); each('mul 3 d', (a) => a * 3, [5.5, 1e10]); each('mul 0', (a) => a * 0, [5, 6]); each('mul -2', (a) => a * -2, [5, 0]); each('mul max', (a) => a * 2147483647, [1, 2]);
each('neg s', (a) => -a, [5, -5]); each('neg d', (a) => -a, [5.5, 1e10]); each('neg 0', (a) => -a, [0, 0]); each('neg x', (a) => -a, ['5', null]);

// In a loop with an accumulator, and in a condition.
function mix(n, a) { let h = a; for (let i = 0; i < n; i++) { h = (h << 5) - h + i | 0; h ^= h >>> 13; h = h * 7 | 0; if (h & 1) h = ~h; h >>= i & 3; } return h; }
out += [mix(200, 1), mix(200, 0.5), mix(200, 1e10), mix(50, '7'), mix(3, 1)].join() + '\n';
print(out.trimEnd());
