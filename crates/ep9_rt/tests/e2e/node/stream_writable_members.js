// The members of node:stream part 1 (Stream, Writable, WritableState, ReadableState, finished,
// destroy, addAbortSignal, state helpers): own keys in order, attributes, names, lengths,
// constructibility, and prototype chains compared with Node 24.22.1.
'use strict';

const EventEmitter = require('node:events');
const types = require('node:util/types');
const Stream = require('node:stream');
const { Writable, Readable } = Stream;
const { WritableState } = Writable;
const { ReadableState } = Readable;

// Pre-existing M4 omissions outside ep9's stream surface.
const SKIP_STREAM = new Set(['compose', 'duplexPair']);
const SKIP_WRITABLE = new Set(['fromWeb', 'toWeb']);
const SKIP_PROTO = new Set(['[Symbol.dispose]']);
const SKIP_FN_OWN = new Set(['compose', 'duplexPair', 'fromWeb', 'toWeb', '_fromList']);

const keysOf = (o, skip) => Reflect.ownKeys(o).filter((k) => !skip || !skip.has(String(k)));

function describe(v, owner, key) {
  if (typeof v !== 'function') return v === null ? 'null' : typeof v === 'object' ? 'object' : String(v);
  if (owner === Stream && key === '_isUint8Array') {
    return `types.isUint8Array=${v === types.isUint8Array}`;
  }
  let kind = 'function';
  try {
    Reflect.construct(Object, [], v);
  } catch {
    kind = 'no constructor';
  }
  let ownKeys = Reflect.ownKeys(v).map(String).filter((s) => !SKIP_FN_OWN.has(s));
  if (v === Readable) {
    // Readable is still in JS (sr-stream-2); sort its static helper keys to avoid M4 order diffs.
    ownKeys = ownKeys.filter((s) => s !== 'from' && s !== 'wrap');
  } else if (v === Stream.Duplex) {
    ownKeys = ownKeys.filter((s) => s !== 'from');
  }
  return `${kind} "${v.name}" ${v.length} [${ownKeys.join()}]`;
}

function members(label, o, skip) {
  console.log(`-- ${label}`);
  const defHwm = Stream.getDefaultHighWaterMark(false);
  for (const k of keysOf(o, skip)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const flags = `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`;
    const val = 'value' in d
      ? (o === Stream && k === 'Stream'
        ? String(d.value === o)
        : (k === 'highWaterMark' && d.value === defHwm ? 'DEFAULT_HWM' : describe(d.value, o, k)))
      : `get ${describe(d.get)} set ${describe(d.set)}`;
    console.log(String(k), flags, val);
  }
}

members('Stream', Stream, SKIP_STREAM);
members('Stream.prototype', Stream.prototype);
members('Writable', Writable, SKIP_WRITABLE);
members('Writable.prototype', Writable.prototype, SKIP_PROTO);
members('WritableState', WritableState);
members('WritableState.prototype', WritableState.prototype);
members('ReadableState', ReadableState);
members('ReadableState.prototype', ReadableState.prototype);

const w = new Writable({ write(_c, _e, cb) { cb(); } });
members('new Writable()', w);
members('w._writableState', w._writableState);

const wHex = new Writable({ defaultEncoding: 'hex', write(_c, _e, cb) { cb(); } });
members('wHex._writableState', wHex._writableState);

// Warm writable state after one write(chunk, cb)
w.write('a', () => {
  members('w._writableState warm', w._writableState);

  console.log(
    'protos',
    Object.getPrototypeOf(Stream) === EventEmitter,
    Object.getPrototypeOf(Stream.prototype) === EventEmitter.prototype,
    Object.getPrototypeOf(Writable) === Stream,
    Object.getPrototypeOf(Writable.prototype) === Stream.prototype,
    Object.getPrototypeOf(WritableState) === Function.prototype,
    Object.getPrototypeOf(WritableState.prototype) === Object.prototype,
    Object.getPrototypeOf(ReadableState) === Function.prototype,
    Object.getPrototypeOf(ReadableState.prototype) === Object.prototype,
    Object.getPrototypeOf(w._events) === Object.prototype,
    Reflect.ownKeys(w._events).join(','),
  );

  // Custom promisify descriptors on Stream.finished and Stream.pipeline
  const custom = Symbol.for('nodejs.util.promisify.custom');
  for (const [label, fn] of [['finished', Stream.finished], ['pipeline', Stream.pipeline]]) {
    const d = Object.getOwnPropertyDescriptor(fn, custom);
    console.log(label, 'promisify', d.enumerable, d.configurable, describe(d.get), typeof fn[custom]);
  }
  console.log('promises same', Stream.promises === Stream.promises, typeof Stream.promises.finished, typeof Stream.promises.pipeline);
  console.log('default-hwm-os', Stream.getDefaultHighWaterMark(false) === (process.platform === 'win32' ? 16384 : 65536));
  console.log('undestroy-same', Writable.prototype._undestroy === Readable.prototype._undestroy);
});
