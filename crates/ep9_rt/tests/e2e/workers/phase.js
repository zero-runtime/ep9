// stress-every: 1000
// The entry of a worker runs in a callback of the poll phase: the check phase comes next, then the timers, then
// what came from outside.
const { Worker } = require('worker_threads');
const { join } = require('path');
const { HEAD } = require('./lib/run.js');

const body = `const list = [], add = (x) => { if (list.push(x) === 5) p.postMessage(list) };
  setTimeout(add, 0, 'timer'); p.once('message', () => add('message')); fs.stat('.', () => add('stat'));
  setImmediate(() => { add('immediate'); setImmediate(add, 'its immediate'); });
  const end = performance.now() + 5; while (performance.now() < end);`;
const events = (w, sent) => new Promise((resolve) => {
  const list = [];
  for (const m of sent) w.postMessage(m);
  w.on('message', (m) => list.push(m)).on('error', (e) => list.push(String(e))).on('exit', (c) => resolve([...list, `exit ${c}`]));
});
// (the timer is due before the check phase ends; the order of the other three is the one of the system)
const first = ([list, exit]) => `${list[0]}, ${list[1]}; all: ${[...list].sort()}; ${exit}`;
(async () => {
  console.log('text:', first(await events(new Worker(`${HEAD} const fs = require('fs'); ${body}`, { eval: true }), [1])));
  console.log('CommonJS file:', first(await events(new Worker(join(__dirname, 'lib/phase.cjs'), { workerData: body }), [1])));
  console.log('module:', first(await events(new Worker(`import { parentPort as p } from 'worker_threads'; import fs from 'fs'; ${body}`, { eval: true }), [1])));
  // A message that waits does not run before the first immediate.
  console.log(await events(new Worker(`${HEAD} p.once('message', (m) => p.postMessage(m)); setImmediate(() => process.exit(3))`, { eval: true }), ['work']));
  console.log(await events(new Worker(`${HEAD} setTimeout(() => p.postMessage('timer'), 0); setImmediate(() => process.exit(4)); const end = performance.now() + 5; while (performance.now() < end);`, { eval: true }), []));
  // A port that the entry closes: 'close' comes before a timer.
  console.log(await events(new Worker(`${HEAD} const { port1 } = new MessageChannel(); port1.on('close', () => p.postMessage('close')); port1.close();
    setTimeout(() => p.postMessage('timer'), 0); setImmediate(() => p.postMessage('immediate')); const end = performance.now() + 5; while (performance.now() < end);`, { eval: true }), []));
  console.log(await events(new Worker(`${HEAD} const u = performance.eventLoopUtilization(); p.postMessage([u.idle, u.active > 0, u.utilization])`, { eval: true }), []));
})();
