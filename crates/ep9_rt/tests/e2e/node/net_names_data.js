// The data of http, http2, net, tls, dns and zlib. And net.isIP.
// node: 24.22.1
// stress-every: 100
'use strict';
const http = require('http'), http2 = require('http2'), net = require('net'), tls = require('tls'), dns = require('dns'), zlib = require('zlib'), { hash } = require('crypto');
const attrs = (o, k) => { const d = Object.getOwnPropertyDescriptor(o, k); return ['writable', 'enumerable', 'configurable'].filter((a) => d[a]).join() + ('value' in d ? '' : ' accessor'); };
console.log(http.STATUS_CODES, http.METHODS.join(), http.METHODS.length, http.maxHeaderSize);
console.log(attrs(http, 'MessageEvent'), Object.getOwnPropertyDescriptor(http, 'MessageEvent').get.name, http.MessageEvent === MessageEvent, http.MessageEvent.name);
console.log(typeof http2.sensitiveHeaders, tls.CLIENT_RENEG_LIMIT, tls.CLIENT_RENEG_WINDOW, tls.DEFAULT_ECDH_CURVE, tls.DEFAULT_MIN_VERSION, tls.DEFAULT_MAX_VERSION);
const FLAGS = ['ADDRCONFIG', 'ALL', 'V4MAPPED'];
const upper = (o) => Object.keys(o).filter((k) => /^[A-Z0-9_]+$/.test(k) && !FLAGS.includes(k)).map((k) => `${k}=${o[k]}`).join(' ');
console.log(FLAGS.map((k) => dns[k]).join() === (process.platform === 'linux' ? '32,16,8' : '1024,256,2048'), upper(dns)); console.log(upper(dns.promises)); console.log(Object.keys(dns.promises).join(), dns.promises.lookup === dns.lookup);
console.log(zlib.codes, Object.isFrozen(zlib.codes), Object.keys(zlib.codes).join());
console.log(Object.getPrototypeOf(zlib.constants), Object.keys(zlib.constants).length, hash('sha1', JSON.stringify(Object.entries(zlib.constants))), zlib.constants.Z_MAX_CHUNK);
console.log(Object.getPrototypeOf(http2.constants) === Object.prototype, Object.keys(http2.constants).length, hash('sha1', JSON.stringify(Object.entries(http2.constants))), attrs(http2, 'constants'), attrs(http2.constants, 'HTTP2_HEADER_PATH'));
const { constants } = require('crypto');
const all = (o) => { const n = {}; for (const k of Reflect.ownKeys(o)) { const a = attrs(o, k); n[a] = (n[a] ?? 0) + 1; } return n; };
console.log(Object.getPrototypeOf(constants), all(constants), all(zlib.constants), all(zlib.codes), all(http.STATUS_CODES), Object.isExtensible(zlib.constants));
const { get, set } = Object.getOwnPropertyDescriptor(constants, 'defaultCipherList');
{
  const a = {}, b = {}; set.call(b, 5);
  console.log(get.name, get.length, set.name, set.length, get.call(a) === constants.defaultCoreCipherList, attrs(a, 'defaultCipherList'), attrs(b, 'defaultCipherList'), b.defaultCipherList);
}
console.log(hash('sha1', JSON.stringify(Object.entries(constants))), attrs(constants, 'defaultCipherList'));
const onModule = Object.keys(zlib.constants).filter((k) => Object.hasOwn(zlib, k));
console.log(onModule.length, onModule.every((k) => attrs(zlib, k) === '' && zlib[k] === zlib.constants[k]), attrs(zlib, 'constants'), attrs(zlib, 'codes'), attrs(zlib, 'createGzip'), attrs(zlib, 'gzip'));

// net.isIP: texts made of the parts of an address, all counted, and the ones that count as addresses listed by their hash.
const seen = { 0: [], 4: [], 6: [] };
const test = (s) => { const n = net.isIP(s); seen[n].push(s); if ((n === 4) !== net.isIPv4(s) || (n === 6) !== net.isIPv6(s)) console.log('not the same', s); };
const v4 = ['0', '1', '9', '10', '99', '100', '199', '200', '249', '250', '255', '256', '260', '300', '00', '01', '001', '1000', '', ' 1', '1 ', '+1', '-1', 'a', '0x1', '1e1'];
for (const a of v4) for (const at of [0, 1, 3]) { const p = ['1', '2', '3', '4']; p[at] = a; test(p.join('.')); }
for (const s of ['1.2.3', '1.2.3.4.5', '1.2.3.4.', '.1.2.3.4', '1..2.3', '1.2.3.4\n', '\uff11.2.3.4', '1.2.3.4%a', '1,2,3,4']) test(s);
const groups = ['0', 'a', 'F', '00', '0001', 'ffff', '12345', 'g', '', '1.2.3.4', '1.2.3', '1.2.3.256', ' 1'];
for (const g of groups) for (let n = 1; n <= 9; n++) {
  for (let at = 0; at <= n; at++) for (const last of [false, true]) {
    const p = Array(n).fill('1'); p[last ? n - 1 : 0] = g;
    const s = at === n ? p.join(':') : `${p.slice(0, at).join(':')}::${p.slice(at).join(':')}`;
    test(s);
  }
}
for (const zone of ['', 'a', '0', 'eth0', 'a.b-c:d', 'a%b', ' ', '\u00e9', '_', 'x'.repeat(300)]) for (const a of ['::1', 'fe80::1', '1.2.3.4', '::1.2.3.4', '']) test(`${a}%${zone}`);
for (const s of [':', '::', ':::', '::::', '1::2::3', ':1', '1:', '[::1]', '::1\n', '\ud800::1']) test(s);
for (const n of [0, 4, 6]) console.log(n, seen[n].length, hash('sha1', JSON.stringify(seen[n])));
const t = (f) => { try { return f(); } catch (e) { return `${e.name}: ${e.message}`; } };
let reads = 0; const text = (s) => ({ toString() { reads++; return s; } });
console.log(t(() => net.isIP()), t(() => net.isIP(null)), t(() => net.isIP(text('::1'))), reads, t(() => net.isIP(text('1.1.1.1'))), reads, t(() => net.isIPv4(5)), t(() => net.isIP(['1.2.3.4'])), t(() => net.isIP(Symbol('x'))), t(() => net.isIPv6({ toString() { throw new TypeError('mine'); } })));
for (const f of [net.isIP, net.isIPv4, net.isIPv6]) console.log(f.name, f.length, typeof new f('::1'), attrs(net, f.name));
