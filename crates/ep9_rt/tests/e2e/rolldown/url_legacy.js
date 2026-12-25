// The older half of node:url: parse, format, resolve, resolveObject, Url, fileURLToPathBuffer.
// node: 24.22.1
// stress-every: 80
'use strict';
process.on('warning', (w) => log('warning', w.code));
const url = require('url');
const log = (...a) => console.log(...a);
const t = (f) => { try { const v = f(); return typeof v === 'string' ? v : JSON.stringify(v); } catch (e) { return `${e.name} ${e.code} ${JSON.stringify(e.message)} ${JSON.stringify(e.input)}`; } };
log(Object.keys(url).join(), url.URL === URL, url.parse.length, url.Url.length);
const urls = ['', ' ', 'a', '/a/b?c=d#e', '//host/path', 'http://user:pass@sub.example.com:8080/p/a/t/h?query=string#hash', 'HTTP://EXAMPLE.com', 'http://example.com:', 'http://example.com:abc/x', 'https://ex%41mple.com/ a"<>`{}|\\^\'b', 'mailto:a@b.c?subject=x', 'javascript:alert(\'hello\');', 'file:///etc/passwd', 'file://localhost/etc', 'file:/etc', 'http:/a', 'http:a', 'x:y', 'xmpp:user@host', 'http://[::1]:80/a', 'http://[fe80::1%25en0]/', 'http://a@b@c/', 'http://a@b?@c', 'http://\u4f60\u597d.com/\u4f60?\u597d#x', 'http://xn--a.com', 'http://a.b/\ttab\nc', '  http://a.b/c  ', 'http:\\\\a.b\\c?d\\e', './img/a.png', '../img/a.png?x#y', '~/x', '@/assets/logo.png', 'data:image/png;base64,AAAA', '#only', '?only', 'git+ssh://user@example.com:npm/x.git', 'http://a..b/', 'http://-a.b/', 'coap:u:p@::1:61616/.well-known/r?n=T#c', 'http://a.com/#a?b', 'http://a.com?b#c?d', `http://${'a'.repeat(260)}/x`, 'http://\u2100.example/', 'http://a:b:c@d/', 'http://goo\u200b.com', 'ws://x', 'gopher:a'];
for (const u of urls) {
  log(JSON.stringify(u), t(() => url.parse(u)));
  log(' ', t(() => url.parse(u, true)), t(() => url.parse(u, false, true)), t(() => url.format(url.parse(u))));
}
for (const v of [undefined, null, 5, {}, [], Symbol.iterator, new URL('http://a/')]) log(t(() => url.parse(v)));
const p = url.parse('http://a/b'); log(url.parse(p) === p, p instanceof url.Url, Object.keys(p).join());
const rel = ['', 'x', '/x', './x', '../x', '../../x', '../../../x', '?q', '#h', '//h/p', 'http://o/p', 'g;x=1/../y', '.', '..', './', '../', 'mailto:z@y', 'https:x', 'a/./b/../c', 'g?y/./x', ':x', 'x:'];
for (const base of ['http://a/b/c/d;p?q', 'http://user:p@h:81/a/b?c#d', '/one/two', 'mailto:local@domain', 'file:///C:/a/b', '', 'x', 'http://a', 'custom:a/b/c']) log(base, rel.map((r) => t(() => url.resolve(base, r))).join(' | '));
log(t(() => url.resolveObject('http://a/b', 'c')), t(() => url.resolveObject('', 'c')), t(() => url.resolve('a')), t(() => url.resolveObject('mailto:local1@domain1', 'local2@domain2')));
for (const o of [{}, { host: 'a', pathname: 'b' }, { protocol: 'http', hostname: 'a', port: 80, pathname: '/x?y#z', search: 'q=1#', hash: 'h' }, { protocol: 'mailto', auth: 'a b', host: 'c' }, { hostname: '::1', port: 1 }, { query: { a: [1, 2], b: 'c d' } }, { slashes: true }, { protocol: 'file' }, { pathname: '#a?' }, { auth: 'u:p@/', host: 'h', protocol: 'x:', slashes: true }]) log(t(() => url.format(o)));
for (const v of ['http://a/b c', undefined, null, 5, Symbol.iterator, true]) log(t(() => url.format(v)));
// A field of any type is read as its text, where node reads it so.
const boxed = { toString: () => '?a#b', valueOf: () => 'v' };
for (const v of [5, 0, true, 1n, ['x y'], [], {}, new String('http'), boxed, Symbol.iterator, Buffer.from('a%41')]) {
  log(['protocol', 'auth', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'query', 'slashes'].map((k) => t(() => url.format({ [k]: v })) + ' ' + t(() => url.format({ protocol: 'http', host: 'h', pathname: '/', [k]: v }))).join(' | '));
}
for (const o of [{ search: 5 }, { search: 5, query: 1 }, { search: 1n }, { hash: 5 }, { protocol: 5 }, { host: 5 }, { pathname: '/x', search: true }, new Date(0), 5]) log(t(() => url.resolveObject('http://a/b?c', o)));
// The class: with new, without it, as the base of another one.
const u = new url.Url(); log(t(() => u), u instanceof url.Url, u.constructor === url.Url, url.parse('a').constructor === url.Url, t(() => (0, url.Url)()));
log(Object.getOwnPropertyNames(url.Url.prototype).join(), Object.keys(url.Url.prototype).map((k) => url.Url.prototype[k].length).join());
function Old() { url.Url.call(this); this.mine = 1; } Object.setPrototypeOf(Old.prototype, url.Url.prototype);
class New extends url.Url { mine = 2; }
for (const C of [Old, New]) { const o = new C(); log(t(() => o.parse('http://a:1/b?c')), o === o.parse('x'), o.resolve('/y'), o instanceof C); }
const old = url.Url.prototype.format; url.Url.prototype.format = function() { return `<${old.call(this)}>`; }; log(url.parse('http://a/b').href, url.resolve('http://a/b', 'c')); url.Url.prototype.format = old;
log(t(() => url.Url.prototype.parse.call({}, 'x')), t(() => url.Url.prototype.format.call({ host: 'x' })), t(() => { const o = { host: 'a:5' }; url.Url.prototype.parseHost.call(o); return o; }));
const w = new URL('http://u:p@xn--g6w251d.test:81/p?q=1#h');
for (const o of [undefined, {}, { auth: false }, { fragment: false }, { search: false }, { unicode: true }, { unicode: true, auth: false, search: 0, fragment: null }]) log(t(() => url.format(w, o)));
// The host of a scheme that is not special stays as it is written, but for its xn-- labels.
for (const u of ['x://a%2Fb/p', 'x://1.2/', 'git+ssh://git@GitHub.com/a', 'x://u:p@xn--g6w251d.B%/q', 'http://1.2/', 'http://[::1]:8/']) log(t(() => url.format(new URL(u), { unicode: true })), t(() => url.format(new URL(u), { unicode: true, auth: false })));
log(t(() => url.format(w, 5)), t(() => url.format(new URL('mailto:a@b?c#d'), { unicode: true, search: false })), t(() => url.format(new URL('file:///a'), { unicode: true })));
for (const u of ['file:///a%20b/%FF%zz', new URL('file:///x'), 'http://a', 5, 'file://host/x', 'nope']) for (const windows of [false, true]) log(t(() => [...url.fileURLToPathBuffer(u, { windows })]).replace(`on ${process.platform}`, 'on <this system>'));
log(String(url.fileURLToPathBuffer('file:///C:/a%20b', { windows: true })), String(url.fileURLToPathBuffer('file://xn--g6w251d.com/s/f', { windows: true })));
