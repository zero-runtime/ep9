// The steps of the methods that read or write one number, for a program that sees them: the order of the reads and conversions, a
// receiver that is no view of bytes, a view that loses bytes while a value is converted.
// node: 24.22.1
// stress-every: 23
'use strict';
const P = Buffer.prototype; let log = [];
const show = (v) => (typeof v === 'bigint' ? `${v}n` : Object.is(v, -0) ? '-0' : typeof v === 'string' ? JSON.stringify(v) : Array.isArray(v) ? `[${v.map(show)}]` : ArrayBuffer.isView(v) ? `${v.constructor.name}[${Array.from(v.buffer ? new Uint8Array(v.buffer) : [])}]` : v && typeof v === 'object' ? JSON.stringify(v) : String(v));
const texts = []; // (an error text is shown in full the first time, then by its number)
const run = (name, f) => { log = []; let r; try { r = show(f()); } catch (e) { const t = `${e.name} ${e.code}: ${e.message}`; const i = texts.indexOf(t); r = i < 0 ? `E${texts.push(t)} = ${t}` : `E${i + 1}`; } console.log(`${name}: ${r}${log.length ? ` <${log.join(' ')}>` : ''}`); };
const val = (v, name = 'v') => ({ [Symbol.toPrimitive](hint) { log.push(`${name}:${hint}`); return v; } });
const kinds = ['UInt8', 'Int8', 'UInt16LE', 'UInt16BE', 'Int16LE', 'Int16BE', 'UInt32LE', 'UInt32BE', 'Int32LE', 'Int32BE', 'BigUInt64LE', 'BigUInt64BE', 'BigInt64LE', 'BigInt64BE', 'FloatLE', 'FloatBE', 'DoubleLE', 'DoubleBE'];
const all = [...kinds.map((k) => [k]), ...['UIntLE', 'UIntBE', 'IntLE', 'IntBE'].flatMap((k) => [1, 2, 3, 4, 5, 6].map((n) => [k, n]))];
// A receiver that logs each read and each write.
const seen = (items) => new Proxy({ length: 8, ...items }, { get(o, k) { log.push(String(k)); return o[k]; }, set(o, k, v) { log.push(`${String(k)}=${show(v)}`); o[k] = v; return true; }, has(o, k) { log.push(`has ${String(k)}`); return k in o; } });
for (const [k, ...n] of all) {
  const big = k[0] === 'B', items = Object.fromEntries([200, 1, 2, 3, 4, 5, 6, 7].map((v, i) => [i, val(v, i)]));
  run(`read${k} ${n} order`, () => P[`read${k}`].call(seen(items), 0, ...n));
  run(`write${k} ${n} order`, () => P[`write${k}`].call(seen({ 0: 9, 1: 9, 2: 9, 3: 9, 4: 9, 5: 9, 6: 9, 7: 9 }), val(big ? 0x1122334455n : /Float|Double/.test(k) ? 1.5 : 77), 0, ...n));
  run(`read${k} ${n} no room`, () => P[`read${k}`].call(seen({}), 0, ...n));
  run(`write${k} ${n} no room`, () => P[`write${k}`].call(seen({}), val(big ? 1n : 1), 0, ...n));
  // Elements that are no bytes.
  for (const [name, o] of [['Array', [4043440900, -5, 1.5, 70000, 2 ** 33, 300, 7, 2 ** 40]], ['Uint16Array', new Uint16Array([60000, 1, 2, 3, 4, 5, 6, 65535])], ['Int8Array', new Int8Array([-1, -2, 3, 4, 5, 6, 7, -8])], ['BigInt64Array', new BigInt64Array(8)], ['string', '12345678'], ['strings', ['1', '2', '3', '4', '5', '6', '7', '8']], ['mixed', [1, '2', 3, null, true, {}, '7', 8]]]) {
    run(`read${k} ${n} ${name}`, () => P[`read${k}`].call(o, 0, ...n));
    run(`write${k} ${n} ${name}`, () => { P[`write${k}`].call(o, big ? 0x81828384858687n : /Float|Double/.test(k) ? -2.5 : 101, 0, ...n); return o; });
  }
}
// Values above and below 32 bits: a receiver of numbers shows what is stored.
for (const [k, n, v] of [['UInt32LE', [], 0xf1f2f3f4], ['UInt32BE', [], 0xf1f2f3f4], ['Int32LE', [], -5], ['Int32BE', [], -5.5], ['UIntLE', [6], 0xf1f2f3f4f5f6], ['UIntBE', [6], 0xf1f2f3f4f5f6], ['UIntLE', [5], 0xf2f3f4f5f6], ['UIntBE', [5], 0xf2f3f4f5f6], ['IntLE', [6], -0x112233445566], ['IntBE', [6], -0x112233445566], ['IntLE', [5], -1.5], ['IntBE', [5], -0.25], ['IntLE', [3], -300.5], ['IntBE', [3], -300.5], ['UInt16LE', [], 0xabcd], ['UInt16BE', [], 0xabcd], ['BigInt64LE', [], -2n], ['BigInt64BE', [], -0x1122334455667788n]]) {
  run(`write${k} ${n} numbers`, () => { const a = [0, 0, 0, 0, 0, 0, 0, 0]; const at = P[`write${k}`].call(a, v, 0, ...n); return [at, a]; });
  run(`write${k} ${n} bytes`, () => { const b = Buffer.alloc(8); b[`write${k}`](v, 0, ...n); return [...b]; });
}
// The conversions of a value: which, how many, and before which check.
const b = Buffer.alloc(8);
run('value before offset', () => b.writeUInt32LE(val(-1), 'x')); run('offset type first for 8 bits', () => b.writeUInt8(val(-1), 'x')); run('range, then offset', () => b.writeUInt16LE(val(1), 99)); run('range before place', () => b.writeInt16BE(val(1e9), 99)); run('byteLength before value', () => b.writeUIntLE(val(1), 0, 7)); run('byteLength object', () => b.writeUIntLE(val(1), 0, val(2, 'n'))); run('byteLength read', () => b.readUIntLE('x', 9)); run('offset object', () => b.readUInt8(val(1, 'at'))); run('BigInt value', () => b.writeUInt8(1n, 0)); run('Number for a BigInt', () => b.writeBigInt64LE(val(5), 0)); run('Number for a BigInt, no room', () => b.writeBigInt64LE(5, 4)); run('text for a BigInt', () => b.writeBigUInt64BE('5', 0)); run('bad text for a BigInt', () => b.writeBigUInt64BE('5x', 0)); run('undefined for a BigInt', () => b.writeBigUInt64LE()); run('object for a BigInt', () => [b.writeBigUInt64LE(val(5n), 0), ...b]); run('symbol', () => b.writeDoubleLE(Symbol('q'), 0));
{ let i = 0; run('another BigInt each time', () => { b.writeBigInt64LE({ valueOf() { log.push(++i); return BigInt(i * 1000); } }, 0); return [...b]; }); }
{ const e = new Error('mine'); run('a throw of the value', () => b.writeUInt8({ valueOf() { throw e; } }, 0)); run('a throw of an element', () => P.readUInt16LE.call({ get 0() { log.push(0); return 1; }, get 1() { throw e; } }, 0)); run('a throw of length', () => P.readUInt8.call({ get length() { throw e; } }, 0)); }
run('own length', () => { const c = Buffer.alloc(2); Object.defineProperty(c, 'length', { value: 77 }); return c.readUInt32LE(0); }); run('own length, place outside', () => { const c = Buffer.alloc(2); Object.defineProperty(c, 'length', { get() { log.push('length'); return '20'; } }); return c.readUInt16LE(5); }); run('length is a BigInt', () => P.readUInt8.call({ length: 4n }, 0)); run('length is an object', () => P.readUInt8.call({ length: val(9, 'length') }, 10)); run('length below 0', () => P.readUInt8.call({ length: -4 }, 10)); run('no object', () => P.readUInt8.call(undefined, 0)); run('null', () => P.writeUInt8.call(null, 1, 0)); run('a number', () => P.readUInt8.call(5, 0)); run('a number', () => P.writeUInt8.call(5, 1, 0));
run('elements of a prototype', () => P.readUInt16BE.call(Object.create({ 0: 1, 1: 2 }), 0)); run('place -0', () => b.readUInt8(-0)); run('place 0.5', () => P.readUInt8.call({ 0.5: 7, length: 1 }, 0.5)); run('frozen', () => P.writeUInt8.call(Object.freeze([1]), 5, 0)); run('elements of 1.5', () => P.readUInt8.call([1.5], 0));
// A view that loses its bytes, or gets more, while the value is converted.
const views = { shrink: (v) => { const ab = new ArrayBuffer(8, { maxByteLength: 16 }); return [Buffer.from(ab), { valueOf() { ab.resize(2); return v; } }, ab]; }, 'shrink, fixed length': (v) => { const ab = new ArrayBuffer(8, { maxByteLength: 16 }); return [Buffer.from(ab, 0, 8), { valueOf() { ab.resize(2); return v; } }, ab]; }, detach: (v) => { const ab = new ArrayBuffer(8); return [Buffer.from(ab), { valueOf() { if (ab.byteLength) structuredClone(ab, { transfer: [ab] }); return v; } }, ab]; }, grow: (v) => { const ab = new ArrayBuffer(1, { maxByteLength: 16 }); return [Buffer.from(ab), { valueOf() { ab.resize(12); return v; } }, ab]; } };
for (const how in views) for (const [k, n = [], v = 3] of [['UInt8'], ['UInt16BE'], ['Int32LE'], ['UIntBE', [5]], ['BigInt64LE', [], 3n], ['DoubleBE'], ['FloatLE']]) for (const at of [0, 3]) run(`${how} write${k} at ${at}`, () => { const [c, x, ab] = views[how](v); const r = c[`write${k}`](x, at, ...n); return [r, ab.byteLength, ...new Uint8Array(ab)]; });
{ const [c] = views.detach(1); structuredClone(c.buffer, { transfer: [c.buffer] }); for (const k of ['readUInt8', 'readInt32LE', 'readBigInt64BE', 'readDoubleLE']) run(`detached ${k}`, () => c[k](0)); run('detached writeUInt8', () => c.writeUInt8(1)); }
// Shared memory, and a view with a prototype of its own.
{ const s = Buffer.from(new SharedArrayBuffer(16), 1, 12); run('shared', () => [s.writeUInt32LE(0xfedcba98, 1), s.readUInt32LE(1), s.writeDoubleBE(1.25, 2), s.readDoubleBE(2), s.writeIntLE(-5, 0, 6), s.readIntLE(0, 6), s.writeBigInt64BE(-9n, 4), s.readBigInt64BE(4), s.writeUInt8(255, 11), s.readInt8(11), s.readUIntBE(8, 3)]); }
{ class Mine extends Uint8Array {} Mine.prototype.r = P.readUInt32BE; Mine.prototype.w = P.writeUInt32BE; const c = new Mine(6); run('another class', () => [c.w(0x01020304, 2), c.r(2), ...c]); const o = Object.assign(Buffer.alloc(4), { x: 1 }); run('an own property', () => [o.writeInt16LE(-2, 1), o.readInt16LE(1), ...o]); }
