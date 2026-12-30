// stress-every: 100
// exit: 1
// stderr: Error: the end
// An uncaught error of the main thread, with a worker that is busy.
const { Worker } = require('worker_threads');

new Worker('for (;;) {}', { eval: true }).on('online', () => {
  console.log('online');
  throw new Error('the end');
});
