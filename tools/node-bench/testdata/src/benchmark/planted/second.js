'use strict';
// Runs one time in t0 and fails the second time: a failure in a round is a FAIL too, not a lost value.
const fs = require('fs');
const path = require('path');
const bench = require('../common.js').createBenchmark(main, { n: [1] });
function main({ n }) {
  const was = path.join(process.env.NODE_TEST_DIR, 'was-here');
  if (typeof structuredClone !== 'function') {
    if (fs.existsSync(was)) throw new Error('not a second time');
    fs.writeFileSync(was, '');
  }
  bench.start();
  JSON.stringify(n);
  bench.end(n);
}
