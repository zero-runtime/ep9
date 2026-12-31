'use strict';
// Runs without its flag, but then it measures something else, as fs/readfile-permission-enabled.js: no row.
const bench = require('../common.js').createBenchmark(main, { n: [10] }, { flags: ['--permission', '--allow-fs-read=*'] });
function main({ n }) {
  bench.start();
  bench.end(n);
}
