// stress-every: 37
// The WHATWG part of node:url: each function with good and bad arguments, a call with new, other receivers.
'use strict';
const url = require('node:url');
const { inspect } = require('node:util');

const posix = { windows: false };
const functions = ['domainToASCII', 'domainToUnicode', 'pathToFileURL', 'fileURLToPath', 'urlToHttpOptions'];
const attrs = (d) => `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`;
const attempt = (what, f) => {
  let text;
  try {
    const v = f();
    text = v instanceof URL ? v.href : inspect(v);
  } catch (e) {
    const own = Reflect.ownKeys(e).filter((k) => k !== 'stack').map((k) => `${String(k)}:${attrs(Object.getOwnPropertyDescriptor(e, k))}`).join();
    text = `${e.name} ${e.code} ${e.message.replace(process.platform, '<platform>')} | ${own} ${inspect(e.input)} | ${String(e.stack).split('\n')[0] === String(e)}`;
  }
  print(what, text);
};

print(Object.keys(url).join(), url.URL === URL, url.URLSearchParams === URLSearchParams, url.URLPattern === URLPattern);
for (const name of functions) {
  const f = url[name];
  print(name, f.name, f.length, Reflect.ownKeys(f).join(), attrs(Object.getOwnPropertyDescriptor(url, name)), attrs(Object.getOwnPropertyDescriptor(f, 'prototype')));
  for (const args of [[], [undefined], [null], [1], [{}], [[]], [Symbol('s')], ['file:///a b', posix], [new URL('file:///x/y'), posix], [new URLSearchParams()]]) {
    if (name === 'pathToFileURL' && typeof args[0] === 'string') continue;
    attempt(`${name}(${args.map((a) => inspect(a).split('\n')[0]).join()})`, () => f(...args));
  }
  attempt(`new ${name}`, () => { const o = new f(name === 'pathToFileURL' ? '/a' : name === 'urlToHttpOptions' ? new URL('http://h/') : 'file:///a', posix); return [typeof o, o instanceof f, o instanceof URL]; });
  attempt(`${name} of null`, () => typeof f.call(null, name === 'urlToHttpOptions' ? new URL('http://h/') : name === 'pathToFileURL' ? '/a' : 'file:///x', posix));
}

for (const domain of ['Ex.COM', 'fa\u00df.example', 'xn--d-iga7r', '', 'a:80', 'a b', '[::1]', 'xn--a', '\u4f60\u597d', '1.2', '\ud800']) print(inspect(url.domainToASCII(domain)), inspect(url.domainToUnicode(domain)));

for (const windows of [true, false]) {
  for (const text of ['/a b?c#d%e', '\\\\srv\\share\\x', '\\\\srv', '\\\\', '\\\\ \\x', 'C:\\x\\', 'c:/y/../z', '/\u20ac/\ud800', '/a\nb\tc\rd', '/a\\b', '/~[x]^|']) {
    if (!windows && !text.startsWith('/')) continue;
    // (a win32 path with no drive takes the one of the process)
    const path = windows && text.startsWith('/') ? `c:${text}` : text;
    attempt(`to URL ${JSON.stringify(path)} ${windows}`, () => url.pathToFileURL(path, { windows }));
  }
  for (const from of ['file:///a%20b/c', 'file:///', 'file:///C:/a', 'file://h/a', 'file:///a%2Fb', 'file:///a%5cb', 'file:///c:/%', 'file:///c:/%ff', 'file:///c:/a?q#h', 'http://h/', 'nope', 'file:///c|/x', 'file:///c:/%E2%82%AC']) {
    attempt(`to path ${from} ${windows}`, () => url.fileURLToPath(from, { windows }));
    attempt(`to path of a URL ${from} ${windows}`, () => url.fileURLToPath(new URL(from), { windows }));
  }
}
// An object that looks like a URL.
for (const o of [{ href: 'x', protocol: 'file:', hostname: '', pathname: '/x' }, { href: 'x', protocol: 'file:', hostname: '', pathname: '/x', auth: null }, { href: '', protocol: 'file:' }, { href: 'x', protocol: 'http:' }]) {
  attempt(`path of ${inspect(o)}`, () => url.fileURLToPath(o, { windows: false }));
  attempt(`options of ${inspect(o)}`, () => url.urlToHttpOptions(o));
}
for (const from of ['http://u:p@h:81/p?q=1#f', 'http://[::1]:3000/', 'https://h', 'http://a%40b:c%3Ad@h/', 'mailto:a', 'http://h/?', 'http://%zz:x@h/']) {
  attempt(`options of ${from}`, () => {
    const o = url.urlToHttpOptions(new URL(from));
    return [Object.getPrototypeOf(o), o];
  });
}
attempt('options with more', () => url.urlToHttpOptions(Object.assign(new URL('http://h/?a'), { extra: 1, path: 'mine', port: 9 })));
class Port extends URL {
  get port() { return '0x10'; }
}
attempt('options of a subclass', () => url.urlToHttpOptions(new Port('http://h/')));
for (const hostname of [
  ['[abc]'],
  { 0: '[foo', toString() { return '[abc]'; } },
  { 0: '[', toString() { return '[abc]'; } },
  new String('[abc]'),
]) {
  attempt(`options hostname ${inspect(hostname)}`, () => url.urlToHttpOptions({ hostname }).hostname);
}
