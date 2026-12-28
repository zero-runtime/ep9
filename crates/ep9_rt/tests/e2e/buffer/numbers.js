// The methods of Buffer.prototype that read or write one number: each one at each place, its range, its errors, and calls with odd
// arguments.
// node: 24.22.1
// stress-every: 61
'use strict';
const P = Buffer.prototype, keys = Object.getOwnPropertyNames(P), show = (v) => (typeof v === 'bigint' ? `${v}n` : Object.is(v, -0) ? '-0' : typeof v === 'string' ? JSON.stringify(v) : String(v));
// (an error text is shown in full the first time, then by its number)
const texts = [], run = (f) => { try { return show(f()); } catch (e) { const t = `${e.name} ${e.code}: ${e.message} [${Object.keys(e)}]`; const i = texts.indexOf(t); return i < 0 ? `E${texts.push(t)} = ${t}` : `E${i + 1}`; } };
const reads = keys.filter((k) => /^read/.test(k)), writes = keys.filter((k) => /^write./.test(k)), sized = (k) => /U?[Ii]nt[BL]E$/.test(k);
const ab = new ArrayBuffer(20); const b = Buffer.from(ab, 3, 12); b.set([0x80, 0x01, 0xfe, 0x7f, 0xff, 0x00, 0x81, 0xc3, 0x55, 0xf0, 0x3f, 0x40]);
// Each place, behind the last one, and no place.
for (const k of reads) {
  if (sized(k)) for (let n = 1; n <= 6; n++) console.log(k, n, [0, 1, 5, 12 - n].map((at) => run(() => b[k](at, n))).join(' '), run(() => b[k](13 - n, n)));
  else console.log(k, [0, 1, 2, 3, 4].map((at) => run(() => b[k](at))).join(' '), run(() => b[k]()), run(() => b[k](12)), run(() => b[k](-1)));
}
// Values in the range and at its ends: the result and the bytes.
const ints = (n) => [0, 1, -1, 2 ** (8 * n - 1) - 1, 2 ** (8 * n - 1), -(2 ** (8 * n - 1)), -(2 ** (8 * n - 1)) - 1, 2 ** (8 * n) - 1, 2 ** (8 * n), 1.7, -1.7, -0.5, 0x123456789abc % 2 ** (8 * n - 1), -0x123456789abc % 2 ** (8 * n - 1) + 0.5];
const bigs = [0n, 1n, -1n, 2n ** 63n - 1n, 2n ** 63n, -(2n ** 63n), -(2n ** 63n) - 1n, 2n ** 64n - 1n, 2n ** 64n, 2n ** 200n, -(2n ** 200n), 0x1122334455667788n, -0x1122334455667788n];
const floats = [0, -0, 1.5, -2.25, NaN, Infinity, -Infinity, 1e300, 5e-324, 1.401298464324817e-45, 3.4028235677973366e38, 0.1, 123456789.125, '3.5', true, null];
for (const k of writes) {
  const values = /Big/.test(k) ? bigs : /Float|Double/.test(k) ? floats : ints(sized(k) ? 1 : /8$/.test(k) ? 1 : /16/.test(k) ? 2 : 4);
  const one = (v, ...rest) => { b.fill(0xee); const r = run(() => b[k](v, ...rest)); return `${show(v)}: ${r} ${b.toString('hex').replace(/^(ee)+|(ee)+$/g, '')}`; };
  if (sized(k)) { for (let n = 1; n <= 6; n++) for (const v of ints(n)) console.log(k, n, one(v, 2, n)); console.log(k, run(() => b[k](1, 11, 2)), run(() => b[k](1, 12, 1))); } else { for (const v of values) console.log(k, one(v, 3)); console.log(k, one(/Big/.test(k) ? 7n : 7), run(() => b[k](/Big/.test(k) ? 1n : 1, 12)), run(() => b[k](/Big/.test(k) ? 1n : 1, -1))); }
}
// Odd arguments, for one method of each kind.
const odd = [undefined, null, '1', true, {}, [], 1.5, NaN, -0, Infinity, -Infinity, 2 ** 31, 2 ** 32, 2 ** 53, 1e30, 1n, Symbol('s'), () => 1];
const some = ['UInt8', 'Int8', 'UInt16LE', 'Int32BE', 'BigInt64LE', 'BigUInt64BE', 'FloatLE', 'DoubleBE', 'UIntLE', 'IntBE'], word = (v) => (typeof v === 'symbol' ? 'symbol' : typeof v === 'function' ? 'function' : JSON.stringify(typeof v === 'bigint' ? `${v}n` : typeof v === 'number' ? String(v) : v));
for (const k of some) for (const v of odd) {
  const one = k[0] === 'B' ? 1n : 1, n = /^U?Int[BL]E$/.test(k) ? [3] : []; b.fill(1);
  console.log(k, word(v), '|', run(() => b[`read${k}`](v, ...n)), '|', run(() => b[`write${k}`](one, v, ...n)), '|', run(() => b[`write${k}`](v, 0, ...n)), b.toString('hex').slice(0, 16), n.length ? `| ${run(() => b[`read${k}`](0, v))} | ${run(() => b[`write${k}`](1, 0, v))}` : '');
}
// The memory around the view is as before; a view that has no room for one number.
b.fill(0); for (const k of writes) { const v = /Big/.test(k) ? 5n : 5; if (sized(k)) { b[k](v, 0, 6); b[k](v, 6, 6); } else { b[k](v, 0); b[k](v, 12 - (/8$/.test(k) ? 1 : /16/.test(k) ? 2 : /32|Float/.test(k) ? 4 : 8)); } }
console.log(new Uint8Array(ab).join());
for (const n of [0, 1, 2, 3, 7]) { const s = Buffer.alloc(n); console.log(n, ['readUInt8', 'readInt16BE', 'readUInt32LE', 'readBigInt64BE', 'readDoubleLE'].map((k) => run(() => s[k](0))).join(' | '), '|', run(() => s.readUIntBE(0, 3)), '|', run(() => s.writeUInt32BE(1, 0)), '|', run(() => s.writeBigInt64LE(1n, 0))); }
// The aliases are the same functions.
console.log(keys.filter((k) => /Uint/.test(k)).every((k) => P[k] === P[k.replace('Uint', 'UInt')]), keys.filter((k) => /Uint/.test(k)).length);
// Many calls of one place, also with a value that is not a small whole number.
{ const c = Buffer.alloc(16); let sum = 0; for (let i = 0; i < 300; i++) { c.writeUInt32LE(i * 14316557, 4); c.writeUInt8(i & 255, 1); c.writeDoubleLE(i / 3, 8); sum += c.readUInt32LE(4) + c.readUInt8(1) + c.readDoubleLE(8) + c.readInt16BE(4); } console.log(sum, c.toString('hex')); }
