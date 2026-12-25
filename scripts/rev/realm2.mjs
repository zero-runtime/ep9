import { S, val } from './cdp.mjs';
const [bin, file] = process.argv.slice(2); const s = await S.launch(bin, [], file); await s.start(); await s.go();
for (let i = 0; i < 2; i++) { const p = await s.next('Debugger.paused', 1500); console.log(s.at(p), 'Runtime.evaluate who =>', val(await s.send('Runtime.evaluate', { expression: 'who' })), '| made =>', val(await s.send('Runtime.evaluate', { expression: 'globalThis.made' + i + ' = 1; typeof console' })));
 if (i === 0 && p.callFrames[1]) console.log('  write in frame 1:', val(await s.ev(p, 'who = "changed"', 1))); await s.go(); }
await s.done; console.log(s.out.trim()); process.exit(0);
