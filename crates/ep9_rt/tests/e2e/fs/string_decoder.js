// node:string_decoder: characters that lie in two chunks, all encodings, end, the errors.
// node: 24.22.1
// stress-every: 15
'use strict';
const { StringDecoder } = require('string_decoder');
const { say, t } = require('./lib/kit')('fs string_decoder');
const text = 'a\u00e9\u20ac\u{1f600}z', hex = (s) => Array.from(s, (c) => c.codePointAt(0).toString(16)).join('.');
for (const enc of ['utf8', 'utf-8', 'utf16le', 'ucs2', 'base64', 'base64url', 'latin1', 'binary', 'ascii', 'hex', undefined]) {
  const bytes = Buffer.from(text, enc === 'utf16le' || enc === 'ucs2' ? enc : 'utf8'), out = [];
  for (let size = 1; size < 5; size++) { const d = new StringDecoder(enc); let s = ''; for (let i = 0; i < bytes.length; i += size) s += d.write(bytes.subarray(i, i + size)); out.push(hex(s + d.end())); }
  say(new StringDecoder(enc).encoding, out[0], out.every((x) => x === out[0]));
}
for (const bad of ['ff', 'c3', 'e282', 'f09f98', 'c328', 'e28228', 'eda080', 'f8888080', 'e2c3a9', 'f09fe282ac']) { const d = new StringDecoder('utf8'); let s = ''; for (const b of Buffer.from(bad, 'hex')) s += `${hex(d.write(Buffer.from([b])))}/`; say(bad, s, d.lastNeed, d.lastTotal, hex(d.end()), hex(d.end())); }
{ const d = new StringDecoder('utf16le'); say(hex(d.write(Buffer.from('3dd8', 'hex'))), hex(d.write(Buffer.from('00', 'hex'))), hex(d.end(Buffer.from('de41', 'hex')))); }
t('encoding', () => new StringDecoder('nope')); t('write 1', () => new StringDecoder().write(1)); t('write a string', () => new StringDecoder().write('abc')); t('write a view', () => new StringDecoder().write(new Uint16Array([0x4241]))); t('text', () => new StringDecoder('utf8').text(Buffer.from('xabc'), 1)); say(new StringDecoder());
