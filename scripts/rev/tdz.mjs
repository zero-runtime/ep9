import { S, val } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/tdz.js'); await s.start();
try { for (;;) { await s.go(); const p = await s.next('Debugger.paused', 2500); const o = []; for (const x of ['b', 'typeof b', 'b = 3', 'typeof b', 'c', 'typeof c', 'c = 5', '(() => typeof c)()', 'typeof named', 'named = 4', 'typeof named']) o.push(x + '=' + val(await s.ev(p, x)).split('\n')[0]); console.log(s.at(p), o.join(' ; ')); } } catch (e) { console.log(e.message); } s.kill(); process.exit(0);
