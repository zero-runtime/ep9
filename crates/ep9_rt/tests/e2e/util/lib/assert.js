// A small stand-in for node:assert (ep9_rt has no node:assert yet), for the ported
// test-util-*.js programs: strictEqual, notStrictEqual, deepStrictEqual (util.isDeepStrictEqual),
// notDeepStrictEqual, ok, match, throws (an error class, a RegExp, a validation function or an
// object of expected keys, as node checks them), doesNotThrow, ifError, fail. A failure throws
// an Error with code 'ERR_ASSERTION' and a message with the inspected values.
'use strict';
const util = require('util');

function fail(message) {
  const e = new Error(typeof message === 'string' ? message : 'Failed');
  e.code = 'ERR_ASSERTION';
  if (message instanceof Error) throw message;
  throw e;
}

function show(v) {
  return util.inspect(v, { depth: 3 });
}

function strictEqual(actual, expected, message) {
  if (!Object.is(actual, expected)) {
    fail(message ?? `Expected values to be strictly equal:\n${show(actual)} !== ${show(expected)}`);
  }
}

function notStrictEqual(actual, expected, message) {
  if (Object.is(actual, expected)) {
    fail(message ?? `Expected "actual" to be strictly unequal to: ${show(expected)}`);
  }
}

function deepStrictEqual(actual, expected, message) {
  if (!util.isDeepStrictEqual(actual, expected)) {
    fail(message ?? `Expected values to be strictly deep-equal:\n${show(actual)}\n!==\n${show(expected)}`);
  }
}

function notDeepStrictEqual(actual, expected, message) {
  if (util.isDeepStrictEqual(actual, expected)) {
    fail(message ?? `Expected "actual" not to be strictly deep-equal to: ${show(expected)}`);
  }
}

function ok(value, message) {
  if (!value) fail(message ?? `The expression evaluated to a falsy value: ${show(value)}`);
}

function match(string, regexp, message) {
  if (typeof string !== 'string' || !regexp.test(string)) {
    fail(message ?? `The input did not match the regular expression ${regexp}. Input: ${show(string)}`);
  }
}

function checkError(err, expected, message) {
  if (expected === undefined) return;
  if (typeof expected === 'function') {
    if (expected.prototype !== undefined && err instanceof expected) return;
    if (Error.isPrototypeOf(expected) || expected === Error) {
      fail(message ?? `The error is expected to be an instance of "${expected.name}". Received ${show(err)}`);
    }
    if (expected.call({}, err) === true) return;
    fail(message ?? `The validation function is expected to return "true". Received ${show(err)}`);
  }
  if (expected instanceof RegExp) {
    if (expected.test(String(err))) return;
    fail(message ?? `The input did not match the regular expression ${expected}. Input: ${show(String(err))}`);
  }
  if (typeof expected === 'object' && expected !== null) {
    const keys = Object.keys(expected);
    if (expected instanceof Error) keys.push('name', 'message');
    for (const key of keys) {
      const want = expected[key];
      const got = err?.[key];
      if (want instanceof RegExp && typeof got === 'string') {
        if (!want.test(got)) fail(message ?? `${key}: ${show(got)} does not match ${want}`);
      } else if (!util.isDeepStrictEqual(got, want)) {
        fail(message ?? `${key}: expected ${show(want)}, got ${show(got)}`);
      }
    }
  }
}

function throws(fn, expected, message) {
  if (typeof expected === 'string') {
    message = expected;
    expected = undefined;
  }
  let threw = false;
  let err;
  try {
    fn();
  } catch (e) {
    threw = true;
    err = e;
  }
  if (!threw) fail(message ?? 'Missing expected exception.');
  checkError(err, expected, message);
}

function doesNotThrow(fn, message) {
  try {
    fn();
  } catch (e) {
    fail(typeof message === 'string' ? message : `Got unwanted exception: ${show(e)}`);
  }
}

function ifError(err) {
  if (err !== null && err !== undefined) throw err;
}

function assert(value, message) {
  ok(value, message);
}

Object.assign(assert, {
  fail,
  strictEqual,
  notStrictEqual,
  deepStrictEqual,
  notDeepStrictEqual,
  ok,
  match,
  throws,
  doesNotThrow,
  ifError,
});
assert.strict = assert;

module.exports = assert;
