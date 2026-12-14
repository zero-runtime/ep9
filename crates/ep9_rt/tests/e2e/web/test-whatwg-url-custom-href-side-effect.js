// Ported from node v24.22.1 test/parallel/test-whatwg-url-custom-href-side-effect.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/).
// Rows out: none.
'use strict';

// Tests below are not from WPT.
require('./usp/common');
const assert = require('./usp/assert');

const ref = new URL('http://example.com/path');
const url = new URL('http://example.com/path');
assert.throws(() => {
  url.href = '';
}, {
  name: 'TypeError'
});

assert.deepStrictEqual(url, ref);
