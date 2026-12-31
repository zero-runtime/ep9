// stress-every: 1500
// node:net: a host with more than one address: the attempts one after the other, their events, the time limit, and the error with all errors.
'use strict';
const net = require('net'); const once = (o, e) => new Promise((r) => o.once(e, (...a) => r(a)));
const names = ['lookup', 'connectionAttempt', 'connectionAttemptFailed', 'connectionAttemptTimeout', 'connect', 'ready', 'error', 'close'];
const watch = (s, port) => { const out = []; for (const e of names) s.on(e, (...a) => out.push([e, ...a.map((x) => x === port ? 'PORT' : x instanceof Error ? x.code : String(x))].join(' '))); return out; };
const lookup = (list) => (name, options, cb) => { if (options.all) process.nextTick(cb, null, list); else process.nextTick(cb, null, list[0].address, list[0].family); };
const v4 = (address) => ({ address, family: 4 }), v6 = (address) => ({ address, family: 6 });
(async () => {
  const gone = net.createServer().listen(0, '127.0.0.1'); await once(gone, 'listening'); const none = gone.address().port; gone.close(); await once(gone, 'close');
  const server = net.createServer((s) => { s.on('error', () => {}); s.end('hello'); }).listen(0, '127.0.0.1'); await once(server, 'listening'); const port = server.address().port;
  { const c = net.connect({ port, host: 'one.test', lookup: lookup([v4('127.0.0.1')]) }), out = watch(c, port); c.resume(); await once(c, 'close'); console.log(out.join(' | '), c.autoSelectFamilyAttemptedAddresses); }
  { const c = net.connect({ port: none, host: 'two.test', lookup: lookup([v4('127.0.0.1'), v4('127.0.0.1')]) }), out = watch(c, none); const [e] = await once(c, 'error'); await once(c, 'close'); console.log(out.join(' | '), e.code, e.name); }
  { const s = new net.Socket(); const out = watch(s, port); const real = net.Server; const list = [v4('127.0.0.1'), v6('::1'), v4('127.0.0.1')]; s.connect({ port, host: 'order.test', lookup: lookup(list), autoSelectFamily: true }); s.resume(); await once(s, 'close'); console.log(out.join(' | '), s.autoSelectFamilyAttemptedAddresses.map((a) => a.replace(port, 'PORT')), typeof real); }
  { const block = new net.BlockList(); block.addAddress('::1', 'ipv6'); const s = net.connect({ port, host: 'blocked.test', lookup: lookup([v6('::1'), v4('127.0.0.1')]), blockList: block, autoSelectFamily: true }); const out = watch(s, port); s.resume(); await once(s, 'close'); console.log(out.join(' | ')); }
  { const block = new net.BlockList(); block.addAddress('::1', 'ipv6'); block.addSubnet('127.0.0.0', 8); const s = net.connect({ port, host: 'all blocked.test', lookup: lookup([v6('::1'), v4('127.0.0.1')]), blockList: block, autoSelectFamily: true }); const [e] = await once(s, 'error'); console.log(e.name, e.constructor.name, e.code, JSON.stringify(e.message), e.errors.map((x) => `${x.code} ${x.message}`).join(' | ')); }
  { const s = net.connect({ port, host: 'late.test', lookup(name, o, cb) { setImmediate(() => cb(Object.assign(new Error('no such name'), { code: 'ENOTFOUND' }))); } }); const out = watch(s, port); await once(s, 'close'); console.log(out.join(' | ')); }
  { const s = net.connect({ port, host: 'bad.test', family: 4, lookup: (n, o, cb) => { console.log(n, JSON.stringify(o)); cb(null, 'nonsense', 4); } }); const [e] = await once(s, 'error'); console.log(e.code, e.message); }
  { const s = net.connect({ port, host: 'bad family.test', family: 4, lookup: (n, o, cb) => cb(null, '127.0.0.1', 5) }); const [e] = await once(s, 'error'); console.log(e.code, e.message.replace(port, 'PORT'), e.host, e.port === port); }
  { const s = net.connect({ port, host: 'empty.test', lookup: () => {} }); s.destroy(); console.log(s.destroyed, s._host); }
  { const c = new AbortController(); const s = net.connect({ port, host: '127.0.0.1', signal: c.signal }); await once(s, 'connect'); c.abort(); console.log(s.destroyed, s._aborted); s.destroy(); }
  server.close();
})().catch((e) => console.log('failed', e));
process.on('uncaughtException', (e) => console.log('uncaught', e.message));
