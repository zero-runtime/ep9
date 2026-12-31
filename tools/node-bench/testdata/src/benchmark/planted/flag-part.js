'use strict';
// Only one of its configurations needs the flag, as streams/iter-creation.js: the other one is a row.
const bench = require('../common.js').createBenchmark(main, { api: ['classic', 'iter'], n: [100] }, { flags: ['--expose-internals'], setup() {} });
function main({ api, n }) {
  if (api === 'iter') require('internal/util');
  bench.start();
  JSON.stringify(n);
  bench.end(n);
}
