// Ported for ep9 from Node.js test/parallel/test-util-deprecate-invalid-code.js at v26.14.0 (193c052e). MIT
// (THIRD-PARTY-LICENSE, "Node.js"). ep9 changes: the requires of ../common, assert and
// node:test name the stand-ins in ./lib (ep9_rt has no node:assert or node:test yet).
'use strict';

const common = require('./lib/common');
const assert = require('./lib/assert');
const util = require('util');

[1, true, false, null, {}].forEach((notString) => {
  assert.throws(() => util.deprecate(() => {}, 'message', notString), {
    code: 'ERR_INVALID_ARG_TYPE',
    name: 'TypeError',
    message: 'The "code" argument must be of type string.' +
             common.invalidArgTypeHelper(notString)
  });
});
