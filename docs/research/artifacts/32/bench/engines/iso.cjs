// The isolation ladder: cost of one fresh unit that runs one tiny script and returns.
// usage: iso.cjs <ctx|worker|spawn> [N]
//   ctx    : vm.createContext({}) + runInContext            (new realm, same isolate/VM)
//   worker : new worker_threads.Worker(eval) -> 'ready' -> terminate   (new isolate/VM + thread)
//   spawn  : spawnSync(<this runtime> -e '0')               (new process)
const vm = require('node:vm');
const { Worker } = require('node:worker_threads');
const { spawnSync } = require('node:child_process');
const process = require('node:process');
const { now, out, median, argv } = require('./lib.cjs');
const mode = argv[0]; const N = +(argv[1] || 20);
const isDeno = typeof Deno !== 'undefined';
function workerOnce() {
  return new Promise((res, rej) => {
    const w = new Worker("require('node:worker_threads').parentPort.postMessage('ready')", { eval: true });
    w.once('message', () => { w.terminate().then(res, rej); });
    w.once('error', rej);
  });
}
function spawnOnce() {
  const args = isDeno ? ['eval', '0'] : ['-e', '0'];
  const r = spawnSync(process.execPath, args, { stdio: 'ignore' });
  if (r.status !== 0) throw new Error('spawn failed ' + r.status);
}
(async () => {
  const ts = [];
  for (let i = 0; i < N + 2; i++) {
    const t0 = now();
    if (mode === 'ctx') { const c = vm.createContext({}); vm.runInContext('1 + 1', c); }
    else if (mode === 'worker') await workerOnce();
    else if (mode === 'spawn') spawnOnce();
    else throw new Error('bad mode');
    if (i >= 2) ts.push(now() - t0);
  }
  out({ bench: 'iso', mode, N, msMedian: +median(ts).toFixed(3), msMin: +Math.min(...ts).toFixed(3), msMax: +Math.max(...ts).toFixed(3) });
})();
