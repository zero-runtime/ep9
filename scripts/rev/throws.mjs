import { S } from './cdp.mjs';
const [bin, state, file, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, file);
const log = [];
try {
  let p = await s.start(); await s.send('Debugger.setPauseOnExceptions', { state }); await s.go();
  for (;;) { p = await s.next('Debugger.paused', 4000); const f = p.callFrames[0]; if (s.scripts.get(f.location.scriptId)?.url !== s.url) { await s.go(); continue; } log.push(s.at(p) + ' uncaught=' + p.data?.uncaught + ' ' + (p.data?.description ?? p.data?.value ?? '').split('\n')[0]); await s.go(); }
} catch (e) { log.push('END ' + e.message); }
console.log(log.join('\n')); console.log(s.out.trim()); s.kill(); process.exit(0);
