import { S, val } from './cdp.mjs';
const [bin, how, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/pausecall.js');
const race = (p, ms) => Promise.race([p, new Promise((ok) => setTimeout(() => ok('nothing in ' + ms + ' ms'), ms))]);
let p = await s.start(); await s.go(); p = await s.next('Debugger.paused');
if (how === 'global') console.log(val(await race(s.send('Runtime.evaluate', { expression: 'process.exit(3)' }), 3000)));
else if (how === 'running') { await s.go(); await new Promise((ok) => setTimeout(ok, 100)); console.log('running', JSON.stringify(await race(s.send('Runtime.evaluate', { expression: 'process.exit(3)' }), 3000)).slice(0, 200)); }
else console.log(val(await race(s.ev(p, 'process.exit(3)'), 3000)));
console.log('exit?', JSON.stringify(await race(s.done, 2000)));
if (!s.exited) { console.log('1+1', val(await race(s.ev(p, '1+1'), 2000)), '| var', val(await race(s.ev(p, 'n'), 2000))); await race(s.go(), 1000); console.log('after resume', JSON.stringify(await race(s.done, 3000))); }
s.kill(); process.exit(0);
