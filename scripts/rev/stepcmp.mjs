import { S } from './cdp.mjs';
const [file, how, max, ...bins] = process.argv.slice(2); const res = [];
for (const b of bins) { const [bin, ...args] = b.split(' '); const s = await S.launch(bin, args, file); const log = [];
  try { let p = await s.start(); for (let i = 0; i < +max; i++) { const f = p.callFrames[0]; const own = s.scripts.get(f.location.scriptId)?.url === s.url; if (own) log.push(`${f.functionName || '-'} ${f.location.lineNumber + 1}:${f.location.columnNumber}`.replace(/^(Object\.<anonymous>|<[a-z_]+>)/, '-')); await s.go(own ? how : 'stepOut'); p = await s.next('Debugger.paused', 3000); } } catch (e) { log.push('END ' + e.message); }
  s.kill(); res.push(log); }
const [x, y] = res; // LCS diff
const n = x.length, m = y.length, L = Array.from({ length: n + 1 }, () => new Uint16Array(m + 1)); for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) L[i][j] = x[i] === y[j] ? L[i + 1][j + 1] + 1 : Math.max(L[i + 1][j], L[i][j + 1]);
let i = 0, j = 0; const o = []; while (i < n || j < m) { if (i < n && j < m && x[i] === y[j]) { i++; j++; } else if (j >= m || (i < n && L[i + 1][j] >= L[i][j + 1])) o.push('- node ' + x[i++] + '   (after ' + (x[i - 2] ?? '') + ')'); else o.push('+ ep9  ' + y[j++] + '   (after ' + (y[j - 2] ?? '') + ')'); }
console.log(file, how, 'node', n, 'ep9', m, 'same', L[0][0]); console.log(o.join('\n')); process.exit(0);
