// Time per 2^20 iterations before, during and after a session in a running loop.
import { S } from './cdp.mjs';
const [bin, how, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/longloop.js', false); s.stay = true; const wait = (ms) => new Promise((ok) => setTimeout(ok, ms)); const lines = () => s.out.trim().split('\n').length; const until = async (n) => { while (lines() < n && !s.exited) await wait(2); };
await until(5); const mark = []; mark.push('connect@' + lines()); if (s.closed) await s.connect(); await s.send('Debugger.enable'); 
if (how === 'bp') { const r = await s.bp(7, 4); await s.next('Debugger.paused'); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); await s.go(); }
else if (how === 'pause') { await s.send('Debugger.pause'); await s.next('Debugger.paused'); await s.go(); }
await until(10); mark.push('close@' + lines()); s.ws.close(); await s.done; console.log(how, args.join(' '), mark.join(' '), s.out.trim().split('\n').map((l) => l.split(' ')[1]).join(' ')); process.exit(0);
