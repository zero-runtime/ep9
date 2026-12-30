'use strict';
// Async work that waits for a thread-safe function while a worker or the program ends.
const { spawnSync } = require('child_process');
const { Worker, isMainThread, workerData } = require('worker_threads');
if (!isMainThread) {
  require('./build/Release/waits.node').start();
  if (workerData === 'exit') process.exit(4);
  require('worker_threads').parentPort.postMessage('ready');
  setInterval(() => {}, 1000);
} else if (process.argv[2] === undefined) {
  for (const how of ['loop', 'main', 'exit', 'terminate']) {
    const r = spawnSync(process.execPath, [__filename, how], { encoding: 'utf8', timeout: 60000, killSignal: 'SIGKILL' });
    console.log(how, r.status, r.signal, r.stdout.split(/\r?\n/).sort().join('|'));
  }
} else if (process.argv[2] === 'loop') {
  require('./build/Release/waits.node').start();
} else if (process.argv[2] === 'main') {
  process.on('exit', () => require('./build/Release/waits.node').start());
} else {
  const w = new Worker(__filename, { workerData: process.argv[2] });
  w.on('message', () => w.terminate());
  w.on('exit', (code) => console.log('worker', code));
}
