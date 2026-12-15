// MessageEvent (map M4 W6 piece P2 EVT): node's global is undici's class (lib/web/websocket/
// events.js): its init dictionary, getters, frozen ports, brand checks and errors. MessagePort
// comes in piece P3, so only `source: null` and empty `ports` lists are used here.
const m = new MessageEvent('message');
print(m.type, m.data, JSON.stringify(m.origin), JSON.stringify(m.lastEventId), m.source, m.ports.length, Object.isFrozen(m.ports));
print(m instanceof Event, m.bubbles, m.cancelable, m.composed, String(m), MessageEvent.length, MessageEvent.name);
const data = { a: 1 };
const m2 = new MessageEvent('x', { data, origin: 'o\uD800', lastEventId: 5, source: null, ports: [], cancelable: 1, bubbles: 'y' });
print(m2.data === data, m2.origin === 'o�', m2.lastEventId, m2.cancelable, m2.bubbles);
print('ports same', m2.ports === m2.ports, Object.isFrozen(m2.ports));
const reads = [];
const init = {};
for (const k of ['data', 'origin', 'lastEventId', 'source', 'ports', 'bubbles', 'cancelable', 'composed']) {
  Object.defineProperty(init, k, { get() { reads.push(k); return undefined; } });
}
new MessageEvent('r', init);
print('reads', reads.join(','));
print('null init', new MessageEvent('n', null).data, new MessageEvent('u', undefined).data);
const fn = () => {};
fn.data = 'from a function';
print('function init', new MessageEvent('f', fn).data);
print('keys', Object.keys(MessageEvent.prototype).join(','));
const d = Object.getOwnPropertyDescriptor(MessageEvent.prototype, Symbol.toStringTag);
print('tag', d.value, d.writable, d.enumerable, d.configurable);
const m3 = m2.initMessageEvent('again', true, true, 'd');
print('initMessageEvent', m3 !== m2, m3.type, m3.data, m3.bubbles, m3.cancelable, m2.type);
const t = new EventTarget();
t.addEventListener('message', (e) => print('dispatched', e.data, e.target === t));
t.dispatchEvent(new MessageEvent('message', { data: 42 }));
class Sub extends MessageEvent {}
print('subclass', new Sub('s', { data: 1 }).data);
for (const f of [
  () => new MessageEvent(),
  () => new MessageEvent(Symbol('s')),
  () => new MessageEvent('x', 5),
  () => new MessageEvent('x', { ports: 5 }),
  () => new MessageEvent('x', { ports: [1] }),
  () => new MessageEvent('x', { source: {} }),
  () => new MessageEvent('x', { source: 'x' }),
  () => new MessageEvent('x', { lastEventId: Symbol('l') }),
  () => MessageEvent.prototype.data,
  () => Object.getOwnPropertyDescriptor(MessageEvent.prototype, 'ports').get.call(new Event('e')),
  () => m.initMessageEvent(),
  () => MessageEvent('x'),
]) {
  try {
    f();
    print('no throw');
  } catch (e) {
    print(e.name, e.code, e.message);
  }
}
