// The entries of node:perf_hooks for questions to a name server, with a callback and with a promise. A question that
// fails has none.
// node: 24.22.1
'use strict';
const dgram = require('dgram'), dns = require('dns');
const { PerformanceObserver } = require('perf_hooks');
const udp = dgram.createSocket('udp4');
udp.on('message', (m, from) => {
  // (the question again, and one address; the name 'no' has none)
  const end = m.indexOf(0, 12) + 5, out = Buffer.concat([m.subarray(0, end), Buffer.from('c00c00010001000000070004', 'hex'), Buffer.from([10, 0, 0, 1])]);
  const none = m[12] === 2;
  out.writeUInt16BE(none ? 0x8183 : 0x8180, 2); out.writeUInt16BE(none ? 0 : 1, 6); out.writeUInt16BE(0, 8); out.writeUInt16BE(0, 10);
  udp.send(none ? out.subarray(0, end) : out, from.port, from.address);
});
udp.bind(0, '127.0.0.1', async () => {
  const seen = [], all = new Promise((done) => {
    new PerformanceObserver((list, me) => { seen.push(...list.getEntries()); if (seen.length === 3) { me.disconnect(); done(); } }).observe({ entryTypes: ['dns'] });
  });
  const r = new dns.Resolver(), p = new dns.promises.Resolver(), here = [`127.0.0.1:${udp.address().port}`];
  r.setServers(here); p.setServers(here);
  print(await new Promise((done) => r.resolve4('a.example', (...x) => done(JSON.stringify(x)))));
  print(JSON.stringify(await p.resolve4('b.example', { ttl: true })));
  print(await p.resolve4('no.example').catch((e) => e.code));
  print(await new Promise((done) => r.resolve('c.example', 'A', (...x) => done(JSON.stringify(x)))));
  await all;
  for (const e of seen) print(e.name, e.entryType, e.duration >= 0, e.startTime > 0, JSON.stringify(e.detail));
  udp.close();
});
