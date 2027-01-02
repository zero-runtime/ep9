'use strict';
module.exports = () => `b and ${require('./a.cjs').name()}`;
