set -u; export CARGO_TERM_COLOR=never; mkdir -p ../bin w/m out; X=""; [ "$RUNNER_OS" = Windows ] && X=.exe; PY=python3; command -v python3 >/dev/null || PY=python
cat > w/m/a1-load-mix.js <<'QEOF'
// loads of [double]: fractions k + 0.5 and k + 0.1 in random order
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const D = []; for (let i = 0; i < 65536; i++) D.push(((rnd() * 1000) | 0) + (rnd() < 0.5 ? 0.5 : 0.1));
function f() { let s = 0; for (let i = 0; i < 65536; i++) { s = D[i]; } return s; }
let r = 0; for (let k = 0; k < 180; k++) r = f(); print(r);
QEOF
cat > w/m/a2-load-ctl.js <<'QEOF'
// control of a1: only k + 0.1
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const D = []; for (let i = 0; i < 65536; i++) D.push(((rnd() * 1000) | 0) + (rnd() < 0.5 ? 0.3 : 0.1));
function f() { let s = 0; for (let i = 0; i < 65536; i++) { s = D[i]; } return s; }
let r = 0; for (let k = 0; k < 180; k++) r = f(); print(r);
QEOF
cat > w/m/a3-load-half.js <<'QEOF'
// only k + 0.5
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const D = []; for (let i = 0; i < 65536; i++) D.push(((rnd() * 1000) | 0) + (rnd() < 0.5 ? 0.5 : 0.25));
function f() { let s = 0; for (let i = 0; i < 65536; i++) { s = D[i]; } return s; }
let r = 0; for (let k = 0; k < 180; k++) r = f(); print(r);
QEOF
cat > w/m/b1-one-decimal.js <<'QEOF'
// numbers with one decimal (temperatures, grades): mean, variance, min, max
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const D = []; for (let i = 0; i < 20000; i++) D.push(Math.round(rnd() * 400) / 10);
function st(a) { let s = 0, lo = Infinity, hi = -Infinity; for (let i = 0; i < a.length; i++) { const v = a[i]; s += v; if (v < lo) lo = v; if (v > hi) hi = v; } const m = s / a.length; let q = 0; for (let i = 0; i < a.length; i++) { const d = a[i] - m; q += d * d; } return m + q + lo + hi; }
let r = 0; for (let k = 0; k < 180; k++) r = st(D); print(r);
QEOF
cat > w/m/b2-prices.js <<'QEOF'
// prices with cents, quantity int32: totals of orders
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const P = [], Q = []; for (let i = 0; i < 20000; i++) { P.push(Math.round(rnd() * 10000) / 100); Q.push(1 + ((rnd() * 5) | 0)); }
function t(a, b) { let s = 0, tax = 0; for (let i = 0; i < a.length; i++) { const l = a[i] * b[i]; s += l; tax += l * 0.2; } return s + tax; }
let r = 0; for (let k = 0; k < 240; k++) r = t(P, Q); print(r);
QEOF
cat > w/m/c1-ids.js <<'QEOF'
// integers from 2^41 to 2^43 in random order, products and sums
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const D = []; for (let i = 0; i < 65536; i++) D.push(2199023255552 + Math.floor(rnd() * 4294967296) * 1024 + ((rnd() * 1024) | 0));
function f() { let s = 0; for (let i = 0; i < 65536; i++) { s = D[i] + 1; } return s; }
let r = 0; for (let k = 0; k < 150; k++) r = f(); print(r);
QEOF
cat > w/m/c2-lcg.js <<'QEOF'
// random numbers by a product that needs 45 bits, kept with floor
function f(n) { let s = 1234567, t = 0; for (let i = 0; i < n; i++) { const p = s * 16807; s = p - Math.floor(p / 2147483647) * 2147483647; t += s; } return t; }
let r = 0; for (let k = 0; k < 30; k++) r = f(200000); print(r);
QEOF
cat > w/m/c3-mulmod.js <<'QEOF'
// products of two numbers below 2^21 (hash of a pair), sums past 2^31
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const A = []; for (let i = 0; i < 65536; i++) A.push((rnd() * 2097152) | 0);
function f() { let s = 0; for (let i = 0; i < 65535; i++) { s = A[i] * A[i + 1]; } return s; }
let r = 0; for (let k = 0; k < 120; k++) r = f(); print(r);
QEOF
cat > w/m/d1-f32.js <<'QEOF'
// vectors in Float32Array: normalize, dot
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const N = 3000, F = new Float32Array(N * 3), G = new Float32Array(N * 3); for (let i = 0; i < N * 3; i++) F[i] = rnd() * 10 - 5;
function f() { let d = 0; for (let i = 0; i < N * 3; i += 3) { const x = F[i], y = F[i + 1], z = F[i + 2], l = 1 / Math.sqrt(x * x + y * y + z * z); G[i] = x * l; G[i + 1] = y * l; G[i + 2] = z * l; d += G[i] * x + G[i + 1] * y + G[i + 2] * z; } return d; }
let r = 0; for (let k = 0; k < 360; k++) r = f(); print(r);
QEOF
cat > w/m/d2-audio.js <<'QEOF'
// 16-bit sound: samples / 32768, gain, mix, back to int16
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const N = 20000, A = new Int16Array(N), B = new Int16Array(N), O = new Int16Array(N); for (let i = 0; i < N; i++) { A[i] = (rnd() * 65536 - 32768) | 0; B[i] = (rnd() * 65536 - 32768) | 0; }
function f() { for (let i = 0; i < N; i++) { const a = A[i] / 32768, b = B[i] / 32768; let m = a * 0.5 + b * 0.75; if (m > 1) m = 1; if (m < -1) m = -1; O[i] = m * 32767; } return O[N >> 1]; }
let r = 0; for (let k = 0; k < 120; k++) r = f(); print(r);
QEOF
cat > w/m/e1-binsearch.js <<'QEOF'
// binary search with Math.floor((lo + hi) / 2)
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const A = []; for (let i = 0; i < 4096; i++) A.push(i * 3); const K = []; for (let i = 0; i < 4096; i++) K.push((rnd() * 12288) | 0);
function bs(a, k) { let lo = 0, hi = a.length - 1; while (lo <= hi) { const m = Math.floor((lo + hi) / 2), v = a[m]; if (v < k) lo = m + 1; else if (v > k) hi = m - 1; else return m; } return -1; }
let r = 0; for (let k = 0; k < 30; k++) for (let i = 0; i < 4096; i++) r += bs(A, K[i]); print(r);
QEOF
cat > w/m/e2-half.js <<'QEOF'
// x * 0.5 and x * 0.25 of random int32: the result is an int32 at random
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const A = []; for (let i = 0; i < 65536; i++) A.push((rnd() * 100000) | 0);
function f() { let s = 0; for (let i = 0; i < 65536; i++) { s = A[i] * 0.5; s = A[i] * 0.25; } return s; }
let r = 0; for (let k = 0; k < 90; k++) r = f(); print(r);
QEOF
cat > w/m/f1-nbody.js <<'QEOF'
// five bodies
const P = Math.PI, S = 4 * P * P, Y = 365.24;
const B = [[0,0,0,0,0,0,S],[4.84143144246472090,-1.16032004402742839,-0.103622044471123109,0.00166007664274403694*Y,0.00769901118419740425*Y,-0.0000690460016972063023*Y,0.000954791938424326609*S],[8.34336671824457987,4.12479856412430479,-0.403523417114321381,-0.00276742510726411831*Y,0.00499852801234917238*Y,0.0000230417297573763929*Y,0.000285885980666130812*S],[12.8943695621391310,-15.1111514016986312,-0.223307578892655734,0.00296460137564761618*Y,0.00237847173959480950*Y,-0.0000296589568540237556*Y,0.0000436624404335156298*S]].map(([x,y,z,vx,vy,vz,m]) => ({x,y,z,vx,vy,vz,m}));
function step(dt) { for (let i = 0; i < B.length; i++) { const a = B[i]; for (let j = i + 1; j < B.length; j++) { const b = B[j], dx = a.x - b.x, dy = a.y - b.y, dz = a.z - b.z, d2 = dx * dx + dy * dy + dz * dz, m = dt / (d2 * Math.sqrt(d2)); a.vx -= dx * b.m * m; a.vy -= dy * b.m * m; a.vz -= dz * b.m * m; b.vx += dx * a.m * m; b.vy += dy * a.m * m; b.vz += dz * a.m * m; } } for (const a of B) { a.x += dt * a.vx; a.y += dt * a.vy; a.z += dt * a.vz; } }
for (let i = 0; i < 36000; i++) step(0.01); print(B[0].x, B[1].y);
QEOF
cat > w/m/f2-matmul.js <<'QEOF'
// matrix product, int32 and double values
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const n = 60, A = [], C = []; for (let i = 0; i < n; i++) { A.push([]); C.push([]); for (let j = 0; j < n; j++) { A[i].push((rnd() * 10) | 0); C[i].push(rnd()); } }
function mul(a, b) { const o = []; for (let i = 0; i < n; i++) { const w = []; for (let j = 0; j < n; j++) { let s = 0; for (let k = 0; k < n; k++) s += a[i][k] * b[k][j]; w.push(s); } o.push(w); } return o; }
let r; for (let k = 0; k < 21; k++) r = mul(A, mul(C, A)); print(r[3][4]);
QEOF
cat > w/m/f3-sort.js <<'QEOF'
// sort with a comparator, values with one decimal and random doubles
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const A = [], C = []; for (let i = 0; i < 6000; i++) { A.push(Math.round(rnd() * 1000) / 10); C.push(rnd()); }
let r = 0; for (let k = 0; k < 18; k++) { r += A.slice().sort((a, b) => a - b)[100]; r += C.slice().sort((a, b) => a - b)[100]; } print(r);
QEOF
cat > w/m/f4-json.js <<'QEOF'
// JSON with numbers: parse, sum, write
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const O = []; for (let i = 0; i < 3000; i++) O.push({ id: i, x: Math.round(rnd() * 1000) / 10, y: rnd(), n: (rnd() * 1e6) | 0 }); const J = JSON.stringify(O);
let r = 0; for (let k = 0; k < 45; k++) { const o = JSON.parse(J); for (const e of o) { r += e.x + e.y + e.n; e.x += 0.5; } r += JSON.stringify(o).length; } print(r);
QEOF
cat > w/m/g1-time.js <<'QEOF'
// times in ms and us: differences, buckets
let sd = 123456789; function rnd() { sd ^= sd << 13; sd ^= sd >>> 17; sd ^= sd << 5; return (sd >>> 0) / 4294967296; }
const T = []; let t0 = 1766600000000; for (let i = 0; i < 20000; i++) { t0 += (rnd() * 5000) | 0; T.push(t0); }
function f() { let c = 0, m = 0; for (let i = 1; i < T.length; i++) { const d = T[i] - T[i - 1]; if (d > 2500) c++; const u = T[i] * 1000 + i; m = Math.max(m, u - T[0] * 1000); const b = Math.floor(T[i] / 60000); c += b & 1; } return c + m; }
let r = 0; for (let k = 0; k < 60; k++) r = f(); print(r);
QEOF
cat > w/m/g2-count.js <<'QEOF'
// a counter past 2^31, ++ and compound +=
function f(n) { let c = 4294967296, h = 0.5, s = 0; for (let i = 0; i < n; i++) { c++; h += 0.5; s += c; } return c + h + s; }
let r = 0; for (let k = 0; k < 75; k++) r = f(200000); print(r);
QEOF
cat > w/m/g3-u32.js <<'QEOF'
// FNV and xorshift with >>> 0
function f(n) { let h = 2166136261, x = 88172645; for (let i = 0; i < n; i++) { h = Math.imul(h ^ (i & 255), 16777619) >>> 0; x ^= x << 13; x >>>= 0; x ^= x >>> 17; x ^= x << 5; x = x >>> 0; } return h + x; }
let r = 0; for (let k = 0; k < 45; k++) r = f(200000); print(r);
QEOF
cat > w/mx.js <<'QEOF'
// matrix: each operator form with each pair of a table of numbers, one hash per operator
if (typeof print === 'undefined') globalThis.print = console.log;
const F = new Float64Array(1), U = new Uint32Array(F.buffer), B = new BigUint64Array(F.buffer);
let h = 1, bad = 0; const T = []; for (let i = 0; i < 300; i++) T.push('t' + i);
const M = new Map(); for (let i = -300; i < 300; i++) M.set(i, i); for (const x of [2147483647, -2147483648, 2147483648, -2147483649, 4294967295, 4294967296, 0.5, -0.5, 1099511627776]) M.set(x, x);
const mix = (n) => { h = Math.imul(h ^ n, 16777619); h = (h ^ (h >>> 13)) >>> 0; };
function put(v) {
  if (typeof v === 'boolean') { mix(v ? 5 : 6); return; }
  if (typeof v !== 'number') { mix(9); return; }
  if (v !== v) { mix(77); return; }
  F[0] = v; mix(U[0]); mix(U[1]);
  if (v >= 0 && v < 300 && v % 1 === 0 && T[v] !== 't' + String(v + 0)) bad++;
  const m = M.get(v); if (m !== undefined) { if (m !== v) bad++; mix(3); }
}
const V = [0, -0, NaN, Infinity, -Infinity, 5e-324, -5e-324, 1.7976931348623157e308, 2.2250738585072014e-308, 0.1, -0.1, 1 / 3, 0.5, -0.5, 0.25, 1.5, -1.5, 2.5, 0.999999999999, 1e-7];
for (const k of [0, 1, 2, 3, 7, 8, 11, 12, 15, 16, 20, 21, 22, 23, 24, 29, 30, 31, 32, 33, 40, 41, 42, 43, 44, 46, 51, 52, 53, 54, 61, 62, 63, 64, 65, 95, 96, 1000]) { const p = 2 ** k; for (const x of [p, p - 1, p + 1, p + 0.5, p - 0.5, p * (1 + 2 ** -52), p * (1 - 2 ** -53), p * (1 + 2 ** -40), p * (1 + 2 ** -41)]) V.push(x, -x); }
// NaNs with other bits, read as elements
const NN = new Float64Array(6), NB = new BigUint64Array(NN.buffer); [0x7ff0000000000001n, 0xfff8000000000000n, 0xfff8000000000001n, 0x7fffffffffffffffn, 0xfffe000000000000n, 0xfffe000000000005n].forEach((b, i) => NB[i] = b); for (let i = 0; i < 6; i++) V.push(NN[i]);
let a = 0x12345678, b0 = 0x9e3779b9; const r32 = () => { a ^= a << 13; a ^= a >>> 17; a ^= a << 5; b0 = (b0 + 0x6d2b79f5) | 0; return (a ^ b0) >>> 0; };
const N = [...new Set(V.filter((v) => v === v)), ...V.filter((v) => v !== v).slice(0, 8)]; print('values', N.length);
const OPS = ['+', '-', '*', '/', '%', '|', '^', '&', '<<', '>>', '>>>', '<', '>', '<=', '>=', '==', '===', '!='];
const G = {};
for (const o of OPS) {
  const f = new Function('a', 'b', `return a ${o} b;`), g = new Function('a', 'b', `let x = a; x = x ${o} b; const y = b ${o} x; return y;`);
  const j = new Function('a', 'b', `let n = 0; if (a ${o} b) n = 1; else n = 2; while (!(b ${o} a)) { n += 4; break; } return n;`);
  h = 1; for (const x of N) for (const y of N) put(f(x, y)); const h1 = h;
  h = 1; for (let i = 0; i < N.length; i += 3) for (const y of N) put(g(N[i], y)); const h2 = h;
  h = 1; for (let i = 0; i < N.length; i += 3) for (const y of N) put(j(N[i], y)); const h3 = h;
  // random words
  h = 1; const R = new Float64Array(2), RU = new Uint32Array(R.buffer);
  for (let i = 0; i < 40000; i++) { RU[0] = r32(); RU[1] = r32(); RU[2] = r32(); RU[3] = r32(); if (i & 1) RU[1] = (RU[1] & 0x800fffff) | (0x3ff00000 + ((r32() % 70) << 20)); if (i & 2) RU[3] = (RU[3] & 0x800fffff) | (0x3ff00000 + ((r32() % 70) << 20)); if (i & 4) { RU[0] = 0; RU[1] &= 0xffffff00; } if (i & 8) R[1] = r32() | 0; put(f(R[0], R[1])); put(f(R[1], R[0])); }
  print('op', o, h1, h2, h3, h);
  // the constant forms
  let line = 'smi ' + o; for (const c of [-2147483648, -65537, -32769, -32768, -129, -128, -33, -32, -31, -7, -2, -1, 0, 1, 2, 3, 7, 10, 31, 32, 33, 63, 64, 127, 128, 255, 256, 32767, 32768, 65535, 65536, 1000000, 2147483647, 4294967295, 0.5, 0.1]) { const p = new Function('a', `return a ${o} ${c < 0 ? '(' + c + ')' : c};`), q = new Function('a', `return ${c < 0 ? '(' + c + ')' : c} ${o} a;`); h = 1; for (const x of N) { put(p(x)); put(q(x)); } for (let i = 0; i < 60; i++) { put(p(i)); put(p(r32() | 0)); put(p((r32() | 0) / 8)); } line += ' ' + h; } print(line);
}
const UN = { neg: (a) => -a, not: (a) => ~a, plus: (a) => +a, inc: (a) => ++a, dec: (a) => --a, pinc: (a) => { const o = { x: a }; const r = o.x++; return r + o.x; }, einc: (a) => { const o = [a]; o[0]--; ++o[0]; o[0]--; return o[0]; }, cap: (a) => { const f = () => a++; f(); f(); return a; }, notnot: (a) => ~~a, negneg: (a) => -(-a), i2: (a) => { a++; a++; a--; a = -a; return a; } };
for (const k in UN) { h = 1; for (const x of N) put(UN[k](x)); for (let i = 0; i < 30000; i++) { put(UN[k](r32() | 0)); put(UN[k]((r32() | 0) / 4)); } print('un', k, h); }
// stores and loads of each element kind
for (const A of [Array, Float64Array, Float32Array, globalThis.Float16Array, Uint32Array, Int32Array, Uint16Array, Int8Array, Uint8ClampedArray]) { if (!A) continue; const t = new A(N.length); h = 1; for (let i = 0; i < N.length; i++) t[i] = N[i]; for (let i = 0; i < N.length; i++) { put(t[i]); put(t[i] * 2); t[i]++; put(t[i]); t[i] -= 0.5; put(t[i]); } const dv = A === Array ? null : new DataView(t.buffer); if (dv) for (let i = 0; i + 8 <= t.byteLength; i += 5) { put(dv.getFloat64(i)); put(dv.getFloat32(i, true)); put(dv.getUint32(i)); put(dv.getInt32(i, true)); } print('el', A.name, h); }
// built-in functions that box a number
h = 1; for (const x of N) { for (const f of [Math.floor, Math.ceil, Math.round, Math.trunc, Math.abs, Math.sqrt, Math.sign, Math.fround, Math.clz32]) put(f(x)); put(Math.max(x, 1.5, 3)); put(Math.min(x, 2)); put(Math.imul(x, 7)); put(Number(String(x))); put(parseFloat(String(x))); put(parseInt(String(x), 10)); if (x === x && x - x === 0) { put(JSON.parse(JSON.stringify([x]))[0]); put(JSON.parse('{"a":' + x + '}').a); } put([x, 1].reduce((p, c) => p + c)); put([3, x].indexOf(x)); put([x].includes(x)); put(new Date(x).getTime()); put(structuredCheck(x)); }
function structuredCheck(x) { switch (x) { case 0: return 1; case 1: return 2; case 2147483647: return 3; case -2147483648: return 4; case 0.5: return 5; default: return 6; } }
print('fn', h, 'bad', bad);
QEOF
cat > w/facts.py <<'QEOF'
# writes a program with one site for each operator and each pair of kinds of operands
V=['3','-7','0','2147483647','-2147483648','46341','(-0)','0.5','0.1','2147483648','4294967297.5','9223372036854775808','-9223372036854775808','1e300','NaN','"7"','undefined','true','({})','12n']
O=['+','-','*','/','%','|','^','&','<<','>>','>>>','<','>','<=','>=','==','===','**']
out=['let r=0;function t(f,a,b){for(let i=0;i<3;i++){try{r=f(a,b)}catch(e){}}}']
for o in O:
    for a in V:
        for b in V: out.append(f't(function(a,b){{return a {o} b}},{a},{b});')
    for c in ('0','1','-1','3','255','2147483647'):
        for a in V: out.append(f't(function(a){{return a {o} {"("+c+")" if c[0]=="-" else c}}},{a});')
for u in ('-a','~a','+a','++a','--a','a++','a--','(a++,a)'):
    for a in V: out.append(f't(function(a){{return {u}}},{a});')
for a in V: out.append(f't(function(a){{const D=[0.5,1.5];D[0]=a;return D[0]}},{a});t(function(a){{const D=new Float64Array(1);D[0]=a;return D[0]}},{a});t(function(a){{let n=0;if(a<3)n=1;while(a>n){{n=1/0}}return n}},{a});')
open('w/facts.js','w').write('\n'.join(out)+'\n')
QEOF
cat > w/ab.py <<'QEOF'
import sys,glob,subprocess,statistics as st,os
R=int(sys.argv[1]); V=sys.argv[2].split(','); W=os.name=='nt'; X='.exe' if W else ''
if W:
    import ctypes; from ctypes import wintypes as w
    def cpu(p):
        a=[w.FILETIME() for _ in range(4)]; ctypes.windll.kernel32.GetProcessTimes(w.HANDLE(int(p._handle)),*[ctypes.byref(x) for x in a])
        return sum((x.dwHighDateTime<<32)+x.dwLowDateTime for x in a[2:])/1e7
def one(v,f):
    b=os.path.abspath(f'../bin/{v}{X}')
    if W:
        p=subprocess.Popen([b,f],stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True); o=p.stdout.read(); p.wait(); return cpu(p),o,p.returncode
    import resource; a=resource.getrusage(resource.RUSAGE_CHILDREN); r=subprocess.run([b,f],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True); c=resource.getrusage(resource.RUSAGE_CHILDREN)
    return c.ru_utime+c.ru_stime-a.ru_utime-a.ru_stime,r.stdout,r.returncode
for f in sys.argv[3:]:
    D={v:[] for v in V}; O=set()
    for i in range(R):
        for v in (V if i%2 else V[::-1]):
            t,o,rc=one(v,f); D[v].append(t); O.add((o,rc))
    b=D[V[0]]
    print('ROW',f'{os.path.basename(f):22}',f'base {st.median(b)*1000:7.1f} ms',' '.join(f'{v} med {100*(st.median(D[v])/st.median(b)-1):+6.1f}% min {100*(min(D[v])/min(b)-1):+6.1f}%' for v in V[1:]),'' if len(O)==1 and list(O)[0][1]==0 else f'DIFF {O}',flush=True)
QEOF
b() { cargo build --release --locked -p ep9_cli > out/build-$1.log 2>&1; rc=$?; echo "build $1 rc $rc $(date +%H:%M:%S)"; [ $rc = 0 ] || { grep -E "^error" -A14 out/build-$1.log | head -60; exit 1; }; cp target/release/ep9$X ../bin/$1$X; }
b new
git fetch -q --depth 1 origin b124bf29165b9161f2fea42d6053c09d9ddc9123 && git checkout -q FETCH_HEAD -- crates || exit 9
rm -f crates/ep9_vm/src/interp/num.rs crates/ep9_cli/tests/e2e/arith/number-forms.*; git status --short crates | head
b base
[ "$RUNNER_OS" = Linux ] && lscpu | grep "Model name"; [ -n "$X" ] && powershell -c "(Get-CimInstance Win32_Processor).Name"
nl() { tr -d '\r'; }
node w/mx.js | nl > w/node.txt; tail -1 w/node.txt
for v in base new; do for fl in "" "--feedback-threshold 0" "--force-tier=baseline"; do ../bin/$v$X $fl w/mx.js 2>w/err.txt | nl > w/o.txt; if cmp -s w/o.txt w/node.txt; then echo "MX $v [$fl] equal to node"; else echo "MX $v [$fl] DIFFERS"; diff w/node.txt w/o.txt | head -12 | cut -c1-300; head -3 w/err.txt; fi; done; done
$PY w/facts.py; for fl in "--feedback-threshold 0" "--force-tier=baseline"; do for v in base new; do ../bin/$v$X $fl --facts-out w/$v.bin w/facts.js > /dev/null 2> w/err.txt; echo "facts $v rc $? $(wc -c < w/$v.bin)"; head -2 w/err.txt; done; ../bin/base$X $fl --facts-out w/base2.bin w/facts.js > /dev/null 2>&1; cmp w/base.bin w/base2.bin && echo "FACTS base twice equal"; cmp w/base.bin w/new.bin && echo "FACTS [$fl] base and new equal"; done
$PY w/ab.py 9 base,new w/m/*.js | tee out/ab.txt
