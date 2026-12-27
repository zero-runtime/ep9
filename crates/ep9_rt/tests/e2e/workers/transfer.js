// stress-every: 300
// Buffers and ports on their way to other threads and back.
const { Worker, MessageChannel, receiveMessageOnPort } = require('worker_threads');
const { HEAD } = require('./lib/run.js');

const bytes = (b) => Array.from(new Uint8Array(b)).join();
const worker = (code, options) => new Worker(`${HEAD} ${code}`, { eval: true, ...options });
// The messages of a worker, after its end. (Two messages can come in one callback with no promise job
// between them, so an `await` for each one can miss the second.)
const all = (w) => new Promise((resolve) => {
  const list = [];
  w.on('message', (m) => list.push(m));
  w.on('exit', () => resolve(list));
});

(async () => {
  const a = new Uint8Array([1, 2, 3, 4]).buffer;
  const r = new ArrayBuffer(3, { maxByteLength: 10 });
  new Uint8Array(r).fill(9);
  let w = worker("const v = new Uint8Array(d.a); v[0]++; d.r.resize(5); p.postMessage([d.a, d.r, d.v.length], [d.a, d.r]); p.postMessage([d.a.byteLength, d.r.byteLength])", {
    workerData: { a, r, v: new Uint8Array(a, 1, 2) }, transferList: [a, r],
  });
  console.log(a.byteLength, r.byteLength);
  const [[a2, r2, n], left] = await all(w);
  console.log(bytes(a2), bytes(r2), r2.resizable, r2.maxByteLength, n, left);

  // A port with messages that wait moves to a worker: the buffers in them go with it.
  const { port1, port2 } = new MessageChannel();
  const b = new Uint8Array([5, 6]).buffer;
  const c = new Uint8Array([7]).buffer;
  port1.postMessage({ b, list: [b] }, [b]);
  port1.postMessage('text');
  w = worker("d.on('message', (m) => { if (m === 'end') d.close(); else d.postMessage(m, m.b ? [m.b] : []) })", { workerData: port2, transferList: [port2] });
  port1.postMessage({ b: c }, [c]);
  port1.postMessage('end');
  console.log(b.byteLength, c.byteLength);
  const got = [];
  port1.on('message', (m) => got.push(m.b ? [bytes(m.b), m.list?.[0] === m.b] : m));
  await new Promise((resolve) => port1.on('close', resolve));
  console.log('port1 closed', JSON.stringify(got));

  // A port that goes through a worker and comes back, with a message inside a message.
  const x = new MessageChannel();
  const y = new MessageChannel();
  const e = new Uint8Array([8, 8]).buffer;
  y.port1.postMessage(e, [e]);
  x.port1.postMessage(y.port2, [y.port2]);
  w = worker("const { receiveMessageOnPort: r } = require('worker_threads'); const { message } = r(d); d.postMessage(message, [message]); p.postMessage(d, [d])", { workerData: x.port2, transferList: [x.port2] });
  const [back] = await all(w);
  const y2 = receiveMessageOnPort(x.port1).message;
  console.log(bytes(receiveMessageOnPort(y2).message), receiveMessageOnPort(y2));
  back.postMessage('still open');
  console.log(receiveMessageOnPort(x.port1));
  x.port1.close();
  y.port1.close();

  // The same bytes in two threads.
  const shared = new SharedArrayBuffer(8, { maxByteLength: 16 });
  const v = new Int32Array(shared);
  w = worker("const v = new Int32Array(d); for (let i = 0; i < 1000; i++) Atomics.add(v, 0, 1); d.grow(12); p.postMessage(d)", { workerData: shared });
  for (let i = 0; i < 1000; i++) Atomics.add(v, 0, 1);
  const [same] = await all(w);
  console.log(v[0], shared.byteLength, same.byteLength, same !== shared, new Int32Array(same)[0]);
})();
