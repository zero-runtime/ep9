// stress-every: 50
// node:tls: does a certificate hold for a name? And the small functions of the module.
'use strict';
const tls = require('tls'), { file } = require('./lib/help.js');
const t = (host, cert) => { const e = tls.checkServerIdentity(host, cert); console.log(host, JSON.stringify(cert.subjectaltname), e ? [e.code, e.reason, e.host === String(host), e.cert === cert, e.message].join(' | ') : e); };
for (const [host, subject, subjectaltname] of [
  ['a.com', { CN: 'a.com' }], ['a.com', { CN: 'A.COM' }], ['a.com', { CN: 'b.com' }], ['a.com', { CN: 'a.com.' }], ['a.com', { CN: '.a.com' }], ['a.com.', { CN: 'a.com' }], ['a.com', { CN: 'b.a.com' }], ['a.com', {}], ['a.com', { CN: ['b.com', 'a.com'] }], ['x.a.com', { CN: ['*.b.com', '*.a.com'] }],
  ['b.a.com', { CN: '*.a.com' }], ['a.com', { CN: '*.a.com' }], ['a.com', { CN: '*.com' }], ['a.co.uk', { CN: '*.co.uk' }], ['foo.a.com', { CN: 'f*.a.com' }], ['bar.a.com', { CN: 'f*.a.com' }], ['foo.a.com', { CN: '*o.a.com' }], ['foo.a.com', { CN: 'f*o.a.com' }], ['f.a.com', { CN: 'f*f.a.com' }], ['x.b.a.com', { CN: '*.a.com' }], ['b.a.com', { CN: 'b.*.com' }], ['xn--b.a.com', { CN: 'xn--*.a.com' }], ['b.a.com', { CN: '**.a.com' }], ['b.a.com', { CN: '*.a.*' }], ['a\u00e9.com', { CN: '*.com' }],
  ['a.com', { CN: 'a.com' }, 'DNS:b.com'], ['b.com', { CN: 'a.com' }, 'DNS:b.com'], ['a.com', { CN: 'a.com' }, 'URI:http://b.com/'], ['a.com', { CN: 'a.com' }, 'IP Address:1.2.3.4'], ['x.b.com', {}, 'DNS:*.b.com, DNS:c.com'], ['c.com', {}, 'DNS:*.b.com, DNS:c.com'], ['d.com', {}, 'DNS:*.b.com, DNS:c.com'],
  ['8.8.8.8', { CN: '8.8.8.8' }], ['8.8.8.8', {}, 'IP Address:8.8.8.8'], ['8.8.8.8', {}, 'IP Address:8.8.4.4'], ['8.8.8.8', {}, 'DNS:8.8.8.8'], ['::1', {}, 'IP Address:0:0:0:0:0:0:0:1'], ['::1', {}, 'IP Address:::2'], ['::ffff:1.2.3.4', {}, 'IP Address:0:0:0:0:0:FFFF:102:304'],
  ['a.com', {}, 'DNS:"a.com"'], ['evil.com', {}, 'DNS:"evil.com, DNS:a.com"'], ['a.com', {}, 'DNS:"x\\u002c DNS:y", DNS:a.com'], ['localhost', { CN: 'localhost' }, ''], ['a.com', { CN: 'a.com' }, 'othername:<unsupported>'], [undefined, { CN: 'undefined' }], [5, { CN: '5' }], ['', { CN: '' }],
]) { try { t(host, { subject, subjectaltname }); } catch (e) { console.log(host, 'throws', e.name, e.code, e.message); } }
for (const c of [{ subjectaltname: 'DNS:"a' }, {}, { subject: null }]) { try { console.log(tls.checkServerIdentity('a.com', c)?.message); } catch (e) { console.log(e.name, e.code, e.message); } }
// protocols
for (const p of [['h2', 'http/1.1'], [], ['\u00e9'], Buffer.from('\x01a'), new Uint16Array([1, 2]), new DataView(new ArrayBuffer(3)), 'h2', 5, null]) { const out = {}; try { tls.convertALPNProtocols(p, out); console.log(out.ALPNProtocols); } catch (e) { console.log(e.code, e.message); } }
for (const p of [['x'.repeat(256)], [1]]) { try { const out = {}; tls.convertALPNProtocols(p, out); console.log(out.ALPNProtocols.length); } catch (e) { console.log(e.name, e.code, e.message); } }
{ const b = Buffer.from('\x01a'), out = {}; tls.convertALPNProtocols(b, out); b[1] = 98; console.log(out.ALPNProtocols.toString('latin1')); }
// the lists
const all = tls.getCiphers(); console.log(Array.isArray(all), all.every((c) => c === c.toLowerCase()), ['tls_aes_256_gcm_sha384', 'ecdhe-rsa-aes128-gcm-sha256', 'ecdhe-ecdsa-chacha20-poly1305'].every((c) => all.includes(c)), all !== tls.getCiphers());
const roots = tls.rootCertificates; console.log(roots.length > 100, Object.isFrozen(roots), roots === tls.rootCertificates, roots.every((c) => c.startsWith('-----BEGIN CERTIFICATE-----\n') && c.endsWith('\n-----END CERTIFICATE-----')), new Set(roots).size === roots.length);
{ let sum = 0; for (const c of roots) for (let i = 0; i < c.length; i++) sum = (Math.imul(sum, 31) + c.charCodeAt(i)) | 0; console.log(roots.length, sum, tls.getCACertificates('bundled').every((c, i) => c === roots[i]), tls.getCACertificates().every((c, i) => c === roots[i])); }
console.log(tls.getCACertificates() === tls.getCACertificates('default'), tls.getCACertificates('bundled').length === roots.length, tls.getCACertificates('extra'), Array.isArray(tls.getCACertificates('system')), Object.isFrozen(tls.getCACertificates('bundled')));
for (const a of ['x', 1]) try { tls.getCACertificates(a); } catch (e) { console.log(e.code, e.message); }
const ca = String(file('ca.crt')); tls.setDefaultCACertificates([ca, ca]); console.log(tls.getCACertificates().length, tls.getCACertificates()[0].trim() === ca.trim(), tls.getCACertificates('bundled').length === roots.length); tls.setDefaultCACertificates([Buffer.from(ca)]); tls.setDefaultCACertificates([]); console.log(tls.getCACertificates());
for (const a of [undefined, 'x', [1], ['x']]) try { tls.setDefaultCACertificates(a); console.log('no error'); } catch (e) { console.log(e.name, e.code, e.message.split(':')[0]); }
// a broken block in a list of authorities is an error, and the list stays as it was
{ const broken = '-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n', self = String(file('self.crt'));
  for (const list of [[ca + broken], [broken + ca], [ca, broken], [ca, 'x'], [self + ca], [Buffer.from(self + broken)], ['x', '']]) try { tls.setDefaultCACertificates(list); console.log('taken', tls.getCACertificates().length); } catch (e) { console.log(e.code.startsWith('ERR_OSSL_') ? 'ERR_OSSL' : e.code, tls.getCACertificates().length); }
  tls.setDefaultCACertificates([]); }
console.log(Object.keys(require('_tls_common')).join(), Object.keys(require('_tls_wrap')).join(), require('_tls_wrap').TLSSocket === tls.TLSSocket, require('_tls_common').createSecureContext === tls.createSecureContext);
console.log(process.features.tls, process.features.tls_alpn, process.features.tls_sni, process.features.tls_ocsp);
