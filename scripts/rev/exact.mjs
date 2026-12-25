import { S } from './cdp.mjs';
const [bin, file, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, file); const p = await s.start(); const id = [...s.scripts.values()].find((q) => q.url === s.url).scriptId;
const l = (await s.send('Debugger.getPossibleBreakpoints', { start: { scriptId: id, lineNumber: 0, columnNumber: 0 } })).result.locations; let bad = 0; const o = [];
for (const x of l) { const r = await s.send('Debugger.setBreakpoint', { location: { scriptId: id, lineNumber: x.lineNumber, columnNumber: x.columnNumber } }); const a = r.result?.actualLocation; if (r.result) await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); if (!a || a.lineNumber !== x.lineNumber || a.columnNumber !== x.columnNumber) { bad++; o.push(`${x.lineNumber + 1}:${x.columnNumber} -> ${a ? a.lineNumber + 1 + ':' + a.columnNumber : r.error?.message}`); } }
console.log(file, 'places', l.length, 'wrong', bad, o.join('  ')); s.kill(); process.exit(0);
