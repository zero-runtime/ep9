import { S } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/below.js'); let p = await s.start(); const o = [s.at(p)];
await s.go(); p = await s.next('Debugger.paused', 5000); o.push(s.at(p));
await s.bp(7, 2); await s.go(); try { for (;;) { p = await s.next('Debugger.paused', 2000); o.push(s.at(p)); if (o.length === 4) await s.bp(9, 2); await s.go(); } } catch (e) { o.push(e.message); }
console.log(o.join(' | ')); s.kill(); process.exit(0);
