import { S } from './cdp.mjs';
const [bin, wait, ...args] = process.argv.slice(2); const t0 = Date.now(); const s = await S.launch(bin, args, 'p/late1.js', false); s.stay = true; const T = () => Date.now() - t0;
const l = ['conn@' + T()]; await new Promise((ok) => setTimeout(ok, +wait)); await s.send('Debugger.enable'); l.push('enabled@' + T()); const p = await s.next('Debugger.paused', 4000).catch(() => null); l.push((p ? 'PAUSED@' : 'NO PAUSE@') + T());
const e = await Promise.race([s.send('Runtime.evaluate', { expression: 'n' }), new Promise((ok) => setTimeout(() => ok('no answer'), 1000))]); l.push('n=' + JSON.stringify(e.result?.result?.value ?? e)); console.log(bin.split('/').pop(), args.join(' '), l.join(' '), JSON.stringify(s.out)); s.kill(); process.exit(0);
