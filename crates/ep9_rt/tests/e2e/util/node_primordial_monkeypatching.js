// Ported for ep9 from Node.js test/parallel/test-util-primordial-monkeypatching.js at v26.14.0 (193c052e). MIT
// (THIRD-PARTY-LICENSE, "Node.js"). ep9 changes: the requires of ../common, assert and
// node:test name the stand-ins in ./lib (ep9_rt has no node:assert or node:test yet).
'use strict';

// Monkeypatch Object.keys() so that it throws an unexpected error. This tests
// that `util.inspect()` is unaffected by monkey-patching `Object`.

require('./lib/common');
const assert = require('./lib/assert');
const util = require('util');

Object.keys = () => { throw new Error('fhqwhgads'); };
assert.strictEqual(util.inspect({}), '{}');
