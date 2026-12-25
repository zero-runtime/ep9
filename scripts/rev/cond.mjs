import { S } from './cdp.mjs'; import { execFileSync } from 'node:child_process';
const [bin, n, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/cond.js');
const rss = () => +execFileSync('ps', ['-o', 'rss=', '-p', String(s.p.pid)]).toString();
let p = await s.start(); console.log('rss at start', rss());
await s.bp(4, 4, `i === ${n}`); const t = performance.now(); await s.go(); p = await s.next('Debugger.paused', 120000);
console.log(s.at(p), Math.round(performance.now() - t), 'ms, rss KB', rss()); s.kill(); process.exit(0);
