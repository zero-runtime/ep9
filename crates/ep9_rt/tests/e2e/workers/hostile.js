// stress-every: 1000
// Bad and large input of the constructor and of the ports.
const { Worker, MessageChannel } = require('worker_threads');
const { show, HEAD } = require('./lib/run.js');

const first = (f) => {
  try { f(); console.log('no error'); } catch (e) { console.log(e?.name, e?.code, e?.message ?? e); }
};
(async () => {
  const make = (options) => () => new Worker('0', { eval: true, ...options });
  first(make({ workerData: () => 1 }));
  first(make({ workerData: { get a() { throw new RangeError('getter'); } } }));
  first(make({ workerData: Symbol('s') }));
  const { port1, port2 } = new MessageChannel();
  first(make({ workerData: port1 }));
  first(make({ transferList: [port1, port1], workerData: port1 }));
  first(make({ transferList: [5] }));
  first(make({ transferList: [{}] }));
  const b = new ArrayBuffer(4);
  first(make({ transferList: [b, b], workerData: b }));
  console.log('the buffer stays', b.byteLength);
  first(make({ env: { get x() { throw new Error('env'); } } }));
  first(make({ argv: [Symbol('a')] }));
  first(make({ argv: [{ toString() { throw new Error('argv'); } }] }));
  first(() => Worker('0', { eval: true }));
  port1.close();
  // (with no reference the loop can end before the event, as in node)
  port2.ref();
  await new Promise((r) => port2.on('close', r));
  first(make({ transferList: [port1], workerData: port1 }));

  // Many messages before the worker runs, and many after its end began.
  await show('10,000 messages', `${HEAD} let n = 0; p.on('message', (m) => { n += m; if (m === 0) { p.postMessage(n); p.close(); } })`, {}, (w) => {
    for (let i = 1; i <= 10000; i++) w.postMessage(1);
    w.postMessage(0);
  });
  let n = 0;
  const w = new Worker(`${HEAD} for (let i = 0; i < 5000; i++) p.postMessage(i); process.exit()`, { eval: true });
  w.on('message', (m) => { if (m === n) n++; });
  await new Promise((r) => w.on('exit', r));
  console.log('5,000 messages before the end', n);

  // A listener that throws: the other messages and events come all the same.
  process.on('uncaughtException', (e) => console.log('uncaught', e.message));
  const v = new Worker(`${HEAD} p.postMessage(1); p.postMessage(2); p.once('message', () => {})`, { eval: true });
  v.on('online', () => { throw new Error('in online'); });
  v.on('message', (m) => {
    if (m === 2) setImmediate(() => v.postMessage('end'));
    throw new Error(`in message ${m}`);
  });
  await new Promise((r) => v.on('exit', () => { r(); throw new Error('in exit'); }));
  // Changed built-ins of the parent.
  Array.prototype.map = Array.prototype.forEach = String.prototype.trim = () => { throw new Error('patched'); };
  const u = new Worker("require('worker_threads').parentPort.postMessage('patched parent')", { eval: true });
  u.on('message', (m) => console.log(m));
})();
