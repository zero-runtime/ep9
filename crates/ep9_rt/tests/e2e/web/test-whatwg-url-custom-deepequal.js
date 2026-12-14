// Ported from node v24.22.1 test/parallel/test-whatwg-url-custom-deepequal.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/).
// Rows out: none.
'use strict';
// This tests that the internal flags in URL objects are consistent, as manifest
// through assert libraries.
// See https://github.com/nodejs/node/issues/24211

// Tests below are not from WPT.

require('./usp/common');
const assert = require('./usp/assert');

assert.deepStrictEqual(
  new URL('./foo', 'https://example.com/'),
  new URL('https://example.com/foo')
);
assert.deepStrictEqual(
  new URL('./foo', 'https://user:pass@example.com/'),
  new URL('https://user:pass@example.com/foo')
);
