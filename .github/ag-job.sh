set -uo pipefail
mkdir -p kit out
cat > kit/files.inc <<'KIT_END_OF_FILE'
# The files of the measurement in w/: as npm gives them (w/*.js) and with the syntax of ES2016 (low/*.js), and lib/ of TypeScript 6
mkdir -p w low npm; for p in typescript@5.9.3 typescript@6.0.3 prettier@3.10.2 lodash@4.18.1 react-dom@19.3.1 react@19.3.1 scheduler@0.28.0 terser@5.51.4 esbuild@0.28.2; do t=$(cd npm && npm pack --silent "$p" | tail -1); mkdir -p "npm/$p"; tar xzf "npm/$t" -C "npm/$p" --strip-components 1; done
(cd npm && npm install --silent --no-audit --no-fund --prefix es esbuild@0.28.2 > /dev/null 2>&1)
cp npm/typescript@5.9.3/lib/typescript.js npm/lodash@4.18.1/lodash.js npm/react-dom@19.3.1/cjs/react-dom-client.development.js npm/prettier@3.10.2/standalone.js npm/prettier@3.10.2/plugins/babel.js npm/prettier@3.10.2/plugins/estree.js w/
cp npm/terser@5.51.4/dist/bundle.min.js w/terser.js; cp npm/typescript@6.0.3/lib/_tsc.js w/; cp npm/typescript@6.0.3/lib/*.d.ts w/ 
sed -i.bak "s#require(\"react-dom\")#{__DOM_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE:{d:{}},version:'19.3.1'}#; s#require(\"react\")#require('./react.js')#; s#require(\"scheduler\")#require('./scheduler.js')#" w/react-dom-client.development.js; cp npm/react@19.3.1/cjs/react.development.js w/react.js; cp npm/scheduler@0.28.0/cjs/scheduler.development.js w/scheduler.js; rm -f w/*.bak
sed -i.bak "s#require(.@jridgewell/source-map.)#{}#g" w/terser.js; rm -f w/*.bak
echo 'const a: number = 1; interface X { a: string } export function f(x: X): number { return x.a.length + a }' > w/one.ts
for f in w/*.js; do npm/es/node_modules/.bin/esbuild "$f" --target=es2016 --log-level=error --outfile="low/$(basename "$f")" --keep-names=false; done; cp w/*.d.ts w/one.ts low/
wc -c w/*.js low/*.js
KIT_END_OF_FILE
cat > kit/req.cjs <<'KIT_END_OF_FILE'
// req.cjs [--shim] <file> [args]: runs a CommonJS file by require; use.cjs gets the global load() that it wants.
const path = require('path'); const a = process.argv.slice(2); if (a[0] === '--shim') { a.shift(); require('./shim.cjs'); }
const file = path.resolve(a[0]); process.argv.splice(1, process.argv.length - 1, file, ...a.slice(1));
globalThis.load = (f) => require(path.resolve(f)); require(file);
KIT_END_OF_FILE
cat > kit/use.cjs <<'KIT_END_OF_FILE'
// use.cjs, run by evalrun.cjs: loads libraries of w/ with global load() and uses each a little. args: ts0 | ts1 | prettier | lodash | react | terser
const w = process.argv[2], fs = require('fs'), dir = __dirname + '/../w/'; const out = (x) => console.log(String(x).slice(0, 80));
const code = fs.readFileSync(__dirname + '/evalrun.cjs', 'utf8');
if (w === 'ts0') out(load(dir + 'typescript.js').version);
if (w === 'ts1') out(load(dir + 'typescript.js').transpileModule('const a: number = 1;', { compilerOptions: {} }).outputText);
if (w === 'lodash') { const _ = load(dir + 'lodash.js'); out(_.chunk(_.map([1, 2, 3], (x) => x + 1), 2).length + _.camelCase('a b')); }
if (w === 'react') { out(Object.keys(load(dir + 'react-dom-client.development.js') || {}).length); }
if (w === 'terser') { const t = load(dir + 'terser.js'); if (t.minify_sync) out(t.minify_sync(code).code.length); }
if (w === 'prettier') { const p = load(dir + 'standalone.js'); if (p.format) p.format(code, { parser: 'babel', plugins: [load(dir + 'babel.js'), load(dir + 'estree.js')] }).then((r) => out(r.length)); else { load(dir + 'babel.js'); load(dir + 'estree.js'); } }
KIT_END_OF_FILE
cat > kit/evalrun.cjs <<'KIT_END_OF_FILE'
// Loads a CommonJS file through an indirect eval of its wrapper text (a probe): the lazy path of eval texts on a file.
// evalrun.cjs [--shim] [--none] <file> [args]: --none reads the text and does not compile it.
let a = process.argv.slice(2); const has = (o) => { const i = a.indexOf(o); if (i < 0 || i > 1) return false; a.splice(i, 1); return true; };
const shim = has('--shim'), none = has('--none'); if (shim) require('./shim.cjs');
const fs = require('fs'), path = require('path'); const cache = {};
globalThis.load = (f) => {
  f = path.resolve(f); if (cache[f]) return cache[f].exports; const m = cache[f] = { exports: {} }; const d = path.dirname(f);
  const src = fs.readFileSync(f, 'utf8'); if (none) return {};
  const text = '(function (exports, require, module, __filename, __dirname) { ' + src + '\n})';
  const req = (n) => (n[0] === '.' || n[0] === '/') ? globalThis.load(path.resolve(d, n)) : require(n); req.main = undefined;
  (0, eval)(text).call(m.exports, m.exports, req, m, f, d); return m.exports;
};
const file = path.resolve(a[0]); process.argv.splice(1, process.argv.length - 1, file, ...a.slice(1)); globalThis.load(file);
KIT_END_OF_FILE
cat > kit/shim.cjs <<'KIT_END_OF_FILE'
// A shim over the node:fs of ep9 for the functions that tsc and prettier need (a probe, not product code).
const fs = require('fs');
if (!fs.openSync) {
  const fds = new Map(); let next = 100;
  fs.openSync = (p, f = 'r') => { if (f[0] === 'w') fs.writeFileSync(p, ''); const d = next++; fds.set(d, { p, f, s: '' }); return d; };
  fs.writeSync = (d, s) => { fds.get(d).s += s; return s.length; };
  fs.closeSync = (d) => { const o = fds.get(d); if (o.s) fs.appendFileSync(o.p, o.s); fds.delete(d); };
}
if (typeof Buffer === 'undefined') {
  const dec = { utf8: new TextDecoder('utf-8', { ignoreBOM: true }), utf16le: new TextDecoder('utf-16le', { ignoreBOM: true }) };
  class Buf extends Uint8Array { toString(e = 'utf8', a = 0, b = this.length) { return dec[e].decode(this.subarray(a, b)); } }
  const read = fs.readFileSync;
  fs.readFileSync = (p, o) => { const r = read(p, o); if (typeof r === 'string') return r; return new Buf(r.buffer, r.byteOffset, r.byteLength); };
  globalThis.Buffer = { from: (s) => { const b = new TextEncoder().encode(s); return new Buf(b.buffer, b.byteOffset, b.byteLength); }, byteLength: (s) => new TextEncoder().encode(s).length };
}
KIT_END_OF_FILE
cat > kit/ab.cjs <<'KIT_END_OF_FILE'
// Times of commands in turn. ab.cjs <rounds> <file with "label<TAB>cmd<TAB>arg.."> : median wall ms, and user+system ms, of each
const { spawnSync } = require('child_process'); const fs = require('fs'); const rounds = Number(process.argv[2]);
const cs = fs.readFileSync(process.argv[3], 'utf8').trim().split('\n').map((l) => { const [label, ...c] = l.split('\t'); return { label, c, w: [], bad: 0 }; });
for (let r = 0; r < rounds; r++) for (const x of cs) { const t = process.hrtime.bigint(); const p = spawnSync(x.c[0], x.c.slice(1), { stdio: ['ignore', 'pipe', 'pipe'] }); x.w.push(Number(process.hrtime.bigint() - t) / 1e6); if (p.status !== 0) { x.bad++; x.err = String(p.stderr).slice(0, 200); } }
const med = (a) => { a = [...a].sort((p, q) => p - q); return a[a.length >> 1]; };
for (const x of cs) console.log(`${x.label}\t${med(x.w).toFixed(1)} ms (min ${Math.min(...x.w).toFixed(1)})${x.bad ? ` BAD ${x.bad} ${x.err}` : ''}`);
KIT_END_OF_FILE
cat > kit/allrun.cjs <<'KIT_END_OF_FILE'
// allrun.cjs <functions>: writes all.js, a file of small and middle functions that all run once, nested and not.
const n = +process.argv[2]; let s = "'use strict';\nconst table = [];\nconst helper = (a, b) => a + b;\n";
for (let i = 0; i < n; i++) s += `/** The part ${i} of the table. */
function part${i}(input, options = {}) {
  const result = { kind: ${i % 7}, name: input.name + ${i}, children: [] };
  if (options.deep && input.children) {
    for (let k = 0; k < input.children.length; k++) result.children.push(helper(input.children[k], k));
  } else if (input.name === 'skip') { return undefined; }
  const each = (value) => { const text = String(value); return text.length > ${i % 5} ? text.slice(1) : text; };
  result.text = result.children.map(each).join('${i % 3 ? ',' : ';'}');
  return result;
}
table.push(part${i});
class Item${i} { constructor(v) { this.v = v; } get double() { return this.v * 2; } add(o) { return new Item${i}(this.v + o.v); } }
table.push((x) => new Item${i}(x.name.length).add(new Item${i}(1)).double);
`;
s += `let sum = 0; for (const f of table) { const r = f({ name: 'node', children: [1, 22, 333] }, { deep: true }); sum += typeof r === 'number' ? r : r.text.length; }\nconsole.log(sum, table.length);\n`;
require('fs').writeFileSync('w/all.js', s);
KIT_END_OF_FILE
cat > kit/gen.cjs <<'KIT_END_OF_FILE'
// node gen.cjs <first seed> <count> <folder>: random programs about scopes, closures and classes.
// Forms by the seed: .cjs, .js (a script), .mjs. A program prints what it reads and each error.
const fs = require('fs'), path = require('path');
const [first, count, folder] = [+process.argv[2], +process.argv[3], process.argv[4]];
fs.mkdirSync(folder, { recursive: true });
let s; const below = (n) => { s ^= s << 13; s ^= s >>> 17; s ^= s << 5; return (s >>> 0) % n; };
const pick = (a) => a[below(a.length)], chance = (n) => below(100) < n;
const NAMES = ['a', 'b', 'c', 'd', 'e', 'f', 'g'];
let budget, privates, ctx, uid, taken = [];
const ref = () => pick(NAMES);
function params() { const n = below(4), out = []; const names = [...NAMES].sort(() => below(3) - 1).slice(0, n);
  names.forEach((p, i) => out.push(chance(15) ? `{ ${p}, x: [${'p' + i}] = [${expr(1)}] } = { ${p}: ${below(9)} }` : chance(25) ? `${p} = ${expr(1)}` : i === n - 1 && chance(15) ? `...${p}` : p)); taken = names; return out.join(', '); }
function inside(over, make) { const old = ctx; ctx = { ...ctx, ...over }; const r = make(); ctx = old; return r; }
const FN = { top: false, taken: [], ret: true, loop: false, arrow: false, sup: false, supcall: false, nt: true, args: true, gen: false, async: false };
const pad = () => chance(35) ? `/* ${'-'.repeat(below(220))} */ ` : '';
function body(over, depth) { return inside(over, () => `{ F(); ${pad()}${stmts(1 + below(4), depth - 1)} return ${expr(depth - 1)}; }`); }
// `(params) { body }`: the body declares no name of a parameter.
function rest(over, depth, arrow = '') { const p = inside(over, params), names = taken; return `(${p})${arrow} ${body({ ...over, taken: names }, depth)}`; }
function gen(over, depth) { const p = inside(FN, params), names = taken; return `(${p}) ${body({ ...over, taken: names }, depth)}`; }
function fn(depth) { const k = below(10), name = chance(30) ? ' ' + ref() : '';
  if (k < 5) { const over = { top: false, taken: [], ret: true, loop: false, arrow: true, gen: false, async: false };
    return chance(40) ? rest(over, depth, ' =>') : `(() => ${inside(over, () => { const e = expr(depth - 1); return e.startsWith('{') ? `(${e})` : e; })})`; }
  if (k < 8) return `function${name}${rest(FN, depth)}`;
  if (k < 9) return `function*${name}${gen({ ...FN, gen: true }, depth)}`;
  return `async function${name}${gen({ ...FN, async: true }, depth)}`; }
function cls(depth, name) { const ps = chance(50) ? ['#x', '#y'].slice(0, 1 + below(2)) : []; const old = privates; const ext = chance(40) ? ` extends ${chance(60) ? 'Base' : `(${expr(1)})`}` : ''; privates = [...privates, ...ps]; const out = [];
  const m = { ...FN, sup: true }; const field = { ...FN, taken: [], ret: false, sup: true, args: false };
  for (const p of ps) out.push(chance(60) ? `${p} = ${inside(field, () => expr(depth - 1))};` : chance(50) ? `${p}${rest(m, depth)}` : `get ${p}() ${body(m, depth)}`);
  for (let i = below(4); i > 0; i--) { const st = chance(30) ? 'static ' : '', k = below(6), key = chance(20) ? `[${expr(1)}]` : pick(['m', 'n', 'a', 'b']);
    out.push(k < 2 ? `${st}${key} = ${inside(field, () => expr(depth - 1))};` : k < 3 ? `${st}get ${key}() ${body(m, depth)}` : k < 4 && chance(50) ? `static { ${inside(field, () => stmts(2, depth - 1))} }` : `${st}${key}${rest(m, depth)}`); }
  if (chance(35)) { const ps = inside(m, params), names = taken; out.push(`constructor(${ps}) { F(); ${ext ? chance(70) ? 'super(' + (chance(40) ? inside(m, () => expr(1)) : '') + ');' : 'const s = () => super(); s();' : ''} ${inside({ ...m, ret: false, taken: names }, () => stmts(2, depth - 1))} }`); }
  privates = old; return `class${name ? ' ' + name : ''}${ext} { ${pad()}${out.sort(() => below(3) - 1).join(' ')} }`; }
const later = (depth) => inside({ gen: false, async: false, top: false }, () => expr(depth));
const now = () => ctx.top ? `T(() => (${later(1)}))` : expr(1);
function expr(depth) { if (--budget < 0 || depth <= 0) return chance(75) ? ref() : pick(['1', '2', '"s"', 'null', 'undefined', 'this', '[]']);
  switch (below(26)) {
    case 0: case 1: case 2: return ref();
    case 3: case 4: case 5: return `(${fn(depth)})`;
    case 6: case 7: return `C(${expr(depth - 1)}, ${expr(depth - 1)})`;
    case 8: return `C(${ref()})`;
    case 9: return `(${ref()} ${pick(['=', '??=', '||=', '&&=', '='])} ${expr(depth - 1)})`;
    case 10: return `typeof ${ref()}`;
    case 11: return `[${expr(depth - 1)}, ${expr(depth - 1)}]`;
    case 12: return `({ ${ref()}: ${expr(depth - 1)}, ${chance(50) ? `m${rest({ ...FN, sup: true }, depth)}` : `get ${ref()}() ${body({ ...FN, sup: true }, depth)}`} })`;
    case 13: return `(${expr(depth - 1)} ${pick(['+', '===', '&&', '||', ','])} ${expr(depth - 1)})`;
    case 14: return `(${cls(depth, chance(50) ? pick(['A', 'B', 'a', 'b']) : '')})`;
    case 15: return `N(${expr(depth - 1)}, ${ref()})`;
    case 16: return ctx.nt ? 'typeof new.target' : 'this';
    case 17: return ctx.args ? 'arguments.length' : 'this';
    case 18: return ctx.sup ? pick(['super.m', 'super.a', 'typeof super.n']) : ref();
    case 19: return privates.length ? pick([`this.${pick(privates)}`, `(${pick(privates)} in Object(${ref()}))`, `${ref()}.${pick(privates)}`, `(this.${pick(privates)} = ${expr(1)})`]) : `${ref()}?.${pick(['m', 'a', 'n'])}`;
    case 20: return `(${ref()} ${chance(50) ? '++' : '--'})`;
    case 21: return `(${expr(depth - 1)} ? ${expr(depth - 1)} : ${expr(depth - 1)})`;
    case 22: return '`' + `t\${typeof ${expr(depth - 1)}}` + '`';
    case 23: return ctx.gen ? `(yield ${expr(depth - 1)})` : ctx.async ? `(await ${expr(depth - 1)})` : `C((${fn(depth)}))`;
    case 24: return ctx.module ? `(${fn(depth)}, typeof import.meta)` : `(function () { return ${inside(FN, () => expr(depth - 1))}; })()`;
    default: return `(() => ${chance(50) ? `[${ref()}, () => ${ref()}]` : `() => ${ref()}`})()`;
  } }
function stmts(n, depth) { const lets = new Set(ctx.taken ?? []), vars = new Set(), out = []; const fresh = () => { const c = NAMES.filter((x) => !lets.has(x) && !vars.has(x)); return c.length ? pick(c) : null; };
  for (let i = 0; i < n; i++) { if (ctx.top) budget = 20 + below(110); if (--budget < 0) break; const k = below(20), nm = fresh();
    if (k < 6 && nm) { lets.add(nm); const w = pick(['let', 'const', 'let']); const top = ctx.top; const pre = top && ctx.module && chance(50) ? 'export ' : ''; const v = top ? `T(() => (${inside({ nt: false, args: false }, () => later(depth))}))` : expr(depth); out.push(chance(12) ? `${pre}${w} { ${nm} = ${v} } = {};` : `${pre}${w} ${nm} = ${v};`); }
    else if (k < 8 && nm) { lets.add(nm); out.push(`${ctx.top && ctx.module && chance(50) ? 'export ' : ''}function ${nm}${rest(FN, depth)}`); }
    else if (k < 10 && nm) { lets.add(nm); out.push(ctx.top ? `const ${nm} = T(() => ${inside({ top: false, gen: false, async: false }, () => cls(depth, nm))});` : cls(depth, nm)); }
    else if (k < 14) out.push(`P(() => ${wrap(later(depth))});`);
    else if (k === 14) out.push(`{ ${sub(depth)} }`);
    else if (k === 15) out.push(`try { ${sub(depth)} } catch (${chance(50) ? 'x' : '{ message: x }'}) { P(() => x.name); P(() => ${wrap(later(depth - 1))}); }`);
    else if (k === 16) { const v = 'i' + uid++; out.push(`for (let ${v} = 0, ${ref()} = 9; ${v} < 2; ${v}++) { ${sub(depth, true)} H.push(() => ${v}); }`); }
    else if (k === 17) out.push(`for (const ${ref()} of [1, 2]) { ${sub(depth, true)} }`);
    else if (k === 18) out.push(`switch (${now()}) { case ${now()}: { ${sub(depth)} } default: P(() => ${ref()}); }`);
    else out.push(`if (${now()}) { ${sub(depth)} } else { ${sub(depth)} }`); }
  if (ctx.top) for (const nm of NAMES) if (!lets.has(nm)) out.splice(below(out.length + 1), 0, `${ctx.module && chance(50) ? 'export ' : ''}${pick(['let', 'const'])} ${nm} = ${pick(['[1, () => a]', '{ m() { return () => this; }, a: 1 }', 'function () { return this; }', '() => () => b', '7'])};`);
  return out.map((t) => ctx.top && /^(for|\{|if|switch|try)/.test(t) ? `try { ${t} } catch (x) { out(E(x)); }` : t).join('\n'); }
const wrap = (e) => e.startsWith('{') || e.startsWith('(') === false && e.startsWith('function') ? `(${e})` : e;
const sub = (depth, loop = ctx.loop) => inside({ top: false, loop, taken: [] }, () => stmts(1 + below(3), depth - 1));
const PRE = `let fuel = 2000; const H = []; class Base { constructor(v) { this.a = v; } m() { return "bm"; } get n() { return this; } static a = 5; }
const F = () => { if (--fuel < 0) throw new RangeError("fuel"); };
const S = (v, d = 0) => { try { if (typeof v === "function") return "F:" + v.name + ":" + v.length + ":" + String(v).length; if (typeof v === "symbol") return "sym"; if (v === globalThis) return "global"; if (v && typeof v === "object") return d > 2 ? "..." : (Array.isArray(v) ? "[" + v.map((x) => S(x, d + 1)) + "]" : "{" + Object.getOwnPropertyNames(v).slice(0, 6).map((k) => k + ":" + S(Object.getOwnPropertyDescriptor(v, k).value, d + 1)) + "}"); return String(v); } catch (e) { return "S!" + e.name; } };
const E = (e) => e instanceof Error ? e.name + ": " + (e.name === "RangeError" ? "" : e.message) : "thrown " + S(e);
const P = (f) => { try { out(S(f())); } catch (e) { out(E(e)); } };
const C = (f, ...v) => { F(); return typeof f === "function" ? f.apply({ a: 1, m() { return 2; } }, v) : f; };
const N = (f, v) => { F(); return typeof f === "function" ? new f(v) : f; };
const T = (f) => { try { return f(); } catch (e) { return E(e); } };
const W = (v, d = 0) => { if (d > 3 || seen.has(v) || seen.size > 60) return; seen.add(v);
  if (typeof v === "function") { if (/^class/.test(String(v))) { P(() => { const o = new v(d, a); W(o, d + 1); return o; }); for (const k of Object.getOwnPropertyNames(v).slice(0, 9)) if (k !== "prototype" && k !== "caller") P(() => { const x = v[k]; W(x, d + 1); return x; }); const p = T(() => v.prototype); for (const k of Object.getOwnPropertyNames(Object(p))) if (k !== "constructor") P(() => { const x = Object.getOwnPropertyDescriptor(p, k); return x.get ? x.get.call({ a: 3 }) : W(x.value, d + 1); }); }
    else P(() => { const x = v.call({ a: 2, m: () => d }, d, b); if (x && typeof x.next === "function") { const y = [x.next(4), x.next(5)]; if (typeof y[0].then !== "function") return y; } W(x, d + 1); return x; }); }
  else if (v && typeof v === "object" && v !== globalThis) for (const k of Object.getOwnPropertyNames(v).slice(0, 9)) P(() => { const x = v[k]; W(x, d + 1); return x; }); };
const seen = new Set(); let lines = 0; const out = (t) => { if (lines++ < 400) print(t); };
`;
const END = '\nfor (const h of H.splice(0, 20)) P(h); P(() => [a, b, c, d, e, f, g].map((x) => S(x))); for (const x of [a, b, c, d, e, f, g]) { fuel = 400; W(x); }\nprint("end", lines > 400);\n';
for (let seed = first; seed < first + count; seed++) {
  s = (Math.imul(seed, 2654435761) ^ 0x9e3779b9) | 1; budget = 60 + below(260); privates = []; uid = 0;
  const form = seed % 3; ctx = { ...FN, ret: false, nt: form === 0, args: form === 0, module: form === 2, top: true };
  const strict = form !== 2 && chance(30) ? "'use strict';\n" : '';
  let text = stmts(8 + below(10), 5);
  if (form === 2) {
    text = `import * as self from "./g${seed}.mjs"; H.push(() => Object.keys(self).map((k) => k + S(self[k])));\n` + text; }
  fs.writeFileSync(path.join(folder, `g${seed}.${['cjs', 'js', 'mjs'][form]}`), strict + PRE + text + END);
}
KIT_END_OF_FILE
cat > kit/genrun.cjs <<'KIT_END_OF_FILE'
// node genrun.cjs <ep9rt> <folder> [node driver] : each program with eager and with lazy files; the same output, error text and exit code. With a driver: node's output too.
const cp = require('child_process'), fs = require('fs'), path = require('path'), os = require('os');
const [bin, folder, driver, extra] = process.argv.slice(2); const files = fs.readdirSync(folder); let i = 0, bad = 0, nodebad = 0, lines = 0, live = 0, asked = 0, lazy = 0, alone = 0;
const run = (cmd, args) => new Promise((done) => cp.execFile(cmd, args, { timeout: 60000, maxBuffer: 1 << 26 }, (e, out, err) => done({ code: e ? e.code ?? e.signal : 0, out, err })));
const node = process.execPath; const X = extra ? extra.split(' ') : [];
async function worker() { while (i < files.length) { const f = path.join(folder, files[i++]); const s = f.endsWith('.js') ? ['--script'] : [];
  const [a, b] = await Promise.all([run(bin, [...X.filter((x) => x === 'run'), '--lazy-files=off', ...s, f]), run(bin, [...X, '--lazy-files=force', ...s, f])]);
  lines += a.out.split('\n').length; if (/\nend/.test(a.out)) live++;
  if (a.code !== b.code || a.out !== b.out || a.err !== b.err) { if (bad++ < 12) { console.log('DIFFERENT', f, a.code, b.code); const x = a.out.split('\n'), y = b.out.split('\n'); const at = x.findIndex((l, k) => l !== y[k]); console.log(' off  ', (x[at] ?? '').slice(0, 300)); console.log(' lazy ', (y[at] ?? '').slice(0, 300)); if (a.err !== b.err) console.log(' err  ', a.err.slice(0, 300), '|', b.err.slice(0, 500)); } }
  if (i % 10 === 0) { const c = await run(bin, [...X, '--lazy-files=force', '--load-stats', ...s, f]); const m = /string-compiles (\d+)/.exec(c.out + c.err); asked++; if (m && +m[1] > 0) { lazy++; alone += +m[1]; } }
  if (driver && !f.endsWith('.js')) { const n = await run(node, ['--require', driver, f]); if (n.out !== a.out || (n.code !== 0) !== (a.code !== 0)) { if (nodebad++ < 4) { const x = n.out.split('\n'), y = a.out.split('\n'); const at = x.findIndex((l, k) => l !== y[k]); console.log('NOT AS NODE', f, n.code, a.code, '\n node ', (x[at] ?? '').slice(0, 200), '\n ep9  ', (y[at] ?? '').slice(0, 200)); } } } } }
Promise.all(Array.from({ length: Math.min(os.cpus().length, +(process.env.JOBS ?? 99)) }, worker)).then(() => { console.log(`${files.length} programs, ${lines} lines, ${live} run to the end, ${bad} different, ${nodebad} not as node; of ${asked} asked ${lazy} are lazy, ${alone} functions alone`); process.exitCode = bad ? 1 : 0; });
KIT_END_OF_FILE

P=$PWD; X=; [ "${RUNNER_OS:-}" = Windows ] && { P=$(cygpath -m "$PWD"); X=.exe; }
N=$(node -p process.execPath); [ -n "$X" ] && { cp "$(cygpath -u "$N")" "$P/node.exe"; N=$P/node.exe; }; "$N" -v || exit 9
E=$P/target/release/ep9$X
export NODE_ENV=production
build() { cargo build --release --locked -p ep9_cli 2>&1 | tail -1; echo "rc build ${PIPESTATUS[0]}"; }
PART=cli
F="--config .github/ci-debug-fast.toml"
sum() { grep -E "^test .*FAILED|panicked at|test result|^error|^warning: unused|^warning" -A3 | cut -c1-400 | head -${1:-90}; }
[ "$PART" = lint ] && { cargo fmt --check > fmt.txt 2>&1; echo "rc fmt $?"; head -20 fmt.txt; cargo clippy --workspace --all-targets --locked -- -D warnings > clippy.txt 2>&1; echo "rc clippy $?"; grep -E "^(error|warning)" -A12 clippy.txt | head -150
for t in gc-lint extref-lint oxc-sites api-list; do cargo xtask $t > x.txt 2>&1; echo "rc $t $?"; tail -25 x.txt | cut -c1-300; done; RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked --document-private-items > doc.txt 2>&1; echo "rc doc $?"; grep -E "^error" -A8 doc.txt | head -60; }
[ "$PART" = front ] && { cargo test $F -p ep9_frontend -p ep9_bytecode --locked > t.txt 2>&1; echo "rc front $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
[ "$PART" = vm ] && { cargo test $F -p ep9_vm --features jit,fastdiff-hits --locked > t.txt 2>&1; echo "rc vm $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
[ "$PART" = rt ] && { cargo test $F -p ep9_rt --locked --no-fail-fast > t.txt 2>&1; echo "rc rt $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
[ "$PART" = cli ] && { cargo test $F -p ep9_cli --locked --no-fail-fast > t.txt 2>&1; echo "rc cli $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
[ "$PART" = rel ] && { cargo test --release --locked -p ep9_vm -p ep9_frontend -p ep9_bytecode --features ep9_vm/fastdiff-hits --no-fail-fast > t.txt 2>&1; echo "rc rel $?"; sum < t.txt; cargo test --release --locked -p ep9_rt -p ep9_cli --no-fail-fast > t.txt 2>&1; echo "rc rel2 $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
[ "$PART" = noopt ] && { cargo test -p ep9_frontend -p ep9_bytecode --locked --no-fail-fast > t.txt 2>&1; echo "rc noopt front $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
[ "$PART" = noopt2 ] && { cargo test -p ep9_vm --locked --no-fail-fast --lib > t.txt 2>&1; echo "rc noopt vm $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
[ "$PART" = noopt3 ] && { cargo test -p ep9_rt -p ep9_cli --locked --no-fail-fast > t.txt 2>&1; echo "rc noopt rt cli $?"; sum < t.txt; grep -E "lazy_files|stack_end|first_call_at" t.txt | head -12; }
true
