// Cost to create one isolation unit inside one process, and retained heap per unit.
// usage: ctx.cjs <ctx|dont|realm|ctx-run|dont-run|realm-run> [N]
const vm = require('node:vm');
const { gc, mem, now, out, argv } = require('./lib.cjs');
const mode = argv[0]; const N = +(argv[1] || 200);
const make = {
  'ctx': () => vm.createContext({}),
  'dont': () => vm.createContext(vm.constants.DONT_CONTEXTIFY),
  'realm': () => new ShadowRealm(),
  'ctx-run': () => { const c = vm.createContext({}); vm.runInContext('globalThis.x = [1,2,3].map(v => v + 1)', c); return c; },
  'dont-run': () => { const c = vm.createContext(vm.constants.DONT_CONTEXTIFY); vm.runInContext('globalThis.x = [1,2,3].map(v => v + 1)', c); return c; },
  'realm-run': () => { const r = new ShadowRealm(); r.evaluate('globalThis.x = [1,2,3].map(v => v + 1); 0'); return r; },
}[mode];
if (!make) throw new Error('bad mode ' + mode);
for (let i = 0; i < 20; i++) make();          // warm up the create path
gc(); const m0 = mem();
const keep = [];
const t0 = now();
for (let i = 0; i < N; i++) keep.push(make());
const t1 = now();
gc(); const m1 = mem();
out({ bench: 'ctx', mode, N, usPerUnit: +((t1 - t0) * 1000 / N).toFixed(2),
  heapKBPerUnit: +((m1.heap - m0.heap) / N / 1024).toFixed(1), rssKBPerUnit: +((m1.rss - m0.rss) / N / 1024).toFixed(1), kept: keep.length });
