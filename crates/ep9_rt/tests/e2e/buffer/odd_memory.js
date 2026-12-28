// Shared memory, memory that shrinks and grows, and detached memory under the functions with a short form.
// stress-every: 7
'use strict';
const s = new SharedArrayBuffer(16, { maxByteLength: 32 }), b = Buffer.from(s), c = Buffer.alloc(8), l = [];
for (let i = 0; i < 3; i++) { l.push(b.write('héllo'), b.toString(), b.copy(c), c.toString(), c.copy(b), b.subarray(1, 3).toString('hex'), b.slice(2, 4).toString('hex'), b.write('x', 3), b.readUInt32LE(0), b.writeUInt32LE(5, 4), b.swap16().toString('hex')); }
const r = new ArrayBuffer(8, { maxByteLength: 16 }), v = Buffer.from(r), w = Buffer.from(r, 4, 4);
for (const n of [8, 6, 2, 0, 12]) { r.resize(n); for (const x of [v, w]) l.push([n, x.length, x.toString(), x.write('ab'), x.copy(c), c.copy(x), x.subarray(0, 2).length, x.slice(1).length]); }
const d = Buffer.from(new ArrayBuffer(8)); structuredClone(d.buffer, { transfer: [d.buffer] });
for (const f of [() => d.toString(), () => d.write('ab'), () => d.copy(c), () => c.copy(d), () => d.subarray(0, 2), () => d.slice(0, 2), () => d.readUInt8(0), () => d.writeUInt8(1, 0)]) { try { l.push(typeof f() === 'object' ? 'an object' : f()); } catch (e) { l.push(e.name + ' ' + e.code + ' ' + e.message); } }
console.log(JSON.stringify(l, null, 1));
// A conversion makes the view shorter: toString throws where the end is behind the bytes that are left.
for (const [n, end] of [[2, 5], [4, 3], [0, 5]]) for (const enc of ['ucs2', 'hex', undefined, 'latin1']) {
  const m = new ArrayBuffer(8, { maxByteLength: 8 }), x = Buffer.from(m);
  try { console.log(n, end, enc, JSON.stringify(x.toString(enc, { valueOf() { m.resize(n); return 1; } }, end))); } catch (e) { console.log(n, end, enc, e.name, e.code, e.message); }
}
