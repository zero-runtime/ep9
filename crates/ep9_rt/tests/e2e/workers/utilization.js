// stress-every: 1000
// performance.eventLoopUtilization of this thread and of a worker.
const { Worker } = require('worker_threads');
const { performance, eventLoopUtilization } = require('perf_hooks');
const { HEAD } = require('./lib/run.js');

const elu = performance.eventLoopUtilization;
const near = (a, b) => Math.abs(a - b) < 1e-6;
console.log(elu === eventLoopUtilization, elu.name, elu.length, 'eventLoopUtilization' in performance);
console.log(Object.prototype.propertyIsEnumerable.call(Object.getPrototypeOf(performance), 'eventLoopUtilization'));
console.log(elu({ idle: 5, active: 10 }, { idle: 2, active: 4 }));

const busy = (ms) => { const end = performance.now() + ms; while (performance.now() < end); };

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
// (a machine with much other work gives the first waits late: until there is some idle time)
const until = async (read, idle) => {
  let now = read();
  for (let i = 0; i < 500 && now.idle < idle; i++) {
    await sleep(10);
    now = read();
  }
  return now;
};

setTimeout(async () => {
  const a = await until(elu, 20);
  console.log(Object.keys(a).join(), a.idle >= 20, a.active > 0, near(a.utilization, a.active / (a.idle + a.active)));
  busy(60);
  const b = elu(a);
  console.log(b.idle < 5, b.active > 50, b.utilization > 0.9);
  const c = elu();
  const d = elu(c, a);
  console.log(near(d.idle, c.idle - a.idle), near(d.active, c.active - a.active));

  const w = new Worker(`${HEAD} p.on('message', (m) => {
    if (m === 'end') return p.close();
    const end = performance.now() + m; while (performance.now() < end); p.postMessage('done');
  })`, { eval: true });
  const { eventLoopUtilization: of } = w.performance;
  console.log(of());
  await new Promise((resolve) => w.once('online', resolve));
  await new Promise((resolve) => { w.once('message', resolve); w.postMessage(1); });
  const first = of();
  await new Promise((resolve) => { w.once('message', resolve); w.postMessage(80); });
  const work = of(first);
  console.log('worker', Object.keys(work).join(), work.active > 70);
  // A wait counts while it runs: the worker gets no message here, and its idle time grows.
  const all = await until(() => of(first), 100);
  console.log(all.idle >= 100, near(all.utilization, all.active / (all.idle + all.active)));
  await new Promise((resolve) => { w.once('exit', resolve); w.postMessage('end'); });
  console.log(of());
}, 30);
