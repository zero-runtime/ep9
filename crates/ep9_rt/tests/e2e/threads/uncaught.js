// stress-every: 7
// A listener, a tick or a job that throws, with an 'uncaughtException' listener: the other messages
// come after the immediates for a listener and a tick, at once for a job.
const log = console.log;
process.on('uncaughtException', (e) => { log('uncaught', e.message); setImmediate(() => log('immediate after', e.message)); });
const run = (name, f) => new Promise((resolve) => {
  const { port1, port2 } = new MessageChannel();
  port2.on('message', (m) => { log(name, m); process.nextTick(() => log(name, 'tick', m)); if (m === 4) port2.close(resolve); if (m === 2) f(); });
  port2.on('message', (m) => log(name, 'second', m));
  for (const i of [1, 2, 3, 4]) port1.postMessage(i);
});
setImmediate(async () => {
  await run('listener', () => { throw new Error('in a listener'); });
  await run('tick', () => { process.nextTick(() => { throw new Error('in a tick'); }); });
  await run('job', () => { queueMicrotask(() => { throw new Error('in a job'); }); });
  await run('rejection', () => { Promise.reject(new Error('in a promise')); });
});
