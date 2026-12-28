// node-flag: --expose-internals
// node's internal getURLOrigin(url) (lib/internal/url.js; its one caller is lib/internal/http2,
// not in ep9rt yet): the origin of a URL string through the binding GetOrigin, with no URL
// object; a plain TypeError "Invalid URL" with the code ERR_INVALID_URL (no input property) for
// one that does not parse. node reads it with --expose-internals; ep9rt from K (the record of
// web/url/node_url.rs, research 38 phase U4b).
'use strict';
const K = globalThis[Symbol.for('ep9.rt')];
const { getURLOrigin } = K === undefined ? require('internal/url') : K.mods['ep9:url'];
// JSON text with every code unit above 0x7E as \uXXXX (an ASCII .out file).
const show = (s) => JSON.stringify(s).replace(/[\u007f-\uffff]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);

for (const input of [
  'https://example.com:8443/a?b#c', 'https://example.com:443/', 'HTTP://EXAMPLE.COM:80/', 'ws://example.com',
  'wss://example.com:1', 'ftp://example.com:21/', 'file:///a', 'blob:https://example.com/id',
  'blob:http://example.com:8080/id', 'blob:ftp://example.com/id', 'blob:not a url', 'blob:', 'data:,x',
  'mailto:x@example.com', 'foo://example.com/', 'http://\u0131\u00edd.example/', 'http://[::1]:8080/',
  'http://user:pass@a.invalid/', 'http://example.com/\u00e9',
]) {
  print(show(input), getURLOrigin(input));
}
for (const input of ['not a url', '', '/a', 'http://exa mple.example/', 'http://[::1/']) {
  try {
    getURLOrigin(input);
  } catch (e) {
    print(show(input), e.name, e.code, e.message, Object.keys(e).join(), 'input' in e);
  }
}
