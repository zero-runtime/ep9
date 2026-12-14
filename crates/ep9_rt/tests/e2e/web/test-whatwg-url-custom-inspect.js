// Ported from node v24.22.1 test/parallel/test-whatwg-url-custom-inspect.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/).
// Rows out: none. The host of node's copy is example.com here, 2 characters
// longer, so the 4 offsets after it are 2 more.
'use strict';

// Tests below are not from WPT.

const common = require('./usp/common');
if (!common.hasIntl) {
  // A handful of the tests fail when ICU is not included.
  common.skip('missing Intl');
}

const util = require('util');
const assert = require('./usp/assert');

const url = new URL('https://username:password@example.com:8080/path/name/?que=ry#hash');

assert.strictEqual(
  util.inspect(url),
  `URL {
  href: 'https://username:password@example.com:8080/path/name/?que=ry#hash',
  origin: 'https://example.com:8080',
  protocol: 'https:',
  username: 'username',
  password: 'password',
  host: 'example.com:8080',
  hostname: 'example.com',
  port: '8080',
  pathname: '/path/name/',
  search: '?que=ry',
  searchParams: URLSearchParams { 'que' => 'ry' },
  hash: '#hash'
}`);

assert.strictEqual(
  util.inspect(url, { showHidden: true }),
  `URL {
  href: 'https://username:password@example.com:8080/path/name/?que=ry#hash',
  origin: 'https://example.com:8080',
  protocol: 'https:',
  username: 'username',
  password: 'password',
  host: 'example.com:8080',
  hostname: 'example.com',
  port: '8080',
  pathname: '/path/name/',
  search: '?que=ry',
  searchParams: URLSearchParams { 'que' => 'ry' },
  hash: '#hash',
  Symbol(context): URLContext {
    href: 'https://username:password@example.com:8080/path/name/?que=ry#hash',
    protocol_end: 6,
    username_end: 16,
    host_start: 25,
    host_end: 37,
    pathname_start: 42,
    search_start: 53,
    hash_start: 60,
    port: 8080,
    scheme_type: 2,
    [hasPort]: [Getter],
    [hasSearch]: [Getter],
    [hasHash]: [Getter]
  }
}`);

assert.strictEqual(
  util.inspect({ a: url }, { depth: 0 }),
  '{ a: URL {} }');

class MyURL extends URL {}
assert(util.inspect(new MyURL(url.href)).startsWith('MyURL {'));
