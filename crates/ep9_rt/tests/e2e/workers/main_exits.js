// stress-every: 100
// exit: 4
// process.exit() in the main thread, with workers that keep it alive.
const { Worker } = require('worker_threads');

const w = new Worker('for (;;) {}', { eval: true });
new Worker("process.on('exit', () => console.log('never')); setInterval(() => {}, 1)", { eval: true });
w.on('exit', () => console.log('never'));
w.on('online', () => process.exit(4));
