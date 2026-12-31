'use strict';
// Needs a flag of node: the list with the reason.
const bench = require('../common.js').createBenchmark(main, { n: [10] }, { flags: ['--expose-internals'] });
function main({ n }) {
  require('internal/util');
  bench.start();
  bench.end(n);
}
