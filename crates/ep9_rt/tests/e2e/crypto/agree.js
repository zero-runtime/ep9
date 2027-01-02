// node:crypto: key derivation, DH, ECDH, X25519 and primes, at once and with a callback.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const keys = require('./lib/keys.js');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, '!', e.name, e.code); } };
const hex = (b) => Buffer.from(b).toString('hex');
for (const h of ['md5', 'sha1', 'sha256', 'sha512', 'sha3-256', 'ripemd160', 'blake2s256', 'sm3']) {
  t('pbkdf2 ' + h, () => hex(c.pbkdf2Sync('password', 'salt', 3, 70, h)));
  t('hkdf ' + h, () => hex(c.hkdfSync(h, 'key', 'salt', 'info', 70)));
}
t('hkdf empty', () => hex(c.hkdfSync('sha256', Buffer.alloc(0), '', '', 33)));
t('hkdf key', () => hex(c.hkdfSync('sha256', c.createSecretKey(Buffer.from('key')), 'salt', 'info', 20)));
t('hkdf most', () => c.hkdfSync('sha256', 'k', '', '', 255 * 32).byteLength);
t('hkdf long', () => c.hkdfSync('sha256', 'k', '', '', 255 * 32 + 1));
t('hkdf info', () => c.hkdfSync('sha256', 'k', '', Buffer.alloc(1025), 1));
t('scrypt', () => hex(c.scryptSync('pass', 'salt', 64, { N: 16, r: 8, p: 2 })));
t('scrypt names', () => hex(c.scryptSync('pass', 'salt', 20, { cost: 32, blockSize: 4, parallelization: 1 })));
t('scrypt both', () => c.scryptSync('pass', 'salt', 20, { cost: 32, N: 32 }));
t('scrypt N', () => c.scryptSync('pass', 'salt', 20, { N: 15 }));
t('scrypt memory', () => c.scryptSync('pass', 'salt', 20, { N: 2 ** 16 }));
t('pbkdf2 digest', () => c.pbkdf2Sync('a', 'b', 1, 1, 'nope'));
t('pbkdf2 rounds', () => c.pbkdf2Sync('a', 'b', 0, 1, 'sha1'));
t('pbkdf2 type', () => c.pbkdf2Sync('a', 'b', 1, 1));
t('pbkdf2 callback', () => c.pbkdf2('a', 'b', 1, 1, 'sha1'));
// Diffie-Hellman
t('groups', () => ['modp1', 'modp2', 'modp5', 'modp14', 'modp15', 'modp16', 'modp17', 'modp18'].map((name) => {
  const g = c.getDiffieHellman(name);
  return g.getPrime().length + g.getGenerator('hex') + g.verifyError;
}).join());
t('dh', () => {
  const prime = c.getDiffieHellman('modp5').getPrime();
  const a = c.createDiffieHellman(prime, 2), b = c.createDiffieHellman(prime.toString('hex'), 'hex', Buffer.from([2]));
  a.setPrivateKey(Buffer.alloc(24, 5)); b.setPrivateKey('07'.repeat(24), 'hex');
  const A = a.generateKeys(), B = b.generateKeys('base64');
  const s = a.computeSecret(B, 'base64', 'hex');
  return [hex(c.createHash('sha1').update(A).digest()), s === b.computeSecret(A, null, 'hex'), s.slice(0, 40), a.verifyError].join(' ');
});
t('dh generator', () => c.createDiffieHellman(Buffer.from([13]), 1));
t('dh no key', () => c.createDiffieHellman(c.getDiffieHellman('modp5').getPrime()).getPublicKey());
t('dh group', () => c.getDiffieHellman('modp3'));
t('dh set', () => c.getDiffieHellman('modp5').setPrivateKey);
// ECDH
for (const curve of ['prime256v1', 'secp384r1', 'secp521r1', 'secp256k1', 'secp224r1']) {
  t(curve, () => {
    const a = c.createECDH(curve), b = c.createECDH(curve);
    a.setPrivateKey('11'.repeat(28), 'hex'); b.setPrivateKey(Buffer.alloc(28, 9));
    const point = a.getPublicKey('hex', 'compressed');
    const s = b.computeSecret(point, 'hex');
    return [point, a.getPublicKey('hex', 'hybrid').slice(0, 2), c.ECDH.convertKey(point, curve, 'hex', 'hex', 'uncompressed') === a.getPublicKey('hex'),
      s.equals(a.computeSecret(b.getPublicKey())), hex(s)].join(' ');
  });
}
t('curve', () => c.createECDH('nope'));
t('point', () => c.createECDH('prime256v1').generateKeys('hex', 'nope'));
t('no private', () => c.createECDH('prime256v1').getPrivateKey());
t('scalar', () => c.createECDH('prime256v1').setPrivateKey(Buffer.alloc(32, 255)));
t('other key', () => { const a = c.createECDH('prime256v1'); a.generateKeys(); a.computeSecret(Buffer.alloc(65)); });
t('x25519', () => {
  const privateKey = c.createPrivateKey({ key: keys.x25519, format: 'jwk' });
  return hex(c.diffieHellman({ privateKey, publicKey: c.createPublicKey(privateKey) }));
});
t('mixed', () => c.diffieHellman({ privateKey: c.createPrivateKey({ key: keys.x25519, format: 'jwk' }), publicKey: c.createPublicKey({ key: keys.p256, format: 'jwk' }) }));
// primes
t('primes', () => [2n, 3n, 4n, 561n, 7919n, 2n ** 127n - 1n, 2n ** 128n + 1n, Buffer.from([1, 1])].map((n) => c.checkPrimeSync(n)).join());
t('prime', () => { const n = c.generatePrimeSync(40, { bigint: true, add: 30n, rem: 7n }); return [n % 30n, c.checkPrimeSync(n), n >> 39n].join(); });
t('safe', () => { const n = c.generatePrimeSync(32, { bigint: true, safe: true }); return c.checkPrimeSync((n - 1n) / 2n); });
t('prime size', () => c.generatePrimeSync(0));
t('prime add', () => c.generatePrimeSync(8, { add: 2n ** 20n }));
// with a callback, in order
const steps = [
  (next) => c.pbkdf2('password', 'salt', 3, 20, 'sha256', next),
  (next) => c.pbkdf2('password', 'salt', 40000, 20, 'sha256', next),
  (next) => c.hkdf('sha256', 'key', 'salt', 'info', 20, next),
  (next) => c.scrypt('pass', 'salt', 20, next),
  (next) => c.checkPrime(7919n, next),
  (next) => c.generatePrime(64, next),
  (next) => c.diffieHellman({ privateKey: c.createPrivateKey({ key: keys.p256, format: 'jwk' }), publicKey: c.createPublicKey({ key: keys.p256, format: 'jwk' }) }, next),
];
(function step(i) {
  if (i === steps.length) return;
  let isLate = false;
  steps[i]((e, v) => { console.log('callback', i, e, isLate, typeof v === 'boolean' ? v : i === 5 ? v.byteLength : hex(v)); step(i + 1); });
  isLate = true;
})(0);
