'use strict';
Object.defineProperty(exports, '__esModule', { value: true });
var r = require('./dep.cjs');
exports.own = 3;
Object.keys(r).forEach(function (k) {
  if (k !== 'default' && !Object.prototype.hasOwnProperty.call(exports, k)) Object.defineProperty(exports, k, { enumerable: true, get: function () { return r[k]; } });
});
