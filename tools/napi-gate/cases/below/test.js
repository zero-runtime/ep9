'use strict';
// An addon that is loaded while another one is there: from JS, and below a call of the other one. The constructor of its
// library uses the env of the other one.
const { share, call } = require('./build/Release/outer.node');
globalThis.loads = [];
share();
console.log(require('./build/Release/inner1.node'), loads);
console.log(call(() => {
  const text = require('./build/Release/inner2.node');
  loads.push('behind it');
  return text;
}), loads);
console.log(call(() => call(() => loads.length)));
