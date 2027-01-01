// A worker takes --enable-source-maps from its option execArgv, and not what its parent switched on.
'use strict';
const { Worker, isMainThread, parentPort } = require('node:worker_threads');
if (isMainThread) {
  process.setSourceMapsEnabled(true);
  const all = [undefined, [], ['--enable-source-maps'], ['--enable_source_maps', '--no-enable-source-maps']];
  const next = () => {
    if (!all.length) return;
    const execArgv = all.shift();
    const worker = new Worker(__filename, { execArgv });
    worker.on('message', (m) => print(JSON.stringify(execArgv), m));
    worker.on('exit', next);
  };
  next();
} else {
  const shop = require('./maps/shop.js');
  try { shop.visit(new shop.Shop('A')); } catch (e) {
    parentPort.postMessage(`${process.sourceMapsEnabled} ${e.stack.split('\n')[1].replace(/.*[\\/]/, '').replace(')', '')}`);
  }
}
