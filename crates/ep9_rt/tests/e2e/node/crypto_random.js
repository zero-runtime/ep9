// node:crypto: random values, timingSafeEqual and the global crypto.
// node: 24.22.1
// stress-every: 1000
'use strict';
const c = require('crypto');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, e.name, e.code, e.message, Object.keys(e).join()); } };
const some = (bytes) => new Set(new Uint8Array(bytes.buffer ?? bytes, bytes.byteOffset ?? 0, bytes.byteLength)).size > 1;

// The sizes and the kinds.
for (const n of [0, 1, 16, 4095, 4096, 5000, 1e5]) t('randomBytes', () => { const b = c.randomBytes(n); return [b instanceof Buffer, b.length, b.buffer.byteLength, n < 16 || some(b)]; });
console.log(new Set(Array.from({ length: 300 }, () => c.randomBytes(8).toString('hex'))).size);
for (const args of [[], [-1], ['a'], [2 ** 31], [NaN], [1.5], [4, 5]]) t('randomBytes', () => c.randomBytes(...args).length);
{
  const all = new Uint32Array(64);
  t('randomFillSync', () => c.randomFillSync(all) === all && some(all));
  t('randomFillSync', () => { const b = Buffer.alloc(40); c.randomFillSync(b, 8, 24); return [some(b.subarray(8, 32)), some(b.subarray(0, 8)), some(b.subarray(32))]; });
  t('randomFillSync', () => { const b = new Uint16Array(40); c.randomFillSync(b, 8, 24); return [some(b.subarray(8, 32)), some(b.subarray(0, 8)), some(b.subarray(32))]; });
  t('randomFillSync', () => some(c.randomFillSync(new ArrayBuffer(32))));
  t('randomFillSync', () => some(c.randomFillSync(new DataView(new ArrayBuffer(32), 4))));
  t('randomFillSync', () => some(c.randomFillSync(new SharedArrayBuffer(32))));
  // (a view whose length is no number for the program: `Math.min` gives NaN)
  for (const offset of [-1, NaN, 0]) t('randomFillSync', () => { const b = new Uint8Array(4); Object.defineProperty(b, 'byteLength', { value: undefined }); return c.randomFillSync(b, offset, 0) === b; });
  for (const args of [[], ['a'], [all, 65], [all, -1], [all, 0, 65], [all, 'a'], [all, 0, 'a'], [all, 60, 8]]) t('randomFillSync', () => c.randomFillSync(...args));
  for (const args of [[], [all], [all, 0], [all, 0, 4], [all, 0, 4, 5], [all, 70, () => {}]]) t('randomFill', () => c.randomFill(...args));
}
// Whole numbers: each one of the range comes, and no other.
for (const [min, max] of [[0, 1], [0, 6], [-3, 3], [2 ** 40, 2 ** 40 + 5]]) {
  const seen = new Set();
  for (let i = 0; i < 400; i++) seen.add(c.randomInt(min, max));
  console.log([...seen].sort((a, b) => a - b).join());
}
t('randomInt', () => c.randomInt(1)); t('randomInt', () => { const x = c.randomInt(2 ** 48 - 1); return Number.isInteger(x) && x >= 0 && x < 2 ** 48; });
for (const args of [[], [0], [-1], [5, 5], [5, 3], [0, 2 ** 48], [1.5], ['a'], [0, 'a'], [2 ** 53], [5, 5, 5], [0, 5, 5]]) t('randomInt', () => c.randomInt(...args));
{
  const ids = Array.from({ length: 300 }, () => c.randomUUID());
  console.log(ids.every((id) => /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(id)), new Set(ids).size);
  const id = c.randomUUIDv7();
  console.log(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(id), Math.abs(parseInt(id.replace('-', '').slice(0, 12), 16) - Date.now()) < 60000);
  for (const options of [{}, { disableEntropyCache: true }, null, 5, { disableEntropyCache: 1 }]) t('randomUUID', () => c.randomUUID(options).length);
}
// timingSafeEqual
const b = Buffer.from('abcd');
for (const args of [[b, Buffer.from('abcd')], [b, Buffer.from('abce')], [b, b.subarray(1)], [b, new Uint16Array([0x6261, 0x6463])], [b, new DataView(new Uint8Array(b).buffer)], [b, new Uint8Array(b).buffer],
  [Buffer.alloc(0), Buffer.alloc(0)], [b], [], ['abcd', b], [b, 'abcd'], [b, null]]) t('timingSafeEqual', () => c.timingSafeEqual(...args));
// The global.
for (const name of ['crypto']) { const d = Object.getOwnPropertyDescriptor(globalThis, name); console.log(name, Object.keys(d).join(), typeof d.get, d.set, d.enumerable, d.configurable); }
// (the 3 classes are no globals here)
const Crypto = crypto.constructor, SubtleCrypto = crypto.subtle.constructor;
console.log(crypto.randomUUID.length, crypto.getRandomValues.length);
console.log(crypto === c.webcrypto, crypto.subtle === c.subtle, crypto instanceof Crypto, String(crypto), String(crypto.subtle), Object.getOwnPropertyNames(Crypto.prototype).join());
for (const view of [new Uint8Array(20), new BigInt64Array(4), Buffer.alloc(65536)]) t('getRandomValues', () => crypto.getRandomValues(view) === view && some(view));
for (const view of [undefined, 5, new Float64Array(2), new DataView(new ArrayBuffer(4)), Buffer.alloc(65537)]) t('getRandomValues', () => crypto.getRandomValues(view));
t('getRandomValues', () => crypto.getRandomValues()); t('getRandomValues', () => c.getRandomValues(new Uint8Array(3)).length); t('getRandomValues', () => crypto.getRandomValues.call(5, b));
for (const f of [function(...a) { return [this === crypto, a.length]; }, 5]) t('getRandomValues of the object', () => { crypto.getRandomValues = f; try { return c.getRandomValues(5, 6); } finally { delete crypto.getRandomValues; } });
t('randomUUID', () => crypto.randomUUID().length); for (const v of [null, 5, 'x', { disableEntropyCache: 1 }]) t('randomUUID of the global', () => crypto.randomUUID(v).length); t('randomUUID', () => Reflect.apply(crypto.randomUUID, undefined, [])); t('subtle', () => Crypto.prototype.subtle);
for (const C of [Crypto, SubtleCrypto]) t(C.name, () => new C());
{
  const proto = SubtleCrypto.prototype, names = Object.keys(proto);
  console.log(names.map((k) => `${proto[k].name}:${proto[k].length}:${typeof proto[k].prototype}`).join(' '), Object.getPrototypeOf(proto.digest) === Function.prototype);
  Promise.allSettled(names.map((k) => proto[k].call({}))).then((all) => console.log(new Set(all.map((r) => `${r.status} ${r.reason?.name} ${r.reason?.code} ${r.reason?.message}`))));
}
// The names, and what is behind the callbacks.
console.log(Object.keys(c).join(), c.prng === c.randomBytes, c.rng === c.randomBytes, c.pseudoRandomBytes === c.randomBytes, c.getFips());
console.log(Object.keys(c).filter((k) => typeof c[k] === 'function' && /^random|^get(Fips|Random)|^hash|^createHash/.test(k)).map((k) => `${c[k].name}:${c[k].length}`).join(' '));
console.log(Object.keys(c.constants).length, c.constants.RSA_PKCS1_PADDING, Object.isFrozen(c.constants), c.constants.SSL_OP_ALL);
const order = [];
c.randomBytes(8, (e, bytes) => order.push(['randomBytes', e, bytes.length, some(bytes)]));
c.randomFill(new Uint8Array(16), 8, (e, bytes) => order.push(['randomFill', e, some(bytes.subarray(0, 8)), some(bytes.subarray(8))]));
c.randomBytes(0, (e, bytes) => order.push(['at once', e, bytes.length]));
c.randomInt(5, (e, n) => order.push(['randomInt', e, n < 5]));
process.nextTick(() => order.push('tick'));
order.push('end of the script');
// (each has a job of its own, so a program that replaces the timers does not stop it)
const own = [];
{
  const timers = require('timers'), { setImmediate } = timers;
  timers.setImmediate = globalThis.setImmediate = () => own.push('a timer of the program');
  c.randomBytes(8, (e, bytes) => own.push(['randomBytes', e, bytes.length])); c.randomFill(new Uint8Array(4), (e, bytes) => own.push(['randomFill', e, bytes.length])); c.randomInt(5, (e, n) => own.push(['randomInt', e, n < 5]));
  timers.setImmediate = globalThis.setImmediate = setImmediate;
}
process.on('exit', () => { console.log(order[0], order[1], order[2], order.slice(3).sort(), own.sort()); });
