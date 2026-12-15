// A small stand-in for node:test (ep9_rt has none yet), for the ported test-util-*.js programs:
// test, describe and it run their function in order (an async one is awaited before the next
// starts) with a context of { name, test, assert }; a failure sets the exit code to 1 and
// prints the test name and the error message.
'use strict';
const assert = require('./assert');

let queue = Promise.resolve();

function run(name, fn) {
  queue = queue.then(async () => {
    try {
      await fn({ name, test: run, assert });
    } catch (e) {
      console.log(`not ok: ${name}: ${e && e.message}`);
      process.exitCode = 1;
    }
  });
  return queue;
}

function test(name, options, fn) {
  if (typeof name === 'function') return run(name.name, name);
  if (typeof options === 'function') return run(name, options);
  return run(name, fn);
}

module.exports = test;
module.exports.test = test;
module.exports.describe = test;
module.exports.it = test;
