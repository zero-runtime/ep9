// stress-every: 9
// AbortSignal.any over an endless iterator of host functions: no step of its loop is code of a program, and a worker
// in it can be stopped all the same.
'use strict';
const { Worker } = require('node:worker_threads');
const w = new Worker(`
  const { parentPort } = require('node:worker_threads');
  const { valueOf } = Object.prototype;
  parentPort.postMessage('starts');
  AbortSignal.any({ [Symbol.iterator]: valueOf, next: valueOf, done: false, value: new AbortController().signal });
  parentPort.postMessage('ends');
`, { eval: true });
w.on('message', (m) => {
  print(m);
  // (a worker that does not stop holds the process: the guard ends it with no last line)
  const guard = setTimeout(() => process.kill(process.pid, 'SIGKILL'), 30_000);
  setTimeout(() => w.terminate().then((code) => { clearTimeout(guard); print('stopped', code); }), 20);
});
