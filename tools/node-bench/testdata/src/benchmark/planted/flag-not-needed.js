'use strict';
// Names a flag and runs without it: measured.
const bench = require('../common.js').createBenchmark(main, { dur: [5] }, { flags: ['--no-warnings'] });
function main({ dur }) {
  let k = 0;
  bench.start();
  const end = Date.now() + dur * 100;
  while (Date.now() < end) k++;
  bench.end(k);
}
