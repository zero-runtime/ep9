'use strict';
// Fails one time in t0 with node's own amount of work (a setup, so the runner takes no more than that), then runs: the
// amount did not change, so the failure stays.
const fs = require('fs');
const path = require('path');
const bench = require('../common.js').createBenchmark(main, { n: [100] }, { setup() {} });
function main({ n }) {
  const was = path.join(process.env.NODE_TEST_DIR, 'failed-before');
  if (n === 100 && typeof structuredClone !== 'function' && !fs.existsSync(was)) {
    fs.writeFileSync(was, '');
    throw new Error('only the first time');
  }
  bench.start();
  JSON.stringify(n);
  bench.end(n);
}
