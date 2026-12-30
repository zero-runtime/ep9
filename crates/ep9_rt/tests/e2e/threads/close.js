// stress-every: 7
// close(): the messages that wait still come, the event 'close' of both ends, the callback, a port with
// messages that nobody reads, off and on again.
const log = console.log;
const { receiveMessageOnPort } = require('worker_threads');
const steps = [];
const next = () => setImmediate(() => steps.shift()?.());
const twoLater = (f) => setImmediate(() => setImmediate(() => setImmediate(f)));
steps.push(() => {
  const { port1, port2 } = new MessageChannel();
  port2.on('message', (m) => { log('A', m); if (m === 1) { port2.close(function(...a) { log('A callback', this === port2, a.length, a[0]?.type); }); log('A post on a closing port', port2.postMessage('x')); port1.postMessage(4); } });
  for (const i of [1, 2, 3]) port1.postMessage(i);
  port2.on('close', (e) => log('A port2 close', e.type));
  port2.addEventListener('close', (e) => log('A port2 close event', e.type, e.constructor.name, e.isTrusted, e instanceof MessageEvent));
  port1.on('close', () => { log('A port1 close'); next(); });
  port1.ref();
  setImmediate(() => log('A immediate'));
}, () => {
  // The last one closed has its event first, after the immediates.
  const a = new MessageChannel(), b = new MessageChannel();
  a.port1.on('close', () => { log('B a1'); setImmediate(() => log('B immediate of a1')); next(); });
  b.port1.on('close', () => log('B b1'));
  a.port1.close();
  b.port1.close();
  a.port1.close();
  setImmediate(() => log('B immediate'));
}, () => {
  // The other end reads its messages first, then it closes.
  const { port1, port2 } = new MessageChannel();
  port2.on('close', () => { log('C port2 close'); setImmediate(() => { log('C end', port2.hasRef(), port2.postMessage('x')); next(); }); });
  port1.postMessage(1);
  port1.postMessage(2);
  port1.close();
  twoLater(() => {
    log('C still open', port2.postMessage('nobody'));
    log(receiveMessageOnPort(port2), receiveMessageOnPort(port2), receiveMessageOnPort(port2), port2.hasRef());
  });
}, () => {
  const { port1, port2 } = new MessageChannel();
  const first = (m) => {
    log('D first', m);
    port2.off('message', first);
    log('D', port2.hasRef(), port2.listenerCount('message'), port2.eventNames().join());
    twoLater(() => port2.on('message', (m) => { log('D second', m); if (m === 3) { port2.close(); next(); } }));
  };
  port2.on('message', first);
  for (const i of [1, 2, 3]) port1.postMessage(i);
}, () => {
  // onmessage starts the port; null stops the calls and drops the reference.
  const { port1, port2 } = new MessageChannel();
  log('E', port2.onmessage, port2.hasRef());
  port2.onmessage = () => log('E never');
  log('E', typeof port2.onmessage, port2.hasRef());
  port2.onmessage = null;
  log('E', port2.onmessage, port2.hasRef());
  port1.postMessage('stays');
  twoLater(() => { log('E', receiveMessageOnPort(port2)); port1.close(); next(); });
}, () => {
  // addEventListener starts the port too (node has no difference here); once.
  const { port1, port2 } = new MessageChannel();
  port2.addEventListener('message', (e) => { log('F event', e.data); port2.close(); }, { once: true });
  port1.postMessage('one');
});
next();
