// MessagePort, MessageChannel and BroadcastChannel step by step: own keys, the hooks that keep a port open, the members
// that a program replaces, the events of a port, and wrong receivers.
'use strict';
// The module is loaded by a program that has another `bind`: nobody calls it.
const { bind } = Function.prototype;
Function.prototype.bind = () => { throw new Error('the bind of the program'); };
const first = new BroadcastChannel('first');
Function.prototype.bind = bind;
for (const key of Object.getOwnPropertySymbols(first)) {
  const f = first[key];
  if (typeof f === 'function') print(String(key), f.name, f.length, Object.hasOwn(f, 'prototype'), Reflect.ownKeys(f).join());
}
first.close();
const { receiveMessageOnPort } = require('worker_threads');
const { getEventListeners } = require('events');
const show = (label, f) => {
  try {
    print(label, String(f()));
  } catch (e) {
    print(label, 'throws', e?.name, e?.code, e?.message);
  }
};
const log = [];
const flush = (label) => print(label, log.splice(0).join(' '));
const keysOf = (o) => Reflect.ownKeys(o).map((k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  const v = 'value' in d ? (typeof d.value === 'function' ? `fn ${d.value.name} ${d.value.length} ${typeof d.value.prototype}` : typeof d.value) :
    `get ${d.get?.name} set ${d.set?.name}`;
  return `${String(k)}: ${v} ${+!!d.writable}${+d.enumerable}${+d.configurable}`;
}).join('\n  ');
const { port1, port2 } = new MessageChannel();
print(keysOf(port1), keysOf(MessagePort.prototype), keysOf(BroadcastChannel.prototype));
print(Object.getOwnPropertyDescriptor(MessagePort, 'prototype').writable, Object.getOwnPropertyDescriptor(MessageChannel, 'prototype').writable);
print(Object.getPrototypeOf(Object.getPrototypeOf(port1)).constructor.name, port1.eventNames().join());
for (const type of ['newListener', 'removeListener']) {
  const [l] = getEventListeners(port1, type);
  print(type, JSON.stringify(l.name), l.length, typeof l.prototype);
}
show('new MessagePort', () => new MessagePort());
show('MessagePort()', () => MessagePort());
show('MessageChannel()', () => MessageChannel());
show('BroadcastChannel()', () => BroadcastChannel());
show('new BroadcastChannel', () => new BroadcastChannel());
show('symbol', () => new BroadcastChannel(Symbol('s')));
for (const v of [undefined, {}, MessagePort.prototype, new Proxy(port1, {})]) {
  for (const k of ['postMessage', 'start', 'ref', 'unref', 'hasRef', 'close']) show(k, () => MessagePort.prototype[k].call(v, 1));
  show('receive', () => receiveMessageOnPort(v));
}
for (const k of ['postMessage', 'close', 'ref', 'unref']) show(k, () => BroadcastChannel.prototype[k].call({}, 1));
show('name', () => BroadcastChannel.prototype.name);

// A listener of 'message' references the port; the last one that goes takes it back.
print(port1.hasRef());
const f = () => {}, g = () => {};
port1.on('message', f);
print(port1.hasRef());
port1.addEventListener('message', g);
port1.off('message', f);
print(port1.hasRef());
port1.removeEventListener('message', g);
print(port1.hasRef());
port1.onmessage = f;
print(port1.hasRef(), port1.onmessage === f, port1.eventNames().join());
port1.onmessage = null;
print(port1.hasRef(), port1.onmessage);
port1.onmessageerror = f;
print(port1.hasRef(), port1.listenerCount('messageerror'));

// `ref`, `unref`, `on` and `listenerCount` are read by their names.
const { ref, unref, on } = Object.getOwnPropertyDescriptors(MessagePort.prototype);
MessagePort.prototype.ref = function() { log.push('ref'); return ref.value.call(this); };
MessagePort.prototype.unref = function() { log.push('unref'); return unref.value.call(this); };
MessagePort.prototype.on = function(name, l) { log.push(`on ${name}`); return Object.getPrototypeOf(MessagePort.prototype).on.call(this, name, l); };
const named = new MessageChannel();
flush('new');
named.port1.onmessage = f;
named.port1.listenerCount = (...a) => { log.push(`count ${a}`); return 0; };
named.port1.emit('newListener', 'message');
named.port1.emit('newListener', 'other');
named.port1.emit('removeListener', 'message');
named.port1.onmessage = null;
flush('hooks');
MessagePort.prototype.ref = ref.value;
MessagePort.prototype.unref = unref.value;
delete MessagePort.prototype.on;
print(on);

// The events of a port.
const types = [];
port2.on('message', (v) => types.push(typeof v));
port2.addEventListener('message', (e) => types.push(e.constructor.name, e.data?.n, e.target === port2, e.isTrusted, e.ports.length));
port1.postMessage({ n: 1 });
port2.emit('message', 5);
print(types.splice(0).join());
port2.emit('custom', 5);
port2.addEventListener('custom', (e) => types.push(e.constructor.name, e.detail));
port2.emit('custom', 6);
print(types.splice(0).join());
const hybrid = Symbol.for('nodejs.internal.kHybridDispatch');
setImmediate(() => setImmediate(() => {
  print(types.splice(0).join());
  // A port with no EventTarget calls `onmessage` with a plain object.
  Object.defineProperty(port2, hybrid, { value: undefined, configurable: true });
  Object.defineProperty(port2, 'onmessage', { value(e) { print(e.constructor.name, Object.keys(e).join(), e.data, e.type, e.ports.length, this === port2, new e.constructor(1, 2, 3, 4).ports); }, configurable: true });
  port1.postMessage('plain');
  setImmediate(() => setImmediate(() => {
    delete port2[hybrid];
    delete port2.onmessage;
    port2[hybrid] = function(...a) { print('hybrid', a.length, a[0], a[1], a[2], typeof this[Symbol.for('nodejs.internal.kCurrentlyReceivingPorts')]); delete this[hybrid]; };
    const moved = new MessageChannel();
    port1.postMessage('own', [moved.port1]);
    setImmediate(() => setImmediate(close));
  }));
}));

function close() {
  const { inspect } = require('util');
  print(inspect(MessagePort.prototype).startsWith('Object [MessagePort]') || inspect(MessagePort.prototype).slice(0, 30));
  port1.once('close', (...a) => print('close', a.length, a[0]?.constructor?.name));
  port1.addEventListener('close', (e) => print('close', e.type, e.constructor.name, e instanceof Event, e.isTrusted, Object.getPrototypeOf(e.constructor) === Event));
  port1.close(function(...a) { print('callback', a.length, this === port1); });
  print(port1.hasRef());
  setImmediate(() => setImmediate(() => { print(port1.hasRef(), String(port1.postMessage(1)), String(port1.close()), receiveMessageOnPort(port1)); channels(); }));
}

function channels() {
  const a = new BroadcastChannel({ toString: () => 'name' }), b = new BroadcastChannel('name');
  print(a.name, Object.getOwnPropertySymbols(a).map(String).join());
  const handle = Object.getOwnPropertySymbols(b).find((s) => String(s) === 'Symbol(kHandle)');
  print(getEventListeners(b[handle], 'message').map((l) => `${l.name} ${l.length} ${typeof l.prototype}`).join(), b[handle].hasRef());
  b.onmessage = (e) => { print(e.constructor.name, e.data, e.target === b, e.ports.length); };
  b.dispatchEvent = function(e) { print('dispatch', e.type); return EventTarget.prototype.dispatchEvent.call(this, e); };
  a.postMessage('to b');
  show('postMessage', () => a.postMessage());
  show('postMessage', () => a.postMessage(() => {}));
  print(a.ref() === a, a.unref() === a);
  setImmediate(() => setImmediate(() => {
    b[handle].off = function(...x) { print('off', x[0], x[1].name); return Object.getPrototypeOf(Object.getPrototypeOf(this)).off.apply(this, x); };
    print(String(b.close()), String(b.close()), b[handle], b.ref() === b);
    show('closed', () => b.postMessage(1));
    show('closed', () => b.postMessage());
    print(require('util').inspect(b), require('util').inspect(a, { depth: -1 }));
    a.close();
  }));
}

// The channel calls ref and unref of its port by their names.
const broken = new BroadcastChannel('broken');
const inner = broken[Object.getOwnPropertySymbols(broken).find((s) => s.description === 'kHandle')];
Object.defineProperty(inner, 'ref', { configurable: true, value: 5 });
Object.defineProperty(inner, 'unref', { configurable: true, value: undefined });
show('ref', () => broken.ref());
show('unref', () => broken.unref());
delete inner.ref;
delete inner.unref;
// Each read of the port is a step.
const place = Object.getOwnPropertySymbols(broken).find((s) => s.description === 'kHandle');
Object.defineProperty(broken, place, { configurable: true, get() { log.push('get'); return inner; }, set(v) { log.push(`set ${v}`); } });
for (const run of [() => broken.ref(), () => broken.unref(), () => broken.postMessage(1), () => broken.close(), () => receiveMessageOnPort(broken)]) {
  show('handle', () => typeof run());
  flush('handle');
}
inner.close();

// The functions that node writes with `function` have a `this` of their own behind `new`.
const plainPort = new MessageChannel().port1;
const symbolOf = (text) => { for (let o = plainPort; o; o = Object.getPrototypeOf(o)) for (const s of Object.getOwnPropertySymbols(o)) if (s.description === text) return s; };
const kinds = (v) => `${typeof v} ${Object.getPrototypeOf(Object(v))?.constructor?.name} ${v instanceof MessagePort}`;
for (const [key, ...args] of [
  [symbolOf('kNewListener'), 1, 'other'], [symbolOf('kNewListener'), 5, 'message'], [symbolOf('kRemoveListener'), 1, 'other'],
  [symbolOf('kCreateEvent'), 1, 'other'], [symbolOf('kCreateEvent'), 1, 'message'], [symbolOf('oninit')], [symbolOf('handle_onclose')],
  [symbolOf('nodejs.util.inspect.custom')], ['close'], ['close', f], ['hasRef'],
])
  show(`new ${String(key)}`, () => kinds(new plainPort[key](...args)));
for (const l of [...getEventListeners(plainPort, 'newListener'), ...getEventListeners(plainPort, 'removeListener')]) show('new hook', () => kinds(new l('other')));
show('new receive', () => kinds(new receiveMessageOnPort(plainPort)));
show('subclass', () => kinds(new (class extends plainPort[symbolOf('kNewListener')] {})(1, 'other')));
// The size of a hook goes through `size - 1`.
for (const size of [5n, '1', '5', { valueOf: () => 5 }, Symbol('s')])
  for (const type of ['message', 'other']) show(`size ${typeof size}`, () => { plainPort[symbolOf('kNewListener')](size, type); return plainPort.hasRef(); });
// A count or a limit of a program is compared as `>` does it.
for (const count of [5n, 0n, '1', 'x', undefined, { valueOf: () => 2n }, Symbol('s')]) {
  plainPort.listenerCount = () => count;
  show(`emit ${typeof count}`, () => plainPort.emit('nobody'));
}
delete plainPort.listenerCount;
for (const max of [1n, 0n, '1', { valueOf: () => 1n }]) {
  plainPort[symbolOf('events.maxEventTargetListeners')] = max;
  plainPort[symbolOf('events.maxEventTargetListenersWarned')] = false;
  plainPort.on('two', () => {}).on('two', () => {});
  show(`max ${typeof max}`, () => plainPort[symbolOf('events.maxEventTargetListenersWarned')]);
  plainPort.removeAllListeners('two');
}
plainPort.close();

// The options `null` make no duplicate (web/target_steps.js): both listeners count, and the port stays referenced
// until the last one goes.
const nullPort = new MessageChannel().port1;
const counted = (...a) => log.push(a.length);
const stateOf = () => `${nullPort.hasRef()} ${nullPort.listenerCount('message')}`;
for (const [one, two] of [[null, null], [undefined, null], ['on', null], [null, 'on'], [null, undefined]]) {
  for (const o of [one, two]) {
    if (o === 'on') nullPort.on('message', counted);
    else nullPort.addEventListener('message', counted, o);
  }
  log.push(stateOf());
  nullPort.emit('message', 1);
  for (let k = 0; k < 2; k++) { nullPort.off('message', counted, null); log.push(stateOf()); }
  flush(`${one} ${two}`);
}

// `on` and `once` give a literal to `addEventListener`, which reads the receiver first: a getter `constructor` that puts an
// option on `Object.prototype` there is in time for it.
const { constructor } = nullPort;
const optional = ['once', 'capture', 'passive', 'signal'];
for (const method of ['on', 'once']) {
  for (const when of [1, 2, 3]) {
    for (const name of [...optional, 'all']) {
      let reads = 0;
      const put = (key) => Object.defineProperty(Object.prototype, key, { configurable: true, get() { log.push(key); return key !== 'signal'; } });
      Object.defineProperty(nullPort, 'constructor', { configurable: true, get() { if (++reads === when) (name === 'all' ? optional : [name]).forEach(put); return constructor; } });
      let error = 'fine';
      try { nullPort[method]('q', counted); } catch (e) { error = `${e.name} ${e.code}`; } finally { for (const key of optional) delete Object.prototype[key]; delete nullPort.constructor; }
      const [l] = [nullPort.emit('q', 1), nullPort.emit('q', 1)].map(String);
      nullPort.removeEventListener('q', counted, { capture: true });
      nullPort.removeEventListener('q', counted);
      flush(`${method} ${when} ${name} ${error} ${reads} ${l}`);
    }
  }
}
nullPort.close();
