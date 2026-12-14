// A small node:test for the ported node URL tests of research 38 phase U4b (ep9rt has no
// node:test yet): test(name[, options], fn) prints "test <name>", then runs fn at once unless
// options.skip is truthy. A skipped test prints its line too, so the output is the same on
// every platform (node's URL tests skip by platform). A throw ends the run (exit 1), as an
// uncaught failure. node's test() queues fn and reports with its own reporter; these tests make
// no use of that (no subtests, no promises), so the checks are the same.
'use strict';

function test(name, options, fn) {
  if (typeof options === 'function') {
    fn = options;
    options = {};
  }
  print(`test ${name}`);
  if (!options?.skip) fn();
}

module.exports = { test };
