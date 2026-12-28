// The end of the program, of a worker that ends by itself, and of a worker that is told to stop.
'use strict';
const { Worker, isMainThread, workerData } = require('worker_threads');
const { start } = require('./build/Release/late.node');
if (isMainThread) {
  const one = new Worker(__filename, { workerData: 'ends' });
  one.on('exit', (code) => {
    console.log('worker', code);
    const two = new Worker(__filename, { workerData: 'waits' });
    two.on('message', () => two.terminate());
    two.on('exit', (code) => {
      console.log('worker', code);
      start();
      process.on('exit', () => console.log('exit'));
    });
  });
} else {
  start();
  if (workerData === 'waits') {
    setInterval(() => {}, 1000);
    require('worker_threads').parentPort.postMessage('ready');
  }
}
