'use strict';
// Gives a result and ends with exit code 3 in t0: a FAIL.
const bench = require('../common.js').createBenchmark(main, { n: [1e5] });
function main({ n }) {
  bench.start();
  for (let i = 0; i < n; i++) JSON.stringify(i);
  bench.end(n);
  if (typeof structuredClone !== 'function') process.exitCode = 3;
}
