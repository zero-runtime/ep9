import { S } from './cdp.mjs';
const [bin, order, count] = process.argv.slice(2); const T = {};
for (let i = 0; i < +count; i++) { const s = await S.launch(bin, [], order.startsWith('L') ? 'p/pausecall.js' : 'st/c3.js', !order.startsWith('L')); s.send('Debugger.enable');
if (order.startsWith('L')) await new Promise((ok) => setTimeout(ok, 150)); else s.send('Runtime.runIfWaitingForDebugger');
for (const m of order.slice(1).split(',')) s.send({ de: 'Debugger.enable', dd: 'Debugger.disable', p: 'Debugger.pause' }[m]);
let r; try { const p = await s.next('Debugger.paused', 700); r = 'paused ' + p.reason; } catch (e) { r = e.message; }
await new Promise((ok) => setTimeout(ok, 100)); const m = /(internal error[^\n]*|a pause that[^\n]*)/.exec(s.err); r += m ? ' | ' + m[1].slice(0, 120) : ''; T[r] = (T[r] ?? 0) + 1; s.kill(); }
console.log(bin.split('/').slice(-2).join('/'), order, JSON.stringify(T)); process.exit(0);
