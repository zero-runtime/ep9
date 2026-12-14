// The setters of the URL class (research 38 phase U4: n.update over the ep9_url setters): each
// setter on special, non-special, file and opaque URLs, refused values (the URL stays), the string
// conversion of the value, and the order of the conversions.
'use strict';
const cases = [
  ['protocol', 'http://example.com/', ['https', 'ftp:', 'ws://x', 'foo', '1bad', '', 'HTTP']],
  ['protocol', 'foo://host/', ['http', 'bar']],
  ['protocol', 'http://user@example.com:8080/', ['file']],
  ['protocol', 'file:///x', ['http']],
  ['username', 'http://example.com/', ['me', 'a b@c:d', '', '\u00e9']],
  ['username', 'file:///x', ['me']],
  ['username', 'mailto:x', ['me']],
  ['password', 'http://u@example.com/', ['pw', 'a:b', '']],
  ['host', 'http://example.com/', ['example.org:99', 'EXAMPLE.net', '[::1]:1', 'bad host', 'h:x', '', '\u4f60\u597d.example']],
  ['host', 'file:///x', ['server', 'localhost']],
  ['host', 'foo://h/p', ['other:5', '']],
  ['hostname', 'http://example.com:8080/', ['example.org', 'example.org:99', '1.2.3.4', '[::1]', '']],
  ['hostname', 'mailto:x', ['example.com']],
  ['port', 'http://example.com:8080/', ['81', '80', '8080abc', '', '65536', 'x', '-1', ' 9']],
  ['port', 'file:///x', ['1']],
  ['port', 'foo://h/', ['1']],
  ['pathname', 'http://example.com/a', ['b/c', '/x y', '/../..', '', '/%2e/q', '\\back']],
  ['pathname', 'mailto:x', ['/y']],
  ['pathname', 'foo://h/a', ['b', '']],
  ['pathname', 'file:///C:/a', ['/D:/b', 'x']],
  ['search', 'http://example.com/?a#h', ['b=1', '?c=2', '??d', '', 'sp ace', 'e#f', '\u00e9']],
  ['search', 'mailto:x', ['q']],
  ['hash', 'http://example.com/#a', ['b', '#c', '', 'sp ace', '#\u00e9', '##']],
  ['hash', 'mailto:x', ['h']],
  ['href', 'http://example.com/', ['https://example.org/x?y#z', 'foo:bar', 'file:///f']],
];
for (const [name, start, values] of cases) {
  for (const value of values) {
    const u = new URL(start);
    u[name] = value;
    print(name, JSON.stringify(start), JSON.stringify(value), '->', u.href);
  }
}
// The value is made a string first.
const u = new URL('http://example.com/');
u.port = 8081;
u.pathname = { toString() { return '/obj'; } };
u.search = null;
u.hash = undefined;
print(u.href);
u.port = '';
u.username = 0;
print(u.href);
// The setters return nothing and a refused value leaves the same href.
const w = new URL('http://example.com:1/');
const before = w.href;
w.port = 'nope';
w.protocol = '1nope';
w.host = 'bad host';
print(before === w.href, w.href);
// A lone surrogate in a value is U+FFFD.
const s = new URL('http://example.com/');
s.pathname = '/\ud800';
s.search = '\udc00';
s.hash = '\ud800';
print(s.href);
