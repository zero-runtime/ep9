// Ported from node v24.22.1 test/parallel/test-whatwg-url-invalidthis.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/).
// Rows out: none.
'use strict';

require('./usp/common');

const { URL } = require('url');
const assert = require('./usp/assert');

[
  'toString',
  'toJSON',
].forEach((i) => {
  assert.throws(() => Reflect.apply(URL.prototype[i], [], {}), {
    name: 'TypeError',
    message: /Receiver must be an instance of class/,
  });
});

[
  'href',
  'search',
].forEach((i) => {
  assert.throws(() => Reflect.get(URL.prototype, i, {}), {
    name: 'TypeError',
    message: /Receiver must be an instance of class/,
  });

  assert.throws(() => Reflect.set(URL.prototype, i, null, {}), {
    name: 'TypeError',
    message: /Cannot read private member/,
  });
});

[
  'protocol',
  'username',
  'password',
  'host',
  'hostname',
  'port',
  'pathname',
  'hash',
].forEach((i) => {
  assert.throws(() => Reflect.get(URL.prototype, i, {}), {
    name: 'TypeError',
    message: /Cannot read private member/,
  });

  assert.throws(() => Reflect.set(URL.prototype, i, null, {}), {
    name: 'TypeError',
    message: /Cannot read private member/,
  });
});

[
  'origin',
  'searchParams',
].forEach((i) => {
  assert.throws(() => Reflect.get(URL.prototype, i, {}), {
    name: 'TypeError',
    message: /Cannot read private member/,
  });
});
