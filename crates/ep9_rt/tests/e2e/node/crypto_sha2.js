// node:crypto: sha224, sha256, sha384 and sha512 in parts and across all block borders, hash(), getHashes().
// node: 24.22.1
// stress-every: 100
'use strict';
const c = require('crypto');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, e.name, e.code, e.message, Object.keys(e).join()); } };
const all = ['md5', 'sha1', 'sha224', 'sha256', 'sha384', 'sha512'];
const bytes = Buffer.alloc(3000);
let seed = 11;
for (let i = 0; i < bytes.length; i++) bytes[i] = (seed = (seed * 1103515245 + 12345) % 2147483648) >> 8;
for (const a of all) {
  // One sum over the sums of each length from 0 to 300: all places of the padding.
  const sums = c.createHash('sha256');
  for (let n = 0; n <= 300; n++) sums.update(c.hash(a, bytes.subarray(0, n)));
  console.log(a, sums.digest('base64'), c.createHash(a).update('').digest('hex'));
  // Parts of any size, copies, a state above 1 MiB.
  const h = c.createHash(a);
  for (let at = 0, n = 1; at < bytes.length; at += n, n = (n * 7) % 300 + 1) h.update(bytes.subarray(at, at + n));
  const whole = c.createHash(a).update(bytes).digest('hex');
  const copy = h.copy();
  console.log(h.digest('hex') === whole, copy.digest('hex') === whole, whole);
  const big = c.createHash(a);
  for (let i = 0; i < 500; i++) big.update(bytes);
  big.update('é').update(bytes, 'hex');
  console.log(big.copy().update('x').digest('base64url'), big.digest('latin1').length);
}
// The texts: Latin-1, UTF-8, a long one, halves of a pair.
for (const text of ['', 'abc', 'é', '€𝒳', '\ud800x', 'a'.repeat(70000), 'é'.repeat(70000)]) {
  console.log(c.hash('sha1', text), c.createHash('sha1').update(text).digest('hex') === c.hash('sha1', Buffer.from(text)));
}
// A view that changes after update(), small and large.
for (const n of [100, 200000]) { const b = Buffer.alloc(n, 'q'); const h = c.createHash('sha512').update(b); b.fill(0); console.log(h.digest('hex') === c.hash('sha512', 'q'.repeat(n))); }
// hash(): the forms of the result and the checks.
for (const out of [undefined, 'hex', 'HEX', 'base64', 'base64url', 'latin1', 'buffer', 'BUFFER', '', 'none', 5, null, {}, { outputEncoding: 'base64' }, { outputEncoding: 'none' }, { outputLength: 20 }, { outputLength: 3 }, { outputLength: 'a' }]) t('hash', () => c.hash('sha1', 'abc', out));
for (const args of [[], ['sha1'], [5, 'a'], ['sha1', 5], ['sha1', null], ['none', 'a'], ['', 'a'], ['sha1', new Uint16Array([1, 2])], ['sha1', new DataView(new ArrayBuffer(3))], ['sha1', new ArrayBuffer(3)]]) t('hash', () => c.hash(...args));
for (const name of ['SHA224', 'sha-384', 'SHA2-512', 'RSA-SHA384', 'sha512WithRSAEncryption', 'ssl3-sha1', 'rsa-sha1-2']) console.log(name, c.hash(name, 'a').length, c.createHash(name).update('a').digest().length);
{
  const list = c.getHashes();
  console.log(all.every((a) => list.includes(a)), list.includes('RSA-SHA512'), list !== c.getHashes(), list.every((a, i) => i === 0 || list[i - 1] < a));
}
// Views and texts in turn, a view that changes after update(), and a copy that goes its own way.
for (const name of ['md5', 'sha1', 'sha256', 'sha512']) {
  const view = Buffer.alloc(77, 'v'), one = c.createHash(name);
  for (let i = 0; i < 40; i++) { one.update(view.subarray(i)); view.fill(i); if (i % 3 === 0) one.update(`text ${i} é`); if (i % 5 === 0) one.update(new Float64Array([i, -i])); }
  const two = one.copy(), three = two.copy();
  two.update(view); view.fill(0); three.update('three'); three.update(view.subarray(0, 3)); one.update(Buffer.alloc(0));
  const four = three.copy(); four.update('');
  console.log(name, one.digest('hex'), two.digest('base64'), three.digest('hex') === four.digest('hex'));
}
// The bytes of a buffer that threads share, and 2 long buffers with one difference.
{
  const view = new Uint8Array(new SharedArrayBuffer(70001)).map(() => 0), copy = new Uint8Array(new SharedArrayBuffer(70001));
  for (let i = 0; i < copy.length; i++) copy[i] = view[i] = i * 7;
  for (const name of ['md5', 'sha512']) console.log(name, c.createHash(name).update(copy).update(new DataView(copy.buffer, 3, 9)).digest('hex'), c.hash(name, copy) === c.hash(name, view));
  const same = [c.timingSafeEqual(view, copy)];
  for (const at of [0, 7, 65535, 65536, 70000]) { copy[at] ^= 1; same.push(c.timingSafeEqual(view, copy), c.timingSafeEqual(copy, view)); copy[at] ^= 1; }
  for (const n of [63, 64, 65]) same.push(c.timingSafeEqual(view.subarray(0, n), copy.subarray(0, n)), c.timingSafeEqual(view.subarray(0, n), copy.subarray(1, n + 1)));
  console.log(same.join());
}
