'use strict';
// The engine t0 of the test has no structuredClone: a row with FAIL.
const bench = require('../common.js').createBenchmark(main, { n: [1e5] });
function main({ n }) {
  bench.start();
  for (let i = 0; i < n; i++) structuredClone(i);
  bench.end(n);
}
