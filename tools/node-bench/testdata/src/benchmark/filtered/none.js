'use strict';
// As assert/match.js: its filter keeps no configuration.
const bench = require('../common.js').createBenchmark(main, { n: [2e7], method: ['a', 'b'] }, { combinationFilter: ({ n }) => n === 1 });
function main() { bench.end(1); }
