'use strict';
// Ends with exit code 0 and no result in t0: a FAIL too.
const bench = require('../common.js').createBenchmark(main, { n: [1e6] });
function main({ n }) {
  if (typeof structuredClone !== 'function') return;
  bench.start();
  for (let i = 0; i < n; i++) JSON.stringify(i);
  bench.end(n);
}
