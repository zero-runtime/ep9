'use strict';
// JS on bytes of an addon: they have their pattern while a view on them lives, and poison after their finalizer.
// Flags: --expose-gc
const a = require('./build/Release/bytes.node');
const fs = require('fs'), os = require('os'), path = require('path'), crypto = require('crypto');
const { MessageChannel, receiveMessageOnPort } = require('worker_threads');
let seed = 12345, sum = 0, bad = 0;
const rnd = (n) => { seed = (Math.imul(seed, 1103515245) + 12345) >>> 0; return (seed >>> 8) % n; };
const at = (i) => (i * 7 + 3) & 255;
const say = (f) => { try { return String(f()); } catch (e) { return `${e.name} ${e.code}`; } };
const file = path.join(os.tmpdir(), `ep9-mem-bytes-${process.pid}`);
// Each view knows which bytes it must see.
const checks = [
  (b, o, n) => { const u = new Uint8Array(b, o, n); return () => { for (let i = 0; i < u.length; i += 11) if (u[i] !== at(o + i)) return false; return u.length === n; }; },
  (b, o, n) => { const d = new DataView(b, o, n); return () => { for (let i = 0; i + 4 <= n; i += 13) if (d.getUint8(i) !== at(o + i) || (d.getUint32(i, true) & 255) !== at(o + i)) return false; return true; }; },
  (b, o, n) => { const u = Buffer.from(b, o, n).subarray(n >> 1); return () => { for (let i = 0; i < u.length; i += 7) if (u[i] !== at(o + (n >> 1) + i)) return false; return true; }; },
  (b, o, n) => { const e = b.constructor === SharedArrayBuffer ? null : new Uint8Array(b, o, n); return () => { if (!e) return true; const c = structuredClone(e.slice()); for (let i = 0; i < c.length; i += 17) if (c[i] !== at(o + i)) return false; return true; }; },
];
const live = new Array(64).fill(null);
for (let k = 0; k < 6000; k++) {
  const i = rnd(64);
  if (live[i] === null || rnd(3) === 0) {
    const n = 1 + rnd(3000);
    let b = a.make(rnd(3), n, rnd(9));
    let base = 0;
    if (Buffer.isBuffer(b)) { base = b.byteOffset; b = b.buffer; }
    const o = rnd(n), m = rnd(n - o) + 1;
    live[i] = checks[rnd(checks.length)](b, o, Math.min(m, n - o));
    sum += base;
  } else if (rnd(5) === 0) live[i] = null;
  else if (!live[i]()) bad++;
  if (k % 97 === 0) global.gc();
}
live.fill(null);
console.log('views', bad, sum);
// The whole library of buffer functions on bytes of the addon.
const ab = a.make(0, 4096, 0), u8 = new Uint8Array(ab), bf = a.make(1, 4096, 3), sab = a.make(2, 4096, 0);
fs.writeFileSync(file, bf); const back = fs.readFileSync(file); console.log('file', back.equals(bf), back.length);
const fd = fs.openSync(file, 'r'); bf.fill(0); console.log('read', fs.readSync(fd, bf, 0, 4096, 0), bf.equals(back)); fs.closeSync(fd); fs.unlinkSync(file);
console.log('hash', crypto.createHash('sha256').update(bf).digest('hex').slice(0, 16), crypto.createHash('sha256').update(u8).digest('hex').slice(0, 16));
console.log('text', new TextDecoder('utf-16le').decode(u8.subarray(0, 20)).length, bf.toString('hex', 0, 8), bf.toString('base64', 0, 9));
u8.sort(); console.log('sort', u8[0], u8[4095]); u8.copyWithin(10, 0, 100); u8.set(bf.subarray(0, 50), 7); u8.reverse(); console.log('set', u8.at(-8), u8.at(-9));
new Float64Array(ab).fill(1.5); console.log('f64', new Float64Array(ab, 8, 2).join(), new BigUint64Array(ab, 0, 1)[0]);
console.log('atomics', Atomics.add(new Int32Array(sab), 1, 5), Atomics.load(new Int32Array(sab), 1), Atomics.notify(new Int32Array(sab), 0, 1));
const port = new MessageChannel();
port.port1.postMessage({ u8: u8.subarray(8, 24), sab }); const got = receiveMessageOnPort(port.port2).message; port.port1.close();
new Uint8Array(sab)[9] = 77; console.log('message', got.u8.length, new Uint8Array(got.sab)[9]);
const spare = a.make(0, 4096, 0);
for (const [name, b] of [['ab', spare], ['bf', bf.buffer]]) {
  console.log(name, 'clone', say(() => structuredClone(b, { transfer: [b] }).byteLength), 'resizable', b.resizable, b.byteLength, b.detached);
}
console.log('slice', ab.slice(3, 9).byteLength, sab.slice(3, 9).byteLength, sab.growable, say(() => sab.grow(9000)));
console.log('detach', a.detach(ab), ab.byteLength, u8.length, u8[0], say(() => new Uint8Array(ab)), a.detach(ab), a.detach(sab));
console.log('empty', a.make(0, 0, 0).byteLength, a.make(1, 0, 0).length, a.make(2, 0, 0).byteLength);
console.log('sort with a detach', say(() => { const b = a.make(0, 64, 0), v = new Uint8Array(b); v.sort((x, y) => { a.detach(b); return x - y; }); return v.length; }));
