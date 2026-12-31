'use strict';
// Writes who runs with how much work: the test reads the order and the amounts.
const fs = require('fs');
const bench = require('../common.js').createBenchmark(main, { n: [1e6] });
function main({ n }) {
  if (process.env.PLANTED_LOG) fs.appendFileSync(process.env.PLANTED_LOG, `${typeof structuredClone === 'function' ? 'jitless' : 't0'} ${n}\n`);
  bench.start();
  for (let i = 0; i < n; i++) Math.sqrt(i);
  bench.end(n);
}
