// stress-every: 200
// node:tls: connections that one side refuses, and why.
'use strict';
const fs = require('fs'), tls = require('tls'), net = require('net'), { file, pair, once, code, listen, meet } = require('./lib/help.js');
(async () => {
  const show = async (name, ...a) => { const { server, client } = await meet(...a); console.log(`${name}\n  server ${server.join(' ')}\n  client ${client.join(' ')}`); }, ca = file('ca.crt');
  await show('no ca', {}, { ca: undefined });
  await show('no ca, loose', {}, { ca: undefined, rejectUnauthorized: false });
  await show('wrong name', {}, { servername: 'example.org' });
  await show('wrong name, own check', {}, { servername: 'example.org', checkServerIdentity: (h, c) => { console.log('check', h, c.subject.CN); } });
  await show('own check says no', {}, { checkServerIdentity: () => new Error('no') });
  await show('expired', pair('expired'), {});
  await show('self signed', pair('self'), {});
  await show('versions apart', { maxVersion: 'TLSv1.2' }, { minVersion: 'TLSv1.3' });
  await show('versions apart 2', { minVersion: 'TLSv1.3' }, { maxVersion: 'TLSv1.2' });
  await show('ciphers apart', { ciphers: 'ECDHE-RSA-AES256-GCM-SHA384', maxVersion: 'TLSv1.2' }, { ciphers: 'ECDHE-RSA-AES128-GCM-SHA256' });
  await show('no client certificate', { requestCert: true, ca }, { maxVersion: 'TLSv1.2' });
  await show('client certificate not needed', { requestCert: true, rejectUnauthorized: false, ca }, {});
  await show('client certificate', { requestCert: true, ca }, pair('client'));
  await show('unknown client certificate', { requestCert: true, rejectUnauthorized: false, ca }, pair('self'));
  await show('protocols apart', { ALPNProtocols: ['h2'] }, { ALPNProtocols: ['x'] });
  await show('protocol callback, none', { ALPNCallback: () => undefined }, { ALPNProtocols: ['a', 'b'] });
  await show('protocol callback, bad', { ALPNCallback: () => 'zz' }, { ALPNProtocols: ['a', 'b'] });
  await show('name callback, error', { SNICallback: (n, cb) => cb(new Error('no')) }, {});
  await show('name callback, bad', { SNICallback: (n, cb) => cb(null, {}) }, {});
  for (const o of [{ key: undefined, cert: undefined }, { cert: undefined }]) console.log('no certificate', (await meet(o, {})).server.join(' '));
  const server = tls.createServer(pair('rsa')), port = await listen(server);
  for (const bytes of ['GET / HTTP/1.1\r\n\r\n', '', '\x16\x03\x01']) { const c = net.connect(port, '127.0.0.1'); c.on('error', () => {}); c.resume(); c.end(bytes); const [e] = await once(server, 'tlsClientError'); console.log(JSON.stringify(bytes), code(e)); }
  server.close(); await once(server, 'close');
  for (const bytes of ['', 'no tls here, sorry\r\n']) { const plain = net.createServer((c) => { c.on('error', () => {}); c.resume(); c.end(bytes); }), port = await listen(plain), c = tls.connect({ port, host: '127.0.0.1' }), [e] = await once(c, 'error'); console.log(JSON.stringify(bytes), code(e).replace('PACKET_LENGTH_TOO_LONG', 'WRONG_VERSION_NUMBER'), e.host, e.port === port, e.localAddress); plain.close(); await once(plain, 'close'); }
  // a server that says nothing
  { const mute = net.createServer((c) => { c.on('error', () => {}); c.resume(); }), port = await listen(mute), c = tls.connect({ port, host: '127.0.0.1' }); c.on('error', () => {}); await once(c, 'connect'); console.log(c.getProtocol(), c.getCipher(), c.authorized); c.destroy(); await once(c, 'close'); mute.close(); await once(mute, 'close'); }
  { const slow = tls.createServer({ ...pair('rsa'), handshakeTimeout: 30 }), port = await listen(slow), c = net.connect(port, '127.0.0.1'); c.on('error', () => {}); c.resume(); const [e] = await once(slow, 'tlsClientError'); console.log(code(e), e.message); c.destroy(); slow.close(); await once(slow, 'close'); }
  // a signal that was aborted before the call: the socket connects all the same, as in node, and then it closes without a handshake
  { const server = tls.createServer(pair('ec')), port = await listen(server), took = once(server, 'connection'), log = []; server.on('tlsClientError', () => {});
    // (from the turn of a file, so the end of the first try comes before the connection)
    await new Promise((ok) => fs.readFile(__filename, () => { const c = tls.connect({ port, host: '127.0.0.1', signal: AbortSignal.abort(), rejectUnauthorized: false }); for (const e of ['error', 'connect', 'secureConnect', 'close']) c.on(e, () => { log.push(e); if (e === 'close' && c.destroyed) ok(); }); }));
    const [raw] = await took; if (!raw.destroyed) await once(raw, 'close'); console.log(log.join()); server.close(); await once(server, 'close'); }
})();
