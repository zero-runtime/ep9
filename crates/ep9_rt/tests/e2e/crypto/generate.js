// node:crypto: generateKeyPair and generateKey for each kind, at once, with a callback and as a promise; keys in a worker.
// node: 24.22.1
// stress-every: 30
'use strict';
const c = require('crypto');
const { inspect, promisify } = require('util');
const { Worker, isMainThread, parentPort, workerData } = require('worker_threads');
if (!isMainThread) {
  const { secret, pub, key, web } = workerData;
  const { createVerify, KeyObject } = c;
  parentPort.postMessage([secret.export().toString('hex'), pub.type, pub.asymmetricKeyType, createVerify('sha256').update('x').verify(pub, c.createSign('sha256').update('x').sign(key)), key instanceof KeyObject, web.algorithm.name, web.usages].join());
  parentPort.postMessage({ secret, web });
  return;
}
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, '!', e.name, e.code); } };
const spki = { type: 'spki', format: 'pem' }, pkcs8 = { type: 'pkcs8', format: 'pem' };
const kinds = [['rsa', { modulusLength: 1024 }], ['rsa', { modulusLength: 1031, publicExponent: 3 }], ['rsa-pss', { modulusLength: 1024, hashAlgorithm: 'sha256', mgf1HashAlgorithm: 'sha1', saltLength: 16 }],
  ['ec', { namedCurve: 'P-256' }], ['ec', { namedCurve: 'secp256k1' }], ['ed25519'], ['x25519'], ['dh', { group: 'modp5' }], ['dsa', { modulusLength: 1024, divisorLength: 160 }]];
for (const [kind, options] of kinds) {
  t('sync ' + kind, () => {
    const { publicKey, privateKey } = c.generateKeyPairSync(kind, options);
    return [publicKey.type, privateKey.type, privateKey.asymmetricKeyType, inspect(publicKey.asymmetricKeyDetails), c.createPublicKey(privateKey).equals(publicKey)].join(' ');
  });
  t('  encoded', () => {
    const { publicKey, privateKey } = c.generateKeyPairSync(kind, { ...options, publicKeyEncoding: spki, privateKeyEncoding: { ...pkcs8, cipher: 'aes-128-cbc', passphrase: 'open' } });
    return [publicKey.split('\n')[0], privateKey.split('\n')[0], c.createPublicKey({ key: privateKey, passphrase: 'open' }).equals(c.createPublicKey(publicKey))].join(' ');
  });
}
t('aes', () => [128, 192, 256].map((length) => c.generateKeySync('aes', { length }).symmetricKeySize).join());
t('hmac', () => c.generateKeySync('hmac', { length: 123 }).symmetricKeySize);
t('aes length', () => c.generateKeySync('aes', { length: 5 }));
t('hmac length', () => c.generateKeySync('hmac', { length: 1 }));
t('kind', () => c.generateKeyPairSync('nope'));
t('key kind', () => c.generateKeySync('nope', { length: 8 }));
t('no options', () => c.generateKeyPairSync('rsa'));
t('no length', () => c.generateKeyPairSync('rsa', {}));
t('no curve', () => c.generateKeyPairSync('ec', {}));
t('curve', () => c.generateKeyPairSync('ec', { namedCurve: 'nope' }));
t('encoding', () => c.generateKeyPairSync('ec', { namedCurve: 'P-256', publicKeyEncoding: { type: 'nope', format: 'pem' } }));
t('group', () => c.generateKeyPairSync('dh', { group: 'nope' }));
t('both', () => c.generateKeyPairSync('dh', { group: 'modp5', prime: Buffer.alloc(3) }));
t('no callback', () => c.generateKeyPair('ed25519', {}));
(async () => {
  for (const [kind, options] of kinds) {
    await new Promise((done) => c.generateKeyPair(kind, options ?? {}, (e, publicKey, privateKey) => { console.log('callback', kind, e, publicKey.type, privateKey.type); done(); }));
  }
  const { publicKey: pub, privateKey: key } = await promisify(c.generateKeyPair)('ec', { namedCurve: 'P-256' });
  const secret = await promisify(c.generateKey)('aes', { length: 128 });
  console.log('promise', pub.type, key.type, secret.type);
  const web = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 128 }, true, ['encrypt']);
  const w = new Worker(__filename, { workerData: { secret, pub, key, web } });
  let i = 0;
  w.on('message', (m) => {
    if (i++ === 0) console.log('worker', m === [secret.export().toString('hex'), 'public', 'ec', true, true, 'AES-GCM', 'encrypt'].join());
    else console.log('back', m.secret.equals(secret), m.web instanceof CryptoKey, c.KeyObject.from(m.web).equals(c.KeyObject.from(web)));
  });
  w.on('exit', (code) => {
    console.log('exit', code);
  });
})();
