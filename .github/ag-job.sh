mkdir -p ../work out
cat > ../work/rnd.mjs <<'EOFX'
// rnd.mjs <first> <count> <ep9> [node]: random programs of numbers, compares, contexts and receivers. node, T0, forced T1 (form T, form N, GC stress) must print the same
import { spawn } from 'node:child_process'; import { writeFileSync, mkdirSync, rmSync } from 'node:fs'; import { availableParallelism } from 'node:os';
export function program(seed) {
  let s = (seed * 2654435761 >>> 0) || 1; for (let i = 0; i < 8; i++) { s ^= s << 13; s >>>= 0; s ^= s >>> 17; s ^= s << 5; s >>>= 0; }
  const r = (n) => { s ^= s << 13; s >>>= 0; s ^= s >>> 17; s ^= s << 5; s >>>= 0; return s % n; }, p = (a) => a[r(a.length)];
  const num = () => p(['0', '1', '1', '2', '3', '7', '-1', '-5', '31', '32', '100', '255', '65536', '46341', '2147483647', '-2147483648', '2147483648', '4294967295', '0.5', '1.5', '-0.5', '-0', '1e10', 'NaN', '0x7ed55d16', '-1640531527']);
  const lit = () => p([num, num, num, num, () => "'a'", () => "'12'", () => "''", () => 'null', () => 'undefined', () => 'true', () => 'false', () => 'o', () => 'S1', () => '5n', () => '0n'])();
  const mask = () => p(['1', '2', '4', '5', '7', '8', '-1', '-2', '255', '4096', '70000', '-2147483648', '0', 'false', '2147483647']);
  const M = () => p([() => `${v()} & ${mask()}`, () => `!(${v()} & ${mask()})`, () => `(${v()} & ${mask()}) ${p(['&&', '||'])} ${v()}`, () => `(${v()} | ${mask()}) & ${mask()}`, () => `${v()} ${p(['===', '!==', '==', '!=', '<', '>', '<=', '>='])} ${num()}`, () => `!${v()} ${p(['&&', '||'])} ${v()}`, () => `${v()} >> ${r(33)} & ${mask()}`, () => `~${v()}`, () => `!!(${v()} ^ ${mask()})`])();
  let V = [], fnIndex = 0, strict = false, gen = false, uid = 0, loop = 0, hasThis = false;
  const v = () => p(V.length ? V : ['g0']), w = () => p(V.filter((x) => !x.startsWith('i')).length ? V.filter((x) => !x.startsWith('i')) : ['g0']);
  const T = () => p(['a', 'b', 'k', 'z']);
  const cmp = () => p(['<', '>', '<=', '>=', '===', '!==', '==', '!=', '===', '<']);
  const bin = () => p(['+', '+', '-', '*', '/', '%', '|', '&', '^', '<<', '>>', '>>>', '+', '-', '*']);
  const E = (d) => d <= 0 ? p([v, v, v, lit, num])() : p([
    v, num, () => `(${E(d - 1)} ${bin()} ${E(d - 1)})`, () => `(${E(d - 1)} ${bin()} ${E(d - 1)})`, () => `(${E(d - 1)} ${bin()} ${num()})`, () => `(${E(d - 1)} ${bin()} ${num()})`, () => `(${E(d - 1)} >>> 0)`, () => `(${E(d - 1)} | 0)`,
    () => `(${p(['-', '~', '+', '!'])} ${E(d - 1)})`, () => p([`${w()}++`, `++${w()}`, `${w()}--`, `--${w()}`]), () => `(${C(d - 1)})`, () => `(${C(d - 1)} ? ${E(d - 1)} : ${E(d - 1)})`, () => `(${E(d - 1)} ${p(['&&', '||', '??'])} ${E(d - 1)})`,
    () => `this.${T()}`, () => `this.${T()}`, () => `o.${T()}`, () => `(this.${T()} ${bin()} this.${T()})`, () => `ar[${E(d - 1)} & 3]`, () => `(typeof ${E(d - 1)})`, () => fnIndex ? `f${r(fnIndex)}.call(${p(['this', 'o', v()])}, ${E(d - 1)}, ${E(d - 1)})` : v(),
    () => `(() => ${E(d - 1)})()`, () => `(${w()} = ${E(d - 1)})`, () => `Math.imul(${E(d - 1)}, ${num()})`, () => gen && r(3) === 0 ? `(yield ${E(d - 1)})` : v()])();
  const C = (d) => p([() => `${E(d - 1)} ${cmp()} ${E(d - 1)}`, () => `${v()} ${cmp()} ${v()}`, () => `${v()} ${cmp()} ${num()}`, () => `${v()} ${p(['==', '!=', '===', '!=='])} ${p(['null', 'undefined'])}`, () => `typeof ${v()} ${p(['===', '!==', '=='])} '${p(['number', 'string', 'undefined', 'object', 'symbol', 'function', 'boolean'])}'`,
    () => E(d - 1), () => `!${v()}`, M, M, M, () => v(), () => `${C(d - 1 > 0 ? d - 1 : 0)} ${p(['&&', '||'])} ${C(d - 1 > 0 ? d - 1 : 0)}`, () => `${v()} === ${lit()}`, () => `this.${T()} ${cmp()} ${E(d - 1)}`])();
  const B = (d, n = 1 + r(3)) => { const keep = V.length; let t = ''; for (let i = 0; i < n; i++) t += S(d) + '\n'; V.length = keep; return t; };
  const L = (n) => { loop++; const b = B(n); loop--; return b; };
  const S = (d) => (d <= 0 ? p([() => `${w()} = ${E(2)};`, () => `${w()} ${bin()}= ${E(1)};`, () => `log(${E(1)});`]) : p([
    () => `${w()} = ${E(3)};`, () => `${w()} = ${E(2)};`, () => `${w()} ${bin()}= ${E(2)};`, () => `log(${E(2)});`, () => `this.${T()} = ${E(2)};`, () => `o.${T()} = ${E(1)};`, () => `ar[${r(4)}] = ${E(1)};`,
    () => `if (${C(2)}) {\n${B(d - 1)}}${r(2) ? ` else {\n${B(d - 1)}}` : ''}`, () => `if (${C(1)}) ${loop ? p(['break', 'continue', `${w()}++`]) : `return ${E(1)}`};`, () => `if (${C(2)}) ${w()} = ${E(1)};`,
    () => `if (${v()} === ${lit()}) ${w()} = 1; else if (${v()} === ${lit()}) ${w()} = 2; else if (${v()} === ${lit()}) log(3); else ${w()} = ${E(1)};`,
    () => { const i = `i${uid++}`; V.push(i); const b = L(d - 1); V.pop(); return `for (let ${i} = 0; ${i} < ${p([2, 3, 5, 9])}; ${i}++) {\n${b}${cap()}}`; },
    () => { const i = `n${uid++}`; return `{ let ${i} = ${p([2, 4, 7])}; while (${i}-- > 0 && ${C(1)}) {\n${L(d - 1)}${cap()}} }`; },
    () => { const i = `n${uid++}`; return `{ let ${i} = ${p([2, 4])}; do {\n${L(d - 1)}${cap()}} while (--${i} > 0 && ${C(1)}); }`; },
    () => { const x = `c${uid++}`; V.push(x); const b = B(d - 1); V.pop(); return `{ let ${x} = ${E(2)};\n${r(2) ? `keep.push(() => ${x} = ${E(1).replace(/\(yield/g, '(')});\n` : ''}${b}}`; },
    () => { const k = 2 + r(4), n = Array.from({ length: k }, () => `s${uid++}`), at = V.length; let t = '{ '; const early = r(6) === 0;
      if (early) t += `if (${C(1)}) log(${n[r(k)]}); `; t += `keep.push(() => ${n.join(' + ')}); `;
      for (let i = 0; i < k; i++) { t += `let ${n[i]} = ${i && r(2) ? n[r(i)] : E(1)}; `; V.push(n[i]); if (r(3) === 0) t += S(d - 1) + ' '; }
      t += '\n' + B(d - 1) + p(['', `${n[k - 1]} = ${n[0]}; `, `log(${n[r(k)]}); `]) + '}'; V.length = at; return t; },
    () => `if (${M()}) {\n${B(d - 1)}}`, () => `while (${M()}) {\n${L(d - 1)}${cap()}break; }`, () => `log(${M()} ? ${v()} : ${v()});`,
    () => `keep.push(() => ${v()} ${bin()} ${v()});`, () => `for (const h of keep.splice(0, 3)) log(h());`,
    () => { const l = loop; loop = 0; const sw = `switch (${p([E(1), `${v()} & 3`, `typeof ${v()}`])}) {\n${Array.from({ length: 2 + r(4) }, (_, i) => `case ${p([i, i, lit(), "'number'", "'string'"])}: ${S(d - 1)} ${r(3) ? 'break;' : ''}\n`).join('')}default: ${S(d - 1)}\n}`; loop = l; return sw; },
    () => { const e = `e${uid++}`, l = loop; loop = 0; const t = B(d - 1); V.push(e); const c = B(d - 1); V.pop(); const f = B(d - 1, 1); loop = l; return `try {\n${t}if (${C(1)}) throw ${E(1)};\n} catch (${e}) { ${e} = ${e} instanceof Error ? ${e}.name : ${e};\n${c}}${r(2) ? ` finally {\n${f}}` : ''}`; },
    () => gen ? `yield ${E(1)};` : `${w()} = ${E(1)};`]))();
  const cap = () => V.filter((x) => !x.startsWith('i')).slice(0, 5).map((x) => `${x} = cap(${x});`).join(' ') + ' cap();\n';
  let src = `var print = typeof print === 'function' ? print : console.log, out = [], S1 = Symbol('s'), o = { a: 1, b: 2.5, k: 'k', z: null }, ar = [1, 2.5, 'x', undefined], keep = [], g0 = 5, steps = 0;
function sh(v, d = 0) { if (Object.is(v, -0)) return '-0'; if (v === o) return 'o'; if (typeof v === 'symbol') return 'S'; if (typeof v === 'function') return 'f'; if (typeof v !== 'object' || v === null) { v = typeof v + String(v); return v.length > 60 ? v.slice(0, 40) + v.length : v; } if (d > 2) return '..'; if (Array.isArray(v)) return '[' + v.slice(0, 5).map((x) => sh(x, d + 1)) + ']'; return '{' + Object.keys(v).map((k) => k + sh(v[k], d + 1)) + '}'; }
function log(v) { if (out.length < 3000) out.push(sh(v)); return v; }
function cap(v) { if (++steps > 20000) throw new Error('steps'); if (keep.length > 20) keep.length = 9; o.a = short(o.a); o.b = short(o.b); o.k = short(o.k); o.z = short(o.z); for (let i = 0; i < 4; i++) ar[i] = short(ar[i]); g0 = short(g0); return short(v); }
function short(v) { return typeof v === 'string' && v.length > 40 ? v.slice(0, 9) : v; }
`;
  const n = 2 + r(3), kinds = [];
  for (fnIndex = 0; fnIndex < n; fnIndex++) { gen = r(6) === 0; strict = r(2) === 0; kinds.push(gen);
    const g = gen; gen = false; V = ['a', 'b']; const init = E(2) + '; let y = ' + E(1); gen = g; V = ['a', 'b', 'x', 'y']; if (r(3) === 0) V.push('g0');
    src += `function${gen ? '*' : ''} f${fnIndex}(a, b) {${strict ? " 'use strict';" : ''} steps++; let x = ${init};\n${B(3, 3 + r(4))}return ${E(2)};\n}\n`;
    if (gen) { src += `f${fnIndex} = ((g) => function (a, b) { let t = 0, n = 0; for (const v of g.call(this, a, b)) { log(v); t = v; if (++n > 5) break; } return t; })(f${fnIndex});\n`; } }
  src += `const A = [[1, 2], [3, -4], [7, 7], [0, 1]], M = [[1.5, 2], [2147483647, 1], [-2147483648, -1], ['a', 1], [null, undefined], [-0, 0], [NaN, 1], [true, 'b'], [o, o], [S1, S1], [{}, 5], [4294967295, 31], ['12', '12'], [1e300, -1e300], [undefined, 3]];
class P { constructor() { this.a = 3; this.b = -2; this.k = 1.25; } } class Q extends P { constructor() { super(); this.z = this.a + this.b; } get zz() { return this.z; } }
const R = [new P(), new Q(), { z: 1, a: 2 }, o, undefined, 5, 'str', null, true, S1, [1, 2]];
function run(f, t, a, b) { steps = 0; let r; try { r = sh(f.call(t, a, b)); } catch (e) { r = 'E' + (e instanceof Error ? e.name : sh(e)); } out.push(r); keep.length = 0; o.a = 1; o.b = 2.5; o.k = 'k'; o.z = null; ar = [1, 2.5, 'x', undefined]; g0 = 5; if (out.length > 200) { let h = 0; for (const s of out) for (let i = 0; i < s.length; i++) h = Math.imul(h, 31) + s.charCodeAt(i) | 0; print(out.slice(-2).join(' ') + ' ' + h); out.length = 0; } }
for (const f of [${Array.from({ length: n }, (_, i) => `f${i}`)}]) { for (let i = 0; i < ${p([2, 6, 30])}; i++) for (const [a, b] of A) run(f, R[${r(4)}], a, b); for (const [a, b] of M) run(f, R[${r(4)}], a, b); for (const t of R) { run(f, t, 1, 2); run(f, t, 0.5, 'q'); } for (const [a, b] of A) run(f, R[0], a, b); }
print(out.join('\\n'));
`;
  return src;
}
if (process.argv[2] === 'show') { console.log(program(+process.argv[3])); } else {
  const [first, count, ep9, node = 'node'] = process.argv.slice(2), dir = 'rnd'; mkdirSync(dir, { recursive: true }); mkdirSync('out', { recursive: true });
  const run = (cmd, args) => new Promise((ok) => { const q = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'] }); let o = '', e = '', t = false; q.stdout.on('data', (d) => { o += d; }); q.stderr.on('data', (d) => { if (e.length < 1e5) e += d; }); const k = setTimeout(() => { t = true; q.kill('SIGKILL'); }, 60000); q.on('error', (x) => { e += x; }); q.on('close', (c, g) => { clearTimeout(k); ok({ t, c, k: o.replace(/\r\n/g, '\n') + (c === 0 ? '' : `\nSTATUS ${g ?? c}`), e }); }); });
  let next = +first, bad = 0, timeouts = 0, dead = 0, lines = 0; const end = +first + +count;
  const ways = (i) => [[ep9, []], [ep9, ['--force-tier=baseline']], ...(i % 2 === 0 ? [[ep9, ['--force-tier=baseline', '--dispatch=match']]] : []), ...(i % 4 === 1 ? [[ep9, ['--force-tier=baseline', '--gc-stress=37']]] : []), ...(i % 4 === 3 ? [[ep9, ['--tier=baseline', '--feedback-threshold=1']]] : [])];
  await Promise.all(Array.from({ length: availableParallelism() + 1 }, async () => { while (next < end) { const i = next++, f = `${dir}/${i}.js`; writeFileSync(f, program(i));
    const a = await run(node, [f]); if (a.t) { timeouts++; rmSync(f); continue; } if (a.c !== 0) { dead++; if (dead < 4) console.log('node fails', i, a.e.slice(0, 300)); }
    lines += a.k.split('\n').length; let same = true;
    for (const [c, x] of ways(i)) { const b = await run(c, [...x, f]); if (b.t) { timeouts++; console.log('timeout', i, x.join(' ')); continue; }
      if (a.k !== b.k) { same = false; bad++; const m = a.k.split('\n'), n = b.k.split('\n'), j = m.findIndex((l, q) => l !== n[q]); if (bad < 12) console.log(`DIFFERENT seed ${i} ${x.join(' ') || 't0'} line ${j}\n node ${(m[j] ?? '').slice(0, 200)}\n ep9  ${(n[j] ?? '').slice(0, 200)} ${b.e.slice(0, 200)}`); } }
    if (same) rmSync(f); else writeFileSync(`out/bad-${i}.js`, program(i)); } }));
  console.log(`RND ${first}+${count}: different ${bad}, timeouts ${timeouts}, node errors ${dead}, lines ${lines}`); process.exitCode = bad ? 1 : 0; }

EOFX
x=""; [ "$RUNNER_OS" = Windows ] && x=.exe
cargo build --release --locked -p ep9_cli > b.log 2>&1 || { grep -E "^error" -A12 b.log | head -80; exit 1; }
E="$PWD/target/release/ep9$x"; 
node ../work/rnd.mjs 1 1300 "$E"; c=$?; echo "rc rnd $c"; exit $c
