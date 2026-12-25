const how = process.argv[2]; const end = Date.now() + 15000; let n = 0, s = 0; const stop = () => Date.now() > end; class Stop extends Error {}
const L = { length: 1e9 };
const chk = (x) => { n++; if ((n & 1023) === 0 && stop()) throw new Stop(); s += x | 0; return s; };
const small = (x) => { s = (s + 1) | 0; if (s % 1000000 === 0 && stop()) throw new Stop(); };
try {
  if (how === 'mt') { const step = () => { n++; if (!(n & 1023) && stop()) return; Promise.resolve().then(step); }; step(); }
  else if (how === 'async') { (async () => { while (!stop()) { await null; n++; } })(); }
  else if (how === 'from') Array.from(L, chk);
  else if (how === 'each') Array.prototype.forEach.call(L, small);
  else if (how === 'eacharr') { const a = new Array(3e6).fill(1); for (;;) { a.forEach(small); if (stop()) break; } }
  else if (how === 'sortcb') { const a = Array.from({ length: 300000 }, (_, i) => (i * 7919) % 300007); while (!stop()) { a.slice().sort((x, y) => x - y); } }
  else if (how === 'replace') { const t = 'ab'.repeat(200000); while (!stop()) t.replace(/a/g, (m) => { s++; return m; }); }
  else if (how === 'getter') { const o = { get g() { return s++; } }; while (true) { o.g; if (!(s & 0xfffff) && stop()) break; } }
  else if (how === 'imm') { const step = () => { n++; if (!stop()) setImmediate(step); }; step(); }
  else if (how === 'regex') { const t = 'a'.repeat(28) + 'b'; while (!stop()) /^(a+)+$/.test(t.slice(4)); }
  else if (how === 'map') { const m = new Map(Array.from({ length: 300000 }, (_, i) => [i, i])); while (!stop()) m.forEach((v) => { s += v; }); }
  else if (how === 'proxy') { const p = new Proxy({}, { get: () => 1 }); while (true) { s += p.x; if (!(s & 0xfffff) && stop()) break; } }
  else if (how === 'eval') { while (!stop()) s += eval('1+1'); }
  else if (how === 'spread') { const a = Array(100000).fill(1); while (!stop()) s += Math.max(...a, ...a); }
} catch (e) { if (!(e instanceof Stop)) throw e; }
console.log('n', n);
