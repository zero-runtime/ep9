// The methods of Buffer.prototype for one encoding (asciiSlice .. utf8Write), swap16, swap32, swap64 and Buffer.copyBytesFrom.
// node: 24.22.1
// stress-every: 17
'use strict';
const P = Buffer.prototype, names = ['ascii', 'base64', 'base64url', 'latin1', 'hex', 'ucs2', 'utf8']; let log = [];
const show = (v) => (typeof v === 'string' ? JSON.stringify(v) : ArrayBuffer.isView(v) ? `${v.constructor.name} ${Buffer.from(v.buffer, v.byteOffset, v.byteLength).toString('hex')}` : String(v));
const texts = [], run = (name, f) => { log = []; let r; try { r = show(f()); } catch (e) { const t = `${e.name} ${e.code}: ${e.message} [${Object.keys(e)}]`; const i = texts.indexOf(t); r = i < 0 ? `E${texts.push(t)} = ${t}` : `E${i + 1}`; } console.log(`${name}: ${r}${log.length ? ` <${log}>` : ''}`); };
const val = (v, name) => ({ valueOf() { log.push(name); return v; } }), word = (v) => (typeof v === 'symbol' ? 'symbol' : typeof v === 'bigint' ? `${v}n` : Object.is(v, -0) ? '-0' : v && typeof v === 'object' ? 'object' : String(v));
const b = Buffer.from('68c3a96c6cf09f98806fff80', 'hex');
for (const n of names) for (const [s, e] of [[], [1], [1, 3], [2, 9], [0, 12], [0, 13], [12, 12], [12, 13], [13, 13], [13], [5, 2], [-1], [0, -1], [-0.5, 2.9], [NaN, 3], ['1', '4'], [null, null], [1n], [0, 1n], [Symbol('s')], [val(1, 's'), val(4, 'e')], [1e300], [0, 1e300]]) run(`${n}Slice ${word(s)} ${word(e)}`, () => b[`${n}Slice`](s, e));
for (const n of names) for (const [name, v] of [['Uint16Array', new Uint16Array([0x4142, 0x4344])], ['DataView', new DataView(new ArrayBuffer(3))], ['empty', new Uint8Array(0)], ['Array', [1, 2]], ['string', 'abc'], ['undefined', undefined], ['shared', new Uint8Array(new SharedArrayBuffer(4))]]) run(`${n}Slice of ${name}`, () => P[`${n}Slice`].call(v, 0, 2));
const values = { ascii: 'h\u00e9y\u0142', latin1: 'h\u00e9y\u0142', utf8: 'h\u00e9\u20ac\ud83d\ude00', ucs2: 'h\u00e9\ud83d\ude00', hex: '0102fg05', base64: 'AQIDBAUG', base64url: '-_-_AQID' };
for (const n of names) {
  const text = values[n];
  for (const [at, len] of [[], [2], [2, 3], [0, 0], [5], [6], [7], [8], [0, 7], [0, 99], [-1], [0, -1], [1.7, 2.9], [NaN], [1, NaN], ['1', '2'], [null, 3], [1n], [1, 2n], [Symbol('s')], [val(1, 'at'), val(4, 'len')], [undefined, 3], [2 ** 40]]) run(`${n}Write ${word(at)} ${word(len)}`, () => { const c = Buffer.alloc(7); const r = c[`${n}Write`](text, at, len); return `${r} ${c.toString('hex')}`; });
  for (const v of [undefined, 5, null, {}, Buffer.from('ab')]) run(`${n}Write of ${word(v)}`, () => Buffer.alloc(3)[`${n}Write`](v));
  for (const [name, v] of [['Uint16Array', new Uint16Array(4)], ['DataView', new DataView(new ArrayBuffer(3))], ['empty', new Uint8Array(0)], ['Array', [1, 2]], ['string', 'abc'], ['undefined', undefined], ['object', { byteLength: 9 }], ['shared', new Uint8Array(new SharedArrayBuffer(4))]]) run(`${n}Write to ${name}`, () => { const r = P[`${n}Write`].call(v, text, 0, 2); return `${r} ${show(v)}`; });
}
// A conversion takes bytes away: only the bytes that are left are read or written (node writes behind them).
for (const n of names) for (const at of [1, 5]) run(`${n} and a resize, at ${at}`, () => { const ab = new ArrayBuffer(8, { maxByteLength: 8 }), c = Buffer.from(ab); c.fill('abcdefgh'); const cut = () => ({ valueOf() { ab.resize(3); return at; } }); const w = (() => { try { return c[`${n}Write`](values[n], cut()); } catch (e) { return `${e.code} ${e.message}`; } })(); const left = c.toString('latin1'); ab.resize(8); return `${w} ${left} ${c[`${n}Slice`](cut()).slice(0, 2)}`; });
// swap16, swap32, swap64: the bytes of a Buffer, the elements of another short TypedArray, the bytes of a long one.
const items = (T, n) => T.from({ length: n }, (_, i) => (T.name[0] === 'B' ? BigInt(i * 257 + 1) : i * 257 + 1));
for (const k of ['swap16', 'swap32', 'swap64']) {
  for (const n of [0, 1, 2, 4, 6, 8, 16, 32, 40, 48, 56, 64, 72]) run(`${k} ${n}`, () => { const c = Buffer.from(items(Uint8Array, n)); const r = c[k](); return r === c ? c : 'another'; });
  for (const [T, n] of [[Uint16Array, 8], [Uint16Array, 32], [Uint16Array, 40], [Uint16Array, 48], [Float64Array, 8], [BigInt64Array, 8], [Uint8ClampedArray, 16], [Int8Array, 3]]) run(`${k} ${T.name} ${n}`, () => P[k].call(items(T, n)));
  for (const v of [undefined, null, 5, 'abcdefgh', [1, 2], {}, new DataView(new ArrayBuffer(8))]) run(`${k} of ${v === undefined || v === null || typeof v !== 'object' ? v : v.constructor.name}`, () => P[k].call(v));
  run(`${k} shared`, () => Buffer.from(new SharedArrayBuffer(64), 0, 48).fill('abcdefgh')[k]()); run(`${k} own length`, () => Object.defineProperty(Buffer.from('abcdefgh'), 'length', { value: 3 })[k]());
}
{ const long = Buffer.alloc(40000, 'abcdefgh'); console.log(long.swap64().toString('latin1') === 'hgfedcba'.repeat(5000), Buffer.from(new SharedArrayBuffer(40000)).fill('ab').swap16().toString('latin1') === 'ba'.repeat(20000)); }
// Buffer.copyBytesFrom
const u16 = new Uint16Array([0x4142, 0x4344, 0x4546, 0x4748]);
for (const [s, n] of [[], [1], [1, 2], [0, 0], [3, 9], [4], [9], [0, 9], [-1], [0, -1], [1.5], [0, 1.5], ['1'], [0, '1'], [null], [0, null], [NaN], [2 ** 53], [1, 2 ** 53 - 1], [0, Infinity]]) run(`copyBytesFrom ${word(s)} ${word(n)}`, () => Buffer.copyBytesFrom(u16, s, n));
for (const v of [undefined, null, 5, 'abc', [1], new ArrayBuffer(3), new DataView(new ArrayBuffer(3)), {}]) run(`copyBytesFrom of ${v && typeof v === 'object' ? v.constructor.name : v}`, () => Buffer.copyBytesFrom(v));
run('copyBytesFrom, nothing', () => Buffer.copyBytesFrom(new Uint8Array(0), 'x')); run('copyBytesFrom, a part', () => Buffer.copyBytesFrom(new BigInt64Array(new ArrayBuffer(40), 8, 3).fill(258n), 1, 1));
{ const from = new Uint8Array([1, 2, 3]), c = Buffer.copyBytesFrom(from); from[0] = 9; console.log(show(c), c.buffer !== from.buffer, c.buffer === Buffer.from('a').buffer, Buffer.copyBytesFrom(new Uint8Array(40000)).buffer.byteLength, c instanceof Buffer); }
