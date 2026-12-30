// stress-every: 500
// Every number operator with every kind of number on both sides: int32, a double that is close to an
// int32, a double whose low bits are 0 (0.5, -0, 2^40, NaN), and operands that are no numbers. Each
// has a way of its own through the fast bodies of T0 (`interp/num.rs`, `interp/ops.rs`): the int32
// pair, its overflow, an operand that is converted, the box of the result, the cold path. One line
// for an operator and a left operand: a hash of the results, bit by bit.
const F = new Float64Array(1), U = new Uint32Array(F.buffer);
const T = ['zero', 'one', 'two', 'three'];
let h = 0, bad = 0;
const mix = (n) => { h = Math.imul(h ^ n, 16777619); h = (h ^ (h >>> 13)) >>> 0; };
function put(v) {
  if (typeof v === 'number') {
    // The words of a NaN are not visible to a program: one number for all.
    if (v !== v) { mix(77); return; }
    F[0] = v; mix(U[0]); mix(U[1]);
    // An int32 result is an array index at once, in whatever way it was made.
    if (v >= 0 && v < 4 && v === (v | 0) && T[v] !== T[String(v + 0)]) bad++;
  } else if (typeof v === 'boolean') mix(v ? 5 : 6);
  else if (typeof v === 'string') { for (let i = 0; i < v.length; i++) mix(v.charCodeAt(i)); }
  else mix(9);
}
const V = [0, 1, -1, 2, 3, 7, -8, 46341, 65536, 1073741824, 2147483647, -2147483647, -2147483648,
  -0, 0.5, -0.5, 1.5, 0.1, 1 / 3, -1e-7, 2147483646.5, 2147483647.5, 2147483648, -2147483649,
  -2147483648.5, 4294967295, 4294967296, 4294967296.5, 1099511627776, 2199023255553, 4503599627370497, 9007199254740992,
  4611686018427387904, 9223372036854774784, 9223372036854775808, -9223372036854775808,
  18446744073709551616, 1e300, 5e-324, 2.2250738585072014e-308, Infinity, -Infinity, NaN,
  '7', '', 'x', null, undefined, true, { valueOf() { return 2.5; } }];
const PAIR = {
  add: (a, b) => a + b, sub: (a, b) => a - b, mul: (a, b) => a * b, div: (a, b) => a / b, mod: (a, b) => a % b,
  or: (a, b) => a | b, xor: (a, b) => a ^ b, and: (a, b) => a & b, shl: (a, b) => a << b, sar: (a, b) => a >> b,
  shr: (a, b) => a >>> b, lt: (a, b) => a < b, gt: (a, b) => a > b, le: (a, b) => a <= b, ge: (a, b) => a >= b,
  eq: (a, b) => a === b, jlt: (a, b) => { if (a < b) return 1; return 2; }, jge: (a, b) => { if (a >= b) return 1; return 2; },
  jeq: (a, b) => { if (a === b) return 1; return 2; },
};
const ONE = {
  add0: (a) => a + 0, add1: (a) => a + 1, sub1: (a) => a - 1, subn: (a) => a - -2147483648, mul0: (a) => a * 0,
  mul3: (a) => a * 3, muln: (a) => a * -1, mulb: (a) => a * 65536, div1: (a) => a / 1, div2: (a) => a / 2, div7: (a) => a / 7,
  div0: (a) => a / 0, mod7: (a) => a % 7, or0: (a) => a | 0, or5: (a) => a | 5, xor1: (a) => a ^ -1, and255: (a) => a & 255,
  shl0: (a) => a << 0, shl4: (a) => a << 4, sar1: (a) => a >> 1, shr0: (a) => a >>> 0, shr1: (a) => a >>> 1, neg: (a) => -a,
  not: (a) => ~a, plus: (a) => +a, inc: (a) => ++a, dec: (a) => --a, incv: (a) => { const o = a++; return o === a ? 1 : a; },
  chain: (a) => (a * 0.5 + 1) * 2 - a, intdiv: (a) => ((a / 3) | 0) * 3,
};
for (const k in ONE) { h = 1; for (const a of V) put(ONE[k](a)); print(k, h.toString(16)); }
for (const k in PAIR) {
  const f = PAIR[k];
  let line = k;
  for (const a of V) { h = 1; for (const b of V) put(f(a, b)); line += ' ' + h.toString(16); }
  print(line);
}
// The same operators with registers past the one-byte operands (the wide forms of the opcodes).
const many = Array.from({ length: 150 }, (_, i) => 'r' + i + ' = ' + i).join(', ');
const wide = new Function('a', 'b', 'put', 'let ' + many + ', x = a, y = b; put(x + y); put(x - y); put(x * y); put(x / y);' +
  ' put(x | y); put(x >>> y); put(x < y); put(x >= y); put(x === y); put(-x); x++; put(x); y--; put(y); put(x * r149); put(r7);');
h = 1; for (const a of V) for (const b of V) wide(a, b, put); print('wide', h.toString(16));
// Elements: an Array of doubles gives an int32 again where the value is one; so do the typed arrays.
const D = [0.5, 1, -0, 3, 2147483648, -2147483648, 0.1, 2, NaN, 1.5];
h = 1; for (let i = 0; i < D.length; i++) { put(D[i]); put(D[i] + 1); if (D[i] >= 0 && T[D[i]]) put(T[D[i]]); } print('doubles', h.toString(16));
for (const A of [Float64Array, Float32Array, Uint32Array, Int32Array, Uint8Array, Int16Array, Uint8ClampedArray]) {
  const t = new A(V.length); h = 1;
  for (let i = 0; i < V.length; i++) { t[i] = V[i]; put(t[i]); put(t[i] * 2); if (T[t[i]]) put(T[t[i]]); }
  D[0] = t[3]; put(D[0]); D[1] = 7; put(D[1] / 2);
  print(A.name, h.toString(16));
}
// Math functions with an int32, a double and a boxed int32 result.
h = 1; for (const v of V) if (typeof v === 'number') for (const f of [Math.floor, Math.ceil, Math.round, Math.trunc, Math.abs, Math.sqrt, Math.sign, Math.fround]) { put(f(v)); put(Math.max(v, 1.5)); put(Math.min(v, 2)); }
print('math', h.toString(16), 'bad', bad);
