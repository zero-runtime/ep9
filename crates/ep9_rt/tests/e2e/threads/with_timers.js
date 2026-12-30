// Message ports beside the objects of the timers: what a listener does to a timer or an immediate, and which of them
// keeps the process alive.
// node: 24.22.1
// stress-every: 7
'use strict';
const { MessageChannel, receiveMessageOnPort } = require('worker_threads');
const tp = require('timers/promises');
let out = [];
const log = (s) => out.push(s);
const show = (name) => { print(name, out.join(' ')); out = []; };
const parts = [];

// A listener ends a timer, starts one again, and takes the reference of a third.
parts.push(async () => {
  const { port1, port2 } = new MessageChannel();
  // (the event 'close' of a port holds nothing: something else is alive up to the end of this part)
  const alive = setInterval(() => {}, 50);
  const a = setTimeout(() => log('never'), 1e6), b = setTimeout(() => log('b'), 1);
  const alone = setTimeout(() => log('never'), 1e6);
  await tp.setTimeout(10);
  const i = setImmediate(() => log('never'));
  port2.once('message', () => { clearTimeout(a); clearImmediate(i); b.refresh(); alone.unref(); log(`message ${a.hasRef()} ${b.hasRef()} ${alone.hasRef()}`); port2.close(); });
  port1.postMessage(1);
  await new Promise((r) => port1.once('close', r));
  await tp.setTimeout(30);
  clearTimeout(alone);
  clearInterval(alive);
  show('listener');
});

// An immediate with no reference runs while a port with a listener is the only thing that is alive.
parts.push(async () => {
  const { port1, port2 } = new MessageChannel();
  const got = new Promise((r) => port2.on('message', (m) => { log(m); if (m === 'last') { port2.close(); r(); } }));
  setImmediate(() => { log('immediate'); port1.postMessage('last'); }).unref();
  port1.postMessage('first');
  await got;
  show('unref');
});

// After an immediate whose throw a listener took: the next immediate, then the ticks, the jobs and the message.
parts.push(async () => {
  const { port1, port2 } = new MessageChannel();
  const caught = (e) => log(`U-${e.message}`);
  process.on('uncaughtException', caught);
  const end = new Promise((r) => port2.on('message', (m) => { log(m); port2.close(); r(); }));
  await tp.setImmediate();
  setImmediate(() => { log('i1'); process.nextTick(() => log('t1')); Promise.resolve().then(() => log('j1')); port1.postMessage('m'); throw new Error('1'); });
  setImmediate(() => { log('i2'); process.nextTick(() => log('t2')); });
  await end;
  process.off('uncaughtException', caught);
  show('throw');
});

// A timer, an immediate and a promise of a timer each post; the messages come in the order of the sends.
parts.push(async () => {
  const { port1, port2 } = new MessageChannel();
  const end = new Promise((r) => { let n = 0; port2.on('message', (m) => { log(m); if (++n === 4) { port2.close(); r(); } }); });
  const every = setInterval(() => { port1.postMessage('interval'); every.close(); }, 1);
  await tp.setTimeout(5).then(() => port1.postMessage('timer promise'));
  setImmediate((m) => port1.postMessage(m), 'immediate');
  await tp.setImmediate(0, { ref: false });
  port1.postMessage('immediate promise');
  await end;
  show('sends');
});

(async () => {
  for (const part of parts) await part();
  // The end: a port with no reference, an immediate and a timer with none.
  const { port1, port2 } = new MessageChannel();
  port2.on('message', () => print('never'));
  port2.unref();
  setTimeout(() => { port1.postMessage('late'); setImmediate(() => print('never')).unref(); setTimeout(() => print('never'), 1e6).unref(); print('the last timer'); }, 1);
  process.on('exit', () => print('exit', receiveMessageOnPort(port2)?.message));
})();
