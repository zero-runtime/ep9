// node:crypto: KeyObject of each kind, its details, its formats in and out, and the errors of wrong use.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const { inspect, types, isDeepStrictEqual } = require('util');
const keys = require('./lib/keys.js');
// (the certificates of node's tests have a mail address in their names: it is not printed)
const { format } = require('util');
const print = console.log;
console.log = (...args) => print(format(...args).replace(/(emailAddress(?:=|: '))[^\n',]+/g, '$1..'));
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, '!', e.name, e.code); } };
const sum = (v) => c.createHash('sha1').update(v).digest('hex').slice(0, 16);
// secret keys
const secret = c.createSecretKey('0123456789abcdef', 'utf8');
t('secret', () => [secret.type, secret.symmetricKeySize, secret.asymmetricKeyType, secret.export(), JSON.stringify(secret.export({ format: 'jwk' })),
  Object.prototype.toString.call(secret), inspect(secret), secret.constructor.name, secret instanceof c.KeyObject].join());
t('secret equals', () => [secret.equals(c.createSecretKey(Buffer.from('0123456789abcdef'))), secret.equals(c.createSecretKey(Buffer.from('0'))),
  isDeepStrictEqual(secret, c.createSecretKey('0123456789abcdef', 'utf8')), types.isKeyObject(secret), types.isKeyObject({})].join());
t('secret empty', () => c.createSecretKey(Buffer.alloc(0)).symmetricKeySize);
t('secret type', () => c.createSecretKey(5));
t('equals type', () => secret.equals(5));
t('illegal', () => new c.KeyObject('secret', {}));
t('illegal type', () => new c.KeyObject('nope', {}));
t('getter', () => Object.getOwnPropertyDescriptor(Object.getPrototypeOf(secret), 'symmetricKeySize').get.call({}));
// each kind: from its first form to all others and back
const first = {
  rsa: { key: keys.rsa, format: 'jwk' }, p256: { key: keys.p256, format: 'jwk' }, p384: { key: keys.p384, format: 'jwk' }, k256: { key: keys.k256, format: 'jwk' },
  ed25519: { key: keys.ed25519, format: 'jwk' }, x25519: { key: keys.x25519, format: 'jwk' },
  rsaPss: { key: keys.rsaPss, format: 'der', type: 'pkcs8' }, dsa: { key: keys.dsa, format: 'der', type: 'pkcs8' }, dh: { key: keys.dh, format: 'der', type: 'pkcs8' },
};
for (const [name, from] of Object.entries(first)) {
  const key = c.createPrivateKey(from), pub = c.createPublicKey(key);
  t(name, () => [key.type, pub.type, key.asymmetricKeyType, inspect(key.asymmetricKeyDetails), inspect(pub), key.symmetricKeySize].join(' '));
  for (const format of ['pem', 'der']) {
    for (const [k, type] of [[key, 'pkcs8'], [key, 'pkcs1'], [key, 'sec1'], [pub, 'spki'], [pub, 'pkcs1']]) {
      t(`  ${k.type} ${type} ${format}`, () => {
        const out = k.export({ type, format });
        const back = (k === key ? c.createPrivateKey : c.createPublicKey)({ key: out, format, type });
        return [out.length, sum(out), back.equals(k)].join(' ');
      });
    }
  }
  t('  jwk', () => [JSON.stringify(key.export({ format: 'jwk' })) === JSON.stringify(from.key), Object.keys(pub.export({ format: 'jwk' })).join(),
    c.createPublicKey({ key: pub.export({ format: 'jwk' }), format: 'jwk' }).equals(pub)].join(' '));
  for (const format of ['raw-public', 'raw-private', 'raw-seed']) {
    t('  ' + format, () => sum((format === 'raw-public' ? pub : key).export({ format })));
  }
  t('  locked', () => {
    const how = { type: 'pkcs8', format: 'pem', cipher: 'aes-256-cbc', passphrase: 'open' };
    const out = key.export(how);
    const back = c.createPrivateKey({ key: out, passphrase: 'open' });
    let isOpen = true;
    try { c.createPrivateKey({ key: out }); } catch { isOpen = false; }
    return [out.split('\n')[0], back.equals(key), isOpen].join(' ');
  });
}
// wrong input
t('no key', () => c.createPrivateKey());
t('number', () => c.createPublicKey(5));
t('no type', () => c.createPrivateKey({ key: Buffer.alloc(5), format: 'der' }));
t('bad type', () => c.createPrivateKey({ key: Buffer.alloc(5), format: 'der', type: 'nope' }));
t('bad format', () => c.createPrivateKey({ key: 'a', format: 'nope' }));
t('public as private', () => c.createPrivateKey(c.createPublicKey(first.p256)));
t('public of secret', () => c.createPublicKey(secret));
t('jwk kind', () => c.createPublicKey({ key: { kty: 'nope' }, format: 'jwk' }));
t('jwk part', () => c.createPublicKey({ key: { kty: 'EC', crv: 'P-256', x: 1, y: '' }, format: 'jwk' }));
t('jwk curve', () => c.createPublicKey({ key: { kty: 'EC', crv: 'nope', x: '', y: '' }, format: 'jwk' }));
t('jwk point', () => c.createPublicKey({ key: { ...keys.p256, x: keys.p256.y }, format: 'jwk' }));
t('export no options', () => c.createPublicKey(first.p256).export());
t('export type', () => c.createPublicKey(first.p256).export({ type: 'sec1', format: 'pem' }));
t('export cipher', () => c.createPrivateKey(first.p256).export({ type: 'pkcs8', format: 'pem', cipher: 'nope', passphrase: 'a' }));
t('export passphrase', () => c.createPrivateKey(first.p256).export({ type: 'pkcs8', format: 'pem', cipher: 'aes-128-cbc' }));
t('export secret', () => secret.export({ format: 'pem' }));
// PKCS#12
t('pfx', () => { const p = c.parsePKCS12(keys.pfx, { passphrase: '' }); return [p.privateKey?.asymmetricKeyType, p.certificate?.subject, p.additionalCertificates?.length].join(); });
t('pfx junk', () => c.parsePKCS12(Buffer.from('junk')));
