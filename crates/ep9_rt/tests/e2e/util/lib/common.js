// A small stand-in for node's test/common/index.js (MIT, THIRD-PARTY-LICENSE "Node.js"), for
// the ported test-util-*.js programs of this folder: mustCall, mustCallAtLeast, mustSucceed,
// mustNotCall, invalidArgTypeHelper (as node's), hasIntl, hasCrypto (false: ep9_rt has no
// node:crypto), isDebug (false). At exit it checks the call counts and prints `ok` when the
// exit code is 0 (the e2e harness needs a line on stdout).
'use strict';
const { inspect } = require('util');

const checks = [];
let exitHooked = false;

function hookExit() {
  if (exitHooked) return;
  exitHooked = true;
  process.on('exit', (code) => {
    for (const c of checks) {
      const bad = c.exact !== undefined ? c.actual !== c.exact : c.actual < c.minimum;
      if (bad) {
        const want = c.exact !== undefined ? `exactly ${c.exact}` : `at least ${c.minimum}`;
        console.log(`mustCall: ${c.name} was called ${c.actual} times, ${want} wanted`);
        process.exitCode = 1;
        return;
      }
    }
    if (code === 0 && !process.exitCode) console.log('ok');
  });
}
hookExit();

function noop() {}

function inner(fn, criteria = 1, field) {
  if (typeof fn === 'number') {
    criteria = fn;
    fn = noop;
  } else if (fn === undefined) {
    fn = noop;
  }
  const context = { [field]: criteria, actual: 0, name: fn.name || '<anonymous>' };
  checks.push(context);
  const wrapped = function() {
    context.actual++;
    return fn.apply(this, arguments);
  };
  Object.defineProperty(wrapped, 'length', { value: fn.length });
  return wrapped;
}

function mustCall(fn, exact) {
  return inner(fn, exact, 'exact');
}

function mustCallAtLeast(fn, minimum) {
  return inner(fn, minimum, 'minimum');
}

function mustSucceed(fn, exact) {
  return mustCall(function(err, ...args) {
    if (err !== null && err !== undefined) throw err;
    if (typeof fn === 'function') return fn.apply(this, args);
  }, exact);
}

function mustNotCall(msg) {
  return function mustNotCall(...args) {
    throw new Error(`${msg || 'function should not have been called'} (${args.length} arguments)`);
  };
}

function invalidArgTypeHelper(input) {
  if (input == null) {
    return ` Received ${input}`;
  }
  if (typeof input === 'function') {
    return ` Received function ${input.name}`;
  }
  if (typeof input === 'object') {
    const name = input.constructor?.name;
    if (typeof name === 'string' && name !== '') {
      return ` Received an instance of ${name}`;
    }
    return ` Received ${inspect(input, { depth: -1 })}`;
  }

  let inspected = inspect(input, { colors: false });
  if (inspected.length > 28) { inspected = `${inspected.slice(inspected, 0, 25)}...`; }

  return ` Received type ${typeof input} (${inspected})`;
}

module.exports = {
  mustCall,
  mustCallAtLeast,
  mustSucceed,
  mustNotCall,
  invalidArgTypeHelper,
  hasIntl: typeof Intl === 'object',
  hasCrypto: false,
  isDebug: false,
  isWindows: process.platform === 'win32',
};
