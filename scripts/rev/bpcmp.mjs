import { S } from './cdp.mjs'; import { readFileSync } from 'node:fs';
const [file, ...bins] = process.argv.slice(2); const res = []; const lines = readFileSync(file, 'utf8').split(/\r\n|\n|\r|\u2028|\u2029/);
for (const b of bins) { const [bin, ...args] = b.split(' '); const s = await S.launch(bin, args, file); await s.start(); const r = [];
  for (let l = 1; l <= lines.length; l++) { const cols = [0, Math.floor(lines[l - 1].length / 2)]; for (const c of cols) { const q = await s.bp(l, c); r.push(`${l}:${c} -> ` + (q.error ? q.error.message : (q.result.locations.map((x) => x.lineNumber + 1 + ':' + x.columnNumber).join() || 'none'))); if (q.result) await s.send('Debugger.removeBreakpoint', { breakpointId: q.result.breakpointId }); } }
  s.kill(); res.push(r); }
const d = res[0].map((x, i) => x === res[1][i] ? null : `${x}  | ep9 ${res[1][i].split('-> ')[1]}  ## ${lines[+x.split(':')[0] - 1].slice(0, 70)}`).filter(Boolean); console.log(file, res[0].length, 'different', d.length); console.log(d.join('\n')); process.exit(0);
