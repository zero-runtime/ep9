// The class Buffer: JSON, isEncoding, isBuffer, the pool, node:buffer, util.inspect, the global.
// node: 24.22.1
// stress-every: 8
'use strict';
const show = (f) => { try { const v = f(); console.log(v); } catch (e) { console.log(e.name, e.code, e.message, String(e.stack).split('\n')[0]); } };
const x = Buffer.from('abcdef');
show(() => JSON.stringify(x)); show(() => x.toJSON()); show(() => Buffer.alloc(0).toJSON());
for (const v of ['utf8', 'UTF8', 'hex', 'HEX', '', 'nope', 5, null, undefined, 'utf-16le', 'ucs-2', 'Base64URL']) show(() => Buffer.isEncoding(v));
for (const v of [x, new Uint8Array(1), 'a', null, {}]) show(() => Buffer.isBuffer(v));
show(() => x.parent === x.buffer); show(() => x.offset === x.byteOffset); show(() => Buffer.prototype.parent); show(() => Buffer.prototype.offset);
show(() => Buffer.poolSize); show(() => Buffer.name + Buffer.length);
show(() => Object.getPrototypeOf(Buffer) === Uint8Array); show(() => Buffer[Symbol.species].name); show(() => x.constructor === Buffer); show(() => x instanceof Uint8Array);
show(() => x.map((v) => v + 1)); show(() => x.filter((v) => v & 1)); show(() => new (class extends Buffer {})(3));
show(() => [Buffer.from.length, Buffer.from.name, Buffer.concat.length, x.toString.length, x.write.length, x.copy.length, x.slice.length, x.subarray.length, x.fill.length, x.indexOf.length, Buffer.byteLength.length, Buffer.alloc.length].join());
{ const m = require('node:buffer'); console.log(m === require('buffer'), m.Buffer === Buffer, m.kMaxLength, m.kStringMaxLength, m.constants, m.INSPECT_MAX_BYTES); m.INSPECT_MAX_BYTES = 3; console.log(x); m.INSPECT_MAX_BYTES = 50; show(() => { m.INSPECT_MAX_BYTES = -1; }); }
{ const z = Buffer.from('abc'); z.foo = 1; z[Symbol('s')] = 'v'; console.log(z, { z }, [z], Buffer.alloc(0), Buffer.alloc(60)); const e = Buffer.alloc(0); e.bar = { a: 1 }; console.log(e); }
console.log(Object.getOwnPropertyDescriptor(globalThis, 'Buffer'), Object.keys(Object.getOwnPropertyDescriptor(Buffer.prototype, 'copy')).length);
{ const p = Buffer.from('q'); console.log(p.buffer.byteLength, Buffer.from('').buffer.byteLength, Buffer.allocUnsafe(10).buffer === p.buffer, Buffer.alloc(3).buffer.byteLength); const a = Buffer.from('12345678'), b = Buffer.from('1'), c = Buffer.from('x'); console.log(b.byteOffset - a.byteOffset, c.byteOffset - b.byteOffset); const big = 'x'.repeat(32768); console.log(Buffer.from(big).buffer.byteLength, Buffer.from('!!' + big, 'base64').buffer.byteLength, Buffer.from('!!' + big, 'base64').length); }
{ const old = Buffer; globalThis.Buffer = 7; console.log(Buffer, typeof Object.getOwnPropertyDescriptor(globalThis, 'Buffer').get); globalThis.Buffer = old; console.log(Buffer === old); }
