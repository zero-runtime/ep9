import { S } from './cdp.mjs';
const [bin, file] = process.argv.slice(2); const s = await S.launch(bin, [], file); let p = await s.start(); const o = [s.at(p)];
try { for (let i = 0; i < 6; i++) { await s.go('stepOver'); p = await s.next('Debugger.paused', 2000); o.push(s.at(p)); } } catch (e) { o.push(e.message); }
console.log(o.join(' | ')); s.kill(); process.exit(0);
