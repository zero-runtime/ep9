// stress-every: 9
// MessageChannel and MessagePort: their shape, the constructors, methods on another `this`, hasRef,
// util.inspect, a closed port.
const { inspect } = require('util');
const log = console.log;
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message, Object.keys(e).join()); } };
const keys = (o) => Reflect.ownKeys(o).map((k) => { const d = Object.getOwnPropertyDescriptor(o, k); return `${String(k)}:${d.writable ? 'w' : ''}${d.enumerable ? 'e' : ''}${d.configurable ? 'c' : ''}${d.get ? 'g' : ''}${d.set ? 's' : ''}`; }).join(' ');
log(keys(MessagePort.prototype));
log(keys(MessageChannel.prototype));
log(MessagePort.prototype.constructor === MessagePort, Object.getPrototypeOf(MessageChannel) === Function.prototype);
log(Object.getPrototypeOf(MessagePort).name, Object.getPrototypeOf(MessagePort.prototype) === Object.getPrototypeOf(MessagePort).prototype);
log(['postMessage', 'start', 'close', 'ref', 'unref', 'hasRef'].map((k) => `${MessagePort.prototype[k].name} ${MessagePort.prototype[k].length}`).join());
t('new MessagePort', () => new MessagePort());
t('MessagePort()', () => MessagePort());
t('MessageChannel()', () => MessageChannel());
const channel = new MessageChannel();
const { port1, port2 } = channel;
log(Object.keys(channel).join(), channel instanceof MessageChannel, port1 instanceof MessagePort, port1 instanceof EventTarget, port1 === port2);
log(keys(port1).replace(/Symbol\(kEvents\)|Symbol\(kHandlers\)/g, 'sym'));
class Sub extends MessageChannel { get port2() { return 'getter'; } set port2(v) { log('set port2', v instanceof MessagePort); } }
{ const s = new Sub(); log(s instanceof Sub, Object.keys(s).join(), s.port2); }
for (const name of ['postMessage', 'start', 'close', 'ref', 'unref', 'hasRef']) {
  t(`${name} on {}`, () => MessagePort.prototype[name].call({}, 1));
  t(`${name} on a proxy`, () => MessagePort.prototype[name].call(new Proxy(port1, {}), 1));
  t(`${name} on an heir`, () => MessagePort.prototype[name].call(Object.create(port1), 1));
}
t('close on {} with a function', () => MessagePort.prototype.close.call({}, () => {}));
t('no argument', () => port1.postMessage());
t('postMessage', () => port1.postMessage('x'));
t('ref', () => [port1.hasRef(), port1.ref(), port1.hasRef(), port1.unref(), port1.hasRef()].join());
t('start', () => port1.start());
const shown = (p) => inspect(p).split('\n').filter((l) => /^MessagePort|active|refed/.test(l)).join('');
log(shown(port1), shown(port2));
log(inspect(MessagePort.prototype).split('\n')[0]);
port1.close();
t('closing', () => [port1.hasRef(), port1.postMessage('a'), port1.ref(), port1.hasRef(), port1.unref(), port1.start(), port1.close()].join());
t('closing, a value with no clone', () => port1.postMessage(() => {}));
setImmediate(() => setImmediate(() => {
  log(shown(port1), shown(port2));
  t('closed', () => [port1.hasRef(), port1.postMessage('a'), port1.ref(), port1.hasRef(), port1.unref(), port1.start(), port1.close()].join());
  t('closed, a value with no clone', () => port1.postMessage(() => {}));
}));
