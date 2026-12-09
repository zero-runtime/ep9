// Ported for ep9 from Node.js test/parallel/test-util-types-exists.js at v26.14.0 (193c052e). MIT
// (THIRD-PARTY-LICENSE, "Node.js"). ep9 changes: the requires of ../common, assert and
// node:test name the stand-ins in ./lib (ep9_rt has no node:assert or node:test yet).
'use strict';

require('./lib/common');
const assert = require('./lib/assert');

assert.strictEqual(require('util/types'), require('util').types);
