// how long until a request is served while the program is in the loop
import { S, val } from './cdp.mjs';
const [bin, how, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/starve2.js', false, [how]); s.stay = true; await new Promise((ok) => setTimeout(ok, 1500));
const t = Date.now(); const r = await Promise.race([s.send('Runtime.evaluate', { expression: 'n = 0; 6 * 7' }), new Promise((ok) => setTimeout(() => ok(null), 14000))]); const t1 = Date.now() - t; let t2 = '-'; if (r) { const a = Date.now(); await s.send('Debugger.enable'); await s.send('Debugger.pause'); const p = await s.next('Debugger.paused', 12000).catch(() => null); t2 = p ? Date.now() - a : 'never'; }
console.log(how, args.join(' '), 'first answer', r ? t1 + ' ms' : 'none in 14 s', '| pause after', t2); s.kill(); process.exit(0);
