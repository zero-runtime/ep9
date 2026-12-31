'use strict';
// As path/toNamespacedPath-posix.js: the folder of the checkout is an argument.
const path = require('path');
const bench = require('../common.js').createBenchmark(main, { dir: [path.join(__dirname, '..')], n: [10] });
function main({ n }) { bench.start(); bench.end(n); }
