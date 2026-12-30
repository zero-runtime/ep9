// stress-every: 1000
// The order of the events, also with a parent that is busy until the worker has ended.
const { Worker } = require('worker_threads');
const { show, HEAD } = require('./lib/run.js');

const lock = new Int32Array(new SharedArrayBuffer(4));
// The worker has ended (its 'exit' is on its way) a short time after it woke the parent.
const busy = () => {
  Atomics.wait(lock, 0, 0);
  const end = Date.now() + 300;
  while (Date.now() < end);
  Atomics.store(lock, 0, 0);
};
const wake = "process.on('exit', () => { Atomics.store(d, 0, 1); Atomics.notify(d, 0); });";
(async () => {
  await show('steps', `${HEAD} setImmediate(() => p.postMessage('immediate')); process.nextTick(() => p.postMessage('tick'));
    Promise.resolve().then(() => p.postMessage('job')); p.postMessage('entry'); process.on('exit', () => p.postMessage('exit event'))`);
  await show('messages wait for the worker', `${HEAD} p.on('message', (m) => { p.postMessage(m); if (m === 3) p.close() })`, {}, (w) => { for (const m of [1, 2, 3, 4]) w.postMessage(m); });
  await show('busy parent', `${HEAD} p.postMessage(1); p.postMessage(2); ${wake} throw new Error('e')`, { workerData: lock, raw: true }, busy);
  await show('busy parent, no error', `${HEAD} p.postMessage(1); ${wake}`, { workerData: lock, raw: true }, busy);

  // Between two messages of a busy parent run no promise jobs at the end of the worker, but between two
  // callbacks of the loop they do.
  const w = new Worker(`${HEAD} p.postMessage('a'); p.postMessage('b'); ${wake}`, { eval: true, workerData: lock });
  w.on('message', (m) => { console.log('message', m); Promise.resolve().then(() => console.log('job', m)); });
  w.on('online', () => console.log('online'));
  w.on('exit', () => {
    console.log('exit');
    Promise.resolve().then(() => console.log('job of exit'));
    process.nextTick(() => console.log('tick of exit'));
  });
  busy();
})();
