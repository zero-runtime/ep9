'use strict';
// 1 ms for each n, and an error for the amounts that the runner takes for the rounds (60) but not for the short runs before
// them: a failure in a round goes back to node's own amount too.
const bench = require('../common.js').createBenchmark(main, { n: [200] });
function main({ n }) {
  if (n > 48 && n < 200) throw new Error('too many open files');
  bench.start();
  const end = Date.now() + n;
  while (Date.now() < end);
  bench.end(n);
}
