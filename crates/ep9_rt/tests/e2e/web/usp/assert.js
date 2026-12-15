// A copy of tests/e2e/web/lib/assert.js of the lane branch m2m16/w6-evt (not on this base; the
// lane merge can keep one copy). Used by the ported node URLSearchParams tests of map M4 W7 P4a
// and the ported node URL tests of research 38 phase U4 (the URL rule was added for them).
// A small node:assert for the ported node tests (ep9rt has no node:assert yet): ok, equal,
// strictEqual, notStrictEqual, deepStrictEqual, notDeepStrictEqual, throws, doesNotThrow,
// rejects, match, fail, ifError. The checks follow node's rules for the values these tests use
// (deepStrictEqual: Object.is for primitives, the same prototype, own enumerable string and
// symbol keys, Map and Set entries, Date and RegExp values, the href of 2 URLs as node's isURL
// rule; throws with a class, a RegExp, a function or an object of expected properties). It runs
// the same in node and in ep9rt (the e2e .out is node's); a failure throws an AssertionError, so
// the run ends with exit 1.
'use strict';

class AssertionError extends Error {
  constructor(message) {
    super(message);
    this.name = 'AssertionError';
    this.code = 'ERR_ASSERTION';
  }
}

function show(v) {
  try {
    if (typeof v === 'string') return JSON.stringify(v);
    if (typeof v === 'symbol' || typeof v === 'bigint') return String(v);
    if (typeof v === 'function') return `[Function ${v.name}]`;
    if (v !== null && typeof v === 'object') return `[object ${v.constructor?.name ?? 'null'}]`;
    return String(v);
  } catch {
    return '<value>';
  }
}

function fail(message = 'Failed') {
  if (message instanceof Error) throw message;
  throw new AssertionError(message);
}

function ok(value, message) {
  if (!value) fail(message ?? `The expression evaluated to a falsy value: ${show(value)}`);
}

function equal(actual, expected, message) {
  // eslint-disable-next-line eqeqeq
  if (!(actual == expected || (actual !== actual && expected !== expected))) {
    fail(message ?? `${show(actual)} == ${show(expected)}`);
  }
}

function strictEqual(actual, expected, message) {
  if (!Object.is(actual, expected)) fail(message ?? `Expected ${show(actual)} to be ${show(expected)}`);
}

function notStrictEqual(actual, expected, message) {
  if (Object.is(actual, expected)) fail(message ?? `Expected ${show(actual)} not to be ${show(expected)}`);
}

function ownKeys(o) {
  return Reflect.ownKeys(o).filter((k) => Object.prototype.propertyIsEnumerable.call(o, k));
}

// node's isURL (lib/internal/url.js), the test of its deep-equal rule for URLs.
function isURL(v) {
  return Boolean(v?.href && v.protocol && v.auth === undefined && v.path === undefined);
}

function isDeepStrictEqual(a, b, seen = new Map()) {
  if (Object.is(a, b)) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) {
    return false;
  }
  if (Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) return false;
  if (Object.prototype.toString.call(a) !== Object.prototype.toString.call(b)) return false;
  if (seen.get(a) === b) return true;
  seen.set(a, b);
  if (a instanceof Date && a.getTime() !== b.getTime()) return false;
  if (a instanceof RegExp && (a.source !== b.source || a.flags !== b.flags)) return false;
  if (a instanceof Error && (a.message !== b.message || a.name !== b.name)) return false;
  if (isURL(a) && (!isURL(b) || a.href !== b.href)) return false;
  if (Array.isArray(a) && a.length !== b.length) return false;
  if (a instanceof Map) {
    if (a.size !== b.size) return false;
    for (const [k, v] of a) {
      if (!b.has(k) || !isDeepStrictEqual(v, b.get(k), seen)) return false;
    }
  }
  if (a instanceof Set) {
    if (a.size !== b.size) return false;
    for (const v of a) {
      if (!b.has(v)) return false;
    }
  }
  const ka = ownKeys(a);
  const kb = ownKeys(b);
  if (ka.length !== kb.length) return false;
  for (const k of ka) {
    if (!Object.prototype.propertyIsEnumerable.call(b, k)) return false;
    if (!isDeepStrictEqual(a[k], b[k], seen)) return false;
  }
  return true;
}

function deepStrictEqual(actual, expected, message) {
  if (!isDeepStrictEqual(actual, expected)) {
    fail(message ?? `Expected values to be strictly deep-equal: ${show(actual)} and ${show(expected)}`);
  }
}

function notDeepStrictEqual(actual, expected, message) {
  if (isDeepStrictEqual(actual, expected)) {
    fail(message ?? `Expected values not to be strictly deep-equal: ${show(actual)}`);
  }
}

function match(string, regexp, message) {
  if (typeof string !== 'string' || !regexp.test(string)) {
    fail(message ?? `The input did not match ${regexp}: ${show(string)}`);
  }
}

// The check of a caught error against `expected` (node's expectedException).
function check(err, expected, message) {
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
    fail(message ?? `The input did not match ${expected}: ${show(String(err))}`);
  }
  if (typeof expected === 'object' && expected !== null) {
    if (typeof err !== 'object' || err === null) fail(message ?? `The error is not an object: ${show(err)}`);
    const keys = Object.keys(expected);
    if (expected instanceof Error) keys.push('name', 'message');
    for (const key of keys) {
      const want = expected[key];
      const got = err[key];
      if (want instanceof RegExp && typeof got === 'string') {
        if (!want.test(got)) fail(message ?? `${key}: ${show(got)} does not match ${want}`);
      } else if (!isDeepStrictEqual(got, want)) {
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
  check(err, expected, message);
}

function doesNotThrow(fn, message) {
  try {
    fn();
  } catch (e) {
    fail(typeof message === 'string' ? message : `Got unwanted exception: ${show(e && e.message)}`);
  }
}

async function rejects(promiseFn, expected, message) {
  const p = typeof promiseFn === 'function' ? promiseFn() : promiseFn;
  let threw = false;
  let err;
  try {
    await p;
  } catch (e) {
    threw = true;
    err = e;
  }
  if (!threw) fail(message ?? 'Missing expected rejection.');
  check(err, expected, message);
}

function ifError(err) {
  if (err !== null && err !== undefined) throw err;
}

module.exports = ok;
Object.assign(module.exports, {
  AssertionError,
  deepStrictEqual,
  doesNotThrow,
  equal,
  fail,
  ifError,
  match,
  notDeepStrictEqual,
  notStrictEqual,
  ok,
  rejects,
  strictEqual,
  throws,
});
module.exports.strict = module.exports;
