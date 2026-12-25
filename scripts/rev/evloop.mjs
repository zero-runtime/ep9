import { S } from './cdp.mjs';
const [bin, how, after = '1500'] = process.argv.slice(2); const s = await S.launch(bin, [], 'p/starve2.js', false, [how]); s.stay = true; await new Promise((ok) => setTimeout(ok, +after));
let t = Date.now(); const at = () => { const r = Date.now() - t; t = Date.now(); return r; };
await s.send('Runtime.evaluate', { expression: '1' }); const a = at(); await s.send('Debugger.enable'); const b = at(), n = s.scripts.size; await s.send('Runtime.evaluate', { expression: '1' }); const c = at(); const n2 = s.scripts.size; await s.send('Debugger.pause'); const d = at();
const p = await s.next('Debugger.paused', 20000).catch(() => null); console.log(how, 'eval', a, 'enable', b, 'scripts', n, 'eval', c, 'scripts', n2, 'pause', d, 'paused', p ? at() : 'never', 'scripts', s.scripts.size); s.kill(); process.exit(0);
