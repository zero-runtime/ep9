// steps or breakpoints on every common place: prints place and v
import { S, val } from './cdp.mjs';
const [bin, file, lines, ...ex] = process.argv.slice(2); const s = await S.launch(bin, (process.env.ARGS ?? '').split(' ').filter(Boolean), file); await s.start();
for (const l of lines.split(',')) { const [a, c] = l.split(':'); const r = await s.bp(+a, +(c ?? 0)); console.log(l, '->', JSON.stringify(r.result?.locations?.map((q) => q.lineNumber + 1 + ':' + q.columnNumber))); } await s.go(); const o = [];
for (let i = 0; i < 200; i++) { let p; try { p = await s.next('Debugger.paused', 900); } catch { break; } const vs = []; for (const e of ex) vs.push(val(await s.ev(p, e)).split('\n')[0]); o.push(s.at(p) + ' [' + vs.join(', ') + ']'); await s.go(process.env.HOW ?? 'resume'); }
console.log(o.join('\n')); s.kill(); process.exit(0);
