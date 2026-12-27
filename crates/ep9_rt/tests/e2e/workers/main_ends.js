// stress-every: 300
// exit: 7
// The end of the main thread stops every worker, also busy ones and those with unref().
const { Worker } = require('worker_threads');

const texts = ['for (;;) {}', 'Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0)', 'setInterval(() => {}, 1)',
  "const { Worker } = require('worker_threads'); new Worker('for (;;) {}', { eval: true }); for (;;) {}"];
let left = texts.length;
for (const text of texts) {
  const w = new Worker(text, { eval: true });
  w.on('exit', () => console.log('never: the main thread has ended'));
  w.on('online', () => {
    w.unref();
    if (--left === 0) console.log('all run');
  });
}
process.on('exit', (code) => {
  console.log('exit event', code);
  process.exitCode = 7;
});
