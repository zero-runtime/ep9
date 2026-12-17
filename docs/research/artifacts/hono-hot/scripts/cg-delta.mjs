// Scratch (m3m17/hono-hot, never merged). cg-delta.mjs <tag> <calls> <N file> <2N file>
// Parses 2 callgrind.out files (runs of N and 2N calls), subtracts, divides by <calls>.
// Prints the top self functions and the whole delta as xz + base64 JSON:
//   { tag, calls, total, fns: [name], self: [Ir per call], lines: [[fn, file, line, Ir]], edges: [[caller, callee, calls, incl]], files: [name] }
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';
const [tag, callsArg, fa, fb] = process.argv.slice(2);
const calls = Number(callsArg);
function parse(file) {
  const names = { fl: new Map(), fn: new Map(), ob: new Map() };
  const name = (kind, s) => {
    const m = /^\((\d+)\)(?:\s(.*))?$/.exec(s);
    if (!m) return s;
    if (m[2] !== undefined) names[kind].set(m[1], m[2]);
    return names[kind].get(m[1]) ?? `?${m[1]}`;
  };
  const self = new Map(), lines = new Map(), edges = new Map();
  let total = 0, fn = '', fl = '', cfn = '', ncalls = 0, pendingCall = false, pos = 0;
  const add = (m, k, v) => m.set(k, (m.get(k) || 0) + v);
  for (const l of fs.readFileSync(file, 'latin1').split('\n')) {
    if (l === '') continue;
    const c = l.charCodeAt(0);
    if ((c >= 48 && c <= 57) || c === 43 || c === 45 || c === 42) {
      const sp = l.indexOf(' ');
      const p = sp < 0 ? l : l.slice(0, sp);
      const v = sp < 0 ? 0 : Number(l.slice(sp + 1));
      pos = p === '*' ? pos : c === 43 ? pos + Number(p.slice(1)) : c === 45 ? pos - Number(p.slice(1)) : Number(p);
      if (pendingCall) {
        pendingCall = false;
        const k = `${fn}\u0001${cfn}`;
        const e = edges.get(k) || [0, 0];
        e[0] += ncalls; e[1] += v; edges.set(k, e);
      } else {
        total += v; add(self, fn, v); add(lines, `${fn}\u0001${fl}\u0001${pos}`, v);
      }
      continue;
    }
    const eq = l.indexOf('=');
    if (eq < 0) continue;
    const k = l.slice(0, eq), r = l.slice(eq + 1);
    if (k === 'fn') fn = name('fn', r);
    else if (k === 'fl' || k === 'fi' || k === 'fe') fl = name('fl', r);
    else if (k === 'cfn') cfn = name('fn', r);
    else if (k === 'cfi' || k === 'cfl') name('fl', r);
    else if (k === 'ob' || k === 'cob') name('ob', r);
    else if (k === 'calls') { ncalls = Number(r.split(' ')[0]); pendingCall = true; }
  }
  return { total, self, lines, edges };
}
const A = parse(fa), B = parse(fb);
const fnI = new Map(), fns = [], fileI = new Map(), files = [];
const fid = (n) => { if (!fnI.has(n)) { fnI.set(n, fns.length); fns.push(n); } return fnI.get(n); };
const lid = (n) => { if (!fileI.has(n)) { fileI.set(n, files.length); files.push(n); } return fileI.get(n); };
const r2 = (x) => Math.round(x * 100) / 100;
const total = (B.total - A.total) / calls;
const selfD = [...new Set([...A.self.keys(), ...B.self.keys()])].map((k) => [k, ((B.self.get(k) || 0) - (A.self.get(k) || 0)) / calls]).sort((x, y) => y[1] - x[1]);
const self = selfD.filter(([, v]) => Math.abs(v) >= 0.5).map(([k, v]) => [fid(k), r2(v)]);
const lines = [...B.lines].map(([k, v]) => [k, (v - (A.lines.get(k) || 0)) / calls]).filter(([, v]) => v >= 3)
  .sort((x, y) => y[1] - x[1]).map(([k, v]) => { const [f, fl, n] = k.split('\u0001'); return [fid(f), lid(fl), Number(n), r2(v)]; });
const edges = [...B.edges].map(([k, v]) => { const a = A.edges.get(k) || [0, 0]; return [k, (v[0] - a[0]) / calls, (v[1] - a[1]) / calls]; })
  .filter(([, n, v]) => n >= 0.004 || v >= 3).sort((x, y) => y[2] - x[2])
  .map(([k, n, v]) => { const [a, b] = k.split('\u0001'); return [fid(a), fid(b), Math.round(n * 1000) / 1000, r2(v)]; });
console.log(`CG ${tag}: calls ${calls}; Ir total N ${A.total}, 2N ${B.total}; per call ${total.toFixed(0)}; start-up ${(2 * A.total - B.total).toFixed(0)}`);
for (const [k, v] of selfD.slice(0, 45)) console.log(`CG ${tag}  ${v.toFixed(1).padStart(10)} ${(100 * v / total).toFixed(2).padStart(6)}%  ${k.slice(0, 150)}`);
const json = JSON.stringify({ tag, calls, total, startup: 2 * A.total - B.total, fns, files, self, lines, edges });
const b64 = execFileSync('xz', ['-9e', '-c'], { input: json, maxBuffer: 1 << 28 }).toString('base64');
console.log(`XZB64-BEGIN ${tag}.json`);
for (let i = 0; i < b64.length; i += 160) console.log(b64.slice(i, i + 160));
console.log(`XZB64-END ${tag}.json`);
