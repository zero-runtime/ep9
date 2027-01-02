// stress-every: 150
// node:tls: sessions. A client that comes back with one has a shorter handshake, and no second check of the server.
'use strict';
const tls = require('tls'), { file, pair, once, listen } = require('./lib/help.js');
const ask = async (port, options) => { // one connection: was its session an old one, and the last session that it got
  let checks = 0; const c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt'), checkServerIdentity(h, p) { checks++; return tls.checkServerIdentity(h, p); }, ...options }); let session; const got = []; c.on('session', (s) => { session = s; got.push(s); });
  await once(c, 'secureConnect'); const reused = c.isSessionReused(), authorized = c.authorized; c.resume(); await once(c, 'end'); c.end(); await once(c, 'close'); return { reused, authorized, checks, session: session ?? c.getSession(), count: got.length > 0, cert: undefined };
};
const serve = async (options) => { const seen = [], server = tls.createServer({ ...pair('rsa'), ...options }, (c) => { seen.push(c.isSessionReused(), c.authorized, c.getPeerCertificate().subject?.CN); c.resume(); c.end('x'); }); return { server, seen, port: await listen(server) }; }; const stop = async (s) => { s.close(); await once(s, 'close'); };
const line = (name, r) => console.log(name, r.reused, r.authorized, r.checks, r.reused || (r.count && Buffer.isBuffer(r.session)));
(async () => {
  for (const maxVersion of ['TLSv1.2', 'TLSv1.3']) {
    const a = await serve({ maxVersion }), first = await ask(a.port); line(maxVersion, first); line('again', await ask(a.port, { session: first.session })); line('another name', await ask(a.port, { session: first.session, servername: 'x.ep9.example' })); line('garbage', await ask(a.port, { session: Buffer.from('garbage'), rejectUnauthorized: false }).catch((e) => ({ reused: e.message })));
    // the keys of the tickets: another server with the same ones takes the session, one without does not
    const keys = a.server.getTicketKeys(), b = await serve({ maxVersion, ticketKeys: keys, sessionIdContext: 'a' }), d = await serve({ maxVersion, sessionIdContext: 'a' }); console.log(keys.length, b.server.getTicketKeys().equals(keys), d.server.getTicketKeys().equals(keys));
    const two = await ask(b.port); line('the first of b', two); line('b', await ask(b.port, { session: two.session })); d.server.setTicketKeys(keys); line('d with the keys', await ask(d.port, { session: two.session })); d.server.setTicketKeys(Buffer.alloc(48, 1)); line('d with others', await ask(d.port, { session: two.session }));
    for (const s of [a, b, d]) await stop(s.server); console.log(a.seen.join(), b.seen.join(), d.seen.join());
    // with the certificate of a client
    const k = await serve({ maxVersion, requestCert: true, ca: file('ca.crt') }), one = await ask(k.port, pair('client')); line('client', one); line('client again', await ask(k.port, { ...pair('client'), session: one.session })); await stop(k.server); console.log(k.seen.join());
  }
  // sessions that the program of the server keeps (TLS 1.2, no tickets)
  const store = new Map(), { SSL_OP_NO_TICKET } = require('constants'), s = await serve({ maxVersion: 'TLSv1.2', secureOptions: SSL_OP_NO_TICKET }); let asked = 0;
  s.server.on('newSession', (id, data, cb) => { store.set(id.toString('hex'), data); setImmediate(cb); }); s.server.on('resumeSession', (id, cb) => { asked++; setImmediate(cb, null, store.get(id.toString('hex')) ?? null); });
  const one = await ask(s.port); line('kept', one); console.log(store.size, asked, [...store.keys()][0].length); line('kept again', await ask(s.port, { session: one.session })); store.clear(); line('forgotten', await ask(s.port, { session: one.session })); console.log(asked, store.size); await stop(s.server);
  // two servers with one store: a session of one of them is none for the other, if their contexts are not the same
  const both = []; for (const sessionIdContext of ['one', 'two', 'one']) { const k = await serve({ maxVersion: 'TLSv1.2', secureOptions: SSL_OP_NO_TICKET, sessionIdContext }); k.server.on('newSession', (id, data, cb) => { store.set(id.toString('hex'), data); cb(); }); k.server.on('resumeSession', (id, cb) => cb(null, store.get(id.toString('hex')) ?? null)); both.push(k); }
  const mine = await ask(both[0].port); for (const k of both) { line('one store', await ask(k.port, { session: mine.session })); await stop(k.server); }
})();
