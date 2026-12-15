// A copy of tests/e2e/web/lib/common.js of the lane branch m2m16/w6-evt (not on this base; the
// lane merge can keep one copy). Used by the ported node URLSearchParams tests of map M4 W7 P4a
// and the ported node URL tests of research 38 phase U4 (hasIntl and skip were added for them).
// A small copy of node's test/common for the ported node tests (MIT, node's test/common/index.js
// at v26.14.0: mustCall, mustCallAtLeast, mustNotCall, mustSucceed, expectWarning,
// expectsError, invalidArgTypeHelper). It runs the same in node and in ep9rt (the e2e .out is
// node's). At exit (status 0) it checks the mustCall counts and prints one line, so a passing
// test prints a line; node's common adds its exit listener at the first mustCall, this one at
// load.
'use strict';
const assert = require('./assert');

const noop = () => {};
const mustCallChecks = [];

function runCallChecks(exitCode) {
  if (exitCode !== 0) return;
  const failed = mustCallChecks.filter((context) => {
    if ('minimum' in context) {
      context.messageSegment = `at least ${context.minimum}`;
      return context.actual < context.minimum;
    }
    context.messageSegment = `exactly ${context.exact}`;
    return context.actual !== context.exact;
  });
  for (const context of failed) {
    print(`Mismatched ${context.name} function calls. Expected ${context.messageSegment}, actual ${context.actual}.`);
  }
  if (failed.length) process.exit(1);
  print(`common: ${mustCallChecks.length} mustCall checks passed`);
}

function mustCallInner(fn, criteria = 1, field) {
  if (typeof fn === 'number') {
    criteria = fn;
    fn = noop;
  } else if (fn === undefined) {
    fn = noop;
  }
  if (typeof criteria !== 'number') throw new TypeError(`Invalid ${field} value: ${criteria}`);
  const context = { [field]: criteria, actual: 0, name: fn.name || '<anonymous>' };
  mustCallChecks.push(context);
  const _return = function () {
    context.actual++;
    return fn.apply(this, arguments);
  };
  Object.defineProperties(_return, {
    name: { value: fn.name, writable: false, enumerable: false, configurable: true },
    length: { value: fn.length, writable: false, enumerable: false, configurable: true },
  });
  return _return;
}

function mustCall(fn, exact) {
  return mustCallInner(fn, exact, 'exact');
}

function mustCallAtLeast(fn, minimum) {
  return mustCallInner(fn, minimum, 'minimum');
}

function mustSucceed(fn, exact) {
  return mustCall(function (err, ...args) {
    assert.ifError(err);
    if (typeof fn === 'function') return fn.apply(this, args);
  }, exact);
}

function mustNotCall(msg) {
  return function mustNotCall(...args) {
    assert.fail(`${msg || 'function should not have been called'}` +
      (args.length > 0 ? ` (called with ${args.length} arguments)` : ''));
  };
}

function expectWarningOne(name, expected, code) {
  if (typeof expected === 'string') {
    expected = [[expected, code]];
  } else if (!Array.isArray(expected)) {
    expected = Object.entries(expected).map(([a, b]) => [b, a]);
  } else if (expected.length !== 0 && !Array.isArray(expected[0])) {
    expected = [[expected[0], expected[1]]];
  }
  // Remove the "nested" array structure.
  return mustCall((warning) => {
    const expectedProperties = expected.shift();
    if (!expectedProperties) {
      assert.fail(`Unexpected extra warning received: ${warning}`);
    }
    const [message, code] = expectedProperties;
    assert.strictEqual(warning.name, name);
    if (typeof message === 'string') {
      assert.strictEqual(warning.message, message);
    } else {
      assert.match(warning.message, message);
    }
    assert.strictEqual(warning.code, code);
  }, expected.length);
}

let catchWarning;
function expectWarning(nameOrMap, expected, code) {
  if (catchWarning === undefined) {
    catchWarning = {};
    process.on('warning', (warning) => {
      if (!catchWarning[warning.name]) {
        throw new TypeError(`"${warning.name}" was triggered without being expected.`);
      }
      catchWarning[warning.name](warning);
    });
  }
  if (typeof nameOrMap === 'string') {
    catchWarning[nameOrMap] = expectWarningOne(nameOrMap, expected, code);
  } else {
    for (const name of Object.keys(nameOrMap)) {
      catchWarning[name] = expectWarningOne(name, nameOrMap[name]);
    }
  }
}

function expectsError(validator, exact) {
  return mustCall((...args) => {
    if (args.length !== 1) assert.fail(`Expected one argument, got ${args.length}`);
    const error = args.pop();
    assert.strictEqual(Object.prototype.propertyIsEnumerable.call(error, 'message'), false);
    assert.throws(() => { throw error; }, validator);
    return true;
  }, exact);
}

// node's util.inspect of a primitive (the forms that invalidArgTypeHelper needs).
function inspectPrimitive(v) {
  if (typeof v === 'string') {
    if (!v.includes("'")) return `'${v}'`;
    if (!v.includes('"')) return `"${v}"`;
    return `\`${v}\``;
  }
  if (typeof v === 'number' && Object.is(v, -0)) return '-0';
  if (typeof v === 'bigint') return `${v}n`;
  return String(v);
}

function invalidArgTypeHelper(input) {
  if (input == null) return ` Received ${input}`;
  if (typeof input === 'function') return ` Received function ${input.name}`;
  if (typeof input === 'object') {
    const name = input.constructor?.name;
    if (typeof name === 'string' && name !== '') return ` Received an instance of ${name}`;
    return ' Received [Object: null prototype] {}';
  }
  let inspected = inspectPrimitive(input);
  if (inspected.length > 28) inspected = `${inspected.slice(0, 25)}...`;
  return ` Received type ${typeof input} (${inspected})`;
}

// node's hasIntl is false in a node build with no ICU, where the URL tests that need IDNA skip.
// ep9_url has its own IDNA tables, so the URL tests run in ep9rt with or without Intl: true.
const hasIntl = true;

function skip(msg) {
  print(`1..0 # Skipped: ${msg}`);
  process.exit(0);
}

process.on('exit', runCallChecks);

module.exports = {
  expectWarning,
  expectsError,
  hasIntl,
  invalidArgTypeHelper,
  isWindows: process.platform === 'win32',
  mustCall,
  mustCallAtLeast,
  mustNotCall,
  mustSucceed,
  noop,
  platformTimeout: (ms) => ms,
  skip,
};
