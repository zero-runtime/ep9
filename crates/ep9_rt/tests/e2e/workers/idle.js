// node: 24.22.1
// stress-every: 20
// A loop that waits does no work: the turns of the loops of a worker and its parent in 300 ms with nothing to do, with the
// streams of the worker, a lock and a message to the thread.
const { Worker, locks, postMessageToThread } = require('worker_threads');
const { performance, PerformanceObserver } = require('perf_hooks');
const code = `const { parentPort, locks } = require('worker_threads'); const { performance } = require('perf_hooks');
process.on('workerMessage', () => {}); process.stdout.write('out '); process.stdin.on('data', () => {});
parentPort.on('message', () => {
  const n = performance.nodeTiming.uvMetricsInfo.loopCount;
  setTimeout(() => { parentPort.postMessage(performance.nodeTiming.uvMetricsInfo.loopCount - n); }, 300);
});
locks.request('a', () => new Promise((ok) => parentPort.once('close', ok)));`;
const turns = () => performance.nodeTiming.uvMetricsInfo.loopCount;
const w = new Worker(code, { eval: true, stdin: true, stdout: true });
w.stdout.resume();
w.stdin.write('x');
new PerformanceObserver(() => {}).observe({ type: 'gc' });
w.on('online', async () => {
  await postMessageToThread(w.threadId, 1).catch(() => {});
  locks.request('a', () => {}).catch(() => {});
  const n = turns();
  w.postMessage(1);
  w.on('message', (m) => {
    const k = turns() - n;
    console.log('worker', m < 60 || m, 'parent', k < 60 || k);
    w.terminate();
  });
});
