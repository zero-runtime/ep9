// Are dropped vm contexts collected? K contexts, each runs S scripts that install closures,
// then all references are dropped. Count collected contexts via WeakRef after full GCs.
// usage: leak.cjs <ctx|dont> <scripts-per-ctx> <fresh|shared|imd> [K]
//   fresh : new vm.Script per run   shared : one vm.Script per source, reused in every context
//   wrap  : fresh, CommonJS wrapper function called with an outer-realm require (like a test runner)
//   stm   : one vm.SourceTextModule per source, linked and evaluated (node/bun: --experimental-vm-modules)
//   imd   : fresh + importModuleDynamically callback (node: needs --experimental-vm-modules)
const vm = require('node:vm');
const { gc, mem, out, argv } = require('./lib.cjs');
const kind = argv[0]; const S = +argv[1]; const how = argv[2]; const K = +(argv[3] || 50);
const pad = 'x'.repeat(1 << 16); // 64 KB string per context so a leak is visible in heap numbers
const srcs = Array.from({ length: S }, (_, j) => `globalThis.f${j} = function () { return typeof f0 + ${j}; }; globalThis.big${j} = (${JSON.stringify(pad)} + Math.random()).slice(1);`);
const shared = srcs.map((s, j) => new vm.Script(s, { filename: `s${j}.js` }));
const imd = () => { throw new Error('no import'); };
const refs = [];
async function oneModule() {
  const c = kind === 'dont' ? vm.createContext(vm.constants.DONT_CONTEXTIFY) : vm.createContext({});
  for (let j = 0; j < S; j++) {
    const m = new vm.SourceTextModule(srcs[j], { context: c, identifier: `m${j}.mjs` });
    await m.link(() => { throw new Error('no deps'); });
    await m.evaluate();
  }
  refs.push(new WeakRef(c));
}
function one() {
  const c = kind === 'dont' ? vm.createContext(vm.constants.DONT_CONTEXTIFY) : vm.createContext({});
  for (let j = 0; j < S; j++) {
    const s = how === 'shared' ? shared[j]
      : how === 'wrap' ? new vm.Script(`(function (exports, require, module, __filename, __dirname) { ${srcs[j]} })`, { filename: `s${j}.js` })
      : how === 'imd' ? new vm.Script(srcs[j], { filename: `s${j}.js`, importModuleDynamically: imd })
      : new vm.Script(srcs[j], { filename: `s${j}.js` });
    const r = s.runInContext(c);
    if (how === 'wrap') r.call({}, {}, require, { exports: {} }, 'f.js', '.');
  }
  refs.push(new WeakRef(c));
}
(async () => {
  gc(); const m0 = mem();
  for (let i = 0; i < K; i++) how === 'stm' ? await oneModule() : one();
  for (let r = 0; r < 6; r++) { await new Promise(res => setTimeout(res, 10)); gc(); }
  const m1 = mem();
  const alive = refs.filter(w => w.deref() !== undefined).length;
  out({ bench: 'leak', kind, S, how, K, alive, heapKBPerCtxLeft: +((m1.heap - m0.heap) / K / 1024).toFixed(1) });
})();
