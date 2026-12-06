// Is JIT state (feedback, optimized code) shared across vm contexts that run the same vm.Script?
// node --allow-natives-syntax tierup.cjs
const vm = require('node:vm');
const def = new vm.Script('function hot(a) { let s = 0; for (let i = 0; i < a.length; i++) s += a[i] * 2; return s; } hot', { filename: 'hot.js' });
const st = new vm.Script('(f) => %GetOptimizationStatus(f)', { filename: 'st.js' });
// bit layout: deps/v8/src/runtime/runtime.h enum OptimizationStatus (V8 14.6)
const bits = s => [s & 8 ? 'optimized' : '', s & 16 ? 'maglev' : '', s & 32 ? 'turbofan' : '', s & 64 ? 'interpreted' : '', s & 16384 ? 'sparkplug' : '', s & 131072 ? 'lazy(no-bytecode)' : ''].filter(Boolean).join('+') || String(s);
const rows = [];
for (let k = 0; k < 3; k++) {
  const c = vm.createContext({});
  const hot = def.runInContext(c);
  const before = st.runInContext(c)(hot);
  const arr = Array.from({ length: 100 }, (_, i) => i);
  const t0 = performance.now();
  for (let i = 0; i < 20000; i++) hot(arr);
  const ms = performance.now() - t0;
  const after = st.runInContext(c)(hot);
  rows.push({ ctx: k, before: bits(before), after: bits(after), first20kCallsMs: +ms.toFixed(2) });
}
console.log(JSON.stringify(rows));
