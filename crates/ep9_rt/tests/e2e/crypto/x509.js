// node:crypto: X509Certificate, its fields and checks, and the old form of a certificate.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const { inspect } = require('util');
const keys = require('./lib/keys.js');
// (the certificates of node's tests have a mail address in their names: it is not printed)
const { format } = require('util');
const print = console.log;
console.log = (...args) => print(format(...args).replace(/(emailAddress(?:=|: '))[^\n',]+/g, '$1..'));
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, '!', e.name, e.code); } };
for (const name of ['cert', 'caCert', 'altCert', 'infoCert', 'ecCert']) {
  const x = new c.X509Certificate(keys[name]);
  console.log('==', name);
  for (const field of ['subject', 'issuer', 'subjectAltName', 'infoAccess', 'validFrom', 'validTo', 'serialNumber', 'fingerprint', 'fingerprint256', 'fingerprint512',
    'keyUsage', 'ca', 'signatureAlgorithm', 'signatureAlgorithmOid']) t(field, () => inspect(x[field]));
  t('dates', () => x.validFromDate.toISOString() + ' ' + x.validToDate.toISOString());
  t('raw', () => x.raw.equals(keys[name]));
  t('pem', () => x.toString() === x.toJSON() && new c.X509Certificate(x.toString()).fingerprint === x.fingerprint);
  t('key', () => [x.publicKey.asymmetricKeyType, x.publicKey === x.publicKey].join());
  t('self', () => [x.checkIssued(x), x.verify(x.publicKey)].join());
  t('old', () => inspect(x.toLegacyObject()));
}
const x = new c.X509Certificate(keys.cert), ca = new c.X509Certificate(keys.caCert);
t('issued', () => [x.checkIssued(ca), ca.checkIssued(x), x.verify(ca.publicKey), ca.verify(x.publicKey)].join());
t('host', () => [x.checkHost('agent1'), x.checkHost('nope'), x.checkHost('agent1', { subject: 'never' }), x.checkEmail('a@b.c'), x.checkIP('127.0.0.1')].join());
t('private', () => [x.checkPrivateKey(c.createPrivateKey({ key: keys.p256, format: 'jwk' })),
  new c.X509Certificate(keys.cert).checkPrivateKey(c.createPrivateKey({ key: keys.rsa, format: 'jwk' }))].join());
t('inspect', () => inspect(x));
t('tag', () => Object.prototype.toString.call(x) + ' ' + Object.keys(x).join());
t('clone', () => { const y = structuredClone(x); return [y.fingerprint === x.fingerprint, y instanceof c.X509Certificate].join(); });
t('none', () => new c.X509Certificate());
t('junk', () => { try { new c.X509Certificate('junk'); } catch (e) { return e.name + !!e.code; } });
t('host type', () => x.checkHost(5));
t('host subject', () => x.checkHost('a', { subject: 'nope' }));
t('issuer type', () => x.checkIssued({}));
t('verify type', () => x.verify(5));
t('private type', () => x.checkPrivateKey(ca.publicKey));
t('getter', () => Object.getOwnPropertyDescriptor(c.X509Certificate.prototype, 'subject').get.call({}));
