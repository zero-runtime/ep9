// node:crypto hardening regressions: uncloneable X509, strict PEM, timingSafeEqual, sign/p12 errors,
// disableEntropyCache UUID, AES-KWP unwrap, and WebCrypto JWK wrap/unwrap.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const { markAsUncloneable } = require('worker_threads');
const keys = require('./lib/keys.js');

const t = (label, f) => {
  try {
    console.log(label, f());
  } catch (e) {
    console.log(label, '!', e.name, e.code || '-', e.message);
  }
};

async function main() {
  // 1. markAsUncloneable: X509Certificate throws DataCloneError; KeyObject and CryptoKey ignore it.
  const x1 = new c.X509Certificate(keys.cert);
  const x2 = new c.X509Certificate(keys.cert);
  markAsUncloneable(x1);
  t('unclone x509', () => structuredClone(x1) instanceof c.X509Certificate);
  t('clone x509', () => structuredClone(x2).fingerprint256 === x2.fingerprint256);

  const sk = c.createSecretKey(Buffer.alloc(16, 7));
  const pk = c.createPrivateKey({ key: keys.ed25519, format: 'jwk' });
  const pub = c.createPublicKey(pk);
  markAsUncloneable(sk);
  markAsUncloneable(pk);
  markAsUncloneable(pub);
  t('unclone secretKey', () => structuredClone(sk).type);
  t('unclone privateKey', () => structuredClone(pk).asymmetricKeyType);
  t('unclone publicKey', () => structuredClone(pub).asymmetricKeyType);

  const ck = await c.subtle.generateKey({ name: 'HMAC', hash: 'SHA-256' }, false, ['sign', 'verify']);
  markAsUncloneable(ck);
  t('unclone cryptoKey', () => [structuredClone(ck).type, structuredClone(ck).extractable].join(','));

  // 2. Strict X509Certificate PEM parsing.
  const pem = x2.toString();
  const mid = Math.floor(pem.length / 2);
  const checkPem = (label, input) => {
    try {
      const parsed = new c.X509Certificate(input);
      console.log(label, 'ok', parsed.fingerprint256 === x2.fingerprint256);
    } catch (e) {
      console.log(label, '!', e.name, e.code);
    }
  };
  checkPem('pem trailing', pem.replace('-----END CERTIFICATE-----', '-----END CERTIFICATE-----TRAILING'));
  checkPem('pem no_nl_end', pem.replace('\n-----END CERTIFICATE-----', '-----END CERTIFICATE-----'));
  checkPem('pem formfeeds', pem.slice(0, mid) + '\x0c\x0c\x0c\x0c' + pem.slice(mid));
  checkPem('pem vtabs', pem.slice(0, mid) + '\x0b\x0b\x0b\x0b' + pem.slice(mid));
  checkPem('pem spaces4', pem.slice(0, mid) + '    ' + pem.slice(mid));
  checkPem('pem trailing_ws', pem.replace('-----END CERTIFICATE-----\n', '-----END CERTIFICATE-----   \t\n'));

  // 3. timingSafeEqual: non-constructible + constant-time checks across sizes and SAB.
  console.log('tse proto', c.timingSafeEqual.prototype);
  try {
    new c.timingSafeEqual(Buffer.alloc(1), Buffer.alloc(1));
    console.log('new tse', 'unexpected ok');
  } catch (e) {
    console.log('new tse !', e.name, e.message.includes('is not a constructor'));
  }
  for (const size of [0, 16, 128, 2048]) {
    const a = Buffer.alloc(size, 0x5a);
    const b = Buffer.alloc(size, 0x5a);
    const eq = c.timingSafeEqual(a, b);
    let diff = false;
    if (size > 0) {
      b[size - 1] ^= 1;
      diff = c.timingSafeEqual(a, b);
    }
    console.log('tse', size, eq, diff);
  }
  const sab1 = new Uint8Array(new SharedArrayBuffer(96));
  const sab2 = new Uint8Array(new SharedArrayBuffer(96));
  sab1.fill(0x33);
  sab2.fill(0x33);
  const sabEq = c.timingSafeEqual(sab1, sab2);
  sab2[40] ^= 0x80;
  console.log('tse sab', sabEq, c.timingSafeEqual(sab1, sab2));

  // 4. Sign missing key error formatting & parsePKCS12 NUL passphrase.
  t('sign no key', () => {
    try {
      c.createSign('sha256').sign();
    } catch (e) {
      return [e.toString(), e.code].join(' | ');
    }
  });
  t('p12 nul str', () => c.parsePKCS12(keys.pfx, { passphrase: 'abc\0def' }));
  t('p12 nul buf', () => c.parsePKCS12(keys.pfx, { passphrase: Buffer.from('abc\0def') }));

  // 5. randomUUID / randomUUIDv7 disableEntropyCache.
  const isUuid = (s, ver) =>
    typeof s === 'string' &&
    s.length === 36 &&
    s[8] === '-' && s[13] === '-' && s[18] === '-' && s[23] === '-' &&
    s[14] === ver &&
    '89ab'.includes(s[19]);
  const u1 = c.randomUUID({ disableEntropyCache: true });
  const u2 = c.randomUUID({ disableEntropyCache: true });
  const u3 = c.randomUUID({ disableEntropyCache: false });
  const v7a = c.randomUUIDv7({ disableEntropyCache: true });
  const v7b = c.randomUUIDv7({ disableEntropyCache: true });
  console.log('uuid v4', isUuid(u1, '4'), isUuid(u2, '4'), isUuid(u3, '4'), u1 !== u2);
  console.log('uuid v7', isUuid(v7a, '7'), isUuid(v7b, '7'), v7a !== v7b);
  t('uuid bad opt', () => c.randomUUID({ disableEntropyCache: 'yes' }));

  // 6. AES-KWP (id-aes128-wrap-pad) round-trip + tampered rejection.
  const kwpKey = Buffer.alloc(16, 0x22);
  const kwpIv = Buffer.from([0xa6, 0x59, 0x59, 0xa6]);
  for (const len of [1, 7, 8, 15, 16, 31]) {
    const pt = Buffer.alloc(len);
    for (let i = 0; i < len; i++) pt[i] = (i * 13 + 5) & 0xff;
    const enc = c.createCipheriv('id-aes128-wrap-pad', kwpKey, kwpIv);
    const ct = Buffer.concat([enc.update(pt), enc.final()]);
    const dec = c.createDecipheriv('id-aes128-wrap-pad', kwpKey, kwpIv);
    const back = Buffer.concat([dec.update(ct), dec.final()]);
    const badCt = Buffer.from(ct);
    badCt[0] ^= 1;
    let rejected = false;
    try {
      const dec2 = c.createDecipheriv('id-aes128-wrap-pad', kwpKey, kwpIv);
      Buffer.concat([dec2.update(badCt), dec2.final()]);
    } catch {
      rejected = true;
    }
    console.log('kwp', len, back.equals(pt), rejected);
  }

  // 7. WebCrypto wrapKey/unwrapKey JWK with AES-KW and AES-GCM.
  const wrapKey = await c.subtle.generateKey({ name: 'AES-KW', length: 128 }, false, ['wrapKey', 'unwrapKey']);
  const inner = await c.subtle.generateKey({ name: 'HMAC', hash: 'SHA-256', length: 256 }, true, ['sign', 'verify']);
  const wrapped = await c.subtle.wrapKey('jwk', inner, wrapKey, 'AES-KW');
  const unwrapped = await c.subtle.unwrapKey('jwk', wrapped, wrapKey, 'AES-KW', { name: 'HMAC', hash: 'SHA-256' }, true, ['sign', 'verify']);
  const rawA = Buffer.from(await c.subtle.exportKey('raw', inner));
  const rawB = Buffer.from(await c.subtle.exportKey('raw', unwrapped));
  console.log('webcrypto wrap jwk', rawA.equals(rawB), unwrapped.algorithm.name);
}

main().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
