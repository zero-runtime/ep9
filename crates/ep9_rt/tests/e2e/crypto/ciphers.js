// node:crypto: ciphers in all modes, in parts, as streams, with tags, and the errors of wrong use.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, '!', e.name, e.code); } };
const bytes = (n, from = 1) => Buffer.from(Array.from({ length: n }, (_, i) => (i * 7 + from) & 255));
const text = bytes(77, 3);
const run = (x, data, cuts) => {
  const out = [];
  for (let at = 0, i = 0; at < data.length; i++) { const n = cuts[i % cuts.length]; out.push(x.update(data.subarray(at, at + n))); at += n; }
  out.push(x.final());
  return Buffer.concat(out);
};
for (const name of ['aes-128-cbc', 'aes-192-cbc', 'aes-256-cbc', 'aes-128-ctr', 'aes-256-ctr', 'aes-128-ecb', 'aes-256-ecb', 'aes-128-cfb',
  'aes-256-cfb8', 'aes-128-ofb', 'des-ede3-cbc', 'aes-256-xts', 'chacha20']) {
  t(name, () => {
    const info = c.getCipherInfo(name);
    const key = bytes(info.keyLength), iv = info.ivLength ? bytes(info.ivLength, 9) : null;
    const whole = name.endsWith('xts') ? [77] : [1, 16, 30, 5];
    const sealed = run(c.createCipheriv(name, key, iv), text, whole);
    const back = run(c.createDecipheriv(name, key, iv), sealed, whole.length > 1 ? [3, 40] : [77]);
    return [info.mode, info.blockSize, sealed.toString('hex'), back.equals(text)].join(' ');
  });
}
for (const [name, size, iv, options] of [['aes-128-gcm', 16, 12], ['aes-256-gcm', 32, 7], ['aes-128-gcm', 16, 12, { authTagLength: 12 }],
  ['aes-128-ccm', 16, 12, { authTagLength: 8 }], ['aes-256-ccm', 32, 7, { authTagLength: 16 }], ['chacha20-poly1305', 32, 12, { authTagLength: 16 }]]) {
  t(name, () => {
    const isCcm = name.endsWith('ccm'), aad = bytes(20, 5), more = { plaintextLength: text.length };
    const x = c.createCipheriv(name, bytes(size), bytes(iv), options);
    x.setAAD(aad, more);
    const sealed = run(x, text, isCcm ? [77] : [10, 3]), tag = x.getAuthTag();
    const open = (tag, data) => {
      const y = c.createDecipheriv(name, bytes(size), bytes(iv), options);
      y.setAuthTag(tag);
      y.setAAD(aad, more);
      return run(y, data, [77]);
    };
    let bad = 'none';
    try { open(Buffer.alloc(tag.length), sealed); } catch (e) { bad = e.message; }
    return [sealed.toString('hex'), tag.toString('hex'), open(tag, sealed).equals(text), bad].join(' ');
  });
}
for (const [name, iv] of [['id-aes128-wrap', 8], ['aes256-wrap', 8], ['id-aes128-wrap-pad', 4], ['id-aes256-wrap-pad', 4]]) {
  t(name, () => {
    const key = bytes(name.includes('256') ? 32 : 16), data = bytes(name.endsWith('pad') ? 21 : 24);
    const a = c.createCipheriv(name, key, bytes(iv)), sealed = Buffer.concat([a.update(data), a.final()]);
    const b = c.createDecipheriv(name, key, bytes(iv));
    return sealed.toString('hex') + ' ' + Buffer.concat([b.update(sealed), b.final()]).equals(data);
  });
}
// texts in and out
t('encodings', () => {
  const x = c.createCipheriv('aes-128-cbc', 'k'.repeat(16), 'i'.repeat(16));
  let s = x.update('häß', 'utf8', 'base64'); s += x.update('€'.repeat(20), 'utf8', 'base64'); s += x.final('base64');
  const y = c.createDecipheriv('aes-128-cbc', 'k'.repeat(16), 'i'.repeat(16));
  return s + ' ' + y.update(s, 'base64', 'utf8') + y.final('utf8');
});
t('no padding', () => {
  const x = c.createCipheriv('aes-128-cbc', bytes(16), bytes(16)).setAutoPadding(false);
  return x.update(bytes(32), null, 'hex') + x.final('hex');
});
// wrong use
const gcm = () => c.createCipheriv('aes-128-gcm', bytes(16), bytes(12));
t('name', () => c.createCipheriv('nope', bytes(16), bytes(16)));
t('key length', () => c.createCipheriv('aes-128-cbc', bytes(15), bytes(16)));
t('iv length', () => c.createCipheriv('aes-128-cbc', bytes(16), bytes(15)));
t('iv null', () => c.createCipheriv('aes-128-cbc', bytes(16), null));
t('iv type', () => c.createCipheriv('aes-128-cbc', bytes(16), 5));
t('key type', () => c.createCipheriv('aes-128-cbc', 5, bytes(16)));
t('name type', () => c.createCipheriv(5, bytes(16), bytes(16)));
t('tag length', () => c.createCipheriv('aes-128-ccm', bytes(16), bytes(12)));
t('tag length 2', () => c.createCipheriv('aes-128-gcm', bytes(16), bytes(12), { authTagLength: 17 }));
t('tag early', () => gcm().getAuthTag());
t('tag on encrypt', () => gcm().setAuthTag);
t('aad late', () => { const x = gcm(); x.final(); x.setAAD(bytes(3)); });
t('update late', () => { const x = gcm(); x.final(); x.update('a'); });
t('final twice', () => { const x = gcm(); x.final(); x.final(); });
t('update type', () => gcm().update(5));
t('encoding', () => gcm().update('a', 'utf8', 'nope'));
t('encoding change', () => { const x = gcm(); x.update('a', 'utf8', 'hex'); x.update('a', 'utf8', 'base64'); });
t('tag size', () => c.createDecipheriv('aes-128-gcm', bytes(16), bytes(12)).setAuthTag(bytes(3)));
t('tag twice', () => c.createDecipheriv('aes-128-gcm', bytes(16), bytes(12)).setAuthTag(bytes(16)).setAuthTag(bytes(16)));
t('info', () => JSON.stringify([c.getCipherInfo('aes-128-gcm'), c.getCipherInfo('AES-256-CBC'), c.getCipherInfo('nope') ?? null,
  c.getCipherInfo('aes-128-gcm', { ivLength: 20 }), c.getCipherInfo('aes-128-cbc', { keyLength: 3 }) ?? null]));
// streams
const x = c.createCipheriv('aes-256-cbc', bytes(32), bytes(16)), y = c.createDecipheriv('aes-256-cbc', bytes(32), bytes(16));
const got = [];
x.pipe(y).on('data', (d) => got.push(d)).on('end', () => console.log('stream', Buffer.concat(got).equals(bytes(5000))));
x.write(bytes(5000).subarray(0, 1234)); x.end(bytes(5000).subarray(1234));
const z = c.createDecipheriv('aes-256-cbc', bytes(32), bytes(16));
z.on('error', (e) => console.log('stream error', e.name)).on('data', () => {});
z.end(bytes(17));

// A large input, which goes through the cipher in parts: the length of each Buffer, and the sum of all.
{
  const big = Buffer.alloc(300000);
  for (let i = 0; i < big.length; i++) big[i] = i * 7 + (i >> 8);
  const sum = (list) => c.hash('sha256', Buffer.concat(list)).slice(0, 16);
  const sizes = (list) => list.map((b) => `${b.length}/${b.buffer.byteLength === b.length || b.length < 4096}`).join(' ');
  for (const [name, size, iv] of [['aes-128-cbc', 16, 16], ['aes-192-ecb', 24, 0], ['aes-256-ctr', 32, 16], ['aes-128-gcm', 16, 12], ['chacha20-poly1305', 32, 12]]) {
    for (const first of [0, 5, 16]) {
      for (const pads of [true, false]) {
        const [key, start] = [Buffer.alloc(size, 1), Buffer.alloc(iv, 2)];
        const run = (cipher, data) => {
          cipher.setAutoPadding(pads);
          return [cipher.update(data.subarray(0, first)), cipher.update(data.subarray(first)), cipher.final()];
        };
        const aead = iv === 12 ? { authTagLength: 16 } : {};
        const cipher = c.createCipheriv(name, key, iv ? start : null, aead);
        const sealed = run(cipher, big);
        const decipher = c.createDecipheriv(name, key, iv ? start : null, aead);
        if (iv === 12) decipher.setAuthTag(cipher.getAuthTag());
        const open = run(decipher, Buffer.concat(sealed));
        console.log(name, first, pads, sizes(sealed), sum(sealed), sizes(open), Buffer.concat(open).equals(big));
      }
    }
  }
}
