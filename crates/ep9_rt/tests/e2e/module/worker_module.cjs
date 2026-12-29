// stress-every: 12
// node: 24.22.1
// `node:module` inside a `worker_threads.Worker`: independent `Module._load` patching,
// `createRequire`, `isBuiltin`, and `vm` context isolation.
'use strict';
const Module = require('node:module');
const vm = require('node:vm');
const path = require('node:path');
const { Worker } = require('node:worker_threads');

const valFile = path.join(__dirname, 'lib', 'value.js');

const workerCode = `
const { parentPort, workerData } = require('node:worker_threads');
const M = require('node:module');
const req = M.createRequire(workerData.valFile);
const origLoad = M._load;
M._load = (id, parent, isMain) => id === 'worker-virtual' ? { from: 'worker' } : origLoad(id, parent, isMain);
const res = {
  isBuiltin: M.isBuiltin('node:module'),
  loaded: req('./value.js').value,
  virt: req('worker-virtual').from,
  frozen: Object.isFrozen(M.builtinModules),
};
M._load = origLoad;
parentPort.postMessage(res);
`;

const w = new Worker(workerCode, { eval: true, workerData: { valFile } });
w.on('message', (msg) => {
  print('worker', JSON.stringify(msg));
  // Parent's Module._load must NOT have been affected by worker's patch.
  try {
    require('worker-virtual');
    print('parent-isolated', 'FAIL');
  } catch (e) {
    print('parent-isolated', e.code);
  }
  // vm context running code with Module passed in.
  const ctx = vm.createContext({ Module, valFile });
  const vmRes = vm.runInContext(
    'const r = Module.createRequire(valFile); [r("./value.js").value, Module.isBuiltin("fs"), Object.isFrozen(Module.constants)].join(",")',
    ctx,
  );
  print('vm', vmRes);
});
