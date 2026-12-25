// run1.mjs <bin> <file> <mode> [args]: connects, sets the mode, lets it run, prints stderr lines with ms and counts of events
import { S } from './cdp.mjs';
const [bin, file, mode, ...more] = process.argv.slice(2); const s = await S.launch(bin, (process.env.ARGS ?? '').split(' ').filter(Boolean), file, true, more);
await s.send('Runtime.enable'); await s.send('Debugger.enable'); if (mode !== 'none') await s.send('Debugger.setPauseOnExceptions', { state: mode }); await s.send('Runtime.runIfWaitingForDebugger'); await s.next('Debugger.paused'); await s.go();
const r = await Promise.race([s.done, new Promise((ok) => setTimeout(() => ok('TIME'), +(process.env.T ?? 60000)))]);
const n = {}; for (const e of s.events) n[e.method] = (n[e.method] ?? 0) + 1; console.log(mode, s.err.split('\n').filter((l) => /ms|rror/.test(l)).join(' | '), JSON.stringify(r), JSON.stringify(n)); s.kill(); process.exit(0);
