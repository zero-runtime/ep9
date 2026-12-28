'use strict';
// Threads of an addon call a thread-safe function while the worker that owns it ends. In ep9 each thread hears of the
// end and each item goes back once; node leaves threads that wait for room for ever, so they do not count there.
const { Worker, isMainThread, workerData, parentPort } = require('worker_threads');
const { start, facts } = require('./build/Release/race.node');
const last = () => {
  const [threads, lost, ends, wrong] = facts().split(' ').map(Number);
  console.log(process.versions.ep9 ? threads + lost : 0, ends, wrong);
};
if (isMainThread) {
  const ROUNDS = 60;
  let round = 0, open = 0;
  const next = () => {
    if (round === ROUNDS) { if (open === 0) setTimeout(last, 300); return; }
    const k = round++;
    open++;
    const w = new Worker(__filename, { workerData: k });
    w.on('message', () => { if (k % 3 !== 2) setTimeout(() => w.terminate(), k % 7); });
    w.on('error', (e) => console.log('error', e.message));
    w.on('exit', () => { open--; next(); });
  };
  for (let i = 0; i < 4; i++) next();
} else {
  let n = 0;
  start(() => { if (++n === 200 && workerData % 3 === 2) process.exit(0); }, 4, [0, 1, 7, 100][workerData % 4], !!process.versions.ep9);
  parentPort.postMessage('ready');
  setInterval(() => {}, 1000);
}
