// attach after a big eval text ran: is it a script, does a breakpoint and a debugger statement in it work?
import { S, val } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/lazyev.js', false); s.stay = true; await new Promise((ok) => setTimeout(ok, 700)); await s.send('Debugger.enable'); await new Promise((ok) => setTimeout(ok, 200));
console.log('scripts', [...s.scripts.values()].filter((x) => !/^node:/.test(x.url)).map((x) => (x.url.split('/').pop() || '(eval)') + ' ' + x.length).join(', ')); let p = await s.next('Debugger.paused', 2500).catch(() => null); console.log('debugger statement in the eval code:', p ? s.at(p) : 'no pause'); s.kill(); process.exit(0);
