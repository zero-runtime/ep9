import { S } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/steps.js');
let p = await s.start();
for (const w of ['plain', 'in forEach']) {
  await s.go(); p = await s.next('Debugger.paused', 60000); const a = s.at(p);
  await s.go('stepOver'); p = await s.next('Debugger.paused', 60000); const t = performance.now(); await s.go('stepOver'); p = await s.next('Debugger.paused', 120000); console.log(w, a, '->', s.at(p), Math.round(performance.now() - t), 'ms');
}
s.kill(); process.exit(0);
