// ep9 computes as always after code of an addon, and in JS that an addon calls. (node does not take care of it.)
'use strict';
const assert = require('assert');
const { call } = require('./build/Release/fp.node');
if (!process.versions.ep9) return;
let [a, b, small] = [0.1, 0.2, 5e-324];
const check = () => {
  assert.strictEqual(a + b, 0.30000000000000004);
  assert.strictEqual(1 / (a * 30), 0.33333333333333331);
  assert.strictEqual(small * 1, 5e-324);
  assert.strictEqual(Number('2.2250738585072011e-308') > 0, true);
  return small + small;
};
check();
assert.strictEqual(call(check), 1e-323);
check();
for (let i = 0; i < 2000; i++) { call(check); check(); }
