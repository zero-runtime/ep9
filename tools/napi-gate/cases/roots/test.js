'use strict';
// Random references, wraps, externals, scopes and buffers beside a model of what must be alive (roots.c).
// Flags: --expose-gc
const a = require('./build/Release/roots.node');
let calls = 0;
const kept = [];
a.callback((v) => {
  calls++;
  const list = [];
  for (let i = 0; i < 40; i++) list.push({ i, text: `t${i}` });
  kept[calls % 50] = list;
  if (calls % 16 === 0) global.gc();
  return v;
});
const COUNT = 150;
let round = 0;
(function next() {
  a.run((round + 1) * 7919, 400);
  if (++round < COUNT) return setImmediate(next);
  console.log(a.facts());
})();
