// A small stand-in for WPT's testharness.js for the e2e copies of the WPT urlpattern files of
// research 38 phase U6c (wpt-urlpattern-*.js): test(fn, name) runs fn at once and prints
// "test <name>: pass"; a failed assert throws, so the run ends with exit 1 in node and in ep9rt.
// assert_throws_js has testharness.js's check (the constructor and the name of the error).
// tests/urlpattern.rs runs the WPT files themselves with testharness.js when the node-test
// checkout is there (the rt job of CI has none).
'use strict';

function test(fn, name) {
  fn();
  print(`test ${JSON.stringify(name)}: pass`);
}

function assert_true(v, description) {
  if (v !== true) throw new Error(`${description}: expected true, got ${v}`);
}

function assert_false(v, description) {
  if (v !== false) throw new Error(`${description}: expected false, got ${v}`);
}

function assert_implements(v, description) {
  if (!v) throw new Error(`not implemented: ${description}`);
}

function assert_throws_js(constructor, fn, description) {
  try {
    fn();
  } catch (e) {
    if (typeof e !== 'object' || e === null || e.constructor !== constructor || e.name !== constructor.name) {
      throw new Error(`${description}: threw ${e}, expected ${constructor.name}`);
    }
    return;
  }
  throw new Error(`${description}: did not throw`);
}

module.exports = { test, assert_true, assert_false, assert_implements, assert_throws_js };
