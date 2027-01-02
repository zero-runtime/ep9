// stress-every: 200
// node:tls: the context for a name gives its certificate and its authorities. The versions, the ciphers, the curves and the
// signature algorithms stay those of the server: else a name would bring back what the program had turned off.
'use strict';
const tls = require('tls'), net = require('net'), { file, pair, meet, once, code, listen } = require('./lib/help.js');
(async () => {
  const ca = file('ca.crt'), cn = (c) => c?.subject?.CN; const show = async (name, main, other, client) => {
    for (const how of ['addContext', 'SNICallback']) {
      const options = how === 'addContext' ? main : { ...main, SNICallback: (n, cb) => setImmediate(cb, null, tls.createSecureContext(other)) }; let seen = '';
      const { server, client: c } = await meet(options, client, (k, s) => { if (how === 'addContext') s.addContext('localhost', other); k.prependOnceListener('secureConnect', () => { seen = `${k.getProtocol()} ${k.getCipher().name} ${k.getEphemeralKeyInfo().name ?? ''} ${cn(k.getPeerCertificate())}`; }); });
      console.log(`${name}, ${how}: ${seen || c.join(' ')} | ${server[0]}${server[0] === 'secure' ? ` ${server[1]} ${server[2]}` : ''}`);
    }
  };
  const ec = pair('ec'), loose = { ca: undefined, rejectUnauthorized: false };
  await show('a server with TLS 1.3 only', { minVersion: 'TLSv1.3' }, ec, { maxVersion: 'TLSv1.2', ...loose });
  await show('a server with TLS 1.2 only', { maxVersion: 'TLSv1.2', ciphers: 'ECDHE+AES128' }, ec, loose);
  await show('a server with one cipher', { ciphers: 'TLS_AES_128_GCM_SHA256' }, ec, loose);
  await show('a server with one curve', { ecdhCurve: 'P-384' }, ec, loose);
  await show('versions of the context', {}, { ...ec, minVersion: 'TLSv1.3' }, { maxVersion: 'TLSv1.2', ciphers: 'ECDHE+AES128', ...loose });
  await show('ciphers of the context', { maxVersion: 'TLSv1.2', ciphers: 'ECDHE+AES256' }, { ...ec, ciphers: 'ECDHE+AES128' }, loose);
  await show('no certificate', {}, { minVersion: 'TLSv1.3' }, { maxVersion: 'TLSv1.2', ciphers: 'ECDHE+AES128' });
  // the authorities for the certificate of the client: those of the context, if it has a certificate
  const asks = { requestCert: true, rejectUnauthorized: false, maxVersion: 'TLSv1.2', ciphers: 'ECDHE+AES128' }, mine = { ...loose, ...pair('client') };
  await show('authorities of the context', { ...asks, ca: file('self.crt') }, { ...ec, ca }, mine);
  await show('authorities of the server', { ...asks, ca }, { ...ec, ca: file('self.crt') }, mine);
  await show('authorities, no certificate', { ...asks, ca }, { ca: file('self.crt') }, mine);
  // the group of the key exchange: the first one of the server that the client has sent a key for, and no slow one
  for (const ecdhCurve of ['auto', 'X25519:P-256:P-384', 'P-384:X25519', 'P-384:P-256', 'P-384']) for (const maxVersion of ['TLSv1.2', 'TLSv1.3']) for (const honorCipherOrder of [true, false]) { let seen; await meet({ honorCipherOrder }, { ecdhCurve, maxVersion }, (k) => k.once('secureConnect', () => { seen = k.getEphemeralKeyInfo().name; })); console.log(ecdhCurve, maxVersion, honorCipherOrder, seen); }
  for (const ecdhCurve of ['P-384:X25519', 'P-384', 'P-256:X25519']) { let seen; await meet({ ecdhCurve }, { maxVersion: 'TLSv1.2' }, (k) => k.once('secureConnect', () => { seen = k.getEphemeralKeyInfo().name; })); console.log('server', ecdhCurve, seen); }
  // a client that comes back with an older version, and says so (`TLS_FALLBACK_SCSV`, in the place of the last suite of its list)
  const hello = await new Promise((ok) => { const s = net.createServer((c) => { c.once('data', (d) => { ok(Buffer.from(d)); c.destroy(); s.close(); }); }); s.listen(0, '127.0.0.1', () => tls.connect({ port: s.address().port, host: '127.0.0.1', maxVersion: 'TLSv1.2' }).on('error', () => {})); });
  const at = 44 + hello[43], end = at + 2 + hello.readUInt16BE(at); hello.writeUInt16BE(0x5600, end - 2);
  for (const maxVersion of ['TLSv1.3', 'TLSv1.2']) { const server = tls.createServer({ ...pair('rsa'), maxVersion }), refused = once(server, 'tlsClientError'), c = net.connect(await listen(server), '127.0.0.1'); c.on('error', () => {}); c.write(hello); const [first] = await once(c, 'data'); let why = ''; if (first[0] === 21) why = code((await refused)[0]); console.log('a second try, server', maxVersion, first[0] === 21 ? `alert ${first[6]} ${why}` : 'answer'); c.destroy(); server.close(); await once(server, 'close'); }
})();
