// Ported from node v26.14.0 test/parallel/test-whatwg-url-custom-searchparams-foreach.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/). Rows out: none.
'use strict';

// Tests below are not from WPT.

require('./usp/common');
const assert = require('./usp/assert');

{
  const params = new URLSearchParams();
  assert.throws(() => {
    params.forEach.call(undefined);
  }, {
    code: 'ERR_INVALID_THIS',
    name: 'TypeError',
    message: 'Value of "this" must be of type URLSearchParams'
  });
}
