import { S } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/pausecall2.js'); let i = 0;
try {
  let p = await s.start(); await s.go(); p = await s.next('Debugger.paused'); console.log(s.at(p));
  const where = [[6, 4], [7, 4], [8, 4], [8, 9], [8, 14], [8, 19], [8, 24]];
  for (i = 0; i < 200; i++) {
    await s.go(); await new Promise((ok) => setTimeout(ok, 2 + (i % 17)));
    const [l, c] = where[i % 7]; const r = await s.bp(l, c); p = await s.next('Debugger.paused', 5000); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId });
  }
  console.log('OK', i);
} catch (e) { console.log('FAIL after', i, e.message, s.exited, s.err.split('\n').slice(2, 4).join(' | ')); }
s.kill(); process.exit(0);
