// how many ticks of a timer run while a client is there and sends little
import { S } from './cdp.mjs';
const [bin, ms, what, every, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/ticks.js', false, [ms]); s.stay = true; const sl = (t) => new Promise((ok) => setTimeout(ok, t));
await sl(500); if (what !== 'none') await s.send(what); const v = async (e) => (await s.send('Runtime.evaluate', { expression: e, returnByValue: true })).result.result.value;
const a = await v('n'); const t = Date.now(); if (+every) { while (Date.now() - t < 3000) { await sl(+every); await v('1'); } } else await sl(3000); const b = await v('n'); const w = Date.now() - t; const l = JSON.parse(await v('JSON.stringify(log)')); let gap = 0; for (let i = 1; i < l.length; i++) gap = Math.max(gap, l[i] - l[i - 1]);
console.log(bin.split('/').pop().padEnd(5), args.join(' '), 'interval', ms, 'method', what, 'a request each', every, 'ms:', b - a, 'ticks in', w, 'ms, expected about', Math.round(w / +ms), 'longest gap', gap); s.kill(); process.exit(0);
