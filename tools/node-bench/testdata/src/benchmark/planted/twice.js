'use strict';
// 1 ms for each n in t0 and 2 ms in jitless: clearly above 1.00 with enough time in both, so nothing but --rounds asks for more
// than the first rounds.
const bench = require('../common.js').createBenchmark(main, { n: [200] });
function main({ n }) {
  bench.start();
  const end = Date.now() + n * (typeof structuredClone === 'function' ? 2 : 1);
  while (Date.now() < end);
  bench.end(n);
}
