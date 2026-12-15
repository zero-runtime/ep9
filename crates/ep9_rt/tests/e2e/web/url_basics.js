// The URL class of research 38 phase U4 (lib/url.js over the host functions of web/url.rs and the
// ep9_url crate): the global, the class shape as node's, the 12 getters for many forms of input
// (a base, special and opaque schemes, IPv4 and IPv6 hosts, IDNA, Latin-1 and UTF-16 strings,
// lone surrogates, file URLs, blob origins), toString, toJSON, URL.parse and URL.canParse.
'use strict';
const show = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  const kind = 'value' in d ? `value ${typeof d.value}` : `get ${d.get && d.get.name} set ${d.set && d.set.name}`;
  print(String(k), kind, 'w', d.writable, 'e', d.enumerable, 'c', d.configurable);
};

show(globalThis, 'URL');
print(typeof URL, URL.name, URL.length, Object.keys(globalThis).includes('URL'));
// URL.createObjectURL and URL.revokeObjectURL need Blob (research 38 section 8.4): not in ep9.
const noBlob = (k) => k !== 'createObjectURL' && k !== 'revokeObjectURL';
print(Object.getOwnPropertyNames(URL).filter(noBlob).join(' | '));
show(URL, 'parse');
show(URL, 'canParse');
print(URL.parse.length, URL.canParse.length, URL.parse.name, URL.canParse.name);
const p = URL.prototype;
print(Object.getOwnPropertyNames(p).join(' | '));
for (const k of Object.getOwnPropertyNames(p)) show(p, k);
show(p, Symbol.toStringTag);
const forIn = [];
for (const k in new URL('http://example.com/')) forIn.push(k);
print('for-in:', forIn.join(' '));

const fields = ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port',
  'pathname', 'search', 'hash'];
function dump(u) {
  print(fields.map((f) => `${f}=${JSON.stringify(u[f])}`).join(' '));
}
const inputs = [
  ['https://user:pass@example.com:8080/p/a/t/h?query=string#hash'],
  ['HTTP://EXAMPLE.COM:80/./a/../b/%2e/c'],
  ['../d?x#y', 'http://example.org/a/b/c'],
  ['//example.net/x', 'https://example.org/'],
  ['?q', 'http://example.org/path#frag'],
  ['#only', 'http://example.org/path?s'],
  ['http://192.168.0.1:65535/'],
  ['http://0x7f.1/'],
  ['http://[::ffff:127.0.0.1]:81/'],
  ['http://[2001:db8::1]/'],
  ['file:///C:/x/../y'],
  ['file://host/share/file.txt'],
  ['mailto:someone@example.com?subject=hi'],
  ['javascript:alert(1)'],
  ['data:text/plain,hello world'],
  ['blob:https://example.com:443/uuid'],
  ['blob:ftp://example.com/uuid'],
  ['blob:not a url'],
  ['ws://example.com/chat'],
  ['wss://example.com:443/chat'],
  ['ftp://example.com:21/f'],
  ['non-special://user@host:1/p?q#f'],
  ['non-special:/p/./q/../r'],
  ['http://\u00e9xample.com/caf\u00e9?\u00e9#\u00e9'],
  ['http://\u4f60\u597d.example/\u4f60'],
  ['https://example.com/\ud800x'],
  ['https://example.com/a b?c d#e f'],
  ['  http://example.com/trim  '],
  ['http://exa\tmple.com/\n'],
  ['http://example.com:0/'],
  ['https://xn--nxasmq6b.example/'],
];
for (const [input, base] of inputs) {
  const u = base === undefined ? new URL(input) : new URL(input, base);
  dump(u);
  print('  string', u.toString() === u.href, u.toJSON() === u.href, JSON.stringify({ u }));
}

// The input and the base are made strings first.
dump(new URL({ toString() { return 'http://example.com/obj'; } }));
dump(new URL('x', { toString() { return 'http://example.com/base/'; } }));
dump(new URL(new URL('http://example.com/u')));
dump(new URL('/rel', new URL('http://example.com/base/')));
dump(new URL('http://example.com/', undefined));

// URL.parse and URL.canParse.
for (const [input, base] of [['http://a/'], ['/x'], ['/x', 'http://a/'], ['x', 'bad'], ['', 'http://a/b'],
  ['http://exa mple/'], [1], [1, 'http://a/'], [null, 'http://a/'], ['http://a/', undefined]]) {
  const r = base === undefined ? URL.parse(input) : URL.parse(input, base);
  const c = base === undefined ? URL.canParse(input) : URL.canParse(input, base);
  print(JSON.stringify(input), JSON.stringify(base), r === null ? 'null' : r.href, c, r === null || r instanceof URL);
}
print(URL.canParse('/x', undefined), URL.canParse('http://a/', 'not a url'), URL.canParse({ toString: () => 'a:b' }));

// A subclass: the class, the brand and the getters.
class MyURL extends URL {
  get extra() { return 'extra'; }
}
const m = new MyURL('http://example.com/m');
print(m instanceof URL, m instanceof MyURL, m.href, m.extra, Object.prototype.toString.call(m));
const pm = MyURL.parse('http://example.com/p');
print(pm instanceof MyURL, pm instanceof URL, pm.href);
