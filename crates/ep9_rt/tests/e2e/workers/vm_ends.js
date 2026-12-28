// node: 24.22.1
// stress-every: 50
// A worker in a step of node:vm or of SourceMap that does not end by itself: `terminate()` ends it. And node:vm in a worker: contexts, scripts and
// errors of its own realm.
const { Worker } = require('node:worker_threads');
const endless = [
  ['SourceMap, sources', "new SourceMap({ sources: { length: 2 ** 53, get 0() { ready(); } }, mappings: '' })"],
  ['SourceMap, sections', "new SourceMap({ sections: new Proxy({}, { get(_, k) { ready(); return k === 'length' ? Infinity : section; } }) })"],
  ['SourceMap, mappings', "new SourceMap({ sources: [], mappings: { n: 1, toString() { ready(); return ';'.repeat(this.n++ % 1e5 + 1); } } })"],
  ['SourceMap, semicolons', "const m = ';'.repeat(1 << 20); ready(); for (;;) new SourceMap({ sources: [], mappings: m })"],
  ['SourceMap, long vlq', "const m = 'g'.repeat(1 << 20) + 'A'; ready(); for (;;) new SourceMap({ sources: [], mappings: m })"],
  ['a sandbox', "vm.runInNewContext('for (;;) ready()', { ready })"],
  ['a trap', "vm.runInNewContext('x', { get x() { ready(); for (;;); } })"],
  ['a throw after a loop', "vm.runInNewContext('try { ready(); for (;;); } finally { gone = 1 }', new Proxy({ ready }, {}))"],
  ['compileFunction params', "vm.compileFunction('', new Proxy([], { get(_, k) { ready(); return k === 'length' ? 2 ** 32 : 'a'; } }))"],
  ['compileFunction extensions', "vm.compileFunction('', [], { contextExtensions: new Proxy([], { get(_, k) { ready(); return k === 'length' ? 2 ** 32 : {}; } }) })"],
];
const text = (code) => `
  const { parentPort } = require('node:worker_threads'), vm = require('node:vm'), { SourceMap } = require('node:module');
  let sent = false;
  const ready = () => { if (!sent) { sent = true; parentPort.postMessage('ready'); } };
  const section = { offset: { line: 0, column: 0 }, map: { sources: [], mappings: '' } };
  ${code};
  parentPort.postMessage('it ended');`;
const runs = endless.map(([name, code]) => new Promise((resolve) => {
  const worker = new Worker(text(code), { eval: true });
  const seen = [];
  worker.on('message', (m) => { seen.push(m); worker.terminate(); });
  worker.on('error', (e) => seen.push(`${e.name}: ${e.message}`));
  worker.on('exit', (code) => resolve(`${name}: ${seen.join()} ${code}`));
}));
const own = new Promise((resolve) => {
  const worker = new Worker(`
    const { parentPort } = require('node:worker_threads'), vm = require('node:vm');
    const context = vm.createContext({ a: 1 }), out = [];
    out.push(vm.runInContext('var b = a + 1; b', context), context.b, new vm.Script('this === globalThis').runInThisContext());
    try { vm.runInContext('null.x', context, 'w.js'); } catch (e) { out.push(e instanceof TypeError, e.stack.split('\\n').slice(0, 3)); }
    out.push(vm.compileFunction('return a', [], { parsingContext: context })());
    parentPort.postMessage(JSON.stringify(out));`, { eval: true });
  worker.on('message', resolve);
});
(async () => {
  for (const run of runs) print(await run);
  print(await own);
})();
