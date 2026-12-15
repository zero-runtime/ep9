// A small stand-in for node's test/common/wpt harness (test, assert_equals, assert_array_equals)
// for the ported test-whatwg-url-custom-searchparams-sort.js and test-whatwg-url-custom-setters.js.
// A failing test throws, so the run ends with exit 1 in node and in ep9rt.
'use strict';
const assert = require('./assert');

function test(fn, name) {
  try {
    fn();
  } catch (e) {
    throw new Error(`${name}: ${e && e.message}`);
  }
}

function assert_equals(actual, expected, description) {
  assert.strictEqual(actual, expected, description);
}

function assert_array_equals(actual, expected) {
  assert.strictEqual(actual.length, expected.length);
  for (let i = 0; i < expected.length; i++) assert.strictEqual(actual[i], expected[i]);
}

module.exports = { harness: { test, assert_equals, assert_array_equals } };
