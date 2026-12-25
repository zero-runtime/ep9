// Breakpoints at every place that both engines have; at each hit: the place, and the values of the scopes. The two lists must be the same.
import { S } from './cdp.mjs';
const [bin, ref, file, ...args] = process.argv.slice(2); const MAX = +(process.env.MAX ?? 700);
const places = async (b, a) => { const s = await S.launch(b, a, file); await s.start(); const id = [...s.scripts.values()].find((q) => q.url === s.url).scriptId; const l = (await s.send('Debugger.getPossibleBreakpoints', { start: { scriptId: id, lineNumber: 0, columnNumber: 0 } })).result.locations; s.kill(); return l.map((x) => x.lineNumber + ':' + x.columnNumber); };
const pe = await places(bin, args), pn = new Set(await places(ref, [])); const both = pe.filter((x) => pn.has(x));
async function run(b, a) {
  const s = await S.launch(b, a, file); await s.start(); const id = [...s.scripts.values()].find((q) => q.url === s.url).scriptId;
  for (const x of both) { const [l, c] = x.split(':'); await s.send('Debugger.setBreakpoint', { location: { scriptId: id, lineNumber: +l, columnNumber: +c } }); }
  const hits = []; await s.go();
  while (hits.length < MAX) {
    let p; try { p = await s.next('Debugger.paused', 3000); } catch { break; }
    const f = p.callFrames[0]; const at = f.location.lineNumber + ':' + f.location.columnNumber; const sc = [];
    for (const c of f.scopeChain) { if (['global', 'script'].includes(c.type) && c.type === 'global') continue; const r = await s.send('Runtime.getProperties', { objectId: c.object.objectId, ownProperties: true }); const v = (r.result?.result ?? []).map((q) => q.name + '=' + (q.value ? (q.value.type === 'object' || q.value.type === 'function' ? (q.value.className ?? q.value.subtype) + (q.value.subtype === 'array' ? q.value.description : '') : q.value.type + ':' + (q.value.description ?? JSON.stringify(q.value.value))) : '-')).sort(); sc.push([c.type, v]); }
    const th = f.this; hits.push({ at, fn: f.functionName, depth: p.callFrames.length, stack: p.callFrames.map((q) => q.functionName + '@' + q.location.lineNumber).join('<'), this: th.type + ':' + (th.className ?? th.description ?? th.value ?? ''), sc }); await s.go();
  }
  s.kill(); return hits;
}
const [a, n] = await Promise.all([run(bin, args), run(ref, [])]); let bad = 0;
// compare the lists by place: the k-th hit of a place
const by = (l) => { const m = new Map(); for (const h of l) { if (!m.has(h.at)) m.set(h.at, []); m.get(h.at).push(h); } return m; }; const A = by(a), N = by(n);
const flat = (h) => { const m = {}; for (const [t, v] of h.sc) for (const x of v) { const i = x.indexOf('='); const k = x.slice(0, i); if (!(k in m)) m[k] = x.slice(i + 1); } return m; };
for (const at of new Set([...A.keys(), ...N.keys()])) {
  const x = A.get(at) ?? [], y = N.get(at) ?? []; const [l, c] = at.split(':'); const w = `${+l + 1}:${c}`;
  if (x.length !== y.length) { bad++; console.log(`HITS ${w}: ep9 ${x.length} node ${y.length}`); }
  const seen = new Set();
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    const p = flat(x[i]), q = flat(y[i]); const d = []; for (const o of [p, q]) for (const k of Object.keys(o)) { if (['module', 'arguments', 'exports', 'require', '__filename', '__dirname'].includes(k)) delete o[k]; else if (o[k] === '-' || o[k] === 'undefined' || o[k] === 'undefined:undefined') o[k] = 'U'; else if (/^(Generator|gen|y\d+|AsyncGenerator|ag)$/.test(o[k])) o[k] = 'G'; } const cut = (t) => t.replace(/(<[^<]*@\d{3,}).*$/, '').replace(/<wrapModuleLoad.*/, ''); y[i].stack = cut(y[i].stack); x[i].stack = cut(x[i].stack);
    for (const k of new Set([...Object.keys(p), ...Object.keys(q)])) if (p[k] !== q[k] && !(process.env.STRICT && (!(k in p) || !(k in q) || p[k] === 'U' || q[k] === 'U'))) d.push(`${k}: ep9 ${p[k]} node ${q[k]}`);
    if (!process.env.STRICT && x[i].stack !== y[i].stack) d.push(`stack: ep9 ${x[i].stack} node ${y[i].stack}`); if (!process.env.STRICT && x[i].this !== y[i].this) d.push(`this: ep9 ${x[i].this} node ${y[i].this}`);
    if (d.length && !seen.has(d.join())) { seen.add(d.join()); bad++; if (seen.size <= 2) console.log(`VAL ${w} hit ${i} ${x[i].fn}: ${d.join(' | ')}`); }
  }
}
const order = a.map((h) => h.at).join(' ') === n.map((h) => h.at).join(' ');
if (process.env.DUMP) { const { writeFileSync } = await import('node:fs'); for (const [n2, l] of [['ep9', a], ['node', n]]) writeFileSync(process.env.DUMP + n2 + '.txt', l.map((h) => { const [x, c] = h.at.split(':'); return `${+x + 1}:${c} ${h.fn} v=${flat(h).v}`; }).join('\n') + '\n'); }
console.log(file, 'places ep9', pe.length, 'node', pn.size, 'both', both.length, 'hits', a.length, n.length, 'same order', order, 'differences', bad); process.exit(0);
