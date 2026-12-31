'use strict';
// A stand-in with the name of node's program, 5 ms for each n: it asks for a cache, so its n does not go under LEAST.
const bench = require('../common.js').createBenchmark(main, { n: [1000] });
function main({ n }) {
  bench.start();
  const end = Date.now() + 5 * n;
  while (Date.now() < end);
  bench.end(n);
}
