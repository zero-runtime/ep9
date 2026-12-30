// stress-every: 1000
// Workers of workers, and what they share.
const { BroadcastChannel } = require('worker_threads');
const { show, HEAD } = require('./lib/run.js');

(async () => {
  await show('ids', `${HEAD} const { Worker, threadId } = require('worker_threads');
    const w = new Worker("const { parentPort: p, threadId: t, isMainThread: m } = require('worker_threads'); p.postMessage([t, m])", { eval: true });
    w.on('message', (m) => p.postMessage([threadId, m]));`);
  await show('the inner one ends with the outer one', `${HEAD} const { Worker } = require('worker_threads');
    new Worker('setInterval(() => {}, 1000)', { eval: true }).on('online', () => process.exit(3))`);
  await show('terminate reaches the inner one', `${HEAD} const { Worker } = require('worker_threads');
    new Worker('for (;;) {}', { eval: true }).on('online', () => p.postMessage('inner runs'))`, {}, (w) => w.on('message', () => w.terminate()));
  await show('error of the inner one', `${HEAD} const { Worker } = require('worker_threads');
    new Worker("throw new Error('inner')", { eval: true })`);

  const all = new BroadcastChannel('all');
  const got = [];
  // (the message of the last one and its 'exit' come in either order)
  const three = new Promise((resolve) => {
    all.onmessage = (e) => { got.push(e.data); if (got.length === 3) { all.close(); resolve(); } };
  });
  for (const name of ['x', 'y', 'z']) {
    await show(`broadcast ${name}`, `const b = new BroadcastChannel('all'); b.postMessage('from ' + ${JSON.stringify(name)}); b.close()`);
  }
  await three;
  console.log(got.sort());
})();
