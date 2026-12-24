// What `console.log` and `String` give for the classes of fetch: they are classes, also the two whose
// constructor is a host function of ep9_rt.
const util = require('util');

for (const C of [Headers, Request, Response]) {
  console.log(C, util.inspect({ C }), /^class\s/.test(String(C)), util.inspect(new Map([[C, 1]])));
  class Sub extends C {}
  console.log(Sub);
}
