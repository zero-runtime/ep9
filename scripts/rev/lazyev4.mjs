import { S } from './cdp.mjs';
const [bin, size, kind, warm, brk, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/lazyev4.js', brk === 'brk', [size, kind, warm]); s.stay = true;
if (brk === 'brk') { await s.start(); await s.go(); } else { await new Promise((ok) => setTimeout(ok, 1100)); await s.send('Debugger.enable'); }
await new Promise((ok) => setTimeout(ok, 200)); const p = await s.next('Debugger.paused', 4000).catch(() => null);
console.log(bin.split('/').pop(), args.join(' '), kind, size, warm, brk, '| scripts of the program', [...s.scripts.values()].filter((x) => !/^node:/.test(x.url)).length, '|', p ? 'paused in ' + p.callFrames[0].functionName : 'NO PAUSE'); s.kill(); process.exit(0);
