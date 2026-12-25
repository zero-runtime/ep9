// stress-every: 7
// The order of messages against ticks, jobs, immediates and timers; a call per message; ping-pong.
const log = console.log;
const steps = [];
const next = () => setImmediate(() => steps.shift()?.());
steps.push(() => {
  // From CHECK: the next POLL has the messages, before the next immediates.
  const { port1, port2 } = new MessageChannel();
  port2.on('message', (m) => {
    log('A', m);
    process.nextTick(() => { log('A tick', m); process.nextTick(() => log('A tick of the tick', m)); });
    Promise.resolve().then(() => { log('A job', m); process.nextTick(() => log('A tick of the job', m)); });
    queueMicrotask(() => log('A microtask', m));
    setImmediate(() => log('A immediate', m));
    if (m === 3) port2.close();
  });
  port1.on('close', () => { log('A port1 close'); next(); });
  port2.on('close', () => log('A port2 close'));
  setImmediate(() => log('A immediate 0'));
  process.nextTick(() => log('A tick 0'));
  Promise.resolve().then(() => log('A job 0'));
  for (const i of [1, 2, 3]) port1.postMessage(i);
  port1.ref();
  log('A sync');
}, () => {
  // Every POLL has one step.
  const { port1, port2 } = new MessageChannel();
  port1.on('message', (m) => { log('B port1', m); setImmediate(() => { log('B immediate of port1', m); if (m < 6) port1.postMessage(m + 1); else { port1.close(); next(); } }); });
  port1.postMessage('first');
  port2.once('message', (m) => { log('B port2', m); port2.on('message', (n) => { log('B port2', n); setImmediate(() => { log('B immediate of port2', n); port2.postMessage(n + 1); }); }); setImmediate(() => port2.postMessage(2)); });
}, () => {
  // What a message posts to its own port comes in the same pass.
  const { port1, port2 } = new MessageChannel();
  port2.on('message', (m) => { log('C', m); if (m < 4) port1.postMessage(m + 1); else { port2.close(); next(); } });
  setImmediate(() => log('C immediate'));
  port1.postMessage(1);
}, () => {
  // Each message has all its jobs behind it.
  const { port1, port2 } = new MessageChannel();
  port2.onmessage = async ({ data }) => { log('D', data); await null; log('D after await', data); await null; log('D end', data); if (data === 'b') { port2.close(); next(); } };
  port1.postMessage('a');
  port1.postMessage('b');
}, () => {
  // A message waits for a listener.
  const { port1, port2 } = new MessageChannel();
  port1.postMessage('waits');
  setTimeout(() => { port2.on('message', (m) => { log('E', m); port2.close(); next(); }); log('E listens'); }, 5);
}, () => {
  // A timer that is due comes before the messages, at the start of an iteration.
  const { port1, port2 } = new MessageChannel();
  setTimeout(() => log('F timer'), 1);
  for (const t = Date.now(); Date.now() - t < 5;);
  port2.on('message', (m) => { log('F', m); port2.close(); });
  port1.postMessage('message');
});
next();
