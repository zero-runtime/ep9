// At each hit (all common places): the value of every name of the file by evaluation, and a write to some of them. Values, errors and the output of the program must be those of node.
import { S, val } from './cdp.mjs'; import { readFileSync } from 'node:fs';
const [bin, ref, file, W, ...args] = process.argv.slice(2); const MAX = +(process.env.MAX ?? 400);
const kw = new Set('break case catch class const continue debugger default delete do else export extends finally for function if import in instanceof let new return static super switch this throw try typeof var void while with yield async await of get set null true false eval arguments console log undefined'.split(' '));
const names = [...new Set(readFileSync(file, 'utf8').replace(/'[^'\n]*'/g, '').replace(/\.\s*[A-Za-z_$][\w$]*/g, '').match(/[A-Za-z_$][\w$]*/g))].filter((n) => !kw.has(n));
const expr = `[${names.map((n) => `(() => { try { const v = ${n}; return typeof v === 'object' && v !== null ? 'o' : typeof v === 'function' ? 'f' : typeof v + ':' + String(v); } catch (e) { return e.name; } })()`).join(',')}].join('|')`;
const places = async (b, a) => { const s = await S.launch(b, a, file); await s.start(); const id = [...s.scripts.values()].find((q) => q.url === s.url).scriptId; const l = (await s.send('Debugger.getPossibleBreakpoints', { start: { scriptId: id, lineNumber: 0, columnNumber: 0 } })).result.locations; s.kill(); return l.map((x) => x.lineNumber + ':' + x.columnNumber); };
const pe = await places(bin, args), pn = new Set(await places(ref, [])); const both = pe.filter((x) => pn.has(x) && !(process.env.SKIP ?? '').split(',').includes(x));
const hash = (t) => { let h = 7; for (const c of t) h = (h * 31 + c.charCodeAt(0)) >>> 0; h ^= h >>> 13; return Math.imul(h, 2654435761) >>> 0; };
async function run(b, a) {
  const s = await S.launch(b, a, file); await s.start(); const id = [...s.scripts.values()].find((q) => q.url === s.url).scriptId;
  for (const x of both) { const [l, c] = x.split(':'); await s.send('Debugger.setBreakpoint', { location: { scriptId: id, lineNumber: +l, columnNumber: +c } }); }
  const hits = [], k = {}; await s.go();
  while (hits.length < MAX) {
    let p; try { p = await s.next('Debugger.paused', 2500); } catch { break; } const f = p.callFrames[0], at = f.location.lineNumber + ':' + f.location.columnNumber; k[at] = (k[at] ?? 0) + 1; const h = hash(at + '/' + k[at] + W);
    const fr = p.callFrames.length > 1 && !p.callFrames[1].url.startsWith('node:') && h % 5 === 0 && p.callFrames[1].url === s.url ? 1 : 0;
    const v = val(await s.ev(p, expr, fr)); let w = '';
    if (+W && h % 3 === 0) { const n = names[(h >>> 8) % names.length]; const e = [`typeof ${n} === 'number' ? ${n} = ${n} + 1000 : 'no'`, `typeof ${n} === 'number' ? ${n} += 0.5 : 'no'`, `typeof ${n} === 'string' ? ${n} = ${n} + 'W' : 'no'`, `typeof ${n} === 'number' ? (() => { ${n}++; return ${n}; })() : 'no'`][(h >>> 16) % 4]; w = n + ' ' + val(await s.ev(p, e, fr)).split('\n')[0]; }
    hits.push({ at, fr, fn: f.functionName, v, w }); await s.go();
  }
  await Promise.race([s.done, new Promise((ok) => setTimeout(ok, 700))]); s.kill(); return { hits, out: s.out };
}
const [a, n] = await Promise.all([run(bin, args), run(ref, [])]); let bad = 0; const m = new Map(); const key = (l) => { const c = {}; return l.map((h) => { c[h.at] = (c[h.at] ?? 0) + 1; return [h.at + '/' + c[h.at], h]; }); }; const N = new Map(key(n.hits)); const seen = new Set();
for (const [q, h] of key(a.hits)) { const g = N.get(q); if (!g) continue; const x = h.v.split('|'), y = g.v.split('|'); const d = []; if (x.length !== y.length) d.push(h.v.slice(0, 80) + ' // ' + g.v.slice(0, 80)); else x.forEach((e, i) => { if (e !== y[i] && !(process.env.STRICT && (y[i] === 'ReferenceError' || y[i] === 'undefined:undefined'))) d.push(`${names[i]}: ep9 ${e} node ${y[i]}`); }); if (h.w !== g.w) d.push(`WRITE ep9 ${h.w} node ${g.w}`); if (d.length) { bad++; const t = h.at + d.join(); const [l, c] = q.split(':'); if (!seen.has(t) && seen.size < 14) { seen.add(t); console.log(`${+l + 1}:${c} frame ${h.fr} ${h.fn}: ${d.slice(0, 4).join(' ; ')}`.slice(0, 330)); } } }
console.log(file, W, args.join(' '), 'names', names.length, 'hits', a.hits.length, n.hits.length, 'different', bad, 'output same', a.out === n.out, a.out === n.out ? '' : a.out.slice(0, 160) + ' // ' + n.out.slice(0, 160)); process.exit(0);
