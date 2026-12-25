import { S } from './cdp.mjs';
const [bin, order, gap, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'st/c3.js'); const om = s.ws.onmessage; s.ws.onmessage = (m) => { const d = JSON.parse(m.data); console.log('  <', d.id ? `${d.id} ${JSON.stringify(d.result ?? d.error)}`.slice(0, 90) : d.method); om(m); };
for (const m of order.split(',')) { s.send({ re: 'Runtime.enable', de: 'Debugger.enable', dd: 'Debugger.disable', run: 'Runtime.runIfWaitingForDebugger', rd: 'Runtime.disable', p: 'Debugger.pause' }[m]); if (+gap) await new Promise((ok) => setTimeout(ok, +gap)); }
await new Promise((ok) => setTimeout(ok, 700)); console.log(JSON.stringify(s.exited), s.err.split('\n').slice(2, 5).join(' | ')); s.kill(); process.exit(0);
