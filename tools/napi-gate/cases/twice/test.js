'use strict';
const { Worker, isMainThread, parentPort } = require('worker_threads');
const file = require.resolve('./build/Release/twice.node');
const a = require(file);
a.next();
delete require.cache[file];
const b = require(file);
const counts = [a.next(), a.next(), b.next(), a === b, a.next === b.next];
if (isMainThread) {
  console.log('main', counts.join());
  let left = 4;
  for (let i = 0; i < 4; i++) {
    new Worker(__filename).on('message', (m) => console.log('worker', m)).on('exit', () => {
      if (--left === 0) console.log('main', a.next(), b.next());
    });
  }
} else {
  parentPort.postMessage(counts.join());
}
