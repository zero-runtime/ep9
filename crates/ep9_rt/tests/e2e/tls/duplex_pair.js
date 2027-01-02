// stress-every: 20
// TLS on the two ends of `stream.duplexPair`, on a stream of `compose`, an https request on such a connection, and what
// an observer of node:perf_hooks hears of net, http and https.
// node: 24.22.1
'use strict';
const tls = require('tls'), https = require('https'), http = require('http'), net = require('net'), fs = require('fs'), path = require('path');
const { duplexPair, compose, PassThrough, Duplex } = require('stream'), { once } = require('events');
const { PerformanceObserver } = require('perf_hooks');
const file = (n) => fs.readFileSync(path.join(__dirname, 'keys', n));
const ca = file('ca.crt'), key = file('rsa.key'), cert = file('rsa.crt');
const text = async (s) => { let out = ''; for await (const c of s) out += c; return out; };
(async () => {
  {
    const [a, b] = duplexPair();
    const server = new tls.TLSSocket(b, { isServer: true, key, cert }), client = tls.connect({ socket: a, ca, servername: 'localhost' });
    server.on('data', (d) => { if (!server.seen) { server.seen = true; print('server has', String(d).slice(0, 10)); } });
    server.on('end', () => server.end('bye'));
    await once(client, 'secureConnect');
    print(client.authorized, client.getProtocol(), client.remoteAddress);
    client.write('0123456789'.repeat(20000)); client.end();
    print(await text(client), server.bytesRead >= 200000);
  }
  {
    // (the bytes go through two more streams on their way)
    const [a, b] = duplexPair(); let count = 0;
    const way = new PassThrough(); way.on('data', (d) => { count += d.length; });
    const through = Duplex.from({ writable: compose(way, a), readable: a });
    const server = new tls.TLSSocket(b, { isServer: true, key, cert }); server.end('hello');
    const client = tls.connect({ socket: through, ca, servername: 'localhost' }); client.end();
    print(await text(client), count > 300);
  }
  {
    const server = https.createServer({ key, cert }, (q, r) => r.end(`${q.method} ${q.url} ${q.socket.encrypted}`));
    const [a, b] = duplexPair(); server.emit('connection', b);
    const req = https.get({ path: '/on-a-pair', createConnection: () => tls.connect({ socket: a, ca, servername: 'localhost' }) });
    const [res] = await once(req, 'response');
    print(res.statusCode, await text(res));
  }
  {
    const seen = [], watch = new PerformanceObserver((list) => seen.push(...list.getEntries()));
    watch.observe({ entryTypes: ['net', 'http'] });
    for (const [lib, options] of [[http, {}], [https, { key, cert }]]) {
      const server = lib.createServer(options, (q, r) => r.end('ok')).listen(0, '127.0.0.1'); await once(server, 'listening');
      const req = lib.get({ host: '127.0.0.1', port: server.address().port, path: '/x', ca, servername: 'localhost', agent: false });
      const [res] = await once(req, 'response'); await text(res);
      server.close(); await once(server, 'close');
    }
    while (seen.length < 6) await new Promise((r) => setTimeout(r, 5));
    watch.disconnect();
    print(seen.map((e) => `${e.entryType} ${e.name} ${e.duration >= 0} ${e.entryType === 'net' ? e.detail.host : `${e.detail.req.method} ${e.detail.res.statusCode}`}`).sort().join('\n'));
  }
})();
