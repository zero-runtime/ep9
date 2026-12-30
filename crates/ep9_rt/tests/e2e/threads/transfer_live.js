// stress-every: 9
// Ports that move while messages wait: a port in a message, a chain of ports, the end of the old
// object, a port that is sent to itself.
const log = console.log;
const { receiveMessageOnPort } = require('worker_threads');
const steps = [];
const next = () => setImmediate(() => steps.shift()?.());
process.on('warning', (w) => { log('warning', w.name, w.message); });
steps.push(() => {
  const a = new MessageChannel(), b = new MessageChannel();
  a.port1.postMessage('one');
  a.port1.postMessage('two');
  b.port1.postMessage({ p: a.port2 }, [a.port2]);
  let old = 'open';
  a.port2.on('close', () => { old = 'closed'; });
  a.port1.postMessage('three');
  b.port2.on('message', ({ p }) => {
    log('A got', p === a.port2, p.hasRef());
    p.on('message', (m) => { log('A', m); if (m === 'four') { p.close(); b.port2.close(); } });
    a.port1.postMessage('four');
  });
  a.port1.ref();
  a.port1.on('close', () => { log('A a1 close, the old object', old); next(); });
}, () => {
  const { port1, port2 } = new MessageChannel();
  port1.on('close', () => { log('B port1 close'); next(); });
  port2.on('close', () => log('B port2 close'));
  port1.on('message', () => {});
  log('B', port1.postMessage(1, [port2]), port2.postMessage(2), port1.hasRef());
}, () => {
  // A port through 5 channels; its messages wait in it.
  const last = new MessageChannel();
  let port = last.port2;
  for (let i = 0; i < 5; i++) {
    const c = new MessageChannel();
    c.port1.postMessage(port, [port]);
    port = c.port2;
    last.port1.postMessage(i);
  }
  while (true) {
    const m = receiveMessageOnPort(port).message;
    if (!(m instanceof MessagePort)) { log('C', m); break; }
    port = m;
  }
  port.on('message', (m) => { log('C', m); if (m === 4) { port.close(); next(); } });
}, () => {
  // A message that nobody reads has a port and a buffer: the other end of the port closes.
  const c = new MessageChannel(), d = new MessageChannel();
  d.port1.on('close', () => { log('D d1 close'); next(); });
  c.port1.postMessage(d.port2, [d.port2, new ArrayBuffer(100)]);
  c.port2.on('close', () => log('D c2 close'));
  c.port2.close();
  d.port1.ref();
}, () => {
  // The same with a port in a message to a port in a message.
  const c = new MessageChannel(), d = new MessageChannel(), e = new MessageChannel();
  d.port1.postMessage(e.port2, [e.port2]);
  c.port1.postMessage(d.port2, [d.port2]);
  e.port1.on('close', () => { log('E e1 close'); next(); });
  e.port1.ref();
  c.port2.close();
}, () => {
  // A getter of the value closes the port that sends.
  const { port1, port2 } = new MessageChannel();
  port2.on('message', (m) => log('F', m.x));
  log('F', port1.postMessage({ get x() { port1.close(); return 'closed by the getter'; } }));
});
next();
