import { S } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2); const s = await S.launch(bin, args, 'p/condcache.js'); await s.start(); const ids = {};
const b = [[4, 'g1 === 5'], [9, 'g1 === 7'], [13, 'z === 100 && i > 350'], [13, 'z === 1000 && i > 350'], [15, 'this.#p === 50 && i > 380'], [16, 'this.#p === 3 && i > 380'], [18, 'lateG % 50 === 0'], [18, 'typeof lateG === "number" && lateG > 395'], [19, 'i === 10 && j === 1'], [5, 'nope()'], [5, '(() => { globalThis.cc = (globalThis.cc ?? 0) + 1; return cc % 100 === 0; })()'], [4, 'eval("var hh = i; hh === 399")']];
for (const [l, c] of b) { const r = await s.bp(l, 0, c); if (r.result) ids[r.result.breakpointId] = l + ' ' + c; else console.log(JSON.stringify(r.error), l, c); } const n = {}; let at = {}; await s.go();
for (;;) { let p; try { p = await s.next('Debugger.paused', 2500); } catch { break; } for (const h of p.hitBreakpoints) { n[ids[h]] = (n[ids[h]] ?? 0) + 1; } at[s.at(p)] = (at[s.at(p)] ?? 0) + 1; await s.go(); }
console.log(JSON.stringify(n, null, 0), JSON.stringify(at), s.out.trim()); s.kill(); process.exit(0);
