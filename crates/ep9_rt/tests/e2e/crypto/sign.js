// node:crypto: sign and verify for each kind of key, RSA encryption, Certificate, in parts and with a callback.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const keys = require('./lib/keys.js');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, '!', e.name, e.code); } };
const sum = (v) => c.createHash('sha1').update(v).digest('hex').slice(0, 16);
const of = (jwk) => c.createPrivateKey({ key: jwk, format: 'jwk' });
const der = (key) => c.createPrivateKey({ key, format: 'der', type: 'pkcs8' });
const rsa = of(keys.rsa), pss = der(keys.rsaPss), p256 = of(keys.p256), p384 = of(keys.p384), k256 = of(keys.k256), ed = of(keys.ed25519), dsa = der(keys.dsa);
const data = Buffer.from('some data to sign');
const { RSA_PKCS1_PSS_PADDING: PSS, RSA_PKCS1_PADDING: PKCS1, RSA_PKCS1_OAEP_PADDING: OAEP, RSA_NO_PADDING: NONE } = c.constants;
// one signature has one form
for (const h of ['md5', 'sha1', 'sha224', 'sha256', 'sha384', 'sha512', 'sha512-256', 'sha3-256', 'RSA-SHA256']) t('rsa ' + h, () => sum(c.sign(h, data, rsa)));
t('rsa parts', () => sum(c.createSign('sha256').update('some data').update(' to sign').sign(rsa)) === sum(c.sign('sha256', data, rsa)));
t('ed25519', () => c.sign(null, data, ed).toString('hex'));
// others are random: the way back
const bad = Buffer.from('other data');
for (const [name, h, key, more] of [['rsa', 'sha256', rsa], ['rsa pss', 'sha256', rsa, { padding: PSS }], ['rsa pss 10', 'sha512', rsa, { padding: PSS, saltLength: 10 }],
  ['pss key', 'sha256', pss], ['p256', 'sha256', p256], ['p256 p1363', 'sha256', p256, { dsaEncoding: 'ieee-p1363' }], ['p384', 'sha1', p384], ['k256', 'sha512', k256],
  ['ed25519', null, ed], ['dsa', 'sha256', dsa], ['dsa p1363', 'sha256', dsa, { dsaEncoding: 'ieee-p1363' }]]) {
  t('verify ' + name, () => {
    const pub = c.createPublicKey(key), s = c.sign(h, data, { key, ...more });
    const out = [c.verify(h, data, { key: pub, ...more }, s), c.verify(h, bad, { key: pub, ...more }, s), c.verify(h, data, { key: pub, ...more }, s.subarray(1))];
    if (h) out.push(c.createVerify(h).update(data).verify({ key: pub, ...more }, c.createSign(h).update(data).sign({ key, ...more, }, 'hex'), 'hex'));
    return out.concat(name.includes('p1363') || name.includes('rsa') ? s.length : '').join(' ');
  });
}
// RSA encryption
for (const [name, padding, more] of [['pkcs1', PKCS1], ['oaep', OAEP], ['oaep sha256', OAEP, { oaepHash: 'sha256', oaepLabel: Buffer.from('label') }]]) {
  t('encrypt ' + name, () => c.privateDecrypt({ key: rsa, padding, ...more }, c.publicEncrypt({ key: rsa, padding, ...more }, data)).equals(data));
}
t('encrypt private', () => { const s = c.privateEncrypt(rsa, data); return sum(s) + c.publicDecrypt(c.createPublicKey(rsa), s).equals(data); });
t('encrypt none', () => { const m = Buffer.alloc(256, 7); m[0] = 0; const s = c.publicEncrypt({ key: rsa, padding: NONE }, m); return sum(s) + c.privateDecrypt({ key: rsa, padding: NONE }, s).equals(m); });
t('encrypt long', () => { try { c.publicEncrypt(rsa, Buffer.alloc(300)); } catch (e) { return e.name + !!e.code; } });
// wrong use
t('hash', () => c.createSign('nope'));
t('key', () => c.createSign('sha256').sign(5));
t('no key', () => c.createSign('sha256').sign());
t('public', () => c.createSign('sha256').sign(c.createPublicKey(p256)));
t('data', () => c.sign('sha256', 5, rsa));
t('signature', () => c.verify('sha256', data, rsa, 5));
t('salt', () => c.sign('sha256', data, { key: rsa, padding: PSS, saltLength: 'a' }));
t('encoding', () => c.sign('sha256', data, { key: p256, dsaEncoding: 'nope' }));
t('update late', () => { const s = c.createSign('sha256'); s.update('a').sign(rsa); s.update('b'); });
t('sign stream', () => { const s = c.createSign('sha256'); s.write('some data'); s.end(' to sign'); return sum(s.sign(rsa)) === sum(c.sign('sha256', data, rsa)); });
// Certificate
const { Certificate } = c;
// (the signature of this one has md5, which OpenSSL takes and BoringSSL does not)
t('spkac', () => [Certificate.exportChallenge(keys.spkac), sum(Certificate.exportPublicKey(keys.spkac)),
  new Certificate().verifySpkac(Buffer.from('junk')), JSON.stringify(Certificate.exportChallenge('junk')), Certificate() instanceof Certificate].join(' '));
// with a callback
c.sign('sha256', data, rsa, (e, s) => {
  console.log('sign', e, sum(s));
  c.verify('sha256', data, rsa, s, (e, ok) => {
    console.log('verify', e, ok);
    c.sign(null, data, ed, (e, s) => console.log('ed25519', e, sum(s)));
  });
});
