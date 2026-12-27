// stress-every: 1000
// The clocks of a worker are the ones of the program: a time of one thread can be compared with a time of
// another one.
const { Worker } = require('worker_threads');
const { show } = require('./lib/run.js');

const now = '[process.hrtime.bigint(), process.hrtime(), process.uptime(), performance.now(), new Event("x").timeStamp]';
const read = () => (0, eval)(now);
const code = `const { parentPort: p, workerData: d } = require('worker_threads');
  const t = ${now}, [s, ns] = process.hrtime(d[1]);
  p.postMessage([t, s >= 0 && s < 60 && ns >= 0]);`;
setTimeout(() => {
  const before = read();
  const w = new Worker(code, { eval: true, workerData: before });
  w.on('message', ([there, diff]) => {
    const after = read();
    const ms = ([s, ns]) => s * 1e3 + ns / 1e6;
    ['hrtime.bigint', 'hrtime', 'uptime', 'performance.now', 'timeStamp'].forEach((name, i) => {
      const [a, b, c] = [before[i], there[i], after[i]].map((t) => (Array.isArray(t) ? ms(t) : t));
      console.log(name, a <= b && b <= c);
    });
    console.log('hrtime(time of the parent)', diff);
  });
  w.on('exit', async () => {
    // A worker in a worker too.
    await show('nested', `const { Worker, workerData: d, parentPort: p } = require('worker_threads');
      new Worker("const { workerData: d, parentPort: p } = require('worker_threads'); p.postMessage(process.hrtime.bigint() > d)",
        { eval: true, workerData: d }).on('message', (m) => p.postMessage(m))`, { workerData: process.hrtime.bigint() });
  });
}, 20);
