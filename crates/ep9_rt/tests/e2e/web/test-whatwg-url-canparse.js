// Ported from node v24.22.1 test/parallel/test-whatwg-url-canparse.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/); `URL` from `require('url')` as in node.
// Rows out: the V8 part of the fast path block (the 2 eval lines of %PrepareFunctionForOptimization
// and %OptimizeFunctionOnNextCall, and the common.isDebug rows of internalBinding('debug')
// getV8FastApiCallCount); testFastPaths runs twice, as in node. So node's "Flags:
// --expose-internals --no-warnings --allow-natives-syntax" line is out.
'use strict';

require('./usp/common');

const { URL } = require('url');
const assert = require('./usp/assert');

// One argument is required
assert.throws(() => {
  URL.canParse();
}, {
  code: 'ERR_MISSING_ARGS',
  name: 'TypeError',
});

// It should not throw when called without a base string
assert.strictEqual(URL.canParse('https://example.org'), true);

{
  // Only javascript methods can be optimized through %OptimizeFunctionOnNextCall
  // This is why we surround the C++ method we want to optimize with a JS function.
  function testFastPaths() {
    // `canParse` binding has two overloads.
    assert.strictEqual(URL.canParse('https://www.example.com/path/?query=param#hash'), true);
    assert.strictEqual(URL.canParse('/', 'http://n'), true);
  }

  testFastPaths();
  testFastPaths();
}
