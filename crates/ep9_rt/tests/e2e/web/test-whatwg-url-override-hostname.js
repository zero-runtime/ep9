// Ported from node v24.22.1 test/parallel/test-whatwg-url-override-hostname.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/).
// Rows out: none. The 2 hosts of node's copy are foo.example and
// bar.example here.
'use strict';

require('./usp/common');
const assert = require('./usp/assert');

{
  const url = new (class extends URL { get hostname() { return 'bar.example'; } })('http://foo.example/');
  assert.strictEqual(url.href, 'http://foo.example/');
  assert.strictEqual(url.toString(), 'http://foo.example/');
  assert.strictEqual(url.toJSON(), 'http://foo.example/');
  assert.strictEqual(url.hash, '');
  assert.strictEqual(url.host, 'foo.example');
  assert.strictEqual(url.hostname, 'bar.example');
  assert.strictEqual(url.origin, 'http://foo.example');
  assert.strictEqual(url.password, '');
  assert.strictEqual(url.protocol, 'http:');
  assert.strictEqual(url.username, '');
  assert.strictEqual(url.search, '');
  assert.strictEqual(url.searchParams.toString(), '');
}
