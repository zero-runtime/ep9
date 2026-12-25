import { S } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/overheavy.js', false); await new Promise((ok) => setTimeout(ok, 700)); await s.send('Debugger.enable');
try { for (const l of [10, 5]) { const r = await s.bp(l); let p = await s.next('Debugger.paused', 9000); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); const t = performance.now(); await s.go('stepOver'); const a = s.at(p); p = await s.next('Debugger.paused', 60000); console.log(a, '->', s.at(p), Math.round(performance.now() - t), 'ms'); await s.go(); } } catch (e) { console.log('END', e.message); }
s.kill(); process.exit(0);
