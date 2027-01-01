// stress-every: 50
// node: 24.22.1
// A new stream of node:zlib: its properties in order, for all kinds of options, and after a program changed what the
// constructors use (ep9 makes a stream in one step if nothing did).
const zlib = require('node:zlib');
const { Transform, Duplex } = require('node:stream');
const { EventEmitter } = require('node:events');
const { inspect } = require('node:util');
const TYPES = ['Deflate', 'Inflate', 'Gzip', 'Gunzip', 'DeflateRaw', 'InflateRaw', 'Unzip', 'BrotliCompress', 'BrotliDecompress', 'ZstdCompress', 'ZstdDecompress'];
const value = (v) => (typeof v === 'function' ? `f:${v.name}` : Array.isArray(v) ? `[${v.length}]` : ArrayBuffer.isView(v) ? `${v.constructor.name}(${v.length})` : v && typeof v === 'object' ? '{}' : String(v));
// (each list of keys has a number, and is printed once)
const lists = [];
const show = (s) => {
  const keys = Reflect.ownKeys(s);
  const list = keys.map(String).join(' ');
  if (!lists.includes(list)) print(`keys ${lists.push(list) - 1}: ${list}`);
  return `${lists.indexOf(list)}: ${keys.map((k) => value(s[k])).join()}`;
};
// (the default is 16 KiB on Windows)
const mark = (n) => (process.platform === 'win32' && n === 16384 ? 65536 : n);
const state = (s) => [mark(s.readableHighWaterMark), mark(s.writableHighWaterMark), s.readableObjectMode, s.writableObjectMode, s.readableEncoding, s.allowHalfOpen, s._readableState.autoDestroy, s._writableState.emitClose, s.listenerCount('prefinish'), Object.keys(s._events).join('+')].join();
const err = (e) => `${e.name} ${e.code} ${e.message}`;
const t = (what, f) => { try { const s = f(); if (what.includes('_construct')) s.on('error', (e) => print(what, 'error', e.message)); print(what, typeof s === 'object' && s ? `${show(s)} | ${state(s)}` : s); } catch (e) { print(what, err(e)); } };

for (const type of TYPES) t(type, () => zlib[`create${type}`]());
const options = [{}, { level: 9, windowBits: 10, memLevel: 1, strategy: 2 }, { chunkSize: 100, flush: 2, finishFlush: 2, info: 'yes', maxOutputLength: 77, rejectGarbageAfterEnd: true }, { highWaterMark: 5 }, { highWaterMark: 0 },
  { readableHighWaterMark: 7, writableHighWaterMark: 8 }, { readableObjectMode: true }, { objectMode: true }, { writableObjectMode: 1 }, { encoding: 'utf8' }, { autoDestroy: false }, { emitClose: false }, { allowHalfOpen: false }, { readable: false }, { transform() {} },
  { flush() {} }, { write() {}, final() {} }, { construct(cb) { cb(); } }, { captureRejections: true }, { decodeStrings: false, defaultEncoding: 'latin1' }, { params: {} }, { params: { 1: 5 } }, { dictionary: Buffer.from('abc') }, { highWaterMark: -1 },
  { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9, level: 1 }, { windowBits: 8 }, { level: undefined, chunkSize: undefined }, { 5: 1, level: 2 }, Object.create({ level: 3 }), Object.create(null, { level: { value: 4, enumerable: true } }), Object.create(null, { level: { value: 4 } }), null, 0, '', 'abc', 5, true, [1], () => {}, Object.freeze({ windowBits: 8 })];
for (const type of ['Gzip', 'DeflateRaw', 'BrotliCompress', 'ZstdDecompress']) {
  for (const o of options) {
    const shown = inspect(o).replace(/\s+/g, ' ');
    t(`${type} ${shown}`, () => zlib[`create${type}`](o));
  }
}
// The reads of the options, in order.
for (const type of ['Gzip', 'BrotliCompress', 'ZstdCompress']) {
  const reads = [];
  const o = new Proxy({ level: 3 }, { get(x, k, r) { reads.push(String(k)); return Reflect.get(x, k, r); }, ownKeys(x) { reads.push('keys'); return Reflect.ownKeys(x); }, has(x, k) { reads.push(`has ${String(k)}`); return k in x; }, set(x, k, v) { reads.push(`set ${String(k)}`); x[k] = v; return true; } });
  t(type, () => new zlib[type](o));
  print(reads.filter((x) => !x.startsWith('has')).join());
}

// What a program can change.
const Zlib = Object.getPrototypeOf(zlib.Gzip);
const Base = Object.getPrototypeOf(Zlib);
const log = [];
const change = (what, apply) => {
  const undo = apply();
  for (const type of ['Gzip', 'ZstdCompress']) { t(`${what}: ${type}`, () => zlib[`create${type}`]({ level: 2 })); t(`${what}, none: ${type}`, () => new zlib[type]()); }
  print(what, 'log', log.splice(0).join(' '));
  undo();
};
const patch = (o, key, d) => () => { const old = Object.getOwnPropertyDescriptor(o, key); Object.defineProperty(o, key, { configurable: true, ...d }); return () => (old ? Object.defineProperty(o, key, old) : delete o[key]); };
const note = (o, key) => { const f = o[key]; return patch(o, key, { writable: true, value(...args) { log.push(`${key}(${args.map(value)})${this && typeof this === 'object' ? Reflect.ownKeys(this).length : ''}`); return Reflect.apply(f, this, args); } }); };
const setter = (o, key) => patch(o, key, { get() { log.push(`get ${String(key)}`); return undefined; }, set(v) { log.push(`set ${String(key)} ${value(v)}`); } });
change('Object.prototype.level', patch(Object.prototype, 'level', { value: 7, writable: true }));
change('Object.prototype.chunkSize', patch(Object.prototype, 'chunkSize', { get() { log.push('chunkSize'); return 99; } }));
change('Object.prototype.highWaterMark', patch(Object.prototype, 'highWaterMark', { value: 3, writable: true }));
change('EventEmitter.prototype.on', note(EventEmitter.prototype, 'on'));
change('Base.prototype.on', note(Base.prototype, 'on'));
change('Buffer.allocUnsafe', note(Buffer, 'allocUnsafe'));
change('Base.prototype._info', setter(Base.prototype, '_info'));
change('Zlib.prototype._handle', setter(Zlib.prototype, '_handle'));
change('Gzip.prototype.bytesWritten', setter(zlib.Gzip.prototype, 'bytesWritten'));
change('Transform.prototype._chunkSize', setter(Transform.prototype, '_chunkSize'));
change('Duplex.prototype._outOffset', setter(Duplex.prototype, '_outOffset'));
change('Zlib.prototype._construct', patch(Zlib.prototype, '_construct', { value(cb) { log.push('construct'); cb(); } }));
change('Gzip[Symbol.hasInstance]', patch(zlib.Gzip, Symbol.hasInstance, { value() { log.push('hasInstance'); return true; } }));
change('Base.prototype._events', patch(Base.prototype, '_events', { writable: true, value: { mine: 1 } }));
change('setPrototypeOf(Gzip.prototype)', () => { const old = Object.getPrototypeOf(zlib.Gzip.prototype); Object.setPrototypeOf(zlib.Gzip.prototype, Object.create(old, { extra: { value: 5 } })); return () => Object.setPrototypeOf(zlib.Gzip.prototype, old); });
{
  const old = zlib.Gzip.prototype;
  zlib.Gzip.prototype = Object.create(old, { constructor: { value: zlib.Gzip }, mine: { value: 5 } });
  const s = new zlib.Gzip();
  print('another prototype', s.mine, s instanceof zlib.Gzip, show(s));
  zlib.Gzip.prototype = old;
}
class Below extends zlib.Gzip { constructor(o) { super(o); this.x = 1; } }
t('class', () => new Below({ level: 1 }));
t('Reflect.construct', () => Reflect.construct(zlib.Gzip, [{ level: 1 }], Below));
t('new.target of another chain', () => Reflect.construct(zlib.Gzip, [{ level: 1 }], class {}));
t('as before', () => zlib.createGzip({ level: 2 }));
// Bytes through streams of both ways, side by side.
(async () => {
  const text = Buffer.alloc(40000, 'abcdefgh ijk ');
  for (const o of [{ level: 3 }, { get level() { return 3; } }]) {
    const g = zlib.createGzip(o);
    g.end(text);
    const parts = [];
    for await (const x of g.pipe(zlib.createGunzip(o))) parts.push(x);
    print(Buffer.concat(parts).equals(text), g._closed, g.bytesWritten, Reflect.ownKeys(g).length);
  }
})();
