// node:url (research 38 phase U4b): the WHATWG part of the module. require('url') and
// require('node:url') give one object, made at the first load; its URL and URLSearchParams are
// the classes of the globals even when user code wrote the globals first (node's internal/url
// keeps them). Each export is a data property (node's module.exports is an object literal). The
// legacy part (url.parse, url.format, url.resolve, url.Url: route NODE-URL) and
// url.fileURLToPathBuffer (a Buffer) are not checked here: ep9rt does not have them yet.
// url.URLPattern came with phase U6c.
'use strict';
const GURL = URL;
const GUSP = URLSearchParams;
globalThis.URL = 'written';
globalThis.URLSearchParams = undefined;
const url = require('url');
globalThis.URL = GURL;
globalThis.URLSearchParams = GUSP;

print('same object', require('node:url') === url, require('url') === url);
print('classes', url.URL === GURL, url.URLSearchParams === GUSP, url.URLPattern === URLPattern);
const names = ['URL', 'URLPattern', 'URLSearchParams', 'domainToASCII', 'domainToUnicode', 'pathToFileURL', 'fileURLToPath', 'urlToHttpOptions'];
for (const name of names) {
  const d = Object.getOwnPropertyDescriptor(url, name);
  print(name, typeof d.value, d.value.name, d.value.length, d.writable, d.enumerable, d.configurable,
    Object.hasOwn(d.value, 'prototype'));
}
// The order of the 8 among the keys (node has more keys around them).
print('order', Object.keys(url).filter((k) => names.includes(k)).join());
// A write to the module object stays (it is a plain object), and the globals do not change.
url.domainToASCII = 'x';
print('write', require('url').domainToASCII, typeof URL.canParse);
