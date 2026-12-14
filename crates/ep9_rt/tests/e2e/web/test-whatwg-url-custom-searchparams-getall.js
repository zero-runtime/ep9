// Ported from node v26.14.0 test/parallel/test-whatwg-url-custom-searchparams-getall.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/). Rows out: none.
'use strict';

// Tests below are not from WPT.

require('./usp/common');
const assert = require('./usp/assert');

{
  const params = new URLSearchParams();
  assert.throws(() => {
    params.getAll.call(undefined);
  }, {
    code: 'ERR_INVALID_THIS',
    name: 'TypeError',
    message: 'Value of "this" must be of type URLSearchParams'
  });
  assert.throws(() => {
    params.getAll();
  }, {
    code: 'ERR_MISSING_ARGS',
    name: 'TypeError',
    message: 'The "name" argument must be specified'
  });

  const obj = {
    toString() { throw new Error('toString'); },
    valueOf() { throw new Error('valueOf'); }
  };
  const sym = Symbol();
  assert.throws(() => params.getAll(obj), /^Error: toString$/);
  assert.throws(() => params.getAll(sym),
                /^TypeError: Cannot convert a Symbol value to a string$/);
}
