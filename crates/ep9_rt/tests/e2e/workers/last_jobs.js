// stress-every: 1000
// What still runs at the end of a worker: the jobs behind an error and those of an 'exit' listener, the ticks
// behind an error of the entry.
const { show, HEAD } = require('./lib/run.js');

const q = `${HEAD} const tick = () => process.nextTick(() => p.postMessage('tick')), job = () => queueMicrotask(() => p.postMessage('job'));`;
(async () => {
  await show('error in a job', `${q} queueMicrotask(() => { job(); tick(); throw new Error('x') })`);
  await show('exit in the job behind it', `queueMicrotask(() => { queueMicrotask(() => process.exit(3)); throw new Error('x') })`);
  await show('two errors in jobs', `${q} queueMicrotask(() => { throw new Error('x') }); queueMicrotask(() => { job(); throw new Error('y') })`);
  await show('exit event', `${q} process.on('exit', (c) => p.postMessage('exit event ' + c)); queueMicrotask(() => { job(); throw new Error('x') })`);
  await show('listener throws', `${q} process.on('uncaughtException', () => { throw new Error('second') }); queueMicrotask(() => { job(); throw new Error('x') })`);
  await show('promise', `${q} Promise.resolve().then(() => { setImmediate(() => p.postMessage('immediate')); queueMicrotask(() => { throw new Error('x') }); job(); })`);

  await show('error of the entry', `${q} tick(); job(); setImmediate(() => p.postMessage('immediate')); throw new Error('x')`);
  await show('a tick throws first', `${q} process.nextTick(() => { throw new Error('tick') }); tick(); throw new Error('x')`);
  await show('a tick exits first', `process.nextTick(() => process.exit(9)); throw new Error('x')`);
  await show('exitCode of a tick', `process.nextTick(() => { process.exitCode = 4 }); throw new Error('x')`);
  await show('the error is taken', `${q} process.on('uncaughtException', (e) => p.postMessage(e.message)); tick(); job(); setImmediate(() => p.postMessage('immediate')); throw new Error('x')`);
  await show('exit in the entry', `${q} tick(); job(); process.exit(2)`);
  await show('error in an immediate', `${q} setImmediate(() => { tick(); job(); throw new Error('x') })`);

  await show('job of exit', `${q} process.on('exit', () => { job(); tick() })`);
  await show('async listener of exit', `${q} process.on('exit', async (c) => { p.postMessage('a'); await 1; p.postMessage('b'); process.exitCode = 5 })`);
  await show('job of exit throws', `${q} process.on('exit', () => { job(); queueMicrotask(() => { throw new Error('in a job') }) })`);
  await show('job of exit exits', `process.on('exit', () => queueMicrotask(() => process.exit(8)))`);
  await show('async listener of exit throws', `process.on('exit', async () => { throw new Error('in exit') })`);
  await show('rejection in exit is taken', `${q} process.on('unhandledRejection', (e) => p.postMessage(['taken', e])); process.on('exit', () => { Promise.reject(1) })`);
  await show('listener of exit throws', `${q} process.on('exit', () => { job(); throw new Error('in exit') })`);
  await show('listener of exit throws, exitCode', `process.exitCode = 4; process.on('exit', () => { throw new Error('in exit') })`);
  await show('error in a listener is taken', `${q} process.on('uncaughtException', (e) => p.postMessage(e.message)); process.on('exit', () => { throw new Error('in exit') })`);
  await show('exit() and jobs', `${q} process.on('exit', () => { job(); tick() }); process.exit(2)`);
  await show('error and jobs', `${q} process.on('exit', () => { job(); tick() }); throw new Error('x')`);
})();
