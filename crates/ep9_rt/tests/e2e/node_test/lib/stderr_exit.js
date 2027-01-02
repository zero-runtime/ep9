'use strict';
// Child test file that writes multiple stderr lines before exiting (`../hooks_abort.js`).
const { test } = require('node:test');

test('stderr-at-exit', () => {
  process.stderr.write('err-line-1\nerr-line-2\nerr-line-3\n');
});
