// Cost of running a small script many times.
// usage: run.cjs <script-reuse|script-new|runInContext|runInNewContext|dont-reuse|main-reuse> [N]
const vm = require('node:vm');
const { now, out, argv } = require('./lib.cjs');
const mode = argv[0]; const N = +(argv[1] || 10000);
const src = 'var x = (typeof x === "number" ? x : 0) + 1; [x, x * 2].length';
let ctx = null;
if (mode === 'dont-reuse') ctx = vm.createContext(vm.constants.DONT_CONTEXTIFY);
else if (mode !== 'runInNewContext' && mode !== 'main-reuse') ctx = vm.createContext({});
const s = new vm.Script(src, { filename: 'small.js' });
const once = {
  'script-reuse': () => s.runInContext(ctx),
  'dont-reuse': () => s.runInContext(ctx),
  'main-reuse': () => s.runInThisContext(),
  'script-new': () => new vm.Script(src, { filename: 'small.js' }).runInContext(ctx),
  'runInContext': () => vm.runInContext(src, ctx, { filename: 'small.js' }),
  'runInNewContext': () => vm.runInNewContext(src, {}, { filename: 'small.js' }),
}[mode];
if (!once) throw new Error('bad mode');
for (let i = 0; i < Math.min(200, N); i++) once();
const t0 = now();
for (let i = 0; i < N; i++) once();
const t1 = now();
out({ bench: 'run', mode, N, usPerRun: +((t1 - t0) * 1000 / N).toFixed(3) });
