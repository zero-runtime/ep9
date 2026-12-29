// Members, own-key order, descriptors, prototype chains, constructibility, non-new calls,
// and Duplex.prototype.destroyed getter/setter behavior compared with Node 24.22.1.
'use strict';

const Stream = require('node:stream');
const promises = require('node:stream/promises');
const consumers = require('node:stream/consumers');
const { Readable, Writable, Duplex, Transform, PassThrough } = Stream;

// Pre-existing M4 omissions outside ep9's Duplex / consumers surface.
const SKIP_DUPLEX = new Set(['from', 'fromWeb', 'toWeb']);
const SKIP_CONSUMERS = new Set(['arrayBuffer', 'blob', 'buffer', 'bytes', 'json']);

const keysOf = (o, skip) => Reflect.ownKeys(o).filter((k) => !skip || !skip.has(String(k)));

function describe(v) {
  if (typeof v !== 'function') return v === null ? 'null' : typeof v === 'object' ? 'object' : String(v);
  let kind = 'function';
  try {
    Reflect.construct(Object, [], v);
  } catch {
    kind = 'no constructor';
  }
  const ownKeys = Reflect.ownKeys(v).map(String).filter((s) => !SKIP_DUPLEX.has(s));
  return `${kind} "${v.name}" ${v.length} [${ownKeys.join()}]`;
}

function members(label, o, skip) {
  console.log(`-- ${label}`);
  for (const k of keysOf(o, skip)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const flags = `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`;
    const val = 'value' in d
      ? describe(d.value)
      : `get ${describe(d.get)} set ${describe(d.set)}`;
    console.log(String(k), flags, val);
  }
}

members('Duplex', Duplex, SKIP_DUPLEX);
members('Duplex.prototype', Duplex.prototype);
members('Transform', Transform);
members('Transform.prototype', Transform.prototype);
members('PassThrough', PassThrough);
members('PassThrough.prototype', PassThrough.prototype);
members('stream/promises', promises);
members('stream/consumers', consumers, SKIP_CONSUMERS);
members('Stream.pipeline', Stream.pipeline);

const d = new Duplex();
const t = new Transform();
const pt = new PassThrough();
members('new Duplex()', d);
members('new Transform()', t);
members('new PassThrough()', pt);

console.log(
  'identities',
  Object.getPrototypeOf(Duplex) === Readable,
  Object.getPrototypeOf(Duplex.prototype) === Readable.prototype,
  Object.getPrototypeOf(Transform) === Duplex,
  Object.getPrototypeOf(Transform.prototype) === Duplex.prototype,
  Object.getPrototypeOf(PassThrough) === Transform,
  Object.getPrototypeOf(PassThrough.prototype) === Transform.prototype,
  Duplex.prototype.write === Writable.prototype.write,
  Duplex.prototype.cork === Writable.prototype.cork,
  Duplex.prototype.uncork === Writable.prototype.uncork,
  Duplex.prototype.setDefaultEncoding === Writable.prototype.setDefaultEncoding,
  Duplex.prototype._write === Writable.prototype._write,
  Duplex.prototype.end === Writable.prototype.end,
  Duplex.prototype.destroy === Writable.prototype.destroy,
  Duplex.prototype.destroy !== Readable.prototype.destroy,
  Object.getOwnPropertyDescriptor(Duplex.prototype, 'writable').get
    === Object.getOwnPropertyDescriptor(Writable.prototype, 'writable').get,
  Object.getOwnPropertyDescriptor(Duplex.prototype, 'writable').set
    === Object.getOwnPropertyDescriptor(Writable.prototype, 'writable').set,
  Object.getOwnPropertyDescriptor(Duplex.prototype, 'writableLength').get
    === Object.getOwnPropertyDescriptor(Writable.prototype, 'writableLength').get,
  Object.getOwnPropertyDescriptor(Duplex.prototype, 'destroyed').get
    !== Object.getOwnPropertyDescriptor(Writable.prototype, 'destroyed').get,
  Stream.promises === promises,
  Stream.pipeline[Symbol.for('nodejs.util.promisify.custom')] === promises.pipeline,
  Stream.finished[Symbol.for('nodejs.util.promisify.custom')] === promises.finished,
  Reflect.ownKeys(d._events).join(','),
  Reflect.ownKeys(pt._events).join(','),
  d._readableState.sync,
  t._readableState.sync,
  pt._readableState.sync,
  pt._eventsCount,
  typeof pt._events.prefinish,
  pt._events.prefinish.name,
  pt._events.prefinish.length,
);

// Non-new constructor calls
console.log(
  'no-new',
  Duplex() instanceof Duplex,
  Transform() instanceof Transform,
  PassThrough() instanceof PassThrough,
);

// Duplex.prototype.destroyed getter/setter edge cases (fast path + slow fallbacks)
const dDesc = Object.getOwnPropertyDescriptor(Duplex.prototype, 'destroyed');
console.log('dest-missing', dDesc.get.call({}));
console.log('dest-only-r', dDesc.get.call({ _readableState: { destroyed: true } }));
console.log('dest-only-w', dDesc.get.call({ _writableState: { destroyed: true } }));
try {
  dDesc.get.call({ _readableState: null, _writableState: null });
  console.log('dest-null', 'NO_ERR');
} catch (e) {
  console.log('dest-null', e.name);
}

// Custom states (falsy non-bool short-circuit + truthy return value)
console.log('dest-custom-falsy', dDesc.get.call({ _readableState: { destroyed: 0 }, _writableState: { destroyed: 'yes' } }));
console.log('dest-custom-truthy', dDesc.get.call({ _readableState: { destroyed: 1 }, _writableState: { destroyed: 'yes' } }));

// Own shadowing property and prototype swap must bypass short_getter
const dShadow = new Duplex();
Object.defineProperty(dShadow._readableState, 'destroyed', { value: true, configurable: true });
Object.defineProperty(dShadow._writableState, 'destroyed', { value: true, configurable: true });
console.log('dest-shadow', dShadow.destroyed);

const dSwap = new Duplex();
Object.setPrototypeOf(dSwap._readableState, { destroyed: true });
Object.setPrototypeOf(dSwap._writableState, { destroyed: true });
console.log('dest-swap', dSwap.destroyed);

// Setter sets both states when both truthy; ignores otherwise
const dSet = new Duplex();
dSet.destroyed = true;
console.log('dest-set-true', dSet._readableState.destroyed, dSet._writableState.destroyed, dSet.destroyed);
dSet.destroyed = false;
console.log('dest-set-false', dSet._readableState.destroyed, dSet._writableState.destroyed, dSet.destroyed);
const bare = Object.create(Duplex.prototype);
bare.destroyed = true;
console.log('dest-set-bare', bare.destroyed);
