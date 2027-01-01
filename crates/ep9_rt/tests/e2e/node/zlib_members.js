// stress-every: 10
// node: 24.22.1
// The names, the classes and the properties of node:zlib.
const zlib = require('node:zlib');
const { Transform } = require('node:stream');
const show = (o, key) => {
  const d = Object.getOwnPropertyDescriptor(o, key);
  const flags = ['writable', 'enumerable', 'configurable'].map((f) => (d[f] ? f[0] : '-')).join('');
  const v = d.get ?? d.value;
  const what = typeof v === 'function' ? `${v.name || "''"}/${v.length}${'prototype' in v ? ' new' : ''}` : typeof v === 'object' ? 'object' : String(v);
  return `${String(key)} ${flags}${d.get ? ' get' : ''} ${what}`;
};
print(Object.keys(zlib).join(' '));
for (const key of Reflect.ownKeys(zlib)) print(show(zlib, key));
print(Object.isFrozen(zlib.codes), Object.getPrototypeOf(zlib.constants), Object.keys(zlib.constants).length);
print(JSON.stringify(zlib.constants));
print(JSON.stringify(zlib.codes));

const line = (f) => {
  const all = [];
  for (; f && f !== Function.prototype; f = Object.getPrototypeOf(f)) all.push(f === Transform ? 'Transform!' : f.name);
  return all.slice(0, all.indexOf('Transform!') + 1).join(' < ');
};
const seen = new Set();
for (const name of ['Deflate', 'Inflate', 'Gzip', 'Gunzip', 'DeflateRaw', 'InflateRaw', 'Unzip', 'BrotliCompress', 'BrotliDecompress', 'ZstdCompress', 'ZstdDecompress']) {
  const c = zlib[name];
  const s = zlib[`create${name}`]();
  print(line(c), s instanceof c, s instanceof Transform, s.constructor === c, Object.prototype.toString.call(s));
  print(' ', Reflect.ownKeys(s).filter((k) => typeof k === 'string' && k.startsWith('_') && !/^_(events|readable|writable)/.test(k)).join(' '));
  print(' ', s._chunkSize, s._defaultFlushFlag, s._finishFlushFlag, s._defaultFullFlushFlag, s._info, s._maxOutputLength, s._level, s._strategy, s._mode, s._rejectGarbageAfterEnd, s._closed, s.bytesWritten);
  print(' ', s._outBuffer.length, s._outOffset, s._writeState.constructor.name, s._writeState.length, typeof s._handle.write, typeof s._handle.writeSync, typeof s._handle.close, typeof s._handle.reset, typeof s._handle.params);
  for (let p = c; p !== Transform; p = Object.getPrototypeOf(p)) {
    if (seen.has(p)) continue;
    seen.add(p);
    print(' ', p.name, p.length, Reflect.ownKeys(p.prototype).map((k) => show(p.prototype, k)).join(', '));
  }
}
const t = (f) => { try { print(f()); } catch (e) { print(e.name, e.code, e.message); } };
t(() => zlib.ZstdCompress());
t(() => new zlib.gzip('x', () => {}) instanceof zlib.gzip);
t(() => (zlib.constants = 1, zlib.constants === 1));
t(() => { 'use strict'; zlib.codes.Z_OK = 5; });
t(() => Object.keys(zlib.Gzip.prototype).join());

// crc32
for (const [data, start] of [['hello world'], ['h\u00e9llo \u4e2d \ud83d\ude00'], ['\ud800'], [''], ['world', zlib.crc32('hello ')], [Buffer.from('hello world')],
  [new Uint16Array([1, 2, 3])], [new DataView(new ArrayBuffer(9), 2, 5)], [new Uint8Array(new SharedArrayBuffer(4))], ['a', 0xffffffff], ['a', -0], ['x'.repeat(70000)]]) t(() => zlib.crc32(data, start));
for (const args of [[], [1], [null], [new ArrayBuffer(3)], ['a', -1], ['a', 2 ** 32], ['a', 1.5], ['a', '1'], ['a', null], ['a', NaN], [{}]]) t(() => zlib.crc32(...args));
