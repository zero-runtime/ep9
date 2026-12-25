import { S, val } from './cdp.mjs';
const [bin, file, exprs, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, file);
try { let p = await s.start(); for (;;) { await s.go(); p = await s.next('Debugger.paused', 3000); const e = []; for (const x of exprs.split(';;').filter(Boolean)) e.push(x + ' => ' + val(await s.ev(p, x)).split('\n')[0]); console.log(s.at(p), '|', (await s.scope(p)).replace(/ (closure|script)\{.*/s, ''), '|', e.join(' ; ')); } } catch (e) { console.log('END', e.message); }
s.kill(); process.exit(0);
