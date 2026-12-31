// stress-every: 1500
// node:dns: lookup of addresses and of localhost, lookupService, the options and their errors, the promises, the order.
'use strict';
const dns = require('dns'), util = require('util'), { promises } = dns; const t = (f) => { try { const v = f(); return util.inspect(v); } catch (e) { return `${e.name} ${e.code} ${e.message.split('\n')[0]}`; } };
const ask = (...a) => new Promise((r) => { let sync = true; const v = dns.lookup(...a, (...x) => r([sync, ...x])); sync = false; if (Object.keys(v).length) console.log(v.constructor.name, Object.keys(v).join(), v.oncomplete.name); });
(async () => {
  for (const a of [['127.0.0.1'], ['::1'], ['127.0.0.1', 6], ['127.0.0.1', { all: true }], ['1.2.3.4', { family: 'IPv4' }], ['::1', { all: true, family: 6, hints: dns.ADDRCONFIG | dns.V4MAPPED }], [''], ['', { all: true }], [null, 6], [undefined, { family: 6 }], [false, null]]) { const said = await ask(...a); if (a[1]?.hints) a[1].hints = 'the two'; console.log(a, said); }
  { const [sync, e, address, family] = await ask('localhost', 4); console.log(sync, e, address, family); } { const [sync, e, all] = await ask('localhost', { all: true, family: 4 }); console.log(sync, e, JSON.stringify(all[0]), Array.isArray(all)); }
  { const [, e, all] = await ask('localhost', { all: true, order: 'ipv4first' }); const f = all.map((x) => x.family); console.log(e, f.join() === [...f].sort().join(), all.every((x) => /^(127\.0\.0\.1|::1)$/.test(x.address))); }
  { const [, e] = await ask('a'.repeat(300)); console.log(e.code, e.syscall, e.hostname.length, typeof e.errno, Object.keys(e).join(), e.message === `getaddrinfo EINVAL ${e.hostname}`); }
  const cb = () => console.log('never');
  for (const a of [[], ['x'], ['x', {}], ['x', 5, cb], [5, cb], [{}, cb], ['a\0b', cb], ['x', 'y', cb], ['x', true, cb], ['x', { hints: 'x' }, cb], ['x', { hints: 1 }, cb], ['x', { family: 5 }, cb], ['x', { family: 'IPv5' }, cb], ['x', { all: 1 }, cb], ['x', { verbatim: 1 }, cb], ['x', { order: 'x' }, cb]]) console.log(t(() => dns.lookup(...a)));
  for (const a of [[5], ['x', 5], ['x', 'y'], ['x', () => {}], ['x', { family: 'IPv4' }], ['x', { all: 1 }], ['x', { hints: 1 }]]) console.log(t(() => promises.lookup(...a)));
  console.log(await promises.lookup('127.0.0.1'), await promises.lookup('::1', { all: true }), await promises.lookup('', 6), await promises.lookup('localhost', 4), await promises.lookup('', { all: true })); await promises.lookup('a'.repeat(300)).catch((e) => console.log(e.code, e.syscall));
  console.log(await util.promisify(dns.lookup)('127.0.0.1'), await util.promisify(dns.lookup)('127.0.0.1', { all: true }));
  { const r = await new Promise((r) => dns.lookupService('127.0.0.1', 0, (...a) => r(a))); console.log(r.length, r[0], typeof r[1], typeof r[2]); const p = await promises.lookupService('127.0.0.1', 0); console.log(Object.keys(p).join(), p.hostname === r[1], p.service === r[2]); }
  for (const a of [[], ['127.0.0.1', 80], ['x', 80, cb], [5, 80, cb], ['127.0.0.1', -1, cb], ['127.0.0.1', 'x', cb], ['127.0.0.1', 80, 5]]) console.log(t(() => dns.lookupService(...a))); console.log(t(() => promises.lookupService('127.0.0.1')), t(() => promises.lookupService('x', 1)), t(() => promises.lookupService('127.0.0.1', 70000)));
  console.log(dns.getDefaultResultOrder(), dns.setDefaultResultOrder('ipv4first'), dns.getDefaultResultOrder(), promises.getDefaultResultOrder(), t(() => dns.setDefaultResultOrder('x')), t(() => dns.setDefaultResultOrder()));
  console.log(require('dns/promises') === promises, require('node:dns/promises') === dns.promises, dns.NODATA, promises.CANCELLED, dns.EOF, Object.keys(dns).join() , Object.keys(promises).length, dns.lookup.length, promises.lookup.length, dns.resolve4.name);
  let order = []; await new Promise((r) => { dns.lookup('127.0.0.1', () => { order.push('lookup'); }); process.nextTick(() => order.push('tick')); Promise.resolve().then(() => order.push('job')); setImmediate(() => { order.push('immediate'); r(); }); order.push('sync'); }); console.log(order.join());
})();
