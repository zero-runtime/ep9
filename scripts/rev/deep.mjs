import { S } from './cdp.mjs';
const [bin, how, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/deep.js'); await s.start();
try { for (;;) { await s.go(); let p = await s.next('Debugger.paused', 30000); const t = performance.now(); let n = 0; for (; n < 5; n++) { await s.go(how); p = await s.next('Debugger.paused', 30000); } console.log(s.at(p), 'frames', p.callFrames.length, how, ((performance.now() - t) / n).toFixed(1), 'ms per step'); } } catch (e) { console.log('END', e.message, s.out.trim()); }
s.kill(); process.exit(0);
