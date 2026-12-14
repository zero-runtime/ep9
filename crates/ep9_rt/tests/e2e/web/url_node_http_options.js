// node:url urlToHttpOptions (research 38 phase U4b): the options object of http.request from a
// URL (or any object: node reads the properties): a null-prototype object with the own enumerable
// properties of the argument, then protocol, hostname (no [ and ] around an IPv6 address), hash,
// search, pathname, path and href; port as a number when it is not ''; auth from the username and
// the password, percent-decoded, when either is not empty. The argument must be an object, an
// array or a function (node's ERR_INVALID_ARG_TYPE otherwise).
'use strict';
const { urlToHttpOptions } = require('url');

// JSON text with every code unit above 0x7E as \uXXXX (an ASCII .out file).
const show = (s) => (s === undefined ? 'undefined' : JSON.stringify(s)).replace(/[\u007f-\uffff]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
const dump = (o) => Reflect.ownKeys(o).map((k) => `${String(k)}=${typeof o[k] === 'number' ? o[k] : show(o[k])}`).join(' ');

for (const href of [
  'http://user:pass@a.invalid:8080/a/b?c=d#e', 'https://example.com', 'http://[::1]:21/', 'http://[::ffff:1.2.3.4]/x',
  'http://u%C3%A9:p%20w@a.invalid/', 'http://:p@a.invalid/', 'http://u@a.invalid/', 'http://example.com:0/',
  'file:///a/b', 'mailto:x@example.com', 'blob:https://example.com/id', 'http://example.com/?', 'http://example.com/#',
  'ws://example.com/p?q', 'http://\u0131\u00edd.example/',
]) {
  const o = urlToHttpOptions(new URL(href));
  print(show(href), Object.getPrototypeOf(o) === null, dump(o));
}

// The own enumerable properties of the argument come first; the named keys overwrite them.
const u = new URL('http://example.com/p');
u.extra = 1;
u.hostname2 = 'x';
Object.defineProperty(u, 'hidden', { value: 2, enumerable: false });
print('extended', dump(urlToHttpOptions(u)));
const s = Symbol('s');
print('symbol key', urlToHttpOptions({ [s]: 1, protocol: 'p:' })[s], dump(urlToHttpOptions({ [s]: 1, protocol: 'p:' })));
// A plain object, an array, a function: read as they are.
print('object', dump(urlToHttpOptions({ hostname: '[x]', port: '80', username: 'a', password: '', pathname: '/p', search: '?s' })));
print('object, no port', dump(urlToHttpOptions({})));
print('array', dump(urlToHttpOptions([])));
print('function', dump(urlToHttpOptions(function f() {})));
print('port strings', urlToHttpOptions({ port: '08' }).port, urlToHttpOptions({ port: 'x' }).port, urlToHttpOptions({ port: 0 }).port);
// The getters run once each (the destructuring), then protocol, hash and href again.
const reads = [];
const spy = new Proxy({}, {
  get(t, k) { if (typeof k === 'string') reads.push(k); return k === 'port' ? '' : `v-${String(k)}`; },
  ownKeys() { return []; },
});
urlToHttpOptions(spy);
print('reads', reads.join());
// A bad percent-escape in the username: decodeURIComponent throws.
try {
  urlToHttpOptions(new URL('http://a%ZZ@a.invalid/'));
} catch (e) {
  print('bad escape', e.name, e.message);
}
for (const [name, v] of [
  ['null', null], ['undefined', undefined], ['string', 'http://127.0.0.1'], ['number', 1], ['true', true],
  ['symbol', Symbol('x')], ['bigint', 1n],
]) {
  try {
    urlToHttpOptions(v);
  } catch (e) {
    print(name, e.name, e.code, show(e.message));
  }
}
print('length', urlToHttpOptions.length, urlToHttpOptions.name);
