// stress-every: 24
// Getters of the engine at a warm site: the length of a TypedArray, the byte length of a buffer, the size of
// a collection. The right receivers, a view that follows its buffer, a detach between two reads, other
// receivers (a throw), a pair that the program replaced, and sites with one, a few and many shapes
// (`t1_shared.rs` of ep9_cli runs this program in T1 code too).
let out = [];
const rec = (f) => { let r; try { r = f(); } catch (e) { r = 'throws ' + e.name; } out.push(typeof r + ':' + String(r)); };
const row = (name) => { let h = 0; const all = out.join('|'); for (let i = 0; i < all.length; i++) h = (h * 31 + all.charCodeAt(i)) | 0; print(name, out.length, h, out.slice(-5).join(' ')); out = []; };
const len = (o) => { 'use strict'; return o.length; }, bytes = (o) => { 'use strict'; return o.byteLength; };
const at = (o) => { 'use strict'; return o.byteOffset; }, size = (o) => { 'use strict'; const n = o.size; return n + 1; };
const views = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array];

// One shape at each site, then all of them.
for (const V of views) {
  const one = new Function('o', '"use strict"; let s = 0; for (let i = 0; i < o.length; i++) s += o.byteLength + i; return s;');
  for (let i = 0; i < 20; i++) rec(() => one(new V(i)));
}
row('one shape');
for (let i = 0; i < 12; i++) for (const V of views) {
  const b = new ArrayBuffer(8 * (i + 3)), v = new V(b, 8, i + 1);
  for (const o of [v, b, v.subarray(1), new V(new SharedArrayBuffer(16)), new DataView(b, i)]) for (const f of [len, bytes, at]) rec(() => f(o));
}
row('all views');

// The buffer changes between two reads of a loop.
const twice = (t, f) => { 'use strict'; let r = ''; for (let i = 0; i < 4; i++) { r += t.length + ',' + t.byteLength + ';'; if (i === 1) f(t); } return r; };
for (let i = 0; i < 20; i++) {
  rec(() => twice(new Int16Array(i + 2), (t) => t.buffer.transfer()));
  rec(() => twice(new Uint8Array(new ArrayBuffer(4, { maxByteLength: 40 })), (t) => t.buffer.resize(i)));
  rec(() => twice(new Uint8Array(new ArrayBuffer(4, { maxByteLength: 40 }), 1, 2), (t) => t.buffer.resize(i % 5)));
  rec(() => { const b = new ArrayBuffer(4, { maxByteLength: 40 }); const r = [bytes(b)]; b.resize(i); r.push(bytes(b)); b.transfer(); r.push(bytes(b)); return r.join(); });
}
row('changes');

// Receivers that the getter refuses, and values that it does not see.
const odd = [Object.create(new Uint8Array(3)), Object.create(new ArrayBuffer(3)), Uint8Array.prototype, ArrayBuffer.prototype, 'text', 5, [1, 2], { length: 'own', byteLength: 'own', size: 'own' }, new Proxy(new Uint8Array(2), {}), Object.setPrototypeOf(new SharedArrayBuffer(3), ArrayBuffer.prototype)];
for (let i = 0; i < 15; i++) for (const o of odd) for (const f of [len, bytes, size]) rec(() => f(o));
row('other receivers');
class Own extends Uint8Array { get length() { return 'own ' + super.length; } }
for (let i = 0; i < 15; i++) { const o = new Own(i); rec(() => len(o)); rec(() => bytes(o)); const p = new Uint8Array(i); if (i % 4 === 3) Object.defineProperty(p, 'length', { value: 'data' }); rec(() => len(p)); }
row('own');

// Collections: the site sees a Map, a Set, a subclass, then many shapes.
class M extends Map { get size() { return super.size * 2; } }
for (let i = 0; i < 30; i++) {
  const m = new Map(), s = new Set(), n = new M(); for (let k = 0; k < i; k++) { m.set(k, k); s.add(k); n.set(k, k); if (k % 7 === 6) { m.delete(k); s.clear(); } }
  if (i > 15) m['p' + i] = i;
  for (const o of [m, s, n, Object.create(m)]) rec(() => size(o));
}
row('collections');

// The program replaces the getter, and puts it back.
const proto = Object.getPrototypeOf(Uint8Array.prototype), old = Object.getOwnPropertyDescriptor(proto, 'length');
const sum = (t) => { 'use strict'; let s = 0; for (let i = 0; i < 3; i++) s += t.length; return s; };
for (let i = 0; i < 30; i++) {
  if (i === 10) Object.defineProperty(proto, 'length', { get() { return 100; }, configurable: true });
  if (i === 20) Object.defineProperty(proto, 'length', old);
  rec(() => sum(new Uint8Array(i)));
}
row('replaced');
