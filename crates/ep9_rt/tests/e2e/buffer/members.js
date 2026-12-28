// The members of node:buffer and node:string_decoder: keys in order, attributes, name, length, prototype and form of each
// function, and `new` of a function of the old kind. (node has 3 more exports: Blob, File, resolveObjectURL.)
// node: 24.22.1
// stress-every: 7
'use strict';
const has = {
  exports: 'Buffer SlowBuffer transcode isUtf8 isAscii kMaxLength kStringMaxLength btoa atob constants INSPECT_MAX_BYTES'.split(' '),
  Buffer: 'length name prototype poolSize from copyBytesFrom of alloc allocUnsafe allocUnsafeSlow isBuffer compare isEncoding concat byteLength Symbol(Symbol.species) Symbol(kIsEncodingSymbol)'.split(' '),
};
const constructs = (f) => { try { Reflect.construct(Object, [], f); return 'new'; } catch { return 'no new'; } };
const own = (f) => Reflect.ownKeys(f).filter((k) => k !== 'arguments' && k !== 'caller' && (f !== Buffer || has.Buffer.includes(String(k)))).map(String).join();
const fn = (f) => (f === undefined ? '-' : `${f.name}/${f.length} ${constructs(f)} [${own(f)}] ${Object.getPrototypeOf(f) === Function.prototype}`);
const value = (v) => (typeof v === 'function' ? fn(v) : v !== null && typeof v === 'object' ? 'object' : String(v));
const list = (what, o, names) => {
  for (const k of Reflect.ownKeys(o)) {
    if (names && !names.includes(String(k))) continue;
    const d = Object.getOwnPropertyDescriptor(o, k);
    console.log(what, String(k), 'value' in d ? value(d.value) : `get ${fn(d.get)} set ${fn(d.set)}`, `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`);
  }
};
const b = require('buffer'), s = require('string_decoder'), F = Buffer[Symbol.species], P = Buffer.prototype;
for (const k of has.exports) if (!Object.hasOwn(b, k)) console.log('missing', k);
console.log(Object.keys(b).filter((k) => has.exports.includes(k)).join() === has.exports.join(), b.atob === globalThis.atob, b.btoa === globalThis.btoa, Buffer[Reflect.ownKeys(Buffer).at(-1)] === Buffer.isEncoding);
for (const k of ['transcode', 'isUtf8', 'isAscii', 'SlowBuffer']) console.log(k, fn(b[k]));
console.log(JSON.stringify(has.exports.map((k) => { const d = Object.getOwnPropertyDescriptor(b, k); return [k, typeof b[k], d.writable, d.enumerable, d.configurable, d.get?.name, d.set?.name]; })));
list('constants', b.constants); list('Buffer', Buffer, has.Buffer); list('Buffer.prototype', P); list('FastBuffer', F);
console.log(F.prototype === P, P.constructor === Buffer, Object.getPrototypeOf(F) === Uint8Array, Object.getPrototypeOf(Buffer) === Uint8Array, Object.getPrototypeOf(P) === Uint8Array.prototype, P.inspect === P[Symbol.for('nodejs.util.inspect.custom')], P.toLocaleString === P.toString);
console.log(Object.isExtensible(Buffer), Object.isExtensible(P), Object.isExtensible(b.constants), Object.getPrototypeOf(b) === Object.prototype, String(F).startsWith('class'), String(Buffer).startsWith('function'));
list('string_decoder', s); list('StringDecoder', s.StringDecoder); list('StringDecoder.prototype', s.StringDecoder.prototype); list('decoder', new s.StringDecoder('hex'));
// Each function of the old kind has a `prototype` of its own, whose `constructor` is the function.
for (const f of [Buffer.from, Buffer.alloc, Buffer.isBuffer, P.slice, P.toString, P.write, s.StringDecoder.prototype.write]) { const p = Object.getOwnPropertyDescriptor(f, 'prototype'); console.log(f.name, p.writable, p.enumerable, p.configurable, p.value.constructor === f, Object.keys(p.value).length); }
// `new`: an object result is the result, else a new object of the function.
const isNew = (f, ...a) => { try { const r = Reflect.construct(f, a); console.log(f.name, typeof r, Object.getPrototypeOf(r) === P, Object.getPrototypeOf(r) === f.prototype); } catch (e) { console.log(f.name, e.name, e.code, f === Buffer.of ? '' : e.message); } };
isNew(Buffer.from, 'abc'); isNew(Buffer.alloc, 3); isNew(Buffer.allocUnsafe, 3); isNew(Buffer.allocUnsafeSlow, 3); isNew(Buffer.concat, []); isNew(Buffer.isBuffer, 1); isNew(Buffer.byteLength, 'abc'); isNew(Buffer.isEncoding, 'hex'); isNew(Buffer.compare, P.slice.call(Buffer.from('a')), Buffer.from('b')); isNew(Buffer.of, 1); isNew(P.toString); isNew(P.readUInt8); isNew(P.swap16); isNew(P.asciiSlice); isNew(Buffer.copyBytesFrom, new Uint8Array(2)); isNew(b.isAscii, new Uint8Array(2)); isNew(P.equals, Buffer.from('a')); isNew(P.indexOf, 1); isNew(P.fill, 1); isNew(P.inspect); isNew(s.StringDecoder.prototype.write, 'a');
class Mine { static from = Buffer.from; } console.log(Mine.from('x') instanceof Buffer, Reflect.construct(Buffer.isBuffer, [1], Mine) instanceof Mine);
console.log(new Buffer.from('6162', 'hex'), new Buffer.concat([Buffer.from('a')]));
console.log(Buffer.prototype.inspect.call(new DataView(new ArrayBuffer(4))), Buffer.prototype.inspect.call(new Uint8Array(2)), Buffer.prototype.inspect.call(new Uint16Array([1, 300])));
