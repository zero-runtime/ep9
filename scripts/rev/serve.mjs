import { S, val } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/serve.js', false); const log = (...a) => console.log(...a);
try {
  while (!/port \d+/.test(s.out)) await new Promise((ok) => setTimeout(ok, 50)); const port = /port (\d+)/.exec(s.out)[1]; const get = () => fetch(`http://127.0.0.1:${port}/`).then((r) => r.text());
  await s.send('Runtime.enable'); await s.send('Debugger.enable'); let t = performance.now(); log('idle eval', val(await s.send('Runtime.evaluate', { expression: '1+1' })), Math.round(performance.now() - t) < 200);
  const r = await s.bp(5); log(JSON.stringify(r.result.locations.map((l) => [l.lineNumber + 1, l.columnNumber]))); const g = get(); let p = await s.next('Debugger.paused'); log(s.at(p), val(await s.ev(p, 'hits')), val(await s.ev(p, 'req.url.length > 5'))); await s.go('stepOver'); p = await s.next('Debugger.paused'); log(s.at(p), val(await s.ev(p, 'body'))); log(JSON.stringify(await s.send('Debugger.setVariableValue', { scopeNumber: 0, variableName: 'body', newValue: { value: 'changed' }, callFrameId: p.callFrames[0].callFrameId }))); await s.go(); log(await g);
  await s.send('Debugger.setBreakpointsActive', { active: false }); log(await get()); await s.send('Debugger.setBreakpointsActive', { active: true }); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId });
  log('gets', (await Promise.all(Array.from({ length: 50 }, get))).length);
  await s.send('Debugger.pause'); const h = get(); p = await s.next('Debugger.paused', 3000); log('pause', p.callFrames.length > 0); await s.go(); log(await h);
  s.ws.close(); await new Promise((ok) => setTimeout(ok, 200)); log(await get()); await s.connect(); await s.send('Debugger.enable'); const q = await s.bp(4); const i = get(); p = await s.next('Debugger.paused'); log(s.at(p)); s.ws.close(); log(await i);
  s.p.kill('SIGTERM'); log(await s.done);
} catch (e) { log('FAIL', e.message, s.err.slice(-500)); } s.kill(); process.exit(0);
