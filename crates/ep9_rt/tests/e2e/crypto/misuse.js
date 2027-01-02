// node:crypto: hostile input and wrong use. What a program learns from it, and that no wrong order of calls makes a
// wrong result or stops the process.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const keys = require('./lib/keys.js');
const { RSA_PKCS1_PADDING: PKCS1, RSA_NO_PADDING: NONE, RSA_PKCS1_PSS_PADDING: PSS, RSA_PKCS1_OAEP_PADDING: OAEP } = c.constants;
// (the library below has its own texts: only that there is an error)
const t = (label, f) => { let out; try { out = f(); } catch { out = 'refused'; } console.log(label, out); };
const rsa = c.createPrivateKey({ key: keys.rsa, format: 'jwk' });
const size = rsa.asymmetricKeyDetails.modulusLength / 8;
const data = Buffer.from('some data');

// A wrong PKCS #1 v1.5 padding is no error: the key and the input make a message, always the same one. (An error, or
// another time, would tell which inputs have a right padding, and with many of them that decrypts a message.)
{
  const open = (sent) => c.privateDecrypt({ key: rsa, padding: PKCS1 }, sent).toString('hex');
  const block = Buffer.alloc(size, 7);
  block[0] = 0; block[1] = 2; block[200] = 0;
  const change = (at, value) => { const b = Buffer.from(block); b[at] = value; return c.publicEncrypt({ key: rsa, padding: NONE }, b); };
  t('right padding', () => open(change(1, 2)));
  t('other kind', () => open(change(1, 1)));
  t('first byte', () => open(change(0, 1)));
  t('7 bytes of padding', () => open(change(9, 0)));
  t('8 bytes of padding', () => open(change(10, 0)));
  t('no end of the padding', () => open(change(200, 7)));
  t('the end at the end', () => JSON.stringify(open(c.publicEncrypt({ key: rsa, padding: PKCS1 }, Buffer.alloc(0)))));
  t('input of zeros', () => open(Buffer.alloc(size)));
  t('short input', () => open(Buffer.alloc(200, 3)));
  t('long input', () => open(Buffer.alloc(size + 1, 3)));
  t('input above the modulus', () => open(Buffer.alloc(size, 255)));
  t('empty input', () => open(Buffer.alloc(0)));
}

// An RSA-PSS key makes signatures of its kind and nothing else, and without more words its salt is as long as the hash.
{
  const { privateKey, publicKey } = c.generateKeyPairSync('rsa-pss', { modulusLength: 1024, hashAlgorithm: 'sha256', mgf1HashAlgorithm: 'sha256', saltLength: 24 });
  const free = c.generateKeyPairSync('rsa-pss', { modulusLength: 1024 });
  for (const padding of [PKCS1, NONE, OAEP]) {
    t(`pss key, padding ${padding}`, () => c.publicEncrypt({ key: publicKey, padding }, data).length);
    t(`pss key, padding ${padding}, open`, () => c.privateDecrypt({ key: privateKey, padding }, Buffer.alloc(128, 1)).length);
    t(`pss key, padding ${padding}, raw signature`, () => c.privateEncrypt({ key: privateKey, padding }, Buffer.alloc(padding === NONE ? 128 : 20, 1)).length);
  }
  t('pss key, digest of its hash', () => c.verify('sha256', data, publicKey, c.privateEncrypt({ key: privateKey, padding: PSS }, c.hash('sha256', data, 'buffer'))));
  t('pss key, digest of another', () => c.privateEncrypt({ key: privateKey, padding: PSS }, c.hash('sha1', data, 'buffer')).length);
  for (const hash of ['sha1', 'sha256', 'sha512']) {
    const s = c.sign(hash, data, free.privateKey);
    t('pss salt of ' + hash, () => [-2, -1, 0, 20, 32, 62].filter((saltLength) => c.verify(hash, data, { key: free.publicKey, saltLength }, s)).join());
  }
}

// No name of a hash function: SHA-256, or the one of the key. A curve takes any hash, Ed25519 takes none.
{
  const ec = c.createPrivateKey({ key: keys.p256, format: 'jwk' }), ed = c.createPrivateKey({ key: keys.ed25519, format: 'jwk' });
  const pss = c.generateKeyPairSync('rsa-pss', { modulusLength: 1024, hashAlgorithm: 'sha1' }).privateKey;
  for (const [name, key, hash] of [['rsa', rsa, 'sha256'], ['rsa-pss', pss, 'sha1'], ['ec', ec, 'sha256']]) {
    for (const none of [null, undefined]) t(`${name}, hash ${none}`, () => c.verify(hash, data, key, c.sign(none, data, key)) && c.verify(none, data, key, c.sign(hash, data, key)));
  }
  for (const hash of ['md5', 'ripemd160', 'md5-sha1', 'blake2b512', 'sha512-224', 'sm3', 'shake128']) {
    t('ec ' + hash, () => c.verify(hash, data, ec, c.sign(hash, data, ec)));
    t('ed25519 ' + hash, () => c.sign(hash, data, ed).length);
    t('ed25519 verify ' + hash, () => c.verify(hash, data, ed, c.sign(null, data, ed)));
  }
  t('rsa sm3', () => c.hash('sha256', c.sign('sm3', data, rsa)));
}

// CCM says the length of its message first: another length, or a second part, is no message, and there is no tag then.
{
  const key = Buffer.alloc(16, 1), iv = Buffer.alloc(12, 2), aad = Buffer.alloc(3, 3);
  const make = (decrypts, plaintextLength) => {
    const x = decrypts ? c.createDecipheriv('aes-128-ccm', key, iv, { authTagLength: 16 }) : c.createCipheriv('aes-128-ccm', key, iv, { authTagLength: 16 });
    if (plaintextLength !== undefined) x.setAAD(aad, { plaintextLength });
    return x;
  };
  const steps = (x, parts) => {
    const out = [];
    const step = (f) => { try { out.push(f().toString('hex')); } catch { out.push('refused'); } };
    for (const n of parts) step(() => x.update(Buffer.alloc(n, 9)));
    step(() => x.final());
    if (x.getAuthTag) step(() => x.getAuthTag());
    return out.join(' ');
  };
  for (const [length, ...parts] of [[5, 5], [5, 4], [5, 6], [5, 2, 3], [5, 4, 5], [0], [0, 0], [0, 1], [1], [1, 0], [undefined], [undefined, 4], [undefined, 2, 2]])
    t(`ccm ${length} [${parts}]`, () => steps(make(false, length), parts));
  for (const [length, ...parts] of [[5, 4], [5, 5, 5], [5]]) t(`ccm open ${length} [${parts}]`, () => {
    const x = make(true, length); x.setAuthTag(Buffer.alloc(16));
    return steps(x, parts);
  });
}

// `setAutoPadding(false)` in the middle: the block that waits for the end goes out with the next one.
for (const [first, then] of [[16, 16], [32, 0], [33, 15], [20, 12], [16, 1]]) t(`padding ${first} ${then}`, () => {
  const key = Buffer.alloc(16, 1), x = c.createDecipheriv('aes-128-cbc', key, key);
  const a = x.update(Buffer.alloc(first, 4), undefined, 'hex');
  x.setAutoPadding(false);
  const b = x.update(Buffer.alloc(then, 5), undefined, 'hex');
  let end; try { end = x.final('hex'); } catch { end = 'refused'; }
  return [a, b, end].join('|');
});

// The lengths of a nonce.
for (const [name, ...sizes] of [['aes-128-gcm', 0, 1, 128], ['chacha20-poly1305', 8, 11, 12, 13], ['aes-128-ccm', 6, 7, 13, 14]]) for (const n of sizes)
  t(`${name} nonce ${n}`, () => c.createCipheriv(name, Buffer.alloc(name[0] === 'c' ? 32 : 16), Buffer.alloc(n, 1), { authTagLength: 16 }).update('abc', 'latin1', 'hex'));
t('xts', () => { const x = c.createCipheriv('aes-256-xts', Buffer.from(Array.from({ length: 64 }, (_, i) => i)), Buffer.alloc(16)); try { x.update(''); } catch { } return x.update(Buffer.alloc(17), undefined, 'hex') + x.final('hex'); });
t('data after a late setAAD', () => {
  const x = c.createCipheriv('aes-128-gcm', Buffer.alloc(16), Buffer.alloc(12));
  const out = [x.update('abc', 'latin1', 'hex')];
  try { x.setAAD(Buffer.alloc(3)); out.push('taken'); } catch { out.push('refused'); }
  return [...out, x.update('def', 'latin1', 'hex'), x.final('hex'), x.getAuthTag().toString('hex')].join(' ');
});

// Names of no length, and a text of no length.
{
  const x = new c.X509Certificate(keys.cert);
  console.log('empty names', x.checkHost(''), x.checkEmail(''));
  console.log('empty spkac', [c.Certificate.verifySpkac(''), c.Certificate.exportPublicKey(''), c.Certificate.exportChallenge('')]);
}

// The program runs in the middle of a call: a setter that sees each error while it is made, and its own warnings.
{
  const sum = c.createHmac('sha1', 'a');
  const seen = [];
  const names = ['code', 'library', 'reason', 'opensslErrorStack', 'function'];
  for (const name of names) Object.defineProperty(Error.prototype, name, { configurable: true, set() { sum.update('x'); seen.push(1); }, get() { } });
  const open = (name, n) => c.createDecipheriv(name, Buffer.alloc(16), Buffer.alloc(n));
  const cbc = open('aes-128-cbc', 16), gcm = open('aes-128-gcm', 12);
  cbc.update(Buffer.alloc(16));
  gcm.setAuthTag(Buffer.alloc(16));
  gcm.update(Buffer.alloc(16));
  for (const x of [cbc, gcm]) { try { x.final(); console.log('no error'); } catch { } }
  for (const name of names) delete Error.prototype[name];
  console.log('setters', seen.length > 0, sum.update('y').digest().length);
  const old = process.emitWarning;
  let count = 0;
  process.emitWarning = () => { count++; open('aes-128-gcm', 12).setAuthTag(Buffer.alloc(8)); };
  open('aes-128-gcm', 12).setAuthTag(Buffer.alloc(8));
  process.emitWarning = old;
  console.log('warnings', count);
}

// webcrypto takes no short nonce for AES-GCM, which `createCipheriv` does.
(async () => {
  const key = await c.subtle.importKey('raw', Buffer.alloc(16), 'AES-GCM', false, ['encrypt']);
  for (const n of [0, 1, 11, 12, 13]) {
    const done = c.subtle.encrypt({ name: 'AES-GCM', iv: Buffer.alloc(n) }, key, data);
    console.log('webcrypto nonce', n, await done.then((v) => Buffer.from(v).toString('hex'), (e) => e.name));
  }
})();
