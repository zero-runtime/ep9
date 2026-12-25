import { S } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'st/c3.js');
s.send('Runtime.enable'); s.send('Debugger.enable'); s.send('Runtime.runIfWaitingForDebugger'); s.send('Debugger.disable'); s.send('Debugger.enable');
let p; try { p = await s.next('Debugger.paused', 1500); console.log('paused', s.at(p)); } catch (e) { console.log('no pause', e.message); }
await new Promise((ok) => setTimeout(ok, 300)); console.log(JSON.stringify(s.exited), s.err.split('\n').slice(2, 4).join(' | ')); s.kill(); process.exit(0);
