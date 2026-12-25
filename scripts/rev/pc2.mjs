import { S } from './cdp.mjs';
const [bin, mode, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/pausecall2.js');
try {
  let p = await s.start(); await s.go(); p = await s.next('Debugger.paused'); console.log(s.at(p));
  for (let i = 0; i < 40; i++) {
    await s.go();
    await new Promise((ok) => setTimeout(ok, 5 + i));
    if (mode === 'bp') { const r = await s.bp(6, 4); p = await s.next('Debugger.paused', 5000); process.stdout.write(s.at(p) + '; '); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); }
    else { await s.send('Debugger.pause'); p = await s.next('Debugger.paused', 5000); process.stdout.write(s.at(p) + '; '); }
  }
  console.log('\nOK 40');
} catch (e) { console.log('\nFAIL', e.message, s.exited, s.err.slice(-900)); }
s.kill(); process.exit(0);
