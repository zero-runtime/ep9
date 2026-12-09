// Cost of global variable access in: the main context, a contextified vm context,
// and a DONT_CONTEXTIFY vm context. ns per loop iteration.
// usage: global.cjs <main|ctx|dont> <rw|read|write|local> [N]
const vm = require('node:vm');
const { now, out, argv } = require('./lib.cjs');
const where = argv[0]; const kind = argv[1]; const N = +(argv[2] || 5e6);
const src = {
  // top-level var loop: g and i are global vars (about 6 global reads/writes per iteration)
  rw: `var g = 0; for (var i = 0; i < ${N}; i++) { g = g + 1; } g;`,
  // one global read of a builtin (Math) per iteration, inside a function
  read: `(function () { let s = 0; for (let i = 0; i < ${N}; i++) { s += Math.PI; } return s; })()`,
  // one global write per iteration, inside a function
  write: `var G = 0; (function () { for (let i = 0; i < ${N}; i++) { G = i; } return G; })()`,
  // no global access (control)
  local: `(function () { let s = 0; for (let i = 0; i < ${N}; i++) { s += i; } return s; })()`,
}[kind];
if (!src) throw new Error('bad kind');
function ctx() {
  if (where === 'ctx') return vm.createContext({});
  if (where === 'dont') return vm.createContext(vm.constants.DONT_CONTEXTIFY);
  return null;
}
const c = ctx();
const script = new vm.Script(src, { filename: 'g.js' });
const run = () => c ? script.runInContext(c) : script.runInThisContext();
run(); // warm (tiers up during the loop anyway)
const ts = [];
for (let r = 0; r < 3; r++) { const t0 = now(); run(); ts.push(now() - t0); }
const best = Math.min(...ts);
out({ bench: 'global', where, kind, N, nsPerIter: +(best * 1e6 / N).toFixed(2), ms: ts.map(x => +x.toFixed(1)) });
