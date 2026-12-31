'use strict';
// Takes no more than node's own amount of work, as fs/bench-timesSync.js (open files): the runner goes back to it.
const bench = require('../common.js').createBenchmark(main, { n: [500] });
function main({ n }) {
  if (n > 500) throw new Error('too many open files');
  bench.start();
  for (let i = 0; i < n; i++) JSON.stringify(i);
  bench.end(n);
}
