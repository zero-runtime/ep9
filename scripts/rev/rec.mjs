import { S } from './cdp.mjs';
const [bin, D, cond, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/rec.js', true, [D]); await s.start(); if (cond) await s.bp(4, 2, cond); const t = performance.now(); await s.go();
const r = await Promise.race([s.done, new Promise((ok) => setTimeout(() => ok('still running after 60 s'), 60000))]); console.log('D', D, cond || 'no breakpoint', Math.round(performance.now() - t), 'ms', JSON.stringify(r), s.out.trim(), (/depth \d+/.exec(s.err) ?? [''])[0]); s.kill(); process.exit(0);
