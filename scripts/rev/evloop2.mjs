import { S } from './cdp.mjs';
const [bin, how, after = '1500'] = process.argv.slice(2); const s = await S.launch(bin, [], 'p/starve2.js', false, [how]); s.stay = true; await new Promise((ok) => setTimeout(ok, +after));
const t0 = Date.now(); s.ws.addEventListener('close', (e) => console.log('closed at', Date.now() - t0, e.code, e.reason)); s.send('Debugger.enable').then(() => console.log('enabled', Date.now() - t0, s.scripts.size)); s.send('Debugger.pause').then(() => console.log('pause', Date.now() - t0));
const i = setInterval(() => console.log(Date.now() - t0, 'scripts', s.scripts.size, 'exit', JSON.stringify(s.exited)), 500);
setTimeout(() => { s.kill(); process.exit(0); }, 6000); const p = await s.next('Debugger.paused', 20000).catch(() => null); console.log('paused', Date.now() - t0);
