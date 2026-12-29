// The members of Readable, Readable.prototype, Readable instances, and Readable getter/setter
// behavior (including custom and missing _readableState) compared with Node 24.22.1.
'use strict';

const Stream = require('node:stream');
const { Readable, Writable } = Stream;
const { ReadableState } = Readable;

// Pre-existing M4 omissions outside ep9's Readable surface.
const SKIP_READABLE = new Set(['_fromList', 'fromWeb', 'toWeb']);
const SKIP_PROTO = new Set([
  'compose',
  'drop',
  'filter',
  'flatMap',
  'map',
  'take',
  'every',
  'forEach',
  'reduce',
  'toArray',
  'some',
  'find',
  'Symbol(Stream.toAsyncStreamable)',
]);
const SKIP_FN_OWN = new Set(['_fromList', 'fromWeb', 'toWeb']);

const keysOf = (o, skip) => Reflect.ownKeys(o).filter((k) => !skip || !skip.has(String(k)));

function describe(v) {
  if (typeof v !== 'function') return v === null ? 'null' : typeof v === 'object' ? 'object' : String(v);
  let kind = 'function';
  try {
    Reflect.construct(Object, [], v);
  } catch {
    kind = 'no constructor';
  }
  const ownKeys = Reflect.ownKeys(v).map(String).filter((s) => !SKIP_FN_OWN.has(s));
  return `${kind} "${v.name}" ${v.length} [${ownKeys.join()}]`;
}

function members(label, o, skip) {
  console.log(`-- ${label}`);
  const defHwm = Stream.getDefaultHighWaterMark(false);
  for (const k of keysOf(o, skip)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const flags = `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`;
    const val = 'value' in d
      ? (k === 'highWaterMark' && d.value === defHwm ? 'DEFAULT_HWM' : describe(d.value))
      : `get ${describe(d.get)} set ${describe(d.set)}`;
    console.log(String(k), flags, val);
  }
}

members('Readable', Readable, SKIP_READABLE);
members('Readable.prototype', Readable.prototype, SKIP_PROTO);

const r = new Readable({ read() {} });
members('new Readable()', r);
members('r._events', r._events);
members('r._readableState', r._readableState);

const rEnc = new Readable({ encoding: 'utf8', read() {} });
members('rEnc._readableState', rEnc._readableState);

console.log(
  'identities',
  Object.getPrototypeOf(Readable) === Stream,
  Object.getPrototypeOf(Readable.prototype) === Stream.prototype,
  Readable.ReadableState === ReadableState,
  Readable.prototype.addListener === Readable.prototype.on,
  Readable.prototype.off === Readable.prototype.removeListener,
  Readable.prototype._undestroy === Writable.prototype._undestroy,
  Readable.prototype.destroy !== Writable.prototype.destroy,
  Object.getPrototypeOf(r._events) === Object.prototype,
  Reflect.ownKeys(r._events).join(','),
);

// Getter/setter behavior on missing _readableState (which throw vs return fallback)
const bare = Object.create(Readable.prototype);
const getters = [
  'readable', 'readableDidRead', 'readableAborted', 'readableHighWaterMark',
  'readableBuffer', 'readableFlowing', 'readableLength', 'readableObjectMode',
  'readableEncoding', 'errored', 'closed', 'destroyed', 'readableEnded',
];
for (const g of getters) {
  try {
    console.log('bare', g, bare[g]);
  } catch (e) {
    console.log('bare', g, 'ERR:' + e.name);
  }
}
bare.readable = false;
bare.readableFlowing = true;
bare.destroyed = true;
console.log('bare-after-set', bare.readable, bare.destroyed);

// Custom non-ReadableState _readableState (exercises slow fallback outside short_getter)
const custom = Object.create(Readable.prototype);
custom._readableState = {
  readable: true,
  dataEmitted: 'yes',
  highWaterMark: 77,
  buffer: ['x'],
  flowing: 'flow',
  length: 9,
  objectMode: 'om',
  encoding: 'hex',
  errored: 'e1',
  closed: 'cl',
  destroyed: false,
  errorEmitted: false,
  endEmitted: false,
};
for (const g of getters) {
  console.log('custom', g, JSON.stringify(custom[g]));
}
custom.readable = 0;
custom.readableFlowing = false;
custom.destroyed = 1;
console.log('custom-after-set', custom._readableState.readable, custom._readableState.flowing, custom._readableState.destroyed);

// Extra own property on real ReadableState (breaks RStateLike exact shape -> slow fallback)
const rMut = new Readable({ read() {} });
rMut._readableState.extra = 1;
rMut.push('abc');
console.log('mutated-state', rMut.readable, rMut.readableLength, rMut.readableHighWaterMark === Stream.getDefaultHighWaterMark(false), rMut.readableDidRead, rMut.readableObjectMode, rMut.closed, rMut.destroyed, rMut.readableEnded);

// Shadowing own property and Object.setPrototypeOf on real ReadableState (must bypass short_r_bit)
const rShadow = new Readable({ read() {} });
Object.defineProperty(rShadow._readableState, 'destroyed', { value: true, configurable: true });
console.log('shadow-destroyed', rShadow.destroyed, rShadow.readable);
const rProto = new Readable({ read() {} });
Object.setPrototypeOf(rProto._readableState, { destroyed: true, endEmitted: true, objectMode: true, closed: true });
console.log('proto-swap', rProto.destroyed, rProto.readableEnded, rProto.readableObjectMode, rProto.closed);

// Constructing .constructs() Readable.prototype accessors with `new`
const bufGetter = Object.getOwnPropertyDescriptor(Readable.prototype, 'readableBuffer').get;
const flowSetter = Object.getOwnPropertyDescriptor(Readable.prototype, 'readableFlowing').set;
const madeBuf = new bufGetter();
const madeFlow = new flowSetter(true);
console.log('construct-accessors', madeBuf instanceof bufGetter, madeFlow instanceof flowSetter);
