// node:querystring: parse, stringify, escape, unescape, unescapeBuffer.
// node: 24.22.1
// stress-every: 50
'use strict';
const qs = require('querystring');
const log = (...a) => console.log(...a);
const show = (v) => JSON.stringify(v, (k, x) => (x === undefined ? 'undefined' : typeof x === 'bigint' ? `${x}n` : x));
const t = (f) => { try { return show(f()); } catch (e) { return `${e.name} ${e.code} ${e.message}`; } };
log(Object.keys(qs).join(), qs.encode === qs.stringify, qs.decode === qs.parse, require('node:querystring') === qs);
const texts = ['', 'a=1', 'a=1&b=2&a=3', 'a', 'a=', '=b', '=', '&', '&&', 'a&b', '&a=1&', 'a==b', 'a=b=c', 'a%20b=c+d', 'a+b=c%2Bd', '%', 'a=%', 'a=%4', 'a=%zz', 'a=%E4%BD%A0', 'a=%E4%BD', '%E4%BD%A0=1', 'a=\u4f60', '__proto__=1&hasOwnProperty=2', 'a[]=1&a[]=2', 'a=1;b=2', 'a=%00', 'a=%F0%9F%98%80', '+=+', 'a=1&a=2&a=3&a=4', 'x'.repeat(50) + '=1'];
for (const s of texts) {
  const o = qs.parse(s);
  log(show(s), show(o), Object.getPrototypeOf(o), t(() => qs.stringify(o)));
}
for (const [s, sep, eq, o] of [['a:1;b:2', ';', ':'], ['a=>1, b=>2', ', ', '=>'], ['aSEP1', '', 'SEP'], ['a=1&b=2&c=3', null, null, { maxKeys: 2 }], ['a=1&b=2&c=3', '&', '=', { maxKeys: 0 }], ['a=1&b=2&c=3', '&', '=', { maxKeys: -1 }], ['a=%zz', '&', '=', { decodeURIComponent: (x) => `<${x}>` }], ['a=%zz&b=1', '&', '=', { decodeURIComponent() { throw new Error('no'); } }], ['a==b==c', '&', '=='], ['a&&b&&&c', '&&'], ['ab=1', 'b']]) log(show(s), show(qs.parse(s, sep, eq, o)));
for (const v of [undefined, null, 5, {}, [], true, Symbol.iterator]) log(t(() => qs.parse(v)));
const objects = [{}, { a: 1 }, { a: [1, 2, 'x y'] }, { a: [] , b: 2 }, { a: undefined, b: null, c: true, d: false, e: NaN, f: Infinity, g: 1n, h: Symbol.iterator, i: {}, j: () => 1 }, { 'a b': 'c&d=e' }, { '\u4f60': '\u{1f600}' }, { a: '!\'()*-._~', b: '"#$%+,/:;<=>?@[\\]^`{|}' }, { a: '' }, [1, 2], 'text', 5, null, undefined, { a: 1.5, b: -0, c: 1e21 }];
for (const o of objects) log(t(() => qs.stringify(o)), t(() => qs.stringify(o, ';', ':')), t(() => qs.stringify(o, '&', '=', { encodeURIComponent: (x) => `<${x}>` })));
for (const s of ['\ud800', 'a\udfff', '\ud800x', '\ud83d\ude00', 'plain', '', 'a b', '\x7f\x80\u07ff\u0800\uffff']) log(t(() => qs.escape(s)), t(() => qs.stringify({ a: s })));
for (const v of [5, null, undefined, {}, [1, 2], { toString() { return 'x y'; } }, true, Object.create(null), Symbol.iterator]) log(t(() => qs.escape(v)));
for (const s of ['a%20b', 'a+b', '%', '%4', '%zz', '%41%zz%42', '%ff', '%E4%BD%A0', '\u4f60%41']) log(show(qs.unescape(s)), show([...qs.unescapeBuffer(s)]), show([...qs.unescapeBuffer(s, true)]), show(qs.unescape(s, true)));
for (const v of [Buffer.from('a%41+'), Buffer.from('\u4f60%41'), ['a%zz'], ['a', 'b'], ['%41', '%42'], { length: 3, toString: () => '%41' }, { length: 2 }, new String('%zz%41'), 5, null, Symbol.iterator, []]) log(t(() => [...qs.unescapeBuffer(v)]), t(() => qs.unescape(v)));
const old = qs.unescape; qs.unescape = (x) => x.toUpperCase(); log(show(qs.parse('a=%41b&%zz=1'))); qs.unescape = old;
const esc = qs.escape; qs.escape = (x) => `[${x}]`; log(qs.stringify({ a: 'b c' })); qs.escape = esc;
const many = Array.from({ length: 1200 }, (_, i) => `k${i}=${i}`).join('&'); log(Object.keys(qs.parse(many)).length, Object.keys(qs.parse(many, '&', '=', { maxKeys: 0 })).length);
