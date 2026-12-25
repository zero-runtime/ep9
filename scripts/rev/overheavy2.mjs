import { S, val } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/overheavy.js', false); await new Promise((ok) => setTimeout(ok, 700)); await s.send('Debugger.enable');
try { for (const l of [10, 5, 5]) { const r = await s.bp(l); let p = await s.next('Debugger.paused', 9000); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); console.log(s.at(p), p.callFrames.map((f) => f.functionName).join('<'), 'r =', val(await s.ev(p, 'typeof r'))); const t = performance.now(); await s.go('stepOver'); p = await s.next('Debugger.paused', 60000); const d = performance.now() - t; console.log(' ->', s.at(p), Math.round(d), 'ms r =', val(await s.ev(p, 'r'))); await s.go(); } } catch (e) { console.log('END', e.message); }
s.kill(); process.exit(0);
