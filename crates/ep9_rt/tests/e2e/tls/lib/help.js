'use strict';
// What the programs of this folder and of ../https share.
const fs = require('fs'), path = require('path'), tls = require('tls');
const file = (name) => fs.readFileSync(path.join(__dirname, '..', 'keys', name));
const pair = (name) => ({ key: file(`${name}.key`), cert: file(`${name}.crt`) });
const once = (o, e) => new Promise((ok) => o.once(e, (...a) => ok(a)));
/** The name of an error of TLS. Node with OpenSSL and node with BoringSSL have another code for some alerts. */
const code = (e) => (e ? String(e.code ?? e.message).replace(/SSL\/TLS_ALERT_H/, 'SSLV3_ALERT_H').replace('TLSV13_ALERT', 'TLSV1_ALERT').replace('NO_SUITABLE_SIGNATURE_ALGORITHM', 'NO_CERTIFICATE_SET') : String(e));
/** Listens on a free port of this machine. */
const listen = async (server) => { server.listen(0, '127.0.0.1'); await once(server, 'listening'); return server.address().port; };
/** One connection to a new server: what each side saw, in an order that does not depend on luck. */
const meet = async (serverOptions, clientOptions, then) => {
  const out = { server: [], client: [] }, server = tls.createServer({ ...pair('rsa'), ...serverOptions });
  let sides = 0, over; const done = new Promise((ok) => { over = ok; }), side = () => { if (++sides === 2) over(); };
  server.on('secureConnection', (c) => { out.server.push('secure', c.authorized, code(c.authorizationError), c.servername, c.alpnProtocol); c.on('error', () => {}); c.on('close', side); c.resume(); c.end('bye'); });
  server.on('tlsClientError', (e, c) => { out.server.push(`refused ${code(e)}`); if (c.destroyed) side(); else c.on('close', side); });
  const port = await listen(server);
  const client = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt'), ...clientOptions }, () => out.client.push('secure', client.authorized, code(client.authorizationError), client.alpnProtocol));
  client.on('error', (e) => out.client.push(`error ${code(e)}`)); client.on('data', (d) => out.client.push(String(d))); client.on('close', side);
  then?.(client, server, out); await done; server.close(); await once(server, 'close'); return out;
};
module.exports = { file, pair, once, code, listen, meet };
