import { S } from './cdp.mjs';
const [bin, file, line, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, file); const log = [];
try { let p = await s.start(); const r = await s.bp(+line); log.push('set ' + line + ' -> ' + JSON.stringify(r.result?.locations.map((l) => [l.lineNumber + 1, l.columnNumber]))); for (;;) { await s.go(); p = await s.next('Debugger.paused', 2000); log.push(s.at(p)); } } catch (e) { log.push('END ' + e.message); }
console.log(log.join(' | ')); s.kill(); process.exit(0);
