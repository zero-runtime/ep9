// stress-every: 31
'use strict';
// Tests in worker threads: each has a run, mocks and a clock of its own.
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');
const path = require('node:path');

if (isMainThread) {
  const { mock } = require('node:test');
  const go = (way) => new Promise((resolve) => {
    const got = [];
    const worker = new Worker(__filename, { workerData: way });
    worker.on('message', (m) => got.push(m));
    worker.on('error', (e) => got.push(`error ${e.message}`));
    worker.on('exit', (code) => { got.push(`exit ${code}`); resolve(got.join('\n')); });
  });
  (async () => {
    for (const way of ['events', 'mocks']) print(`===== ${way}\n${await go(way)}`);
    mock.timers.enable({ now: 7 });
    const all = await Promise.all(Array.from({ length: 4 }, () => go('events')));
    print(new Set(all).size, Date.now());
  })();
} else {
  const { run, mock } = require('node:test');
  const post = (...all) => parentPort.postMessage(all.join(' '));
  if (workerData === 'events') {
    (async () => {
      const files = [path.join(__dirname, 'lib', 'worker.js')];
      for await (const { type, data } of run({ files, isolation: 'none' })) {
        if (!/^duration/.test(data.message)) post(type, data.name ?? data.message ?? '', data.details?.error?.cause?.message ?? '');
      }
    })();
  } else {
    mock.timers.enable({ now: 5 });
    setTimeout(() => post('fired', Date.now()), 1000);
    mock.timers.tick(1000);
    post(mock.fn(() => 3)());
    mock.reset();
    post(Date.now() > 5000);
  }
}
