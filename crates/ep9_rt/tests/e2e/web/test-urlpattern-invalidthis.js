// Ported from node v24.22.1 test/parallel/test-urlpattern-invalidthis.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/). Research 38 phase U6c: no input of the file is
// in a K7 class (crates/ep9_url/PORT.md, "The K7 lines"): a string input is a whole URL, or
// comes with the base "null" that parses on neither side (not #1312); no file port 0, escaped
// backslash, braced prefix, escaped colon, quote in a search or long match.
// Rows out: none.
'use strict';

require('./usp/common');

const { URLPattern } = require('url');
const assert = require('./usp/assert');

const pattern = new URLPattern();
const proto = Object.getPrototypeOf(pattern);

// Verifies that attempts to call the property getters on a URLPattern
// with the incorrect `this` will not crash the process.
[
  'protocol',
  'username',
  'password',
  'hostname',
  'port',
  'pathname',
  'search',
  'hash',
  'hasRegExpGroups',
].forEach((i) => {
  const prop = Object.getOwnPropertyDescriptor(proto, i).get;
  assert.throws(() => prop({}), {
    message: 'Illegal invocation',
  }, i);
});

// Verifies that attempts to call the exec and test functions
// with the wrong this also throw

const { test, exec } = pattern;

assert.throws(() => test({}), {
  message: 'Illegal invocation',
});
assert.throws(() => exec({}), {
  message: 'Illegal invocation',
});
