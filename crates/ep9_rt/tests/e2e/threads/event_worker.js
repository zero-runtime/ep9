// The classes of a worker: its own ones, the messages between the threads, and an event of each kind in both.
'use strict';
const { Worker, isMainThread, parentPort, MessageChannel, receiveMessageOnPort, workerData } = require('node:worker_threads');
const steps = () => {
  const log = [];
  class Sub extends EventTarget { constructor() { super(); this.own = 1; } }
  const t = new Sub();
  const c = new AbortController();
  t.addEventListener('a', function(e) { log.push(`a ${this === t} ${e.target === t} ${e.eventPhase} ${e.cancelable}`); e.preventDefault(); }, { once: true });
  t.addEventListener('a', { handleEvent(e) { log.push(`object ${e.defaultPrevented} ${e.composedPath().length}`); } }, { signal: c.signal });
  log.push(t.dispatchEvent(new Event('a', { cancelable: true })), t.dispatchEvent(new CustomEvent('a', { detail: 1 })));
  c.signal.onabort = (e) => log.push(`abort ${e.isTrusted} ${c.signal.reason}`);
  const any = AbortSignal.any([c.signal]);
  c.abort('why');
  log.push(any.aborted, any.reason, t.dispatchEvent(new Event('a')));
  const { port1, port2 } = new MessageChannel();
  port1.postMessage({ x: 1 });
  log.push(JSON.stringify(receiveMessageOnPort(port2)), receiveMessageOnPort(port2) === undefined);
  try { c.signal.throwIfAborted(); } catch (e) { log.push(`throws ${e}`); }
  try { new AbortSignal(); } catch (e) { log.push(`${e.name} ${e.code}`); }
  return log.join('\n');
};
if (isMainThread) {
  print(steps());
  const { port1, port2 } = new MessageChannel();
  const w = new Worker(__filename, { workerData: { port: port2 }, transferList: [port2] });
  w.once('message', (m) => { print('from the worker', m === steps(), typeof m); port1.postMessage('to the worker'); });
  w.on('error', (e) => print('error', e.name, e.message));
  let n = 0;
  port1.on('message', (m) => { print('port', JSON.stringify(m)); if (++n === 2) port1.close(); });
  let left = 2; const end = () => { if (--left === 0) print('exit', code); };
  let code;
  port1.on('close', () => print('port closed'));
  port1.addEventListener('close', (e) => { print('close event', e.type, e.constructor.name, e instanceof Event); end(); });
  w.on('exit', (c) => { code = c; end(); });
} else {
  parentPort.postMessage(steps());
  const { port } = workerData;
  port.onmessage = function(e) {
    port.postMessage([e.data, e.type, e.constructor.name, e instanceof Event, e.target === port, this === port, e.ports.length]);
    port.postMessage('last');
    port.onmessage = null;
  };
}
