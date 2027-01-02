// stress-every: 100
// node:tls over something else than a connected socket: a Duplex, a socket in the middle of its talk (STARTTLS), a socket that is not
// connected yet, TLS inside of TLS, and a pipe.
'use strict';
const tls = require('tls'), net = require('net'), os = require('os'), path = require('path'), { Duplex } = require('stream'), { file, pair, once, code, listen } = require('./lib/help.js');
const ca = file('ca.crt'), to = { servername: 'localhost', ca }, secureContext = tls.createSecureContext(pair('rsa'));
const wires = (options) => { const ends = [0, 1].map((i) => new Duplex({ ...options, read() {}, write(d, e, cb) { ends[1 - i].push(d); setImmediate(cb); }, final(cb) { ends[1 - i].push(null); cb(); } })); return ends; };
const talk = async (name, client, server) => { // both ends of one connection
  let text = ''; server.on('data', (d) => server.write(`<${d}>`)); server.on('end', () => server.end('bye')); client.setEncoding('utf8'); client.on('data', (d) => { text += d; }); for (const s of [client, server]) s.on('error', (e) => console.log(name, 'error', code(e)));
  client.write('one'); client.write('two'); client.end('three'); const closed = [once(client, 'close'), once(server, 'close')]; await once(client, 'end'); console.log(name, text.replaceAll('><', ''), client.authorized, client.getProtocol(), server.encrypted); await Promise.all(closed); console.log(name, client.destroyed, server.destroyed);
};
(async () => {
  { const [a, b] = wires(), server = new tls.TLSSocket(b, { isServer: true, secureContext }), client = tls.connect({ socket: a, ...to }); await once(client, 'secureConnect'); console.log(client.remoteAddress, client.bytesRead, client.bytesWritten, client.remotePort); await talk('duplex', client, server); console.log(a.destroyed, b.destroyed); }
  { const [a] = wires({ readableObjectMode: true }), client = tls.connect({ socket: a, ...to }); a.push('text'); const [e] = await once(client, 'error'); console.log(e.code, e.message); a.destroy(); }
  { const [a] = wires(), client = tls.connect({ socket: a, ...to }); setImmediate(() => a.destroy(new Error('the wire broke'))); const [e] = await once(client, 'error'); console.log(e.message); await once(client, 'close'); }
  { const [a, b] = wires(), client = tls.connect({ socket: a, ...to }); client.on('error', (e) => console.log(code(e))); b.end(); b.resume(); await once(client, 'close'); }
  // STARTTLS: some lines of plain text, then the handshake on the same socket; the writes before it go out as they are
  for (const big of [0, 400000]) { const server = net.createServer((s) => { let n = 0; s.on('data', function plain(d) { n += d.length; if (d[d.length - 1] !== 10) return; s.removeListener('data', plain); s.write(`READY ${n}\n`); const t = new tls.TLSSocket(s, { isServer: true, secureContext }); t.on('data', (d) => t.write(`<${d}>`)); t.on('end', () => t.end('bye')); }); }), port = await listen(server), s = net.connect(port, '127.0.0.1');
    s.write(`${'x'.repeat(big)}\n`); const [d] = await once(s, 'data'); const c = tls.connect({ socket: s, ...to }); let text = ''; c.setEncoding('utf8'); c.on('data', (x) => { text += x; }); c.end('hi'); await once(c, 'close'); console.log(String(d).trim(), text, c.authorized, s.destroyed, c.remotePort === port); server.close(); await once(server, 'close'); }
  const server = tls.createServer({ secureContext, ...pair('rsa') }, (c) => { c.on('data', (d) => c.write(`<${d}>`)); c.on('end', () => c.end('bye')); }), port = await listen(server);
  const say = async (name, c, n) => { let text = ''; c.setEncoding('utf8'); c.on('data', (d) => { text += d; }); c.on('error', (e) => console.log(name, code(e))); await once(c, 'secureConnect'); c.write('hi'); await once(c, 'data'); c.end(); await once(c, 'close'); console.log(name, n ? text.slice(0, n) : text, c.authorized); };
  await say('not connected yet', tls.connect({ socket: new net.Socket().connect(port, '127.0.0.1'), ...to })); { const s = new net.Socket(), c = tls.connect({ socket: s, ...to }); s.connect(port, '127.0.0.1'); await say('connect later', c); }
  await say('TLSSocket.connect', (() => { const c = new tls.TLSSocket(undefined, { ca }); c.connect(port, '127.0.0.1', () => c._start()); c.on('secure', () => c.emit('secureConnect')); return c; })());
  { // a tunnel: the inner connection goes through the outer one (the last word of the server can come too late there)
    const outer = tls.createServer(pair('rsa'), (c) => { const far = net.connect(port, '127.0.0.1'); c.pipe(far).pipe(c); c.on('error', () => {}); far.on('error', () => {}); }), at = await listen(outer), first = tls.connect({ port: at, host: '127.0.0.1', ...to }); await once(first, 'secureConnect'); await say('inside', tls.connect({ socket: first, ...to }), 4); console.log(first.destroyed); outer.close(); await once(outer, 'close'); }
  server.close(); await once(server, 'close');
  { const at = process.platform === 'win32' ? `\\\\.\\pipe\\ep9-tls-${process.pid}` : path.join(os.tmpdir(), `ep9-tls-${process.pid}`), s = tls.createServer(pair('rsa'), (c) => c.end('pipe')); s.listen(at); await once(s, 'listening'); await say('path', tls.connect({ path: at, ...to })); s.close(); await once(s, 'close'); const c = tls.connect({ path: at, ...to }), [e] = await once(c, 'error'); console.log(e.syscall, e.code === (process.platform === 'win32' ? 'ENOENT' : 'ENOENT')); }
})();
