// stress-every: 1000
// terminate() at any point of a worker's life.
const { Worker } = require('worker_threads');
const { show, HEAD } = require('./lib/run.js');

const later = (ms) => (w) => w.on('online', () => setTimeout(() => w.terminate(), ms));
(async () => {
  await show('loop', 'for (;;) {}', {}, later(5));
  await show('recursion', 'const f = (n) => n < 50 ? f(n + 1) + f(n + 1) : 1; f(0)', {}, later(5));
  await show('Atomics.wait', 'Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0)', {}, later(5));
  await show('RegExp', "/(a+)+b/.test('a'.repeat(60))", {}, later(5));
  await show('timers', 'setInterval(() => {}, 1)', {}, later(5));
  await show('sleep', 'setTimeout(() => {}, 1e6)', {}, later(5));
  await show('port', `${HEAD} p.on('message', () => {})`, {}, later(5));
  await show('waitAsync', 'Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0); setInterval(() => {}, 1e6)', {}, later(5));
  await show('promise jobs', 'const f = () => Promise.resolve().then(f); f()', {}, later(5));
  await show('ticks', 'const f = () => process.nextTick(f); f()', {}, later(5));
  await show('nothing after it runs', `${HEAD} process.on('exit', () => p.postMessage('exit event')); try { for (;;) {} } finally { p.postMessage('finally') }`, {}, later(5));
  await show('a catch does not see it', `${HEAD} for (;;) { try { for (;;) {} } catch { p.postMessage('caught') } }`, {}, later(5));
  await show('exitCode does not count', 'process.exitCode = 7; for (;;) {}', {}, later(5));

  const w = new Worker('for (;;) {}', { eval: true });
  w.on('online', async () => {
    const all = await Promise.all([w.terminate(), w.terminate(), w.terminate()]);
    console.log('three calls', all, await w.terminate(), w.threadId);
    process.on('warning', (x) => console.log(x.name, x.code, x.message));
    const v = new Worker('for (;;) {}', { eval: true });
    v.on('online', () => {
      v.terminate((err, code) => console.log('callback', err, code)).then((c) => console.log('promise', c));
    });
  });
})();
