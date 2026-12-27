// stress-every: 300
// A synchronous call from a worker into its parent, as worker pools of npm do it: post on a port, wait
// on a lock, take the answer from the port.
const { Worker, MessageChannel } = require('worker_threads');

const CALLS = 50;
const code = `
const { parentPort, workerData: [sync, lock, calls], receiveMessageOnPort } = require('worker_threads');
let sum = 0;
for (let i = 0; i < calls; i++) {
  Atomics.store(lock, 0, 1);
  sync.postMessage({ i });
  while (Atomics.load(lock, 0) === 1) Atomics.wait(lock, 0, 1, 5000);
  const answer = receiveMessageOnPort(sync);
  if (answer.message.i !== i) throw new Error('a wrong answer');
  sum += answer.message.result;
}
parentPort.on('message', (m) => { parentPort.postMessage([m, sum]); parentPort.unref(); });
`;

Promise.all(Array.from({ length: 4 }, (_, n) => new Promise((resolve) => {
  const { port1, port2 } = new MessageChannel();
  const lock = new Int32Array(new SharedArrayBuffer(4));
  port1.on('message', ({ i }) => {
    port1.postMessage({ i, result: i * (n + 1) });
    Atomics.store(lock, 0, 0);
    Atomics.notify(lock, 0);
  });
  port1.unref();
  const w = new Worker(code, { eval: true, workerData: [port2, lock, CALLS], transferList: [port2] });
  w.on('message', (m) => { w.unref(); resolve(m); });
  w.postMessage(n);
}))).then((all) => console.log(JSON.stringify(all)));
