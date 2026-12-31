'use strict';
// The engine jitless of the test does JSON.stringify 5 times: a row clearly above 1.00. The filter keeps one n only, as
// crypto/class-construction.js does: the runner still changes the amount of work.
const bench = require('../common.js').createBenchmark(main, { n: [5e6] }, { combinationFilter: ({ n }) => n === 5e6 });
function main({ n }) {
  bench.start();
  for (let i = 0; i < n; i++) JSON.stringify([1, 2, 3]);
  bench.end(n);
}
