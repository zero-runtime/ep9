// The flag --enable-source-maps is in process.execArgv, so a worker that gets this list has the maps too.
'use strict';
const { spawnSync } = require('node:child_process');
const { Worker, isMainThread, parentPort } = require('node:worker_threads');
const program = require('../node/lib/program');
const look = () => {
  const shop = require('./maps/shop.js');
  try { shop.visit(new shop.Shop('A')); } catch (e) { return `${process.sourceMapsEnabled} ${e.stack.split('\n')[1].replace(/.*[\\/]/, '').replace(')', '')}`; }
};
if (!isMainThread) parentPort.postMessage(look());
else if (process.argv[2] === 'child') {
  console.log(process.execArgv.filter((a) => /source/.test(a)).join(), look());
  new Worker(__filename, { execArgv: process.execArgv.filter((a) => /source/.test(a)) }).on('message', (m) => console.log('the worker', m));
} else {
  for (const flags of [[], ['--enable-source-maps']]) print(flags.join(), spawnSync(process.execPath, [...program, ...flags, __filename, 'child']).stdout.toString().trim());
}
