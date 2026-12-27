// stress-every: 12
// receiveMessageOnPort: messages without the event loop, on a port that listens, that closes, that has
// a close waiting.
const { receiveMessageOnPort } = require('worker_threads');
const log = console.log;
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message); } };
const { port1, port2 } = new MessageChannel();
for (const v of [undefined, null, 5, {}, new EventTarget(), new Proxy(port1, {}), Object.create(port1)]) t('not a port', () => receiveMessageOnPort(v));
port1.postMessage(undefined);
port1.postMessage({ a: [1, , 3], s: new Set([1n]) });
port2.postMessage('the other way');
log(receiveMessageOnPort(port2), receiveMessageOnPort(port2), receiveMessageOnPort(port2), receiveMessageOnPort(port1));
port2.on('message', (m) => log('event', m));
port1.postMessage(1);
port1.postMessage(2);
port1.postMessage(3);
log(receiveMessageOnPort(port2));
port2.close();
log(receiveMessageOnPort(port2));
setImmediate(() => {
  log(receiveMessageOnPort(port2), receiveMessageOnPort(port1));
  setImmediate(() => log(receiveMessageOnPort(port2), receiveMessageOnPort(port1)));
});
// A synchronous exchange as plugins do it, with a shared counter.
{
  const { port1: a, port2: b } = new MessageChannel();
  const flag = new Int32Array(new SharedArrayBuffer(4));
  b.postMessage({ flag, id: 1 });
  const got = receiveMessageOnPort(a).message;
  Atomics.add(got.flag, 0, 7);
  log(flag[0], got.id, Atomics.notify(got.flag, 0));
}
{
  // moveMessagePortToContext: the checks of its arguments.
  const { moveMessagePortToContext: move } = require('worker_threads');
  const vm = require('vm');
  const { port1, port2 } = new MessageChannel();
  const helpers = (e) => e.stack.split('\n').filter((line) => line.includes('(node:worker_threads') && !line.includes('moveMessagePortToContext')).length;
  const t = (...a) => { try { move(...a); } catch (e) { console.log(e.name, e.code, e.message, e.constructor.name, Reflect.ownKeys(e).join(), ...(e instanceof TypeError ? [e.stack.split('\n')[0], helpers(e)] : [])); } };
  t(); t(5); t({}, {}); t(MessagePort.prototype, vm.createContext()); t(Object.create(port1), vm.createContext()); t(port2); t(port2, 5); t(port2, {});
  port1.close();
  t(port1, {}); t(port1, vm.createContext());
}
