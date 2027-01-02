// stress-every: 200
// node:tls: the name of the server, the contexts behind it, and the protocols.
'use strict';
const tls = require('tls'), { file, pair, once, code, listen, meet } = require('./lib/help.js');
(async () => {
  const show = (name, { server, client }) => console.log(`${name}\n  server ${server.join(' ')}\n  client ${client.join(' ')}`), ec = tls.createSecureContext(pair('ec')), cn = (log) => (c) => c.once('secureConnect', () => log.push(c.getPeerCertificate().bits));
  const seen = []; const look = (c, s, out) => c.prependOnceListener('secureConnect', () => { const p = c.getPeerCertificate(); out.client.push(`${p.asn1Curve ?? 'rsa'} ${p.bits}`); });
  show('callback', await meet({ SNICallback(n, cb) { seen.push(n, this.servername, this instanceof tls.TLSSocket); cb(null, ec); } }, {}, look)); console.log(seen);
  show('callback later', await meet({ SNICallback(n, cb) { setImmediate(cb, null, ec); } }, {}, look));
  show('callback, native context', await meet({ SNICallback(n, cb) { cb(null, ec.context); } }, {}, look));
  show('callback, none', await meet({ SNICallback(n, cb) { cb(null, null); } }, {}, look));
  show('callback and protocols', await meet({ ALPNProtocols: ['h2', 'http/1.1'], SNICallback(n, cb) { cb(null, ec); } }, { ALPNProtocols: ['http/1.1', 'h2'] }, look));
  show('no name', await meet({ SNICallback() { seen.push('never'); } }, { servername: undefined }, look)); console.log(seen.length);
  show('protocols', await meet({ ALPNProtocols: ['h2', 'http/1.1'] }, { ALPNProtocols: ['http/1.1'] }));
  show('protocols of the server alone', await meet({ ALPNProtocols: ['h2'] }, {}));
  show('protocols of the client alone', await meet({}, { ALPNProtocols: ['h2'] }));
  show('protocols as bytes', await meet({ ALPNProtocols: Buffer.from('\x02h2\x01x') }, { ALPNProtocols: new Uint8Array([1, 120]) }));
  show('protocol callback', await meet({ ALPNCallback({ servername, protocols }) { seen.push(servername, protocols.join()); return protocols[1]; } }, { ALPNProtocols: ['a', 'b'] })); console.log(seen.slice(3));
  for (const maxVersion of ['TLSv1.2', 'TLSv1.3']) {
    const server = tls.createServer({ ...pair('rsa'), maxVersion }); server.addContext('*.ep9.example', pair('ec')); server.addContext('a.ep9.example', tls.createSecureContext(pair('self')));
    const port = await listen(server); server.on('secureConnection', (c) => c.end()); server.on('tlsClientError', () => {});
    const ask = async (servername) => { const c = tls.connect({ port, host: '127.0.0.1', servername, rejectUnauthorized: false }); await once(c, 'secureConnect'); const p = c.getPeerCertificate(); c.resume(); await once(c, 'close'); return `${servername} ${p.subject.CN} ${p.bits}`; };
    for (const n of ['localhost', 'x.ep9.example', 'X.EP9.example', 'a.ep9.example', 'x.y.ep9.example', 'ep9.example']) console.log(maxVersion, await ask(n));
    server.setSecureContext(pair('ec')); console.log(await ask('localhost')); server.setSecureContext({ ...pair('rsa'), maxVersion: 'TLSv1.2' }); console.log(await ask('localhost')); try { server.setSecureContext(1); } catch (e) { console.log(e.code); }
    server.close(); await once(server, 'close');
  }
  // the name of a client: what it can be, and when
  const c = new tls.TLSSocket(); try { c.setServername(1); } catch (e) { console.log(e.code, e.message); } c.destroy();
  const s = new tls.TLSSocket(null, { isServer: true, secureContext: ec }); try { s.setServername('x'); } catch (e) { console.log(e.code, e.message); } s.destroy(); void cn;
  const w = once(process, 'warning'); console.log('an address', (await meet({}, { servername: '127.0.0.1' })).client.join(' ')); const [e] = await w; console.log(e.name, e.code, e.message);
  // Client certificates: what the server sees of them.
  const both = await meet({ requestCert: true, ca: file('ca.crt') }, pair('client'), (k, server) => server.prependListener('secureConnection', (t) => { const p = t.getPeerCertificate(true); console.log(p.subject, p.issuerCertificate.subject, t.getCertificate().subject, t.getPeerCertificate().issuerCertificate, t.getSession() === undefined || Buffer.isBuffer(t.getSession())); })); show('client', both); void code;
})();
