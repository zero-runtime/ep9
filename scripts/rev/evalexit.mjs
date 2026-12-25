import { S, val } from './cdp.mjs';
const [bin, text, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/pausecall.js');
let p = await s.start(); await s.go(); p = await s.next('Debugger.paused');
const r = await Promise.race([s.ev(p, text), new Promise((ok) => setTimeout(() => ok({ error: { message: 'no answer in 4 s' } }), 4000))]);
console.log(val(r)); await Promise.race([s.done, new Promise((ok) => setTimeout(ok, 4000))]); console.log('exited:', JSON.stringify(s.exited), s.err.split('\n').slice(-3).join(' | ')); s.kill(); process.exit(0);
