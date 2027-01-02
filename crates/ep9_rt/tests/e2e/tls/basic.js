// stress-every: 20
// node:tls: one connection, what each side says about it, and its end.
'use strict';
const tls = require('tls'), net = require('net'), { file, pair, once, listen } = require('./lib/help.js');
(async () => {
  for (const [name, options] of [['1.3', {}], ['1.2', { maxVersion: 'TLSv1.2', ecdhCurve: 'prime256v1' }]]) {
    const log = [], server = tls.createServer({ ...pair('rsa'), ...options }, (c) => {
      log.push(`server ${c.encrypted} ${c.isSessionReused()} ${c.getProtocol()} ${JSON.stringify(c.getCipher())} ${c instanceof net.Socket} ${c instanceof tls.TLSSocket} ${c.getPeerCertificate() && Object.keys(c.getPeerCertificate()).length} ${c.getEphemeralKeyInfo()}`);
      c.setEncoding('utf8'); c.on('data', (d) => { log.push(`server got ${d}`); c.write(`you said ${d}`); }); c.on('end', () => { log.push('server end'); c.end(); }); c.on('close', (e) => log.push(`server close ${e}`));
    });
    const port = await listen(server), c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt') });
    console.log(name, c.connecting, c.encrypted, c.authorized, c.secureConnecting, c.pending, c.alpnProtocol, c.servername);
    await once(c, 'secureConnect');
    console.log(c.connecting, c.authorized, c.authorizationError, c.secureConnecting, c.getProtocol(), c.getCipher().name, c.servername, c.remotePort === port, c.remoteFamily);
    const p = c.getPeerCertificate(true); console.log(Object.keys(p).join(), p.subject, p.issuer, p.subjectaltname, p.ca, p.bits, p.exponent, p.ext_key_usage, p.raw.length > 500, p.pubkey.length, p.fingerprint.length, p.issuerCertificate.subject, p.issuerCertificate.issuerCertificate === p.issuerCertificate);
    console.log(c.getCertificate(), c.isSessionReused(), c.exportKeyingMaterial(20, 'label', Buffer.from('ctx')).length, c.renegotiate === tls.TLSSocket.prototype.renegotiate);
    c.write('hello'); const [d] = await once(c, 'data'); console.log(String(d), c.bytesWritten, c.bytesRead); c.end(); await once(c, 'close'); console.log(c.destroyed, c.getProtocol(), c.getCipher(), c.getPeerCertificate());
    server.close(); await once(server, 'close'); for (const l of log) console.log(l);
  }
  console.log(Object.keys(tls).join()); console.log(tls.DEFAULT_MIN_VERSION, tls.DEFAULT_MAX_VERSION, tls.DEFAULT_ECDH_CURVE, tls.CLIENT_RENEG_LIMIT, tls.DEFAULT_CIPHERS.length > 100, typeof tls.TLSSocket, tls.Server.name, tls.connect.length);
  // errors before a connection
  for (const f of [() => tls.connect({ port: 1, checkServerIdentity: 1 }), () => tls.connect({ port: 1, minDHSize: 0 }), () => tls.createServer(5), () => tls.createServer({ handshakeTimeout: 'x' }), () => tls.createServer({ ALPNProtocols: ['a'], ALPNCallback() {} }), () => tls.createServer({ SNICallback: 1 }), () => new tls.TLSSocket(null, { enableTrace: 1 }), () => tls.createServer().addContext('', {}), () => tls.createServer().setTicketKeys('x'), () => tls.createServer().setTicketKeys(Buffer.alloc(3)), () => tls.createSecureContext({ minVersion: 'x' }), () => tls.createSecureContext({ secureProtocol: 'x' }), () => tls.createSecureContext({ secureProtocol: 'TLSv1_2_method', minVersion: 'TLSv1.2' }), () => tls.createSecureContext({ key: 1 }), () => tls.createSecureContext({ ciphers: 1 }), () => tls.createSecureContext({ sessionTimeout: 'x' }), () => tls.createSecureContext({ ticketKeys: Buffer.alloc(1) }), () => tls.createSecureContext({ cert: {} })]) { try { f(); console.log('no error'); } catch (e) { console.log(e.name, e.code, e.message.split('\n')[0].replace(/\(0x.*/, '')); } }
  const s = new tls.TLSSocket(); console.log(s.getProtocol(), s.authorized, s.encrypted, s.getSession(), s.readyState); s.destroy(); await once(s, 'close'); console.log(s.getSession(), s.getProtocol());
})();
