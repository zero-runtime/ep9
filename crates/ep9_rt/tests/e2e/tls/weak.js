// stress-every: 200
// node:tls: the security level of OpenSSL (2, or `@SECLEVEL`), chains that are broken, and the words of cipher strings.
'use strict';
const tls = require('tls'), { file, pair, meet } = require('./lib/help.js');
(async () => {
  const verdict = async (name, client) => { const { client: c } = await meet(open(name), { rejectUnauthorized: false, ...client }); return c.slice(0, 3).join(' '); }, open = (name) => ({ ...pair(name), ciphers: 'DEFAULT:@SECLEVEL=0' });
  for (const level of ['', ':@SECLEVEL=0', ':@SECLEVEL=1', ':@SECLEVEL=2']) for (const name of ['rsa', 'sha1', 'small', 'expired', 'self']) console.log(`${name}${level} ${await verdict(name, { ciphers: `DEFAULT${level}` })}`);
  for (const name of ['sha1', 'small']) console.log(name, (await meet(open(name), {})).client.join(' '));
  // the level of the server counts for the certificate of a client
  for (const ciphers of ['DEFAULT', 'DEFAULT:@SECLEVEL=0']) console.log('client', (await meet({ requestCert: true, rejectUnauthorized: false, ca: file('ca.crt'), ciphers }, pair('sha1'))).server.slice(0, 3).join(' '));
  // `cert`: each block must be good; `ca`: as far as it can be read
  const good = file('small.crt'), broken = Buffer.from('-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n'), { key } = pair('small');
  const make = (name, options) => { try { tls.createSecureContext(options); console.log(name, 'good'); } catch (e) { console.log(name, e.name, typeof e.code, e.message.length > 0); } };
  const ciphers = 'DEFAULT:@SECLEVEL=1'; make('a short key in the chain', { key, cert: good }); make('whole', { key, cert: good, ciphers }); make('words behind', { ciphers, key, cert: Buffer.concat([good, Buffer.from('words\n')]) }); make('a broken block behind', { ciphers, key, cert: Buffer.concat([good, broken]) }); make('cut', { ciphers, key, cert: good.subarray(0, good.length - 60) }); make('not base64', { ciphers, key, cert: `${good}-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n` }); make('a broken block in ca', { ca: Buffer.concat([good, broken]) }); make('only broken', { cert: broken });
  for (const list of ['ECDH+AESGCM:DH+AESGCM:ECDH+AES256:!aNULL:!MD5', 'EECDH+AESGCM', 'DH+AES', 'ALL:!ALL', 'ECDHE-RSA-AES128-GCM-SHA256:!aRSA', 'HIGH:!aNULL:!MD5', 'aSRP', 'MD5', 'RC4']) make(list, { ciphers: list });
})();
