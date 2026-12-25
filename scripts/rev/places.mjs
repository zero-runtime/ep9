import { S } from './cdp.mjs'; import { readFileSync } from 'node:fs';
const [bin, file, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, file); await s.start(); const id = [...s.scripts.values()].find((q) => q.url === s.url).scriptId;
const l = (await s.send('Debugger.getPossibleBreakpoints', { start: { scriptId: id, lineNumber: 0, columnNumber: 0 } })).result.locations;
console.log(file, l.map((x) => `${x.lineNumber + 1}:${x.columnNumber}${x.type ? x.type[0] : ''}`).join(' '));
const lines = readFileSync(file, 'utf8').split(/\r\n|\n|\r|\u2028|\u2029/); const r = [];
for (let i = 1; i <= lines.length; i++) for (const c of [0, Math.floor(lines[i - 1].length / 2)]) { const q = await s.bp(i, c); r.push(`${i}:${c}>` + (q.error ? 'E' : (q.result.locations.map((x) => x.lineNumber + 1 + ':' + x.columnNumber).join() || 'none'))); if (q.result) await s.send('Debugger.removeBreakpoint', { breakpointId: q.result.breakpointId }); }
console.log(r.join(' ')); s.kill(); process.exit(0);
