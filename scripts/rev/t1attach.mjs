import { S, val } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/t1attach.js', false);
try {
  await new Promise((ok) => setTimeout(ok, 1500)); await s.send('Runtime.enable'); await s.send('Debugger.enable');
  for (const [line, col] of [[9, 0], [4, 41], [10, 2], [11, 2], [6, 29], [6, 53], [2, 16], [18, 38]]) {
    const r = await s.bp(line, col); let p; try { p = await s.next('Debugger.paused', 3000); } catch (e) { console.log('line', line, 'NO PAUSE', JSON.stringify(r.result?.locations?.map((l) => [l.lineNumber + 1, l.columnNumber])), e.message); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); continue; }
    console.log('line', line, s.at(p), p.callFrames.map((f) => f.functionName || '-').join('<'), (await s.scope(p)).replace(/ closure.*/s, "")); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); await s.go();
  }
  for (let i = 0; i < 5; i++) { await s.send('Debugger.pause'); const p = await s.next('Debugger.paused', 3000); console.log('pause', s.at(p)); await s.go('stepOver'); const q = await s.next('Debugger.paused', 3000); await s.go('stepOut'); const o = await s.next('Debugger.paused', 3000); console.log('  over', s.at(q), 'out', s.at(o)); await s.go(); }
  s.ws.close(); await new Promise((ok) => setTimeout(ok, 700)); await s.connect(); await s.send('Debugger.enable'); const r = await s.bp(9); const p = await s.next('Debugger.paused', 3000); console.log('again', s.at(p)); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); await s.go(); s.ws.close();
} catch (e) { console.log('FAIL', e.message, s.exited, s.err.slice(-600)); }
await Promise.race([s.done, new Promise((ok) => setTimeout(ok, 9000))]); console.log(s.out.trim(), s.exited); s.kill(); process.exit(0);
