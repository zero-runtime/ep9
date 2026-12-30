// stress-every: 8
// BroadcastChannel in one thread.
const { receiveMessageOnPort } = require('worker_threads');
const log = console.log;
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message, e instanceof DOMException); } };
const a = new BroadcastChannel('x'), b = new BroadcastChannel('x'), c = new BroadcastChannel('y'), d = new BroadcastChannel(5);
log(a, d.name, typeof d.name);
log(a instanceof EventTarget, Object.keys(a).length, Object.keys(BroadcastChannel.prototype).join(), Object.prototype.toString.call(a));
t('no name', () => new BroadcastChannel());
t('no new', () => { try { BroadcastChannel('x'); } catch (e) { return e.name; } });
t('a symbol', () => new BroadcastChannel(Symbol('s')));
t('an object', () => { const q = new BroadcastChannel({ toString() { return 'Q'; } }); q.close(); return q.name; });
t('name is fixed', () => { a.name = 4; return a.name; });
t('no message', () => a.postMessage());
t('no clone', () => a.postMessage(() => {}));
t('undefined', () => c.postMessage(undefined));
for (const k of ['postMessage', 'close', 'ref', 'unref']) t(`${k} on {}`, () => BroadcastChannel.prototype[k].call({}, 1));
t('name of the prototype', () => BroadcastChannel.prototype.name);
t('ref, unref', () => [a.ref() === a, a.unref() === a, a.ref() === a].join());
t('a port', () => { const { port1 } = new MessageChannel(); a.postMessage(port1); });
for (const [n, x] of [['a', a], ['b', b], ['c', c]]) {
  x.onmessage = (e) => log(n, 'got', e.data, e.constructor === MessageEvent, e.target === x, e.ports.length);
  x.addEventListener('message', (e) => log(n, 'listener', e.data === (n === 'a' ? 'from b' : e.data)));
}
// (the first message goes to the oldest port: the order of Windows and the one of Linux are the same then)
b.postMessage('from b');
a.postMessage({ from: 'a' });
c.postMessage('from c: nobody');
const e = new BroadcastChannel('x');
a.postMessage('to b and e');
log('received', receiveMessageOnPort(e), receiveMessageOnPort(e));
t('a DOMException to two', () => a.postMessage(new DOMException('q')));
e.close();
t('a DOMException to one', () => { a.postMessage(new DOMException('q')); return receiveMessageOnPort(b).message.from; });
setImmediate(() => setImmediate(() => {
  a.close();
  t('closed', () => a.postMessage(1));
  t('closed twice', () => a.close());
  log(a.name, a, a.ref() === a);
  b.postMessage('nobody is left');
  b.close();
  c.close();
  d.close();
}));
