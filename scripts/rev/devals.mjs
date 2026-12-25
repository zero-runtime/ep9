import { S, val } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/devals.js'); await s.start();
const X = ['yy', 'zz', 'vv', 'loc', 'q', 'typeof g', 'x', 'inner', 'typeof this', 'Object.keys(this).join()', 'yy = 100', 'yy', 'loc + 1', 'this === globalThis'];
try { for (;;) { await s.go(); const p = await s.next('Debugger.paused', 2500); const o = []; for (const x of X) { const v = val(await s.ev(p, x)).split('\n')[0]; o.push(x + '=' + v.replace(/THROW ReferenceError: .*/, 'THROW')); } console.log(s.at(p), p.callFrames[0].scopeChain.map((q) => q.type).join(), '|', (await s.scope(p)).slice(0, 200)); console.log('   ', o.join(' ; ')); } } catch (e) { console.log('END', e.message); } console.log(s.out.trim()); s.kill(); process.exit(0);
