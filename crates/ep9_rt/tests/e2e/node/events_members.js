// The members of node:events: own keys in order, attributes, names, lengths and prototypes, as node says; and a
// function of the module in `error.stack` is the line `at <function> (node:<module>)`.
'use strict';

const EventEmitter = require('events');

// (ep9 has no node:async_hooks yet)
const names = (o) => Reflect.ownKeys(o).filter((k) => k !== 'EventEmitterAsyncResource');

function describe(v) {
  if (typeof v !== 'function') return typeof v === 'object' ? 'object' : String(v);
  let kind = 'function';
  try {
    Reflect.construct(Object, [], v);
  } catch {
    kind = 'no constructor';
  }
  return `${kind} "${v.name}" ${v.length} [${names(v).map(String).join()}]`;
}

function members(name, o) {
  console.log(`-- ${name}`);
  for (const k of names(o)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const flags = `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`;
    const value = 'value' in d ? describe(d.value) : `get ${describe(d.get)} set ${describe(d.set)}`;
    console.log(String(k), flags, o === EventEmitter && k === 'EventEmitter' ? d.value === o : value);
  }
}
members('EventEmitter', EventEmitter);
members('EventEmitter.prototype', EventEmitter.prototype);
members('an emitter', new EventEmitter());
members('a prototype of a function', EventEmitter.prototype.on.prototype);

console.log(Object.getPrototypeOf(EventEmitter) === Function.prototype,
            Object.getPrototypeOf(EventEmitter.prototype) === Object.prototype,
            EventEmitter.prototype.addListener === EventEmitter.prototype.on,
            EventEmitter.prototype.off === EventEmitter.prototype.removeListener,
            EventEmitter.captureRejectionSymbol === Symbol.for('nodejs.rejection'),
            EventEmitter.errorMonitor.description,
            require('node:events') === EventEmitter);
console.log(Object.prototype.toString.call(EventEmitter), Object.prototype.toString.call(new EventEmitter()),
            new EventEmitter() instanceof EventEmitter);

// The class is an old function: a call is `init` for its receiver.
{
  const o = { __proto__: EventEmitter.prototype };
  console.log(EventEmitter.call(o), Reflect.ownKeys(o).map(String).join());
  class Sub extends EventEmitter {}
  console.log(new Sub().constructor === Sub, Object.keys(new Sub()).join());
  console.log(Object.getPrototypeOf(Reflect.construct(EventEmitter, [], Sub)) === Sub.prototype);
}

function lines(name, f) {
  try {
    f();
    console.log(name, 'no throw');
  } catch (e) {
    // The frames of helpers in node's files are different, the one of the called function is not.
    const at = e.stack.split('\n').filter((l) => l.startsWith('    at ')).map((l) => l.replace(/:\d+:\d+\)$/, ')'));
    const user = at.findIndex((l) => l.includes('events_members.js'));
    console.log(`${name}: ${e.name} ${e.code} |${at[user - 1]}`);
  }
}
const e = new EventEmitter();
lines('on', () => e.on('a', 5));
lines('addListener', () => e.addListener('a', 5));
lines('once', () => e.once('a', 5));
lines('off', () => e.off('a', 5));
lines('prependListener', () => e.prependListener('a', 5));
lines('emit', () => e.emit('error', 5));
lines('setMaxListeners', () => e.setMaxListeners(-1));
lines('static on', () => EventEmitter.on(e, 'a', 5));
lines('static setMaxListeners', () => EventEmitter.setMaxListeners(-1));
lines('static setMaxListeners of another object', () => ({ other: EventEmitter.setMaxListeners }).other(-1));
lines('getEventListeners', () => EventEmitter.getEventListeners({}, 'a'));
lines('getMaxListeners', () => EventEmitter.getMaxListeners({}));
lines('static listenerCount', () => EventEmitter.listenerCount({}, 'a'));
lines('addAbortListener', () => EventEmitter.addAbortListener());
