'use strict';
// The engine t0 of the test does JSON.parse 5 times: a row clearly below 1.00.
const bench = require('../common.js').createBenchmark(main, { n: [1e7], text: ['[1,2,3]', '{"a":1}'] });
function main({ n, text }) {
  bench.start();
  for (let i = 0; i < n; i++) JSON.parse(text);
  bench.end(n);
}
