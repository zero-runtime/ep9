import { S, val } from './cdp.mjs';
const [bin, file, ...args] = process.argv.slice(2); const out = [];
const s = await S.launch(bin, args, file); let lib = file.endsWith('.mjs') ? 'dep.mjs' : 'lib.js';
const X = ['state', 'count', 'hidden', 'typeof require', 'typeof module', 'lib', 'got', 'ns.count', 'inc', 'count = 5', 'hidden = 1', 'hidden', 'typeof exports', '__filename.length > 5', 'zz', 'yy', 'this === globalThis', 'typeof this', 'p'];
try { let p = await s.start(); const early = await s.send('Debugger.setBreakpointByUrl', { url: s.url.replace(/[^/]*$/, lib), lineNumber: 2, columnNumber: 0 }); out.push('early ' + JSON.stringify(early.result?.locations?.map((l) => [l.lineNumber + 1, l.columnNumber])));
  for (;;) { await s.go(); p = await s.next('Debugger.paused', 2500); const f = p.callFrames[0]; const u = s.scripts.get(f.location.scriptId).url.split('/').at(-1); out.push(`${u || '(no url)'} ${s.at(p)} ` + p.callFrames[0].scopeChain.map((x) => x.type).join()); for (const x of X) { const v = val(await s.ev(p, x)).split('\n')[0]; if (!/is not defined/.test(v)) out.push('   ' + x + ' => ' + v); } } } catch (e) { out.push('END ' + e.message); }
console.log(out.join('\n')); console.log(s.out.trim(), s.err.split('\n').slice(2, 5).join('|')); s.kill(); process.exit(0);
