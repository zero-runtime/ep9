// node:crypto: a Hash as a stream.
// node: 24.22.1
// stress-every: 200
'use strict';
const { createHash, Hash } = require('crypto');
const { Readable, Transform } = require('stream');
const plain = createHash('sha1').update('abc').digest('hex');
const source = (list) => { const r = new Readable({ read() {} }); for (const part of [...list, null]) r.push(part); return r; };
const show = (label, f) => new Promise((done) => f((...a) => { console.log(label, ...a); done(); }));
(async () => {
  const early = createHash('md5').update('a');
  await show('end', (d) => { const h = createHash('sha1'); h.end('abc'); h.on('data', (b) => d(b.toString('hex') === plain, h.digest('hex') === plain)); });
  await show('setEncoding', (d) => { const h = createHash('sha1'); h.setEncoding('hex'); h.write('a'); h.write(Buffer.from('b')); h.write('63', 'hex'); h.end(); h.on('data', (s) => d(s === plain)); });
  await show('read', (d) => { const h = createHash('sha1'); h.end('abc'); h.on('readable', () => { const b = h.read(); if (b) d(b.length); }); });
  await show('pipe', (d) => { let t = ''; source(['a', 'b', 'c']).pipe(createHash('sha1')).setEncoding('hex').on('data', (s) => { t += s; }).on('end', () => d(t === plain)); });
  await show('iterator', async (d) => { const h = createHash('sha1'); h.end('abc'); for await (const b of h) d(b.toString('hex') === plain); });
  await show('mixed', (d) => { early.write('b'); early.update('c'); early.end(); early.once('data', (b) => d(b.toString('hex'), early instanceof Transform)); });
  await show('late', (d) => { const h = createHash('sha1').update('abc'); const first = h.digest('hex'); h.on('data', (b) => d(b.toString('hex') === first)); h.end(); });
  await show('more', (d) => { const h = createHash('sha1'); h.digest(); h.on('error', (e) => d(e.name, e.code, e.message)); h.write('more'); });
  await show('after the end', (d) => { const h = createHash('sha1'); h.end('abc'); h.on('data', () => { const t = (f) => { try { return f(); } catch (e) { return e.code; } }; d(t(() => h.update('x')), t(() => h.digest('hex')) === plain, t(() => h.digest())); }); });
  await show('options', (d) => { const h = createHash('sha1', { highWaterMark: 5 }); d(h.writableHighWaterMark, h.readableHighWaterMark, h.writable, h.readable, h.destroyed, typeof h.pipe, h.listenerCount('x')); });
  await show('large', (d) => { const h = createHash('sha256'); let ends = 0; h.on('data', (b) => { ends++; d(b.toString('hex'), ends); }); for (let i = 0; i < 50; i++) h.write(Buffer.alloc(3000, i)); h.end(); });
  console.log(Object.getPrototypeOf(Hash.prototype) === Transform.prototype || new Hash('md5') instanceof Transform, plain);
})();
