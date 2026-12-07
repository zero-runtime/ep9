// Ported from node v26.14.0 test/parallel/test-whatwg-url-custom-searchparams-stringifier.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/); the block of a URL's search (it needs URL: map M4 W7 piece P4b) is out.
'use strict';

// Tests below are not from WPT.

require('./usp/common');
const assert = require('./usp/assert');

{
  const params = new URLSearchParams();
  assert.throws(() => {
    params.toString.call(undefined);
  }, {
    code: 'ERR_INVALID_THIS',
    name: 'TypeError',
    message: 'Value of "this" must be of type URLSearchParams'
  });
}
