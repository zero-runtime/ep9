// node:url fileURLToPath and pathToFileURL (research 38 phase U4b), with the platform forced by
// { windows } so the output is the same on every OS (the default follows the platform; node's
// own tests test-url-fileurltopath.js and test-url-pathtofileurl.js cover it; the 'roots' line
// checks the 3 hrefs that follow the host's path.sep against each host's href). pathToFileURL
// resolves the path (path.posix.resolve or path.win32.resolve), takes a UNC host apart, then
// node's binding percent-encodes 15 ASCII bytes (RFC 1738 "unsafe": NUL, tab, LF, CR, space,
// " # % ? [ \ ] ^ | ~), parses "file://" + the path and sets the host. node's error codes:
// ERR_INVALID_ARG_TYPE, ERR_INVALID_ARG_VALUE, ERR_INVALID_URL (with input, and base when the
// UNC host does not parse), ERR_INVALID_URL_SCHEME, ERR_INVALID_FILE_URL_HOST,
// ERR_INVALID_FILE_URL_PATH (with input, the URL).
'use strict';
const { fileURLToPath, pathToFileURL } = require('url');

// JSON text with every code unit above 0x7E as \uXXXX (an ASCII .out file).
const show = (s) => JSON.stringify(s).replace(/[\u007f-\uffff]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
const err = (e) => {
  const extra = [];
  if ('input' in e) extra.push(`input ${e.input instanceof URL ? `URL ${e.input.href}` : show(e.input)}`);
  if ('base' in e) extra.push(`base ${show(e.base)}`);
  const msg = e.message.replace(process.platform, '<platform>');
  return `${e.name} ${e.code} ${show(msg)} [${Object.keys(e).join()}]${extra.length ? ' ' + extra.join(' ') : ''}`;
};
const tryShow = (f) => {
  try {
    const v = f();
    return v instanceof URL ? `URL ${show(v.href)}` : show(v);
  } catch (e) {
    return err(e);
  }
};

print('-- fileURLToPath, posix');
for (const input of [
  'file:///a/b', 'file:///a%20b/c%2fd', 'file:///a%2Fb', 'file:///a%5Cb', 'file:///a%5cb',
  'file:///%C3%A9', 'file:///a%ZZ', 'file:///a%', 'file:///a?q#h', 'file://localhost/a',
  'file://host/a', 'file:///C:/a', 'file:', 'FILE:///A', 'https://a/b', 'not a url', 'file:///a/../b',
]) {
  print(show(input), tryShow(() => fileURLToPath(input, { windows: false })));
}
print('-- fileURLToPath, windows');
for (const input of [
  'file:///C:/a/b', 'file:///c:/a%20b', 'file:///C:/a%2Fb', 'file:///C:/a%5cb', 'file:///C|/a',
  'file:///a/b', 'file:///1:/a', 'file:///C', 'file://host/share/a%20b', 'file://xn--d-iga7r/share/x',
  'file://127.0.0.1/s', 'file://[::1]/s', 'file://localhost/C:/a', 'file:///C:/%C3%A9',
  'file:///C:/a%ZZ',
]) {
  print(show(input), tryShow(() => fileURLToPath(input, { windows: true })));
}
print('-- fileURLToPath, arguments');
for (const [name, v] of [
  ['null', null], ['undefined', undefined], ['number', 1], ['object', {}], ['true', true],
  ['symbol', Symbol('s')], ['array', ['file:///a']], ['function', function f() {}],
  ['legacy', { href: 'file:///a', protocol: 'file:', auth: null }],
]) {
  print(name, tryShow(() => fileURLToPath(v)));
}
// A URL from new URL, a subclass, and an object with the shape of one (node's isURL: href,
// protocol, no auth and no path).
class MyURL extends URL {}
print('URL', tryShow(() => fileURLToPath(new URL('file:///x/y'), { windows: false })));
print('subclass', tryShow(() => fileURLToPath(new MyURL('file:///x/y%20z'), { windows: false })));
print('shape', tryShow(() => fileURLToPath({ href: 'file:///q', protocol: 'file:', hostname: '', pathname: '/p%20q' }, { windows: false })));
print('shape, other scheme', tryShow(() => fileURLToPath({ href: 'x', protocol: 'http:' }, { windows: false })));
print('shape, empty href', tryShow(() => fileURLToPath({ href: '', protocol: 'file:' }, { windows: false })));
print('options', tryShow(() => fileURLToPath('file:///a', { windows: 0 })), tryShow(() => fileURLToPath('file:///C:/a', { windows: 1 })));

print('-- pathToFileURL, posix');
for (const path of [
  '/a/b', '/a/b/', '/a//b', '/a/./b/../c', '/a/b/.', '/a/b/..', '/%', '/~', '/a b',
  '/a#b?c', '/a\\b', '/a[b]c^d|e', '/a"b', '/a\tb\nc\rd', '/a\u0000b', '/a\u0001b', '/a\u007fb',
  '/a\u0001', '/a\u001f', '/a ', '/\u00e9', '/\u20ac', '/\ud83d\ude80', '/a\ud800b', '/\udc00',
  '/a:b', '/a;b=c&d', "/a'b(c)d*e+f,g$h!i@j", '/a{b}c<d>e`f',
]) {
  print(show(path), tryShow(() => pathToFileURL(path, { windows: false })));
}
print('-- pathToFileURL, windows');
for (const path of [
  'C:\\a\\b', 'c:\\a b\\', 'C:/a/b', 'C:\\a\\..\\b', 'C:\\a%b', 'C:\\a~b', 'C:\\a#b',
  '\\\\srv\\share\\a b', '\\\\SRV\\Share\\x', '\\\\?\\C:\\a\\b', '\\\\?\\UNC\\srv\\share\\x',
  '\\\\localhost\\share\\x', '\\\\127.0.0.1\\x', '\\\\0x7f.1\\x', '\\\\\u0131\u00edd\\x',
  '\\\\xn--d-iga7r\\x', '\\\\a b\\x', '\\\\a:1\\x', '\\\\a%41\\x', '\\\\a%zz\\x', '\\\\[::1]\\x',
  '\\\\a#b\\x', '\\\\host', '\\\\\\no-server', '\\\\?\\UNC\\\\x', '\\\\?\\UNC\\srv', '\\\\',
  '\\\\.\\pipe\\x',
]) {
  print(show(path), tryShow(() => pathToFileURL(path, { windows: true })));
}
// The 3 roots differ by host: node adds the trailing '/' back when the resolved path does not end
// in path.sep, the separator of the host, not of { windows } (lib/internal/url.js
// pathToFileURL). So one line of booleans, each against the href of the host: 'C:\\' gives
// file:///C:/ on Windows and file:///C:// elsewhere; '/' and '//' give file://// on Windows and
// file:/// elsewhere.
const onWin = process.platform === 'win32';
print('roots', pathToFileURL('C:\\', { windows: true }).href === (onWin ? 'file:///C:/' : 'file:///C://'),
  pathToFileURL('/', { windows: false }).href === (onWin ? 'file:////' : 'file:///'),
  pathToFileURL('//', { windows: false }).href === (onWin ? 'file:////' : 'file:///'));
print('-- pathToFileURL, arguments');
for (const [name, v] of [
  ['undefined', undefined], ['null', null], ['number', 42], ['bigint', 42n], ['symbol', Symbol('s')],
  ['object', {}], ['array', ['\\\\', 'a']], ['String object', new String('/a')],
  ['toPrimitive', { [Symbol.toPrimitive]: () => '/a' }],
]) {
  print(name, tryShow(() => pathToFileURL(v)));
}
print('length', pathToFileURL.length, fileURLToPath.length);
print('options', tryShow(() => pathToFileURL('/a', { windows: 0 })), tryShow(() => pathToFileURL('C:\\a', { windows: 1 })));
const u = pathToFileURL('/a b', { windows: false });
print('a URL', u instanceof URL, Object.getPrototypeOf(u) === URL.prototype, u.pathname, u.searchParams.size);
// A relative path resolves from the cwd (the output does not show the cwd, which differs by
// platform: path.posix.resolve reads node's posix form of it on Windows).
const rel = (p) => pathToFileURL(p, { windows: false }).href;
print('relative', rel('x/y').startsWith('file:///'), rel('x/y').endsWith('/x/y'), rel('x/').endsWith('/x/'),
  rel('') === rel('.'), rel('x/..') === rel(''));
