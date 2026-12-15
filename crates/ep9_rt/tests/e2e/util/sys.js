// node:sys is node:util with the DEP0025 warning.
// stderr: [DEP0025] DeprecationWarning: sys is deprecated. Use util instead.
const sys = require('sys');
const util = require('util');
console.log(sys === util, require('node:sys') === sys);
